//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/execution_managed_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:23:31 Mon

use super::*;
use axum::{ Json, Router, body::Bytes, extract::State, http::{ HeaderMap, Method, StatusCode, Uri }, routing::any };

#[ derive( Default ) ]
struct ServerState { create_keys: Vec< String >, jobs: HashMap< String, ( String, bool ) >, commands: usize, first_create_fails: bool, terminate_confirmed: bool }

async fn gateway( State( state ): State< Arc< AsyncMutex< ServerState > > >, method: Method, uri: Uri, headers: HeaderMap, bytes: Bytes ) -> ( StatusCode, Json< Value > ) {
	assert!( headers.get( "authorization" ).is_some() ); let mut state = state.lock().await;
	let body: Value = if bytes.is_empty() { Value::Null } else { match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } };
	let path = uri.path();
	let response = if path == "/v1/sandboxes" {
		assert_eq!( method, Method::POST ); let key = match headers.get( "x-idempotency-key" ) { Some( value ) => match value.to_str() { Ok( value ) => value.to_owned(), Err( error ) => panic!( "{error}" ) }, None => panic!( "create key" ) }; state.create_keys.push( key ); assert_eq!( body[ "image" ], "fixture-image" ); assert_eq!( body[ "memoryMiB" ], 5120 );
		if state.first_create_fails { state.first_create_fails = false; return ( StatusCode::SERVICE_UNAVAILABLE, Json( json!( { "error": "fixture-private-text" } ) ) ); } json!( { "id": "sandbox-fixture" } )
	} else if path == "/v1/sandboxes/sandbox-fixture/execs" {
		assert_eq!( method, Method::POST ); state.commands += 1;
		let id = match body[ "execId" ].as_str() { Some( value ) => value.to_owned(), None => panic!( "execId" ) }; let command = match body[ "command" ].as_str() { Some( value ) => value.to_owned(), None => panic!( "command" ) }; state.jobs.insert( id.clone(), ( command.clone(), false ) );
		if command == "uncertain" { return ( StatusCode::BAD_GATEWAY, Json( json!( { "error": "fixture-private-text" } ) ) ); } json!( { "execId": id, "status": "running" } )
	} else if path == "/v1/sandboxes/sandbox-fixture/terminate" { assert_eq!( method, Method::POST ); if state.terminate_confirmed { json!( { "terminated": true } ) } else { json!( { "accepted": true } ) } }
	else {
		let parts: Vec< _ > = path.split( '/' ).collect(); let id = parts[ 5 ]; let Some( ( command, cancelled ) ) = state.jobs.get_mut( id ) else { return ( StatusCode::NOT_FOUND, Json( json!( {} ) ) ); };
		if parts.last() == Some( &"cancel" ) { assert_eq!( method, Method::POST ); *cancelled = true; json!( { "accepted": true } ) } else {
			assert_eq!( method, Method::GET ); if *cancelled { json!( { "execId": id, "status": "cancelled", "returncode": 130, "output": "cancelled" } ) } else if command == "hold" { json!( { "execId": id, "status": "running", "output": "waiting" } ) } else { json!( { "execId": id, "status": "completed", "returncode": 0, "output": "remote-fixture-complete" } ) }
		}
	};
	( StatusCode::OK, Json( response ) )
}

fn args( command: &str, background: bool, persist: bool ) -> TerminalArgs { TerminalArgs { command: command.into(), timeout: Some( 5 ), workdir: None, background, pty: false, notify: None, heartbeat: 0, persist_on_release: persist, notify_on_complete: true, watch_patterns: None } }
fn decoded( result: Result< ToolOutput, AgentError > ) -> Value { let output = match result { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; match serde_json::from_str( &output.content ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }

#[ tokio::test ]
async fn managed_gateway_is_durable_session_bound_and_never_replays_uncertain_execution() {
	let root = std::env::temp_dir().join( format!( "hermes-managed-{}", Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let address = match listener.local_addr() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let state = Arc::new( AsyncMutex::new( ServerState { first_create_fails: true, ..ServerState::default() } ) ); let router = Router::new().fallback( any( gateway ) ).with_state( state.clone() ); let shutdown = CancellationToken::new(); let stop = shutdown.clone();
	let server = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, router ).with_graceful_shutdown( stop.cancelled_owned() ).await { panic!( "{error}" ); } } );
	let config = ManagedModalConfig { endpoint: format!( "http://{address}" ), api_key_env: if cfg!( windows ) { "USERNAME" } else { "USER" }.into(), image: "fixture-image".into(), workdir: "/workspace".into(), journal_path: root.join( "jobs.json" ), persistent_filesystem: true, cpu: None, memory_mib: None, cloud: None, modal: None };
	let tools = match ManagedModal::new( config.clone() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let owner = SessionId::new(); let cancel = CancellationToken::new();
	assert!( matches!( tools.terminal( owner, args( "finish", false, false ), &cancel ).await, Err( error ) if !error.to_string().contains( "fixture-private-text" ) ) );
	let complete = decoded( tools.terminal( owner, args( "finish", false, false ), &cancel ).await ); assert_eq!( complete[ "finished" ], true ); assert_eq!( complete[ "exit_code" ], 0 );
	{ let state = state.lock().await; assert_eq!( state.create_keys.len(), 2 ); assert_eq!( state.create_keys[ 0 ], state.create_keys[ 1 ] ); assert_eq!( state.commands, 1 ); }
	let background = decoded( tools.terminal( owner, args( "hold", true, true ), &cancel ).await ); let id = match background[ "session_id" ].as_str() { Some( value ) => value.to_owned(), None => panic!( "id" ) }; assert!( tools.cancel( SessionId::new(), &id ).await.is_err() );
	if let Err( error ) = tools.release( Some( owner ) ).await { panic!( "{error}" ); } assert!( tools.state.lock().await.sessions.contains_key( &owner ) );
	drop( tools );
	let tools = match ManagedModal::new( config.clone() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( state.lock().await.commands, 2 );
	if let Err( error ) = tools.cancel( owner, &id ).await { panic!( "{error}" ); }
	assert!( tools.terminal( owner, args( "uncertain", true, false ), &cancel ).await.is_err() ); assert_eq!( state.lock().await.commands, 3 );
	assert!( tools.terminal( owner, args( "must-not-start", false, false ), &cancel ).await.is_err() ); assert_eq!( state.lock().await.commands, 3 );
	let unknown = { let journal = tools.state.lock().await; match journal.sessions.get( &owner ).and_then( |sandbox| sandbox.jobs.iter().find( |job| job.status == "unknown" ) ) { Some( value ) => value.id.clone(), None => panic!( "unknown" ) } };
	assert!( matches!( tools.poll( owner, &unknown, &cancel ).await, Ok( value ) if value[ "finished" ] == true ) );
	let foreground_cancel = CancellationToken::new(); let trigger = foreground_cancel.clone();
	let ( foreground, () ) = tokio::join!( tools.terminal( owner, args( "hold", false, false ), &foreground_cancel ), async move { tokio::time::sleep( Duration::from_millis( 40 ) ).await; trigger.cancel(); } );
	assert!( matches!( foreground, Err( AgentError::Cancelled ) ) );
	let first = match tools.notifications( owner ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( first.len(), 4 );
	assert!( matches!( tools.notifications( owner ).await, Ok( value ) if value.is_empty() ) );
	assert!( tools.release( None ).await.is_err() ); assert!( tools.state.lock().await.sessions.contains_key( &owner ) );
	state.lock().await.terminate_confirmed = true; if let Err( error ) = tools.release( None ).await { panic!( "{error}" ); } assert!( tools.state.lock().await.sessions.is_empty() );
	let journal = match std::fs::read_to_string( &config.journal_path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !journal.contains( "remote-fixture-complete" ) && !journal.contains( "Bearer" ) && !journal.contains( "uncertain" ) );
	drop( tools ); shutdown.cancel(); if let Err( error ) = server.await { panic!( "{error}" ); }
	if let Err( error ) = std::fs::remove_dir_all( &root ) { panic!( "{error}" ); }
}
