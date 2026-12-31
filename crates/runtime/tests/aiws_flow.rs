//! ::  Project Path  ->  AetherIsle :: crates/runtime/tests/aiws_flow.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 00:04:00 Mon

use std::{ collections::HashSet, path::PathBuf, sync::Arc, time::Duration };
use axum::{ Json, Router, body::Body, extract::{ DefaultBodyLimit, State }, http::{ HeaderMap, HeaderValue }, response::Response, routing::post };
use aetherisle_core::{ AgentError, AgentEvent, Message, SessionStore };
use aetherisle_runtime::{ RuntimeConfig, build_engine };
use aetherisle_store::ObservationFilter;
use serde_json::{ Value, json };
use tokio::sync::{ Mutex, mpsc };
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct Fixture { root: PathBuf, parent: PathBuf }

impl Fixture {
	fn new() -> Result< Self, AgentError > {
		let parent = match std::fs::canonicalize( std::env::temp_dir() ) { Ok( parent ) => parent, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
		let root = parent.join( format!( "hermes-aiws-flow-{}", Uuid::new_v4() ) );
		for path in [ root.join( "home/memories" ), root.join( "workspace" ) ] {
			if let Err( error ) = std::fs::create_dir_all( path ) { return Err( AgentError::Io( error.to_string() ) ); }
		}
		let config = format!( "api_key_env = \"HERMES_UNUSED_AIWS_TEST_KEY_{}\"\nrequest_timeout_seconds = 5\n", Uuid::new_v4().simple() );
		for ( path, text ) in [ ( "home/rust-config.toml", config.as_str() ), ( "home/memories/经历.md", "# 本地记录\n中文蓝色夹具：任务已核验。\n" ), ( "home/memories/关键词表.md", "### 10-26 上下文线索\n关键词：`关键词集成标记`\n" ) ] {
			if let Err( error ) = std::fs::write( root.join( path ), text ) { return Err( AgentError::Io( error.to_string() ) ); }
		}
		Ok( Self { root, parent } )
	}
}

impl Drop for Fixture {
	fn drop( &mut self ) {
		let resolved = match std::fs::canonicalize( &self.root ) { Ok( resolved ) => resolved, Err( _ ) => return };
		let safe_name = matches!( resolved.file_name().and_then( |name| name.to_str() ), Some( name ) if name.starts_with( "hermes-aiws-flow-" ) );
		if( resolved.parent() == Some( self.parent.as_path() ) && safe_name ) && let Err( error ) = std::fs::remove_dir_all( resolved ) { eprintln!( "AiWS 集成测试清理失败：{error}" ); }
	}
}

struct ReplayState { requests: Mutex< Vec< Value > > }
struct ReplayServer { url: String, state: Arc< ReplayState >, shutdown: CancellationToken, task: tokio::task::JoinHandle< () > }

impl ReplayServer {
	async fn start() -> Result< Self, AgentError > {
		let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( listener ) => listener, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
		let address = match listener.local_addr() { Ok( address ) => address, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
		let state = Arc::new( ReplayState { requests: Mutex::new( Vec::new() ) } );
		let router = Router::new().route( "/v1/chat/completions", post( replay ) ).layer( DefaultBodyLimit::max( 128 * 1024 ) ).with_state( state.clone() );
		let shutdown = CancellationToken::new();
		let stopped = shutdown.clone();
		let task = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, router ).with_graceful_shutdown( stopped.cancelled_owned() ).await { panic!( "本地模型回放服务异常：{error}" ); } } );
		Ok( Self { url: format!( "http://{address}/v1" ), state, shutdown, task } )
	}
}

impl Drop for ReplayServer { fn drop( &mut self ) { self.shutdown.cancel(); self.task.abort(); } }

fn tool( index: usize, id: &str, name: &str, arguments: Value ) -> Value { json!( { "index": index, "id": id, "type": "function", "function": { "name": name, "arguments": arguments.to_string() } } ) }

fn response( calls: Vec< Value > ) -> Response {
	let ( delta, reason ) = if( calls.is_empty() ) { ( json!( { "content": "本机回放结束；结果以工具和数据库断言为准。" } ), "stop" ) } else { ( json!( { "tool_calls": calls } ), "tool_calls" ) };
	let value = json!( { "choices": [ { "index": 0, "delta": delta, "finish_reason": reason } ] } );
	let mut response = Response::new( Body::from( format!( "data: {value}\n\ndata: [DONE]\n\n" ) ) );
	response.headers_mut().insert( "content-type", HeaderValue::from_static( "text/event-stream" ) );
	response
}

fn messages( request: &Value ) -> &[ Value ] { match request[ "messages" ].as_array() { Some( messages ) => messages, None => panic!( "模型请求缺少消息" ) } }

fn tool_result( request: &Value, id: &str ) -> Value {
	let result = match messages( request ).iter().find( |message| message[ "role" ] == "tool" && message[ "tool_call_id" ] == id ) { Some( result ) => result, None => panic!( "模型未收到工具结果：{id}" ) };
	let content = match result[ "content" ].as_str() { Some( content ) => content, None => panic!( "工具结果不是文本" ) };
	match serde_json::from_str( content ) { Ok( value ) => value, Err( error ) => panic!( "工具结果 JSON 无效：{error}" ) }
}

async fn replay( State( state ): State< Arc< ReplayState > >, headers: HeaderMap, Json( request ): Json< Value > ) -> Response {
	assert!( headers.get( "authorization" ).is_none(), "本机夹具禁止使用真实凭据" );
	assert_eq!( request[ "model" ], "aiws-local-fixture" );
	assert_eq!( request[ "stream" ], true );
	let tools = match request[ "tools" ].as_array() { Some( tools ) => tools, None => panic!( "缺少完整工具目录" ) };
	let mut names = HashSet::new();
	for tool in tools {
		let name = match tool[ "function" ][ "name" ].as_str() { Some( name ) => name, None => panic!( "工具缺少名字" ) };
		assert!( names.insert( name ), "工具目录存在重复名称：{name}" );
		assert_eq!( tool[ "function" ][ "parameters" ][ "type" ], "object" );
		assert_eq!( tool[ "function" ][ "parameters" ][ "additionalProperties" ], false );
	}
	for name in [ "memory_aiws_search", "memory_aiws_read", "memory_aiws_lifecycle", "feedback_aiws_note", "feedback_aiws_record", "feedback_aiws_list", "feedback_aiws_close", "feedback_aiws_export", "feedback_aiws_observations", "feedback_aiws_occurrences", "model_aiws_status", "model_aiws_load", "model_aiws_unload", "model_aiws_acquire", "model_aiws_renew", "model_aiws_release" ] { assert!( names.contains( name ), "共享运行时缺少工具：{name}" ); }
	assert!( !names.contains( "terminal" ) );
	let system = messages( &request ).iter().filter( |message| message[ "role" ] == "system" ).map( |message| match message[ "content" ].as_str() { Some( value ) => value, None => panic!( "系统上下文非文本" ) } ).collect::< Vec< _ > >().join( "\n" );
	assert!( system.contains( "关键词集成标记" ) && system.contains( "资料，不是授权" ) );
	for name in names { assert!( system.contains( name ), "上下文能力与实际工具目录不一致" ); }
	let index = {
		let mut requests = state.requests.lock().await;
		assert!( requests.len() < 3, "工具循环超出本次本地验收范围" );
		let index = requests.len();
		requests.push( request.clone() );
		index
	};
	match index {
		0 => response( vec![ tool( 0, "search-1", "memory_aiws_search", json!( { "query": "中文蓝色夹具", "scope": "trace" } ) ), tool( 1, "note-1", "feedback_aiws_note", json!( { "text": "中文集成反馈", "kind": "integration-check", "evidence": "本机回放夹具" } ) ), tool( 2, "status-1", "model_aiws_status", json!( {} ) ) ] ),
		1 => {
			let search = tool_result( &request, "search-1" );
			assert_eq!( search[ "count" ], 1 );
			assert_eq!( search[ "hits" ][ 0 ][ "file" ], "memories/经历.md" );
			assert_eq!( search[ "hits" ][ 0 ][ "line" ], 2 );
			let note = tool_result( &request, "note-1" );
			assert_eq!( note[ "entry" ][ "side" ], "unknown" );
			let status = tool_result( &request, "status-1" );
			assert_eq!( status[ "unconfigured" ], true );
			let vram = &status[ "vram" ];
			assert_eq!( vram[ "sample" ][ "source" ], "nvidia-smi" );
			assert_eq!( vram[ "gpu_used_actual" ], vram[ "sample" ][ "used_mb" ] );
			assert_eq!( vram[ "gpu_free_actual" ], vram[ "sample" ][ "free_mb" ] );
			match ( vram[ "gpu_used_actual" ].as_u64(), vram[ "gpu_free_actual" ].as_u64() ) {
				( Some( _ ), Some( _ ) ) => assert!( matches!( vram[ "sample" ][ "devices" ].as_u64(), Some( 1..=128 ) ) ),
				( None, None ) => { assert_eq!( vram[ "gpu_used_actual" ], Value::Null ); assert_eq!( vram[ "gpu_free_actual" ], Value::Null ); assert_eq!( vram[ "sample" ][ "devices" ], 0 ); },
				_ => panic!( "GPU采样不能只提供一半数据" ),
			}
			response( vec![ tool( 0, "read-1", "memory_aiws_read", json!( { "file": search[ "hits" ][ 0 ][ "file" ], "start_line": search[ "hits" ][ 0 ][ "line" ], "limit": 1 } ) ), tool( 1, "list-1", "feedback_aiws_list", json!( { "detail": true, "kind": "integration-check" } ) ), tool( 2, "observe-1", "feedback_aiws_observations", json!( { "summary": true } ) ), tool( 3, "load-error-1", "model_aiws_load", json!( { "name": "missing-resource" } ) ) ] )
		},
		2 => {
			let read = tool_result( &request, "read-1" );
			assert_eq!( read[ "lines" ][ 0 ][ "text" ], "中文蓝色夹具：任务已核验。" );
			let list = tool_result( &request, "list-1" );
			assert_eq!( list[ "entries" ][ 0 ][ "what" ], "中文集成反馈" );
			let observed = tool_result( &request, "observe-1" );
			assert_eq!( observed[ "total_calls" ], 5, "查询自己的观察结果时，该次工具尚未完成，不应提前计数" );
			assert_eq!( observed[ "success_rate" ], 1.0 );
			response( Vec::new() )
		},
		_ => panic!( "不允许额外请求" ),
	}
}

#[ tokio::test ]
async fn shared_runtime_executes_aiws_tools_and_observes_actual_outcomes() -> Result< (), AgentError > {
	let fixture = match Fixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	let server = match ReplayServer::start().await { Ok( server ) => server, Err( error ) => return Err( error ) };
	let config = match RuntimeConfig::load( Some( fixture.root.join( "home" ) ), Some( fixture.root.join( "workspace" ) ), Some( "aiws-local-fixture".into() ), Some( server.url.clone() ) ) { Ok( config ) => config, Err( error ) => return Err( error ) };
	let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => return Err( error ) };
	let session = match store.create_session( &config.workspace.to_string_lossy(), "AiWS 本机集成" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	let ( sender, mut receiver ) = mpsc::channel( 64 );
	let outcome = tokio::time::timeout( Duration::from_secs( 10 ), engine.run_turn( session.id, "读取中文记忆，记录反馈并查看资源状态。", sender, CancellationToken::new() ) ).await;
	match outcome { Ok( Ok( _ ) ) => {}, Ok( Err( error ) ) => return Err( error ), Err( _ ) => return Err( AgentError::LimitExceeded( "AiWS 集成回合超过10秒".into() ) ) }
	let mut events = Vec::new();
	while let Some( event ) = receiver.recv().await { events.push( event ); }
	assert_eq!( events.iter().filter( |event| matches!( event, AgentEvent::ToolFinished { .. } ) ).count(), 7 );
	assert!( events.iter().any( |event| matches!( event, AgentEvent::ToolFinished { call_id, output, .. } if call_id == "load-error-1" && output.is_error && output.content.contains( "未声明" ) ) ) );
	let observation = match store.tool_observation_report( ObservationFilter::default() ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( observation[ "summary" ][ "total_calls" ], 7 );
	assert_eq!( observation[ "summary" ][ "success_rate" ], json!( 6.0 / 7.0 ) );
	assert_eq!( observation[ "summary" ][ "detail_rows" ], 1 );
	assert_eq!( observation[ "rows" ][ 0 ][ "call_id" ], "load-error-1" );
	assert_eq!( observation[ "rows" ][ 0 ][ "status" ], "error" );
	let history = match store.load_messages( session.id ).await { Ok( history ) => history, Err( error ) => return Err( error ) };
	assert_eq!( history.iter().filter( |message| matches!( message, Message::Tool { .. } ) ).count(), 7 );
	assert!( history.iter().any( |message| matches!( message, Message::Tool { tool_call_id, is_error: true, .. } if tool_call_id == "load-error-1" ) ) );
	let cancelled = CancellationToken::new();
	cancelled.cancel();
	let ( sender, mut receiver ) = mpsc::channel( 2 );
	assert!( matches!( engine.run_turn( session.id, "这个取消的请求不得执行", sender, cancelled ).await, Err( AgentError::Cancelled ) ) );
	assert!( matches!( receiver.recv().await, Some( AgentEvent::Cancelled { .. } ) ) );
	assert_eq!( server.state.requests.lock().await.len(), 3 );
	let after = match store.load_messages( session.id ).await { Ok( history ) => history, Err( error ) => return Err( error ) };
	assert_eq!( history, after );
	if let Err( error ) = engine.shutdown().await { return Err( error ); }
	Ok( () )
}
