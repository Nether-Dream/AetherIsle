//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/execution_modal_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 15:52:00 Mon

use super::*;
use axum::{ Router, body::{ Body, Bytes }, extract::State, http::{ HeaderMap, HeaderValue, Response, Uri, Version }, routing::any };
use http_body::Frame;
use http_body_util::StreamBody;
use std::convert::Infallible;

#[ derive( Default ) ]
struct Fixture {
	endpoint: String, journal: PathBuf, name: String, owner: String, sandbox: String, running: bool, creates: usize, commands: usize, snapshots: usize, terminations: usize, inputs: Vec< u8 >, closed: bool,
	lose_create: bool, lose_exec: bool, lose_terminate: bool, snapshot_failure: bool, mismatch_owner: bool, bad_router: bool, large_output: bool, input_error: bool, final_code: Option< i32 >, image_ids: Vec< String >,
}

fn decode< T: Message + Default >( bytes: &[ u8 ] ) -> T {
	assert!( bytes.len() >= 5 ); assert_eq!( bytes[ 0 ], 0 );
	let length = u32::from_be_bytes( [ bytes[ 1 ], bytes[ 2 ], bytes[ 3 ], bytes[ 4 ] ] ) as usize; assert_eq!( bytes.len(), length + 5 );
	match T::decode( &bytes[ 5.. ] ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }
}
fn grpc( messages: Vec< Vec< u8 > >, status: &'static str ) -> Response< Body > {
	let mut frames: Vec< Result< Frame< Bytes >, Infallible > > = Vec::new();
	for message in messages { let mut frame = vec![ 0 ]; frame.extend_from_slice( &( message.len() as u32 ).to_be_bytes() ); frame.extend_from_slice( &message ); frames.push( Ok( Frame::data( Bytes::from( frame ) ) ) ); }
	let mut trailers = HeaderMap::new(); trailers.insert( "grpc-status", HeaderValue::from_static( status ) ); trailers.insert( "grpc-message", HeaderValue::from_static( "fixture-private-text" ) ); frames.push( Ok( Frame::trailers( trailers ) ) );
	let mut response = Response::new( Body::new( StreamBody::new( futures_util::stream::iter( frames ) ) ) ); response.headers_mut().insert( "content-type", HeaderValue::from_static( "application/grpc" ) ); response
}
fn reply< T: Message >( message: T ) -> Response< Body > { grpc( vec![ message.encode_to_vec() ], "0" ) }

async fn fixture( State( shared ): State< Arc< AsyncMutex< Fixture > > >, version: Version, uri: Uri, headers: HeaderMap, bytes: Bytes ) -> Response< Body > {
	assert_eq!( version, Version::HTTP_2 ); assert_eq!( headers.get( "content-type" ), Some( &HeaderValue::from_static( "application/grpc" ) ) );
	let mut state = shared.lock().await; let method = match uri.path().rsplit( '/' ).next() { Some( value ) => value, None => panic!( "RPC path" ) };
	if uri.path().contains( "TaskCommandRouter" ) { assert_eq!( headers.get( "authorization" ), Some( &HeaderValue::from_static( "Bearer fixture-task-only" ) ) ); assert!( headers.get( "x-modal-token-secret" ).is_none() ); }
	else { assert!( headers.get( "x-modal-token-id" ).is_some() && headers.get( "x-modal-token-secret" ).is_some() ); assert!( headers.get( "authorization" ).is_none() ); }
	match method {
		"SandboxGetFromName" => { let request: w::NamedSandbox = decode( &bytes ); assert_eq!( request.app_name, "hermes-fixture" ); assert_eq!( request.environment_name, "main" ); if !state.running { return grpc( vec![], "5" ); } assert_eq!( request.sandbox_name, state.name ); reply( w::Id { id: state.sandbox.clone() } ) },
		"AppGetOrCreate" => { let request: w::AppRequest = decode( &bytes ); assert_eq!( request.object_creation_type, 1 ); reply( w::AppResponse { app_id: "ap-fixture".into() } ) },
		"ImageGetOrCreate" => { let request: w::Build = decode( &bytes ); assert_eq!( request.builder_version, "2024.10" ); assert_eq!( request.image, Some( w::Image { dockerfile_commands: vec![ "FROM debian:bookworm-slim".into() ] } ) ); reply( w::ImageResult { image_id: "im-registry".into(), result: None } ) },
		"ImageJoinStreaming" => { let request: w::JoinImage = decode( &bytes ); assert_eq!( request.image_id, "im-registry" ); reply( w::ImageProgress { result: Some( w::Status { status: 1, exitcode: 0 } ), entry_id: "1".into(), eof: true } ) },
		"SandboxCreate" => {
			let request: w::Create = decode( &bytes ); let Some( definition ) = request.definition else { panic!( "definition" ); }; let Some( name ) = definition.name else { panic!( "name" ); }; assert_eq!( definition.resources, Some( w::Resources { memory_mb: 5120, milli_cpu: 1000 } ) );
			assert_eq!( request.tags.len(), 1 ); let Some( tag ) = request.tags.first() else { panic!( "tag" ); }; assert_eq!( tag.tag_name, "hermes-owner" ); assert_eq!( name, format!( "hermes-{}", tag.tag_value ) );
			state.name = name; state.owner = tag.tag_value.clone(); state.creates += 1; state.sandbox = format!( "sb-fixture-{}", state.creates ); state.running = true; state.image_ids.push( definition.image_id );
			if state.lose_create { state.lose_create = false; return grpc( vec![], "14" ); } reply( w::Id { id: state.sandbox.clone() } )
		},
		"SandboxTagsGet" => { let request: w::Id = decode( &bytes ); assert_eq!( request.id, state.sandbox ); reply( w::Tags { tags: vec![ w::Tag { tag_name: "hermes-owner".into(), tag_value: if state.mismatch_owner { "someone-else".into() } else { state.owner.clone() } } ] } ) },
		"SandboxGetTaskId" => { let request: w::TaskRequest = decode( &bytes ); assert_eq!( request.sandbox_id, state.sandbox ); assert!( request.wait_until_ready ); assert!( state.running ); reply( w::TaskResponse { task_id: Some( "ta-fixture".into() ), task_result: None } ) },
		"TaskGetCommandRouterAccess" => { let request: w::Id = decode( &bytes ); assert_eq!( request.id, "ta-fixture" ); reply( w::Access { jwt: "fixture-task-only".into(), url: if state.bad_router { "http://192.0.2.1/".into() } else { state.endpoint.clone() } } ) },
		"TaskExecStart" => {
			let request: w::Start = decode( &bytes ); assert_eq!( request.task_id, "ta-fixture" ); assert_eq!( request.stdout_config, 1 ); assert_eq!( request.stderr_config, 2 ); assert!( request.command_args.iter().any( |value| value.contains( "exec /bin/sh -lc" ) ) ); assert!( valid_id( &request.exec_id ) ); state.commands += 1;
			if state.lose_exec { state.lose_exec = false; return grpc( vec![], "14" ); } reply( w::Empty {} )
		},
		"TaskExecPoll" => { let _: w::Exec = decode( &bytes ); reply( w::Exit { exit_status: match state.final_code { Some( value ) => Some( w::ExitStatus::Code( value ) ), None => None } } ) },
		"TaskExecStdioRead" => { let request: w::Read = decode( &bytes ); assert_eq!( request.file_descriptor, 0 ); assert_eq!( request.offset, 0 ); reply( w::Data { data: if state.large_output { vec![ b'x'; 1024 * 1024 + 1 ] } else { "你好 stdout stderr".as_bytes().to_vec() } } ) },
		"TaskExecStdinStatus" => { let _: w::Exec = decode( &bytes ); reply( w::InputStatus { num_bytes_written: state.inputs.len() as u64, closed: state.closed } ) },
		"TaskExecStdinWrite" => { let request: w::Input = decode( &bytes ); assert_eq!( request.offset, state.inputs.len() as u64 ); assert!( !state.closed ); state.inputs.extend_from_slice( &request.data ); state.closed = request.eof; if state.input_error { state.input_error = false; return grpc( vec![], "14" ); } reply( w::Empty {} ) },
		"TaskSnapshotFilesystem" => { assert!( state.running ); let request: w::Snapshot = decode( &bytes ); assert_eq!( request.task_id, "ta-fixture" ); assert_eq!( request.ttl_seconds, Some( -1 ) ); assert!( valid_id( &request.snapshot_id ) ); state.snapshots += 1; if state.snapshot_failure { return grpc( vec![], "13" ); } reply( w::Id { id: "im-snapshot".into() } ) },
		"SandboxTerminate" => {
			let request: w::Id = decode( &bytes ); assert_eq!( request.id, state.sandbox );
			let saved: Journal = match std::fs::read( &state.journal ) { Ok( bytes ) => match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }, Err( error ) => panic!( "{error}" ) };
			assert!( saved.sessions.values().any( |sandbox| sandbox.snapshot.as_deref() == Some( "im-snapshot" ) && sandbox.snapshot_sandbox.as_deref() == Some( state.sandbox.as_str() ) && sandbox.releasing ) );
			state.running = false; state.terminations += 1; if state.lose_terminate { state.lose_terminate = false; return grpc( vec![], "14" ); } reply( w::WaitResult { result: None } )
		},
		"SandboxWait" => { let request: w::Wait = decode( &bytes ); assert_eq!( request.sandbox_id, state.sandbox ); reply( w::WaitResult { result: if state.running { None } else { Some( w::Status { status: 3, exitcode: 0 } ) } } ) },
		_ => panic!( "unexpected RPC {method}" ),
	}
}

struct Harness { root: PathBuf, shared: Arc< AsyncMutex< Fixture > >, config: ManagedModalConfig, stop: CancellationToken, server: tokio::task::JoinHandle< () > }
impl Harness {
	async fn start() -> Self {
		let root = std::env::temp_dir().join( format!( "hermes-modal-{}", Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
		let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let address = match listener.local_addr() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		let endpoint = format!( "http://{address}" ); let user_env = if cfg!( windows ) { "USERNAME" } else { "USER" };
		let config = ManagedModalConfig { endpoint: endpoint.clone(), api_key_env: user_env.into(), image: "debian:bookworm-slim".into(), workdir: "/workspace/it's valid".into(), journal_path: root.join( "journal.json" ), persistent_filesystem: true, cpu: None, memory_mib: None, cloud: None, modal: Some( NativeModalConfig { app_name: "hermes-fixture".into(), environment: "main".into(), token_id_env: user_env.into(), image_builder_version: "2024.10".into() } ) };
		let shared = Arc::new( AsyncMutex::new( Fixture { endpoint, journal: config.journal_path.clone(), ..Fixture::default() } ) ); let router = Router::new().fallback( any( fixture ) ).with_state( shared.clone() );
		let stop = CancellationToken::new(); let shutdown = stop.clone(); let server = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, router ).with_graceful_shutdown( shutdown.cancelled_owned() ).await { panic!( "{error}" ); } } );
		Self { root, shared, config, stop, server }
	}
	fn engine( &self ) -> ManagedModal { match ManagedModal::new( self.config.clone() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }
	async fn finish( self ) {
		self.stop.cancel(); if let Err( error ) = self.server.await { panic!( "{error}" ); }
		if let Err( error ) = std::fs::remove_dir_all( self.root ) { panic!( "{error}" ); }
	}
}
fn args() -> TerminalArgs { TerminalArgs { command: "echo hello".into(), timeout: Some( 20 ), workdir: None, background: true, pty: false, notify: None, heartbeat: 0, persist_on_release: false, notify_on_complete: true, watch_patterns: None } }
fn value( result: Result< ToolOutput, AgentError > ) -> Value { let output = match result { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; match serde_json::from_str( &output.content ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }
fn id( value: &Value ) -> String { match value[ "session_id" ].as_str() { Some( value ) => value.into(), None => panic!( "id" ) } }
fn input( id: &str, action: &str, data: &str ) -> ProcessArgs { ProcessArgs { action: action.into(), session_id: Some( id.into() ), data: Some( data.into() ), timeout: None, offset: None, limit: None, rows: None, cols: None } }

#[ tokio::test ]
async fn native_modal_recovers_creation_exec_and_termination_without_replaying() {
	let harness = Harness::start().await; let owner = SessionId::new(); let cancel = CancellationToken::new(); let tools = harness.engine();
	harness.shared.lock().await.lose_create = true;
	assert!( matches!( tools.terminal( owner, args(), &cancel ).await, Err( error ) if !error.to_string().contains( "fixture-private-text" ) ) );
	harness.shared.lock().await.lose_exec = true; assert!( tools.terminal( owner, args(), &cancel ).await.is_err() ); assert!( tools.terminal( owner, args(), &cancel ).await.is_err() );
	let job = { let state = tools.state.lock().await; let Some( sandbox ) = state.sessions.get( &owner ) else { panic!( "sandbox" ); }; let Some( job ) = sandbox.jobs.first() else { panic!( "job" ); }; job.id.clone() };
	drop( tools ); let tools = harness.engine();
	let progress = match tools.poll( owner, &job, &cancel ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( progress[ "backend" ], "modal" ); assert_eq!( progress[ "output" ], "你好 stdout stderr" );
	assert!( tools.manage( SessionId::new(), input( &job, "write", "wrong owner" ), &cancel ).await.is_err() );
	assert!( tools.manage( owner, input( &job, "submit", "你好" ), &cancel ).await.is_ok() );
	harness.shared.lock().await.input_error = true; assert!( tools.manage( owner, input( &job, "write", "abc" ), &cancel ).await.is_err() );
	assert!( tools.manage( owner, input( &job, "write", "def" ), &cancel ).await.is_ok() ); assert!( tools.manage( owner, input( &job, "close", "" ), &cancel ).await.is_ok() );
	assert!( tools.manage( owner, input( &job, "write", "closed" ), &cancel ).await.is_err() ); assert_eq!( harness.shared.lock().await.inputs, "你好\nabcdef".as_bytes() );
	harness.shared.lock().await.snapshot_failure = true; assert!( tools.release( None ).await.is_err() ); assert_eq!( harness.shared.lock().await.terminations, 0 ); assert!( tools.terminal( owner, args(), &cancel ).await.is_err() );
	{ let mut fixture = harness.shared.lock().await; fixture.snapshot_failure = false; fixture.lose_terminate = true; }
	assert!( tools.release( None ).await.is_err() ); drop( tools ); let tools = harness.engine();
	if let Err( error ) = tools.release( None ).await { panic!( "{error}" ); } assert_eq!( harness.shared.lock().await.snapshots, 2 ); assert_eq!( harness.shared.lock().await.terminations, 1 );
	let resumed = id( &value( tools.terminal( owner, args(), &cancel ).await ) ); let another = id( &value( tools.terminal( owner, args(), &cancel ).await ) );
	let killed = value( tools.manage( owner, input( &resumed, "kill", "" ), &cancel ).await ); assert_eq!( killed[ "scope" ], "session_sandbox" ); assert!( matches!( tools.poll( owner, &another, &cancel ).await, Ok( value ) if value[ "status" ] == "cancelled" ) );
	{ let fixture = harness.shared.lock().await; assert_eq!( fixture.creates, 2 ); assert_eq!( fixture.commands, 3 ); assert_eq!( fixture.image_ids, vec![ "im-registry", "im-snapshot" ] ); }
	drop( tools ); harness.finish().await;
}

#[ tokio::test ]
async fn native_modal_checks_ownership_router_logs_and_cancellation() {
	let harness = Harness::start().await; let tools = harness.engine(); let owner = SessionId::new(); let cancel = CancellationToken::new();
	let job = id( &value( tools.terminal( owner, args(), &cancel ).await ) );
	harness.shared.lock().await.mismatch_owner = true; assert!( tools.poll( owner, &job, &cancel ).await.is_err() ); assert!( tools.cancel( owner, &job ).await.is_err() ); assert_eq!( harness.shared.lock().await.terminations, 0 );
	{ let mut fixture = harness.shared.lock().await; fixture.mismatch_owner = false; fixture.bad_router = true; }
	assert!( tools.poll( owner, &job, &cancel ).await.is_err() );
	{ let mut fixture = harness.shared.lock().await; fixture.bad_router = false; fixture.large_output = true; fixture.final_code = Some( 7 ); }
	let output = match tools.poll( owner, &job, &cancel ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( output[ "truncated" ], true ); assert_eq!( output[ "exit_code" ], 7 ); assert_eq!( output[ "status" ], "failed" );
	let cancelled = CancellationToken::new(); cancelled.cancel(); assert!( matches!( tools.terminal( SessionId::new(), args(), &cancelled ).await, Err( AgentError::Cancelled ) ) ); assert_eq!( harness.shared.lock().await.commands, 1 );
	if let Err( error ) = tools.release( None ).await { panic!( "{error}" ); } drop( tools ); harness.finish().await;
}

#[ test ]
fn native_modal_wire_and_endpoint_contract() {
	// Literal protobuf bytes from field numbers in the pinned official contract.
	assert_eq!( w::Tag { tag_name: "a".into(), tag_value: "b".into() }.encode_to_vec(), [ 10, 1, 97, 18, 1, 98 ] );
	assert_eq!( w::Input { task_id: "t".into(), exec_id: "e".into(), offset: 3, data: vec![ 120 ], eof: true }.encode_to_vec(), [ 10, 1, 116, 18, 1, 101, 24, 3, 34, 1, 120, 40, 1 ] );
	for invalid in [ "http://example.com", "https://user:password@api.modal.com", "https://api.modal.com/path", "https://api.modal.com/?key=secret" ] { assert!( checked_endpoint( invalid, true ).is_err() ); }
	assert!( checked_endpoint( "http://127.0.0.1:10000", false ).is_err() ); assert!( checked_endpoint( "https://api.modal.com", false ).is_ok() );
}
