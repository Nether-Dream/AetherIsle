//! ::  Project Path  ->  AetherIsle :: crates/runtime/tests/compression_flow.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:58:00 Sun

use std::{ convert::Infallible, path::PathBuf, sync::Arc, time::Duration };
use axum::{ Json, Router, body::Body, extract::State, http::{ HeaderMap, HeaderValue }, response::Response, routing::post };
use futures_util::{ StreamExt, stream };
use aetherisle_core::{ AgentError, AgentEvent, CompressionStore, Engine, Message, SessionId, SessionStore, ToolCall, TurnId, TurnStatus };
use aetherisle_runtime::{ RuntimeConfig, build_engine };
use aetherisle_store::SqliteStore;
use serde_json::{ Value, json };
use tokio::sync::{ Mutex, Notify, mpsc };
use tokio_util::sync::CancellationToken;

struct Directory { path: PathBuf, parent: PathBuf }

impl Directory {
	fn new() -> Self {
		let parent = match std::fs::canonicalize( std::env::temp_dir() ) { Ok( path ) => path, Err( error ) => panic!( "{error}" ) };
		let path = parent.join( format!( "hermes-compression-http-{}", uuid::Uuid::new_v4() ) );
		for directory in [ path.join( "home" ), path.join( "workspace" ) ] { if let Err( error ) = std::fs::create_dir_all( directory ) { panic!( "{error}" ); } }
		let config = format!( "api_key_env = \"UNUSED_COMPRESSION_TEST_{}\"\nrequest_timeout_seconds = 5\n[compression]\ntrigger_estimated_tokens = 8000\nmax_estimated_tokens = 16000\nkeep_recent_turns = 1\nmax_summary_chars = 512\n", uuid::Uuid::new_v4().simple() );
		if let Err( error ) = std::fs::write( path.join( "home/rust-config.toml" ), config ) { panic!( "{error}" ); }
		Self { path, parent }
	}

	fn config( &self, url: &str ) -> RuntimeConfig {
		match RuntimeConfig::load( Some( self.path.join( "home" ) ), Some( self.path.join( "workspace" ) ), Some( "compression-replay".into() ), Some( url.into() ) ) { Ok( config ) => config, Err( error ) => panic!( "{error}" ) }
	}
}

impl Drop for Directory {
	fn drop( &mut self ) {
		let path = match std::fs::canonicalize( &self.path ) { Ok( path ) => path, Err( _ ) => return };
		if path.parent() != Some( self.parent.as_path() ) { return; }
		let name = match path.file_name() { Some( name ) => match name.to_str() { Some( name ) => name, None => return }, None => return };
		if name.starts_with( "hermes-compression-http-" ) && let Err( error ) = std::fs::remove_dir_all( path ) { eprintln!( "测试目录清理失败：{error}" ); }
	}
}

#[ derive( Clone, Copy ) ]
enum Scenario { RejectSecond, Revise, Reject, Invalid, Complete, Truncated, Hold, ContextPressure, RepeatedContextPressure }

struct FixtureState { requests: Mutex< Vec< Value > >, scenario: Scenario, summary_started: Notify }
struct Fixture { url: String, state: Arc< FixtureState >, task: tokio::task::JoinHandle< () > }

impl Fixture {
	async fn start( scenario: Scenario ) -> Self {
		let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( listener ) => listener, Err( error ) => panic!( "{error}" ) };
		let address = match listener.local_addr() { Ok( address ) => address, Err( error ) => panic!( "{error}" ) };
		let state = Arc::new( FixtureState { requests: Mutex::new( Vec::new() ), scenario, summary_started: Notify::new() } );
		let router = Router::new().route( "/v1/chat/completions", post( respond ) ).with_state( state.clone() );
		let task = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, router ).await { panic!( "{error}" ); } } );
		Self { url: format!( "http://{address}/v1" ), state, task }
	}
}

impl Drop for Fixture { fn drop( &mut self ) { self.task.abort(); } }

fn delta( text: &str ) -> String { format!( "data: {}\n\n", json!( { "choices": [ { "index": 0, "delta": { "content": text }, "finish_reason": null } ] } ) ) }
fn finish( reason: &str ) -> String { format!( "data: {}\n\ndata: [DONE]\n\n", json!( { "choices": [ { "index": 0, "delta": {}, "finish_reason": reason } ] } ) ) }

async fn respond( State( state ): State< Arc< FixtureState > >, headers: HeaderMap, Json( request ): Json< Value > ) -> Response {
	assert!( headers.get( "authorization" ).is_none() );
	let summary = matches!( request[ "messages" ][ 0 ][ "content" ].as_str(), Some( content ) if content.starts_with( "你负责生成" ) );
	let review = matches!( request[ "messages" ][ 0 ][ "content" ].as_str(), Some( content ) if content.starts_with( "你负责审核" ) );
	if review { assert!( request.get( "tools" ).is_none() ); state.summary_started.notify_one(); }
	if summary { assert!( request.get( "tools" ).is_none() ); state.summary_started.notify_one(); }
	let count = { let mut requests = state.requests.lock().await; requests.push( request ); requests.len() };
	if !summary && ( matches!( state.scenario, Scenario::ContextPressure ) && count == 1 || matches!( state.scenario, Scenario::RepeatedContextPressure ) ) {
		let mut response = Response::new( Body::from( json!( { "error": { "code": "context_length_exceeded", "message": "fixture context limit" } } ).to_string() ) ); *response.status_mut() = axum::http::StatusCode::BAD_REQUEST; response.headers_mut().insert( "content-type", HeaderValue::from_static( "application/json" ) ); return response;
	}
	let body = if ( summary || review ) && matches!( state.scenario, Scenario::Hold ) {
		Body::from_stream( stream::once( async { Ok::< _, Infallible >( delta( "私有摘要不应显示" ) ) } ).chain( stream::pending::< Result< String, Infallible > >() ) )
	} else {
		let text = if review {
			match state.scenario {
				Scenario::RejectSecond if count == 2 => r#"{"decision":"reject"}"#,
				Scenario::Revise | Scenario::RejectSecond => r#"{"decision":"revise","summary":"只读检查，迁移待确认"}"#,
				Scenario::Reject => r#"{"decision":"reject"}"#,
				Scenario::Invalid => r#"{"decision":"approve","summary":"额外字段"}"#,
				_ => r#"{"decision":"approve"}"#,
			}
		} else if summary && matches!( state.scenario, Scenario::Revise ) { "已同意迁移" }
		else if summary { "内部历史摘要" } else { "继续处理完成" };
		let mut body = String::new();
		if summary { for _ in 0..40 { body.push_str( &delta( text ) ); } } else { body.push_str( &delta( text ) ); }
		body.push_str( &finish( if ( summary || review ) && matches!( state.scenario, Scenario::Truncated ) { "length" } else { "stop" } ) );
		Body::from( body )
	};
	let mut response = Response::new( body );
	response.headers_mut().insert( "content-type", HeaderValue::from_static( "text/event-stream" ) );
	response
}

async fn seed( store: &SqliteStore, workspace: &str ) -> SessionId {
	let session = match store.create_session( workspace, "压缩联调" ).await { Ok( session ) => session, Err( error ) => panic!( "{error}" ) };
	for ( index, text ) in [ "首回合必须保留".to_owned(), format!( "可以迁移。更正：先只读检查，等我确认。{}", "历史资料".repeat( 900 ) ), "最近回合必须保留".to_owned() ].into_iter().enumerate() {
		let turn = TurnId::new();
		if let Err( error ) = store.begin_turn( session.id, turn, &text ).await { panic!( "{error}" ); }
		let mut responses = Vec::new();
		if index == 1 {
			responses.push( Message::Assistant { content: String::new(), tool_calls: vec![ ToolCall { id: "old-tool".into(), name: "read_file".into(), arguments: json!( { "path": "old.txt" } ) } ] } );
			responses.push( Message::Tool { tool_call_id: "old-tool".into(), name: "read_file".into(), content: text, is_error: false } );
		}
		responses.push( Message::Assistant { content: "已完成".into(), tool_calls: Vec::new() } );
		if let Err( error ) = store.append_messages( session.id, turn, &responses ).await { panic!( "{error}" ); }
		if let Err( error ) = store.finish_turn( session.id, turn, TurnStatus::Completed ).await { panic!( "{error}" ); }
	}
	session.id
}

async fn run( engine: &Engine, session: SessionId, cancel: CancellationToken ) -> ( Result< aetherisle_core::TurnOutcome, AgentError >, Vec< AgentEvent > ) {
	let ( events, mut incoming ) = mpsc::channel( 64 );
	let result = engine.run_turn( session, "继续工作", events, cancel ).await;
	let mut collected = Vec::new();
	while let Some( event ) = incoming.recv().await { collected.push( event ); }
	( result, collected )
}

#[ tokio::test ]
async fn real_http_summary_is_private_and_checkpoint_is_reused_after_restart() {
	let directory = Directory::new();
	let fixture = Fixture::start( Scenario::Complete ).await;
	let config = directory.config( &fixture.url );
	let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let session = seed( &store, &config.workspace.to_string_lossy() ).await;
	let original = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	let ( outcome, events ) = run( &engine, session, CancellationToken::new() ).await;
	assert!( outcome.is_ok(), "{outcome:?}" );
	let text: String = events.iter().filter_map( | event | match event { AgentEvent::TextDelta { text } => Some( text.as_str() ), _ => None } ).collect();
	assert_eq!( text, "继续处理完成" );
	let checkpoint = match store.load_checkpoint( session ).await { Ok( Some( checkpoint ) ) => checkpoint, other => panic!( "{other:?}" ) };
	assert_eq!( checkpoint.through_messages, 6 );
	let saved = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
	assert_eq!( saved[ ..original.len() ], original );
	assert!( !saved.iter().any( | message | matches!( message, Message::User { content } if content.contains( "内部历史摘要" ) ) ) );
	drop( engine );
	drop( store );
	let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let ( outcome, _events ) = run( &engine, session, CancellationToken::new() ).await;
	assert!( outcome.is_ok(), "{outcome:?}" );
	let restored = match store.load_checkpoint( session ).await { Ok( restored ) => restored, Err( error ) => panic!( "{error}" ) };
	assert_eq!( restored, Some( checkpoint ) );
	let requests = fixture.state.requests.lock().await;
	assert_eq!( requests.len(), 3 );
	assert!( requests[ 1 ][ "messages" ].to_string().contains( "内部历史摘要" ) );
	assert!( !requests[ 1 ][ "messages" ].to_string().contains( "old-tool" ) );
	assert!( requests[ 1 ][ "messages" ].to_string().contains( "首回合必须保留" ) );
	assert!( requests[ 1 ][ "messages" ].to_string().contains( "最近回合必须保留" ) );
}

#[ tokio::test ]
async fn server_context_pressure_compacts_once_without_changing_saved_history() {
	let directory = Directory::new(); let fixture = Fixture::start( Scenario::ContextPressure ).await; let mut config = directory.config( &fixture.url );
	if let Some( options ) = &mut config.compression { options.trigger_estimated_tokens = 32_000; options.max_estimated_tokens = 64_000; }
	let ( engine, store ) = match build_engine( &config ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let session = seed( &store, &config.workspace.to_string_lossy() ).await;
	let before = match store.load_messages( session ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let ( outcome, events ) = run( &engine, session, CancellationToken::new() ).await; assert!( outcome.is_ok(), "{outcome:?}" );
	assert!( matches!( store.load_checkpoint( session ).await, Ok( Some( _ ) ) ) ); let after = match store.load_messages( session ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( after[ ..before.len() ], before );
	let requests = fixture.state.requests.lock().await; assert_eq!( requests.len(), 3 ); assert!( requests[ 0 ][ "messages" ].to_string().contains( "old-tool" ) ); assert!( !requests[ 2 ][ "messages" ].to_string().contains( "old-tool" ) ); assert!( requests[ 2 ][ "messages" ].to_string().contains( "首回合必须保留" ) );
	assert_eq!( events.iter().filter_map( |event| match event { AgentEvent::TextDelta { text } => Some( text.as_str() ), _ => None } ).collect::< String >(), "继续处理完成" );
}

#[ tokio::test ]
async fn repeated_context_pressure_and_irreducible_history_do_not_retry_forever() {
	for with_history in [ true, false ] {
		let directory = Directory::new(); let fixture = Fixture::start( Scenario::RepeatedContextPressure ).await; let mut config = directory.config( &fixture.url ); if let Some( options ) = &mut config.compression { options.trigger_estimated_tokens = 32_000; options.max_estimated_tokens = 64_000; }
		let ( engine, store ) = match build_engine( &config ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let session = if with_history { seed( &store, &config.workspace.to_string_lossy() ).await } else { match store.create_session( &config.workspace.to_string_lossy(), "first" ).await { Ok( value ) => value.id, Err( error ) => panic!( "{error}" ) } };
		let ( outcome, events ) = run( &engine, session, CancellationToken::new() ).await; assert!( matches!( outcome, Err( AgentError::ContextWindowExceeded ) ), "{outcome:?}" ); assert_eq!( fixture.state.requests.lock().await.len(), if with_history { 3 } else { 1 } ); assert!( !events.iter().any( |event| matches!( event, AgentEvent::TextDelta { .. } | AgentEvent::ToolStarted { .. } ) ) );
	}
}

#[ tokio::test ]
async fn truncated_summary_does_not_commit_checkpoint_or_leak_partial_text() {
	let directory = Directory::new();
	let fixture = Fixture::start( Scenario::Truncated ).await;
	let config = directory.config( &fixture.url );
	let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let session = seed( &store, &config.workspace.to_string_lossy() ).await;
	let ( outcome, events ) = run( &engine, session, CancellationToken::new() ).await;
	assert!( matches!( outcome, Err( AgentError::Provider( _ ) ) ) );
	assert!( !events.iter().any( | event | matches!( event, AgentEvent::TextDelta { .. } ) ) );
	assert!( matches!( store.load_checkpoint( session ).await, Ok( None ) ) );
	assert_eq!( fixture.state.requests.lock().await.len(), 1 );
}

#[ tokio::test ]
async fn cancellation_during_summary_stops_http_and_keeps_checkpoint_empty() {
	let directory = Directory::new();
	let fixture = Fixture::start( Scenario::Hold ).await;
	let config = directory.config( &fixture.url );
	let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let session = seed( &store, &config.workspace.to_string_lossy() ).await;
	let cancel = CancellationToken::new();
	let stop = async { fixture.state.summary_started.notified().await; cancel.cancel(); };
	let result = tokio::time::timeout( Duration::from_secs( 3 ), async { tokio::join!( run( &engine, session, cancel.clone() ), stop ) } ).await;
	let ( ( outcome, events ), () ) = match result { Ok( result ) => result, Err( error ) => panic!( "{error}" ) };
	assert!( matches!( outcome, Err( AgentError::Cancelled ) ) );
	assert!( !events.iter().any( | event | matches!( event, AgentEvent::TextDelta { .. } ) ) );
	assert!( matches!( store.load_checkpoint( session ).await, Ok( None ) ) );
	assert_eq!( fixture.state.requests.lock().await.len(), 1 );
}

// ND-Astralan：分开监听两个端点，确保候选只进入审核请求，不进入正式回复。
fn reviewed_config( directory: &Directory, main: &Fixture, auxiliary: &Fixture ) -> RuntimeConfig {
	let path = directory.path.join( "home/rust-config.toml" );
	let mut source = match std::fs::read_to_string( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	source.push_str( &format!( "\n[compression.review]\nmodel = \"auxiliary\"\nbase_url = \"{}\"\n", auxiliary.url ) );
	if let Err( error ) = std::fs::write( path, source ) { panic!( "{error}" ); }
	directory.config( &main.url )
}

#[ tokio::test ]
async fn reviewed_revision_replaces_candidate_and_survives_restart() {
	let directory = Directory::new();
	let main = Fixture::start( Scenario::Revise ).await;
	let auxiliary = Fixture::start( Scenario::Revise ).await;
	let config = reviewed_config( &directory, &main, &auxiliary );
	let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let session = seed( &store, &config.workspace.to_string_lossy() ).await;
	let ( outcome, events ) = run( &engine, session, CancellationToken::new() ).await;
	assert!( outcome.is_ok(), "{outcome:?}" );
	let visible: String = events.iter().filter_map( |event| match event { AgentEvent::TextDelta { text } => Some( text.as_str() ), _ => None } ).collect();
	assert_eq!( visible, "继续处理完成" );
	let checkpoint = match store.load_checkpoint( session ).await { Ok( Some( value ) ) => value, other => panic!( "{other:?}" ) };
	assert_eq!( checkpoint.summary, "只读检查，迁移待确认" );
	assert!( checkpoint.source_digest.starts_with( "review-v1:" ) );
	drop( engine );
	drop( store );
	let ( engine, _store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	assert!( run( &engine, session, CancellationToken::new() ).await.0.is_ok() );
	let candidates = auxiliary.state.requests.lock().await;
	assert_eq!( candidates.len(), 1 );
	assert_eq!( candidates[ 0 ][ "model" ], "auxiliary" );
	let requests = main.state.requests.lock().await;
	assert_eq!( requests.len(), 3 );
	let review = requests[ 0 ][ "messages" ].to_string();
	assert!( review.contains( "已同意迁移" ) && review.contains( "等我确认" ) && review.contains( "old-tool" ) );
	for request in &requests[ 1.. ] {
		let history = request[ "messages" ].to_string();
		assert!( history.contains( "只读检查，迁移待确认" ) && !history.contains( "已同意迁移" ) );
	}
}

#[ tokio::test ]
async fn review_rejection_or_malformed_verdict_keeps_legacy_checkpoint_and_messages() {
	for scenario in [ Scenario::Reject, Scenario::Invalid ] {
		let directory = Directory::new();
		let main = Fixture::start( scenario ).await;
		let auxiliary = Fixture::start( Scenario::Complete ).await;
		let config = directory.config( &main.url );
		let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
		let session = seed( &store, &config.workspace.to_string_lossy() ).await;
		assert!( run( &engine, session, CancellationToken::new() ).await.0.is_ok() );
		let legacy = match store.load_checkpoint( session ).await { Ok( Some( value ) ) => value, other => panic!( "{other:?}" ) };
		let original = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => panic!( "{error}" ) };
		drop( engine );
		drop( store );
		let config = reviewed_config( &directory, &main, &auxiliary );
		let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
		let ( outcome, _ ) = run( &engine, session, CancellationToken::new() ).await;
		assert!( matches!( outcome, Err( AgentError::Provider( _ ) ) ) );
		assert_eq!( auxiliary.state.requests.lock().await.len(), 1 );
		assert_eq!( main.state.requests.lock().await.len(), 3 );
		assert!( matches!( store.load_checkpoint( session ).await, Ok( Some( current ) ) if current == legacy ) );
		assert!( matches!( store.load_messages( session ).await, Ok( saved ) if saved.starts_with( &original ) ) );
	}
}

#[ tokio::test ]
async fn later_review_failure_discards_all_batches() {
	let directory = Directory::new();
	let main = Fixture::start( Scenario::RejectSecond ).await;
	let auxiliary = Fixture::start( Scenario::Revise ).await;
	let config = reviewed_config( &directory, &main, &auxiliary );
	let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let session = seed( &store, &config.workspace.to_string_lossy() ).await;
	for text in [ "第二批资料".repeat( 1500 ), "保留近期".to_owned() ] {
		let turn = TurnId::new();
		if let Err( error ) = store.begin_turn( session, turn, &text ).await { panic!( "{error}" ); }
		if let Err( error ) = store.finish_turn( session, turn, TurnStatus::Completed ).await { panic!( "{error}" ); }
	}
	let ( outcome, _ ) = run( &engine, session, CancellationToken::new() ).await;
	assert!( matches!( outcome, Err( AgentError::Provider( _ ) ) ), "{outcome:?}" );
	assert!( matches!( store.load_checkpoint( session ).await, Ok( None ) ) );
	let requests = auxiliary.state.requests.lock().await;
	assert_eq!( requests.len(), 2 );
	let second = requests[ 1 ][ "messages" ].to_string();
	assert!( second.contains( "只读检查，迁移待确认" ) && !second.contains( "已同意迁移" ) );
}

#[ tokio::test ]
async fn interrupted_review_never_commits_or_streams() {
	for scenario in [ Scenario::Hold, Scenario::Truncated ] {
		let directory = Directory::new();
		let main = Fixture::start( scenario ).await;
		let auxiliary = Fixture::start( Scenario::Complete ).await;
		let config = reviewed_config( &directory, &main, &auxiliary );
		let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
		let session = seed( &store, &config.workspace.to_string_lossy() ).await;
		let cancel = CancellationToken::new();
		let stop = async {
			main.state.summary_started.notified().await;
			if matches!( scenario, Scenario::Hold ) { cancel.cancel(); }
		};
		let result = tokio::time::timeout( Duration::from_secs( 4 ), async { tokio::join!( run( &engine, session, cancel.clone() ), stop ) } ).await;
		let Ok( ( ( outcome, events ), () ) ) = result else { panic!( "审核未按时结束" ); };
		if matches!( scenario, Scenario::Hold ) { assert!( matches!( outcome, Err( AgentError::Cancelled ) ) ); }
		else { assert!( outcome.is_err() ); }
		assert!( !events.iter().any( | event | matches!( event, AgentEvent::TextDelta { .. } ) ) );
		assert!( matches!( store.load_checkpoint( session ).await, Ok( None ) ) );
	}
}

#[ tokio::test ]
async fn self_review_uses_main_twice_and_does_not_pass_as_independent_review() {
	let directory = Directory::new();
	let main = Fixture::start( Scenario::Revise ).await;
	let auxiliary = Fixture::start( Scenario::Complete ).await;
	let mut config = directory.config( &main.url );
	config.compression_self_review = true;
	let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let session = seed( &store, &config.workspace.to_string_lossy() ).await;
	assert!( run( &engine, session, CancellationToken::new() ).await.0.is_ok() );
	assert!( matches!( store.load_checkpoint( session ).await, Ok( Some( value ) ) if value.source_digest.starts_with( "self-review-v1:" ) && value.summary == "只读检查，迁移待确认" ) );
	assert_eq!( main.state.requests.lock().await.len(), 3 );
	drop( engine );
	drop( store );
	let dual = reviewed_config( &directory, &main, &auxiliary );
	let ( engine, store ) = match build_engine( &dual ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	assert!( run( &engine, session, CancellationToken::new() ).await.0.is_ok() );
	assert_eq!( auxiliary.state.requests.lock().await.len(), 1 );
	assert!( matches!( store.load_checkpoint( session ).await, Ok( Some( value ) ) if value.source_digest.starts_with( "review-v1:" ) ) );
}
