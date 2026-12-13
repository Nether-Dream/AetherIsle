//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/execution_cloud_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:51:07 Mon

use super::*;
use axum::{ Router, body::Bytes, extract::State, http::{ HeaderMap, Method, StatusCode, Uri }, routing::any };

struct Fixture { vercel: bool, name: String, owner: String, exists: bool, started: bool, creates: usize, commands: usize, resumes: usize, input: String, jobs: HashMap< String, ( String, String, bool ) > }
fn json_response( value: Value ) -> ( StatusCode, String ) { ( StatusCode::OK, value.to_string() ) }
fn sandbox( state: &Fixture ) -> Value { if state.vercel { json!( { "sandbox": { "tags": { "hermes-owner": state.owner } }, "session": { "id": "sbx_fixture", "status": if state.started { "running" } else { "stopped" } } } ) } else { json!( { "id": "sbx_fixture", "labels": { "hermes-owner": state.owner }, "state": if state.started { "started" } else { "stopped" } } ) } }

async fn gateway( State( state ): State< Arc< AsyncMutex< Fixture > > >, method: Method, uri: Uri, headers: HeaderMap, bytes: Bytes ) -> ( StatusCode, String ) {
	assert!( headers.contains_key( "authorization" ) ); let mut state = state.lock().await; let path = uri.path();
	let body: Value = if bytes.is_empty() { Value::Null } else { match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } };
	if path == "/v2/sandboxes" || path == "/sandbox" {
		assert_eq!( method, Method::POST ); state.creates += 1; state.name = match body[ "name" ].as_str() { Some( value ) => value.into(), None => panic!( "name" ) }; state.owner = match body[ if state.vercel { "tags" } else { "labels" } ][ "hermes-owner" ].as_str() { Some( value ) => value.into(), None => panic!( "owner" ) }; state.exists = true; state.started = true;
		if !state.vercel { assert_eq!( body[ "memory" ], 2 ); assert_eq!( body[ "autoStopInterval" ], 5 ); }
		return ( StatusCode::SERVICE_UNAVAILABLE, "fixture-secret-must-not-leak".into() );
	}
	if path == format!( "/v2/sandboxes/{}", state.name ) || path == format!( "/sandbox/{}", state.name ) || path.starts_with( "/sandbox/hermes-" ) || path.starts_with( "/v2/sandboxes/hermes-" ) {
		if !state.exists { return ( StatusCode::NOT_FOUND, "{}".into() ); }
		if method == Method::DELETE { state.exists = false; return json_response( Value::Null ); }
		if path.ends_with( "/start" ) || uri.query().is_some_and( |query| query.contains( "resume=true" ) ) { state.started = true; state.resumes += 1; }
		if path.ends_with( "/stop" ) { state.started = false; }
		return json_response( sandbox( &state ) );
	}
	if path == "/v2/sandboxes/sessions/sbx_fixture/stop" { state.started = false; return json_response( json!( { "session": { "status": "stopped" } } ) ); }
	if path == "/toolbox/sbx_fixture/process/session" { assert_eq!( method, Method::POST ); return ( StatusCode::CREATED, String::new() ); }
	if path == "/v2/sandboxes/sessions/sbx_fixture/cmd" || path.ends_with( "/exec" ) {
		state.commands += 1; let remote = format!( "cmd_{}", state.commands ); let local = if state.vercel { "vercel" } else { match path.split( '/' ).nth( 5 ) { Some( value ) => value, None => panic!( "session path" ) } }.to_string();
		let command = match if state.vercel { body[ "args" ][ 1 ].as_str() } else { body[ "command" ].as_str() } { Some( value ) => value.to_owned(), None => panic!( "command" ) };
		let uncertain = command.contains( "uncertain" ); state.jobs.insert( remote.clone(), ( local, command, false ) );
		if uncertain { return ( StatusCode::BAD_GATEWAY, "fixture-secret-must-not-leak".into() ); }
		return json_response( if state.vercel { json!( { "command": { "id": remote } } ) } else { json!( { "cmdId": remote } ) } );
	}
	if !state.vercel && !path.contains( "/command/" ) && path.starts_with( "/toolbox/sbx_fixture/process/session/" ) {
		let local = match path.rsplit( '/' ).next() { Some( value ) => value, None => panic!( "local id" ) };
		if method == Method::DELETE { state.jobs.retain( |_, job| job.0 != local ); return ( StatusCode::NO_CONTENT, String::new() ); }
		return if state.jobs.values().any( |job| job.0 == local ) { json_response( json!( { "sessionId": local } ) ) } else { ( StatusCode::NOT_FOUND, "{}".into() ) };
	}
	let parts: Vec< _ > = path.split( '/' ).collect(); let remote = match parts.get( if state.vercel { 6 } else { 7 } ) { Some( value ) => *value, None => panic!( "unexpected {path}" ) };
	if path.ends_with( "/stdin" ) || path.ends_with( "/input" ) { state.input = match body[ "data" ].as_str() { Some( value ) => value.into(), None => panic!( "input" ) }; return json_response( json!( {} ) ); }
	if path.ends_with( "/kill" ) { let Some( job ) = state.jobs.get_mut( remote ) else { panic!( "remote" ); }; job.2 = true; return json_response( json!( {} ) ); }
	let Some( job ) = state.jobs.get( remote ) else { return ( StatusCode::NOT_FOUND, "{}".into() ); };
	if path.ends_with( "/logs" ) { return if state.vercel { ( StatusCode::OK, "{\"stream\":\"stdout\",\"data\":\"你好 cloud\"}\n{\"stream\":\"stderr\",\"data\":\" stderr\"}\n".into() ) } else { json_response( json!( { "stdout": "你好 cloud", "stderr": " stderr" } ) ) }; }
	let code = if job.2 { Some( 137 ) } else if job.1.contains( "hold" ) { None } else { Some( 0 ) }; let item = json!( { "id": remote, "exitCode": code } ); json_response( if state.vercel { json!( { "command": item } ) } else { item } )
}

fn args( command: &str ) -> TerminalArgs { TerminalArgs { command: command.into(), timeout: Some( 5 ), workdir: None, background: true, pty: false, notify: None, heartbeat: 0, persist_on_release: false, notify_on_complete: false, watch_patterns: None } }
fn value( result: Result< ToolOutput, AgentError > ) -> Value { let value = match result { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; match serde_json::from_str( &value.content ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }
fn id( value: &Value ) -> String { match value[ "session_id" ].as_str() { Some( value ) => value.into(), None => panic!( "session id" ) } }

async fn roundtrip( vercel: bool, persistent: bool ) {
	let root = std::env::temp_dir().join( format!( "hermes-cloud-{}", Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
	let state = Arc::new( AsyncMutex::new( Fixture { vercel, name: String::new(), owner: String::new(), exists: false, started: false, creates: 0, commands: 0, resumes: 0, input: String::new(), jobs: HashMap::new() } ) );
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let address = match listener.local_addr() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let endpoint = format!( "http://{address}" );
	let shutdown = CancellationToken::new(); let stop = shutdown.clone(); let router = Router::new().fallback( any( gateway ) ).with_state( state.clone() ); let server = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, router ).with_graceful_shutdown( stop.cancelled_owned() ).await { panic!( "{error}" ); } } );
	let cloud = if vercel { CloudBackend::Vercel { project_id: "prj_fixture".into(), team_id: "team_fixture".into(), runtime: "node22".into() } } else { CloudBackend::Daytona { toolbox_endpoint: format!( "{endpoint}/toolbox" ), organization_id: None, target: None } };
	let config = ManagedModalConfig { endpoint, api_key_env: if cfg!( windows ) { "USERNAME" } else { "USER" }.into(), image: if vercel { String::new() } else { "fixture-image".into() }, workdir: "/workspace/it's valid".into(), journal_path: root.join( "jobs.json" ), persistent_filesystem: persistent, cpu: None, memory_mib: Some( 2048 ), cloud: Some( cloud ), modal: None };
	let tools = match ManagedModal::new( config.clone() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let owner = SessionId::new(); let cancel = CancellationToken::new();
	assert!( matches!( tools.terminal( owner, args( "finish" ), &cancel ).await, Err( error ) if !error.to_string().contains( "fixture-secret" ) ) );
	let first = value( tools.terminal( owner, args( "finish" ), &cancel ).await ); let first_id = id( &first ); let completed = match tools.poll( owner, &first_id, &cancel ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( completed[ "output" ], "你好 cloud stderr" ); assert_eq!( completed[ "finished" ], true ); assert_eq!( completed[ "exit_code" ], 0 ); assert_eq!( state.lock().await.creates, 1 );
	let running = id( &value( tools.terminal( owner, args( "hold" ), &cancel ).await ) ); drop( tools ); let tools = match ManagedModal::new( config.clone() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( tools.poll( SessionId::new(), &running, &cancel ).await.is_err() ); assert_eq!( state.lock().await.commands, 2 );
	let process = ProcessArgs { action: "submit".into(), session_id: Some( running.clone() ), data: Some( "中文 input".into() ), timeout: None, offset: None, limit: None, rows: None, cols: None }; assert!( tools.manage( owner, process, &cancel ).await.is_ok() ); assert!( !state.lock().await.input.is_empty() );
	if let Err( error ) = tools.cancel( owner, &running ).await { panic!( "{error}" ); }
	assert!( tools.terminal( owner, args( "uncertain" ), &cancel ).await.is_err() ); assert!( tools.terminal( owner, args( "must-not-run" ), &cancel ).await.is_err() ); assert_eq!( state.lock().await.commands, 3 );
	if let Err( error ) = tools.release( None ).await { panic!( "{error}" ); }
	if persistent { assert!( !state.lock().await.started ); assert_eq!( tools.state.lock().await.sessions.len(), 1 ); let _ = value( tools.terminal( owner, args( "resumed" ), &cancel ).await ); assert_eq!( state.lock().await.creates, 1 ); assert_eq!( state.lock().await.resumes, 1 ); }
	else { assert!( !state.lock().await.exists ); assert!( tools.state.lock().await.sessions.is_empty() ); }
	if persistent { let owner_key = state.lock().await.owner.clone(); state.lock().await.owner = "foreign-owner".into(); assert!( tools.release( None ).await.is_err() ); assert!( state.lock().await.started ); state.lock().await.owner = owner_key; if let Err( error ) = tools.release( None ).await { panic!( "{error}" ); } }
	let journal = match std::fs::read_to_string( &config.journal_path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !journal.contains( "中文 input" ) && !journal.contains( "uncertain" ) && !journal.contains( "Bearer" ) );
	drop( tools ); shutdown.cancel(); if let Err( error ) = server.await { panic!( "{error}" ); }
	if let Err( error ) = std::fs::remove_dir_all( &root ) { panic!( "{error}" ); }
}

#[ tokio::test ]
async fn vercel_native_rest_recovers_creation_and_keeps_persistent_sandboxes_owned() { roundtrip( true, true ).await; roundtrip( true, false ).await; }
#[ tokio::test ]
async fn daytona_native_rest_recovers_creation_and_keeps_persistent_sandboxes_owned() { roundtrip( false, true ).await; roundtrip( false, false ).await; }
