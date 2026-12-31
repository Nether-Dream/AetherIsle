//! ::  Project Path  ->  AetherIsle :: crates/runtime/tests/runtime_flow.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:20:00 Sun

use std::{ convert::Infallible, path::PathBuf, sync::Arc, time::Duration };
use axum::{ Json, Router, body::Body, extract::State, http::{ HeaderMap, HeaderValue }, response::Response, routing::post };
use futures_util::{ StreamExt, stream };
use aetherisle_core::{ AgentError, AgentEvent, Engine, EngineOptions, Message, SessionId, SessionStore, ToolCall, ToolExecutor, TurnId, TurnStatus };
use aetherisle_runtime::{ BuiltinTools, OpenAiProvider, RuntimeConfig, build_engine };
use aetherisle_store::SqliteStore;
use serde_json::{ Value, json };
use tokio::sync::{ Mutex, mpsc };
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct TestDirectory {
	root: PathBuf,
	parent: PathBuf,
}

impl TestDirectory {
	fn new() -> Self {
		let parent = match std::fs::canonicalize( std::env::temp_dir() ) {
			Ok( parent ) => parent,
			Err( error ) => panic!( "临时目录不可用：{error}" ),
		};
		let root = parent.join( format!( "hermes-runtime-test-{}", Uuid::new_v4() ) );
		if let Err( error ) = std::fs::create_dir( &root ) { panic!( "创建临时目录失败：{error}" ); }
		if let Err( error ) = std::fs::create_dir( root.join( "workspace" ) ) { panic!( "创建测试工作区失败：{error}" ); }
		if let Err( error ) = std::fs::create_dir( root.join( "home" ) ) { panic!( "创建测试配置目录失败：{error}" ); }
		let configuration = format!( "api_key_env = \"HERMES_UNUSED_TEST_KEY_{}\"\nrequest_timeout_seconds = 5\n", Uuid::new_v4().simple() );
		if let Err( error ) = std::fs::write( root.join( "home/rust-config.toml" ), configuration ) { panic!( "创建测试配置失败：{error}" ); }
		Self { root, parent }
	}

	fn config( &self, base_url: &str ) -> RuntimeConfig {
		match RuntimeConfig::load( Some( self.root.join( "home" ) ), Some( self.root.join( "workspace" ) ), Some( "replay-model".to_owned() ), Some( base_url.to_owned() ) ) {
			Ok( configuration ) => configuration,
			Err( error ) => panic!( "加载测试配置失败：{error}" ),
		}
	}

	fn database( &self ) -> PathBuf { self.root.join( "home/rust-state-v1.db" ) }
}

impl Drop for TestDirectory {
	fn drop( &mut self ) {
		let resolved = match std::fs::canonicalize( &self.root ) {
			Ok( resolved ) => resolved,
			Err( _ ) => return,
		};
		if resolved.parent() != Some( self.parent.as_path() ) { return; }
		let name = match resolved.file_name().and_then( |name| name.to_str() ) { Some( name ) => name, None => return };
		if !name.starts_with( "hermes-runtime-test-" ) { return; }
		if let Err( error ) = std::fs::remove_dir_all( resolved ) { eprintln!( "测试临时目录清理失败：{error}" ); }
	}
}

#[ derive( Clone, Copy ) ]
enum Scenario { ToolThenAnswer, Truncated, Hold, InvalidArguments, Conversation }

#[ path = "support/queue_flow.rs" ]
mod queue_flow;

#[ path = "support/model_switch.rs" ]
mod model_switch;

struct ReplayState {
	scenario: Scenario,
	requests: Mutex< Vec< Value > >,
}

struct ReplayServer {
	url: String,
	state: Arc< ReplayState >,
	shutdown: CancellationToken,
	task: tokio::task::JoinHandle< () >,
}

impl ReplayServer {
	async fn start( scenario: Scenario ) -> Self {
		let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await {
			Ok( listener ) => listener,
			Err( error ) => panic!( "测试服务无法监听：{error}" ),
		};
		let address = match listener.local_addr() { Ok( address ) => address, Err( error ) => panic!( "{error}" ) };
		let state = Arc::new( ReplayState { scenario, requests: Mutex::new( Vec::new() ) } );
		let router = Router::new().route( "/v1/chat/completions", post( replay ) ).with_state( state.clone() );
		let shutdown = CancellationToken::new();
		let cancellation = shutdown.clone();
		let task = tokio::spawn( async move {
			if let Err( error ) = axum::serve( listener, router ).with_graceful_shutdown( cancellation.cancelled_owned() ).await { panic!( "测试服务失败：{error}" ); }
		} );
		Self { url: format!( "http://{address}/v1" ), state, shutdown, task }
	}
}

impl Drop for ReplayServer {
	fn drop( &mut self ) { self.shutdown.cancel(); self.task.abort(); }
}

fn frame( value: Value ) -> String { format!( "data: {value}\r\n\r\n" ) }

fn text_frame( text: &str ) -> String {
	frame( json!( { "choices": [ { "index": 0, "delta": { "content": text }, "finish_reason": null } ] } ) )
}

fn finished_frame( reason: &str ) -> String {
	frame( json!( { "choices": [ { "index": 0, "delta": {}, "finish_reason": reason } ] } ) )
}

fn tool_frames( arguments: &str ) -> String {
	let split = arguments.char_indices().nth( 10 ).map( |( index, _ )| index );
	let ( first, second ) = match split { Some( split ) => arguments.split_at( split ), None => ( arguments, "" ) };
	let mut body = frame( json!( { "choices": [ { "index": 0, "delta": { "tool_calls": [ { "index": 0, "id": "write-1", "type": "function", "function": { "name": "write_file", "arguments": first } } ] }, "finish_reason": null } ] } ) );
	body.push_str( &frame( json!( { "choices": [ { "index": 0, "delta": { "tool_calls": [ { "index": 0, "function": { "arguments": second } } ] }, "finish_reason": "tool_calls" } ] } ) ) );
	body.push_str( "data: [DONE]\r\n\r\n" );
	body
}

async fn replay( State( state ): State< Arc< ReplayState > >, headers: HeaderMap, Json( request ): Json< Value > ) -> Response {
	assert!( headers.get( "authorization" ).is_none(), "测试不应读取或发送真实密钥" );
	assert_eq!( request[ "model" ], "replay-model" );
	assert_eq!( request[ "stream" ], true );
	let index = {
		let mut requests = state.requests.lock().await;
		let index = requests.len();
		requests.push( request );
		index
	};
	let body = match state.scenario {
		Scenario::ToolThenAnswer if index == 0 => {
			let args = json!( { "path": "result.txt", "content": "Rust 已写入。\n" } ).to_string();
			tool_frames( &args )
		}
		Scenario::InvalidArguments if index == 0 => tool_frames( "{invalid JSON" ),
		Scenario::Conversation => format!( "{}{}data: [DONE]\r\n\r\n", text_frame( &format!( "回放响应 {}，仅用于传输验收。", index + 1 ) ), finished_frame( "stop" ) ),
		Scenario::Truncated => text_frame( "未结束的回复" ),
		Scenario::Hold => {
			let opening = text_frame( "开始" );
			let body = Body::from_stream( stream::once( async move { Ok::< _, Infallible >( opening.into_bytes() ) } ).chain( stream::pending::< Result< Vec< u8 >, Infallible > >() ) );
			let mut response = Response::new( body );
			response.headers_mut().insert( "content-type", HeaderValue::from_static( "text/event-stream" ) );
			return response;
		}
		_ => {
			let text = if index <= 1 { "文件已保存。" } else { "继续会话。" };
			format!( "{}{}{}data: [DONE]\r\n\r\n", text_frame( "  " ), text_frame( text ), finished_frame( "stop" ) )
		}
	};
	let chunks: Vec< Result< Vec< u8 >, Infallible > > = body.as_bytes().chunks( 7 ).map( |chunk| Ok( chunk.to_vec() ) ).collect();
	let mut response = Response::new( Body::from_stream( stream::iter( chunks ) ) );
	response.headers_mut().insert( "content-type", HeaderValue::from_static( "text/event-stream" ) );
	response
}

fn engine( config: &RuntimeConfig, store: Arc< SqliteStore > ) -> Engine {
	let provider = match OpenAiProvider::new( config ) { Ok( provider ) => provider, Err( error ) => panic!( "{error}" ) };
	let tools = BuiltinTools::new( config.workspace.clone(), store.clone(), false );
	Engine::new( Arc::new( provider ), Arc::new( tools ), store, EngineOptions { system_prompt: "integration-test".to_owned(), max_tool_rounds: 4 } )
}

fn open( directory: &TestDirectory ) -> Arc< SqliteStore > {
	match SqliteStore::open( directory.database() ) { Ok( store ) => Arc::new( store ), Err( error ) => panic!( "{error}" ) }
}

async fn session( store: &SqliteStore, config: &RuntimeConfig ) -> SessionId {
	match store.create_session( &config.workspace.to_string_lossy(), "integration" ).await { Ok( session ) => session.id, Err( error ) => panic!( "{error}" ) }
}

async fn run( engine: &Engine, session: SessionId, input: &str ) -> ( Result< aetherisle_core::TurnOutcome, AgentError >, Vec< AgentEvent > ) {
	let ( sender, mut receiver ) = mpsc::channel( 64 );
	let result = engine.run_turn( session, input, sender, CancellationToken::new() ).await;
	let mut events = Vec::new();
	while let Some( event ) = receiver.recv().await { events.push( event ); }
	( result, events )
}

fn wire_messages( request: &Value ) -> &[ Value ] {
	match request[ "messages" ].as_array() { Some( messages ) => messages, None => panic!( "请求必须包含消息数组" ) }
}

fn wire_system_text( request: &Value ) -> String {
	let mut parts = Vec::new();
	for message in wire_messages( request ) {
		if( message[ "role" ] != "system" ) { continue; }
		match message[ "content" ].as_str() { Some( content ) => parts.push( content ), None => panic!( "系统消息必须是文本" ) }
	}
	parts.join( "\n" )
}

#[ tokio::test ]
async fn built_runtime_sends_identity_live_instruction_sources_and_complete_conversation() {
	let directory = TestDirectory::new();
	let server = ReplayServer::start( Scenario::Conversation ).await;
	let config = directory.config( &server.url );
	let agents_path = config.workspace.join( "AGENTS.md" );
	let soul_path = config.home.join( "SOUL.md" );
	if let Err( error ) = std::fs::write( &agents_path, "项目约束版本一：CONTRACT_AGENTS_V1" ) { panic!( "{error}" ); }
	if let Err( error ) = std::fs::write( &soul_path, "表达约束版本一：CONTRACT_SOUL_V1" ) { panic!( "{error}" ); }
	let ( agent, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let session = session( &store, &config ).await;
	let input_first = "第一个普通问题，只检查请求传输。";
	let ( first, _events ) = run( &agent, session, input_first ).await;
	let first = match first { Ok( outcome ) => outcome.text, Err( error ) => panic!( "{error}" ) };
	{
		let requests = server.state.requests.lock().await;
		assert_eq!( requests.len(), 1 );
		let request = &requests[ 0 ];
		assert!( request.get( "tool_choice" ).is_none(), "普通对话不能强制调用工具" );
		let system = wire_system_text( request );
		assert!( system.contains( &config.model ), "配置模型必须传入上下文" );
		assert!( system.contains( "127.0.0.1" ), "模型服务主机必须传入上下文" );
		assert!( system.contains( config.workspace.to_string_lossy().as_ref() ), "实际工作区必须传入上下文" );
		assert!( system.to_lowercase().contains( std::env::consts::OS ), "实际操作系统必须传入上下文" );
		assert!( system.contains( &json!( agents_path.to_string_lossy() ).to_string() ), "项目约束必须标注文件来源" );
		assert!( system.contains( &json!( soul_path.to_string_lossy() ).to_string() ), "表达约束必须标注文件来源" );
		assert_eq!( system.matches( "CONTRACT_AGENTS_V1" ).count(), 1 );
		assert_eq!( system.matches( "CONTRACT_SOUL_V1" ).count(), 1 );
		let tools = match request[ "tools" ].as_array() { Some( tools ) => tools, None => panic!( "请求缺少工具声明" ) };
		assert!( !tools.is_empty() );
		for tool in tools {
			let name = match tool[ "function" ][ "name" ].as_str() { Some( name ) => name, None => panic!( "工具缺少名称" ) };
			assert!( system.contains( name ), "上下文工具能力必须与实际声明一致：{name}" );
			assert_ne!( name, "terminal", "默认不应提供终端工具" );
		}
	}
	if let Err( error ) = std::fs::write( &agents_path, "项目约束版本二：CONTRACT_AGENTS_V2" ) { panic!( "{error}" ); }
	if let Err( error ) = std::fs::write( &soul_path, "表达约束版本二：CONTRACT_SOUL_V2" ) { panic!( "{error}" ); }
	let input_second = "第二个普通问题，保留此前消息。";
	let ( second, _events ) = run( &agent, session, input_second ).await;
	let second = match second { Ok( outcome ) => outcome.text, Err( error ) => panic!( "{error}" ) };
	{
		let requests = server.state.requests.lock().await;
		assert_eq!( requests.len(), 2 );
		let request = &requests[ 1 ];
		assert!( request.get( "tool_choice" ).is_none() );
		let system = wire_system_text( request );
		assert!( !system.contains( "CONTRACT_AGENTS_V1" ) && !system.contains( "CONTRACT_SOUL_V1" ), "下一轮不应重放旧文件内容" );
		assert_eq!( system.matches( "CONTRACT_AGENTS_V2" ).count(), 1 );
		assert_eq!( system.matches( "CONTRACT_SOUL_V2" ).count(), 1 );
		let conversation: Vec< &Value > = wire_messages( request ).iter().filter( |message| message[ "role" ] != "system" ).collect();
		assert_eq!( conversation, vec![ &json!( { "role": "user", "content": input_first } ), &json!( { "role": "assistant", "content": first } ), &json!( { "role": "user", "content": input_second } ) ] );
	}
	let persisted = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	assert_eq!( persisted, vec![ Message::User { content: input_first.to_owned() }, Message::Assistant { content: first, tool_calls: Vec::new() }, Message::User { content: input_second.to_owned() }, Message::Assistant { content: second, tool_calls: Vec::new() } ], "动态指令只能存在于本次请求，不能写入历史" );
}

#[ tokio::test ]
async fn built_runtime_reports_enabled_terminal_from_actual_tool_schema() {
	let directory = TestDirectory::new();
	let server = ReplayServer::start( Scenario::Conversation ).await;
	let mut config = directory.config( &server.url );
	config.allow_shell = true;
	let ( agent, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let session = session( &store, &config ).await;
	let ( result, events ) = run( &agent, session, "仅检查工具声明，不执行命令。" ).await;
	assert!( result.is_ok() );
	assert!( !events.iter().any( |event| matches!( event, AgentEvent::ToolStarted { .. } ) ) );
	let requests = server.state.requests.lock().await;
	assert_eq!( requests.len(), 1 );
	let request = &requests[ 0 ];
	let tools = match request[ "tools" ].as_array() { Some( tools ) => tools, None => panic!( "请求缺少工具声明" ) };
	assert!( tools.iter().any( |tool| tool[ "function" ][ "name" ] == "terminal" ) );
	assert!( wire_system_text( request ).contains( "terminal" ) );
	assert!( request.get( "tool_choice" ).is_none() );
}

#[ tokio::test ]
async fn real_http_tool_flow_persists_and_resumes_after_database_reopen() {
	let directory = TestDirectory::new();
	let server = ReplayServer::start( Scenario::ToolThenAnswer ).await;
	let config = directory.config( &server.url );
	let store = open( &directory );
	let session = session( &store, &config ).await;
	let agent = engine( &config, store.clone() );
	let ( outcome, events ) = run( &agent, session, "写入文件" ).await;
	let outcome = match outcome { Ok( outcome ) => outcome, Err( error ) => panic!( "{error}" ) };
	assert_eq!( outcome.text, "  文件已保存。" );
	let contents = match std::fs::read_to_string( config.workspace.join( "result.txt" ) ) { Ok( contents ) => contents, Err( error ) => panic!( "{error}" ) };
	assert_eq!( contents, "Rust 已写入。\n" );
	assert!( events.iter().any( |event| matches!( event, AgentEvent::TextDelta { text } if text == "  " ) ) );
	assert_eq!( events.iter().filter( |event| matches!( event, AgentEvent::Completed { .. } ) ).count(), 1 );
	let requests = server.state.requests.lock().await;
	assert_eq!( requests.len(), 2 );
	let messages = match requests[ 1 ][ "messages" ].as_array() { Some( messages ) => messages, None => panic!( "wire messages missing" ) };
	assert!( messages.iter().any( |message| message[ "role" ] == "tool" && message[ "tool_call_id" ] == "write-1" ) );
	let assistant = match messages.iter().find( |message| message.get( "tool_calls" ).is_some() ) { Some( assistant ) => assistant, None => panic!( "assistant tool calls missing" ) };
	assert!( assistant[ "tool_calls" ][ 0 ][ "function" ][ "arguments" ].is_string() );
	drop( requests );
	let persisted = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	assert_eq!( persisted.len(), 4 );
	assert!( matches!( &persisted[ 2 ], Message::Tool { tool_call_id, is_error: false, .. } if tool_call_id == "write-1" ) );
	drop( agent );
	drop( store );
	let reopened = open( &directory );
	assert_eq!( match reopened.recover_interrupted().await { Ok( count ) => count, Err( error ) => panic!( "{error}" ) }, 0 );
	let resumed = engine( &config, reopened.clone() );
	let ( result, _events ) = run( &resumed, session, "继续" ).await;
	assert!( matches!( result, Ok( outcome ) if outcome.text == "  继续会话。" ) );
	let requests = server.state.requests.lock().await;
	assert_eq!( requests.len(), 3 );
	let messages = match requests[ 2 ][ "messages" ].as_array() { Some( messages ) => messages, None => panic!( "wire messages missing" ) };
	assert_eq!( messages.iter().filter( |message| message[ "role" ] == "tool" ).count(), 1 );
	assert!( messages.iter().any( |message| message[ "role" ] == "assistant" && message[ "content" ] == "  文件已保存。" ) );
}

#[ tokio::test ]
async fn incomplete_sse_is_failed_without_committing_partial_assistant_text() {
	let directory = TestDirectory::new();
	let server = ReplayServer::start( Scenario::Truncated ).await;
	let config = directory.config( &server.url );
	let store = open( &directory );
	let session = session( &store, &config ).await;
	let ( result, events ) = run( &engine( &config, store.clone() ), session, "测试半截流" ).await;
	assert!( matches!( result, Err( AgentError::Provider( _ ) ) ) );
	assert!( events.iter().any( |event| matches!( event, AgentEvent::TextDelta { text } if text == "未结束的回复" ) ) );
	assert!( !events.iter().any( |event| matches!( event, AgentEvent::Completed { .. } ) ) );
	let persisted = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	assert_eq!( persisted.len(), 1 );
	let turn = TurnId::new();
	assert!( store.begin_turn( session, turn, "允许重试" ).await.is_ok() );
	assert!( store.finish_turn( session, turn, TurnStatus::Cancelled ).await.is_ok() );
}

#[ tokio::test ]
async fn cancelling_a_live_http_stream_does_not_save_partial_answer() {
	let directory = TestDirectory::new();
	let server = ReplayServer::start( Scenario::Hold ).await;
	let config = directory.config( &server.url );
	let store = open( &directory );
	let session = session( &store, &config ).await;
	let agent = engine( &config, store.clone() );
	let ( sender, mut receiver ) = mpsc::channel( 64 );
	let cancel = CancellationToken::new();
	let token = cancel.clone();
	let task = tokio::spawn( async move { agent.run_turn( session, "开始", sender, token ).await } );
	let delta = tokio::time::timeout( Duration::from_secs( 3 ), async {
		while let Some( event ) = receiver.recv().await {
			if matches!( event, AgentEvent::TextDelta { .. } ) { return true; }
		}
		false
	} ).await;
	assert!( matches!( delta, Ok( true ) ) );
	cancel.cancel();
	let result = tokio::time::timeout( Duration::from_secs( 2 ), task ).await;
	assert!( matches!( result, Ok( Ok( Err( AgentError::Cancelled ) ) ) ) );
	let mut terminals = Vec::new();
	while let Some( event ) = receiver.recv().await {
		if matches!( event, AgentEvent::Completed { .. } | AgentEvent::Cancelled { .. } | AgentEvent::Failed { .. } ) { terminals.push( event ); }
	}
	assert_eq!( terminals.len(), 1 );
	assert!( matches!( terminals.first(), Some( AgentEvent::Cancelled { .. } ) ) );
	let persisted = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	assert_eq!( persisted.len(), 1 );
}

#[ tokio::test ]
async fn malformed_tool_arguments_become_a_persisted_error_without_side_effects() {
	let directory = TestDirectory::new();
	let server = ReplayServer::start( Scenario::InvalidArguments ).await;
	let config = directory.config( &server.url );
	let store = open( &directory );
	let session = session( &store, &config ).await;
	let ( result, _events ) = run( &engine( &config, store.clone() ), session, "无效参数" ).await;
	assert!( result.is_ok() );
	assert!( !config.workspace.join( "result.txt" ).exists() );
	let messages = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	assert!( messages.iter().any( |message| matches!( message, Message::Tool { is_error: true, content, .. } if content.contains( "参数无效" ) ) ) );
	assert_eq!( server.state.requests.lock().await.len(), 2 );
}

#[ tokio::test ]
async fn file_tools_reject_escape_paths_and_invalid_parameter_shapes() {
	let directory = TestDirectory::new();
	let config = directory.config( "http://127.0.0.1:1/v1" );
	let store = open( &directory );
	let tools = BuiltinTools::new( config.workspace.clone(), store, false );
	let session = SessionId::new();
	let token = CancellationToken::new();
	let outside = directory.root.join( "outside.txt" );
	if let Err( error ) = std::fs::write( &outside, "protected" ) { panic!( "{error}" ); }
	let mut paths = vec![ "../outside.txt".to_owned(), outside.to_string_lossy().into_owned() ];
	#[ cfg( windows ) ]
	paths.extend( [ "result.txt:stream".to_owned(), "ambiguous. ".to_owned() ] );
	for path in paths {
		let call = ToolCall { id: "malicious".into(), name: "write_file".into(), arguments: json!( { "path": path, "content": "changed" } ) };
		let result = tools.execute( session, &call, &token ).await;
		assert!( matches!( result, Ok( output ) if output.is_error ) );
	}
	let extra = ToolCall { id: "extra".into(), name: "write_file".into(), arguments: json!( { "path": "result.txt", "content": "x", "unknown": true } ) };
	assert!( matches!( tools.execute( session, &extra, &token ).await, Ok( output ) if output.is_error ) );
	let content = match std::fs::read_to_string( &outside ) { Ok( content ) => content, Err( error ) => panic!( "{error}" ) };
	assert_eq!( content, "protected" );
	assert!( !config.workspace.join( "result.txt" ).exists() );
}

#[ tokio::test ]
async fn interrupted_durable_tool_call_is_recovered_without_reexecution() {
	let directory = TestDirectory::new();
	let store = open( &directory );
	let config = directory.config( "http://127.0.0.1:1/v1" );
	let session = session( &store, &config ).await;
	let turn = TurnId::new();
	assert!( store.begin_turn( session, turn, "interrupted" ).await.is_ok() );
	let call = ToolCall { id: "unconfirmed-write".into(), name: "write_file".into(), arguments: json!( { "path": "result.txt", "content": "x" } ) };
	assert!( store.append_messages( session, turn, &[ Message::Assistant { content: String::new(), tool_calls: vec![ call ] } ] ).await.is_ok() );
	drop( store );
	let reopened = open( &directory );
	assert_eq!( match reopened.recover_interrupted().await { Ok( count ) => count, Err( error ) => panic!( "{error}" ) }, 1 );
	let messages = match reopened.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	assert!( matches!( messages.last(), Some( Message::Tool { is_error: true, content, .. } ) if content.contains( "执行状态未知" ) ) );
	assert!( !config.workspace.join( "result.txt" ).exists() );
}

#[ tokio::test ]
async fn unsupported_native_attachment_is_rejected_before_history_and_text_session_remains_usable() {
	let directory = TestDirectory::new();
	let server = ReplayServer::start( Scenario::Conversation ).await;
	let config = directory.config( &server.url );
	let store = open( &directory );
	let session = session( &store, &config ).await;
	let agent = engine( &config, store.clone() );
	let attachments = vec![ aetherisle_core::InputAttachment::Document { mime_type: "application/pdf".into(), name: "test.pdf".into(), data: "JVBERi0=".into() } ];
	let ( sender, mut receiver ) = mpsc::channel( 16 );
	let result = agent.run_rich_turn( session, "读取附件", &attachments, sender, CancellationToken::new() ).await;
	assert!( matches!( result, Err( AgentError::InvalidInput( _ ) ) ) );
	let mut completed = false;
	while let Some( event ) = receiver.recv().await { if matches!( event, AgentEvent::Completed { .. } ) { completed = true; } }
	assert!( !completed );
	let messages = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	assert!( messages.is_empty() );
	assert!( server.state.requests.lock().await.is_empty() );
	let ( result, _ ) = run( &agent, session, "继续普通文本对话" ).await;
	assert!( result.is_ok() );
	let messages = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	assert_eq!( messages.len(), 2 );
	assert!( matches!( &messages[ 0 ], Message::User { content } if content == "继续普通文本对话" ) );
	assert_eq!( server.state.requests.lock().await.len(), 1 );
}
