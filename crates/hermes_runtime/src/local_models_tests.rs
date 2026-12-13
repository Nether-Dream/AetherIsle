//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/local_models_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 00:00:00 Mon

use super::*;

struct Fixture { store: Arc< SqliteStore >, directory: TestDirectory }

struct TestDirectory { root: PathBuf, parent: PathBuf }

impl Drop for TestDirectory {
	fn drop( &mut self ) {
		let resolved = match std::fs::canonicalize( &self.root ) { Ok( resolved ) => resolved, Err( _ ) => return };
		if resolved.parent() != Some( self.parent.as_path() ) { return; }
		let Some( name ) = resolved.file_name() else { return; };
		let Some( name ) = name.to_str() else { return; };
		if !name.starts_with( "hermes-local-model-test-" ) { return; }
		if let Err( error ) = std::fs::remove_dir_all( &resolved ) { eprintln!( "清理本地模型测试目录：{error}" ); }
	}
}

fn fixture() -> Fixture {
	let parent = match std::fs::canonicalize( std::env::temp_dir() ) { Ok( parent ) => parent, Err( error ) => panic!( "{error}" ) };
	let root = parent.join( format!( "hermes-local-model-test-{}", Uuid::new_v4() ) );
	if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
	let store = match SqliteStore::open( root.join( "state.db" ) ) { Ok( store ) => Arc::new( store ), Err( error ) => panic!( "{error}" ) };
	Fixture { store, directory: TestDirectory { root, parent } }
}

async fn build_manager( fixture: &Fixture, config: LocalModelsConfig ) -> LocalModels {
	match LocalModels::new( fixture.store.clone(), config, fixture.directory.root.clone() ).await { Ok( manager ) => manager, Err( error ) => panic!( "{error}" ) }
}

fn unused_port() -> u16 {
	let listener = match std::net::TcpListener::bind( "127.0.0.1:0" ) { Ok( listener ) => listener, Err( error ) => panic!( "{error}" ) };
	match listener.local_addr() { Ok( addr ) => addr.port(), Err( error ) => panic!( "{error}" ) }
}

async fn tool( manager: &LocalModels, session: SessionId, name: &str, args: Value ) -> Result< Value, AgentError > {
	let output = match manager.execute( session, &ToolCall { id: Uuid::new_v4().to_string(), name: name.into(), arguments: args }, &CancellationToken::new() ).await { Ok( output ) => output, Err( error ) => return Err( error ) };
	match serde_json::from_str( &output.content ) { Ok( value ) => Ok( value ), Err( error ) => Err( AgentError::Tool( error.to_string() ) ) }
}

async fn result( manager: &LocalModels, session: SessionId, name: &str, args: Value ) -> Value { match tool( manager, session, name, args ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }

#[ cfg( windows ) ]
fn command( script: &str ) -> CommandSpec { CommandSpec { program: "powershell.exe".into(), args: vec![ "-NoLogo".into(), "-NoProfile".into(), "-NonInteractive".into(), "-Command".into(), script.into() ] } }

#[ cfg( windows ) ]
fn server_spec( port: u16 ) -> LocalModelSpec {
	let script = format!( r#"$ErrorActionPreference = "Stop"; $listener = [System.Net.Sockets.TcpListener]::new( [System.Net.IPAddress]::Loopback, {port} ); $listener.Start(); while( $true ) {{ $client = $listener.AcceptTcpClient(); $stream = $client.GetStream(); $buffer = New-Object byte[] 8192; $null = $stream.Read( $buffer, 0, $buffer.Length ); $bytes = [System.Text.Encoding]::ASCII.GetBytes( "HTTP/1.1 200 OK`r`nContent-Length: 2`r`nConnection: close`r`n`r`nok" ); $stream.Write( $bytes, 0, $bytes.Length ); $client.Close(); }}"# );
	LocalModelSpec { kind: ResourceKind::Helper, vram_mb: 64, launcher: Some( command( &script ) ), health_url: Some( format!( "http://127.0.0.1:{port}/health" ) ), startup_timeout_seconds: 10, ..LocalModelSpec::default() }
}

#[ tokio::test ]
async fn absent_launcher_is_not_configured_and_status_separates_gpu_sampling_from_budget() {
	let fixture = fixture();
	let manager = build_manager( &fixture, LocalModelsConfig { total_vram_mb: Some( 8192 ), models: BTreeMap::from( [ ( "declared".into(), LocalModelSpec { vram_mb: 4096, ..LocalModelSpec::default() } ) ] ) } ).await;
	let session = SessionId::new();
	let load = result( &manager, session, "model_aiws_load", json!( { "name": "declared" } ) ).await;
	assert_eq!( load[ "reason" ], "not_configured" );
	assert_eq!( load[ "ok" ], false );
	let output = match manager.execute( session, &ToolCall { id: "missing-launcher".into(), name: "model_aiws_load".into(), arguments: json!( { "name": "declared" } ) }, &CancellationToken::new() ).await { Ok( output ) => output, Err( error ) => panic!( "{error}" ) };
	assert!( output.is_error );
	let status = result( &manager, session, "model_aiws_status", json!( {} ) ).await;
	assert_eq!( status[ "resources" ][ 0 ][ "state" ], "stopped" );
	assert_eq!( status[ "vram" ][ "gpu_used_actual" ], status[ "vram" ][ "sample" ][ "used_mb" ] );
	assert_eq!( status[ "vram" ][ "sample" ][ "source" ], "nvidia-smi" );
	assert_eq!( status[ "vram" ][ "managed_free_estimate" ], 8192 );
	assert!( tool( &manager, session, "model_aiws_acquire", json!( { "name": "declared" } ) ).await.is_err() );
}

#[ tokio::test ]
async fn unknown_reconciliation_requires_human_evidence_no_leases_and_refused_tcp() {
	let fixture = fixture();
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let address = match listener.local_addr() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = fixture.store.register_resource( "old", ResourceKind::Model, 1024 ).await { panic!( "{error}" ); }
	if let Err( error ) = fixture.store.reserve_resource_start( "old", "old-owner", None ).await { panic!( "{error}" ); }
	if let Err( error ) = fixture.store.set_owned_resource_state( "old", "old-owner", ResourceState::Ready, Some( 1234 ), "old" ).await { panic!( "{error}" ); }
	let lease = match fixture.store.resource_acquire( "old", "old-holder", true, 60, "lease" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let manager = build_manager( &fixture, LocalModelsConfig { models: BTreeMap::from( [ ( "old".into(), LocalModelSpec { vram_mb: 1024, health_url: Some( format!( "http://{address}/health" ) ), ..LocalModelSpec::default() } ) ] ), ..LocalModelsConfig::default() } ).await;
	assert!( manager.reconcile_stopped( "old", "verified", false ).await.is_err() );
	assert!( manager.reconcile_stopped( "old", "verified", true ).await.is_err() );
	drop( listener );
	assert!( manager.reconcile_stopped( "old", "verified", true ).await.is_err() );
	if let Err( error ) = fixture.store.resource_release( &lease.id, "old-holder" ).await { panic!( "{error}" ); }
	assert!( manager.reconcile_stopped( "old", "", true ).await.is_err() );
	if let Err( error ) = manager.reconcile_stopped( "old", "operator verified old process and descendants stopped", true ).await { panic!( "{error}" ); }
	let snapshot = match fixture.store.resource_snapshot().await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( snapshot.resources[ 0 ].state, ResourceState::Stopped );
	assert_eq!( snapshot.resources[ 0 ].pid, None );
	assert!( snapshot.resources[ 0 ].detail.contains( "operator verified" ) );
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn owned_child_health_load_leases_unload_and_shutdown_restart_are_real() {
	let fixture = fixture();
	let port = unused_port();
	let marker = fixture.directory.root.join( "stopper-ran.txt" );
	let mut resource = server_spec( port );
	let marker_text = marker.to_string_lossy().replace( '"', "`\"" );
	resource.stopper = Some( command( &format!( "Set-Content -LiteralPath \"{marker_text}\" -Value \"stopper-{{name}}-{{pid}}\"" ) ) );
	let config = LocalModelsConfig { total_vram_mb: Some( 128 ), models: BTreeMap::from( [ ( "fixture".into(), resource ) ] ) };
	let manager = build_manager( &fixture, config.clone() ).await;
	let session = SessionId::new();
	let load = result( &manager, session, "model_aiws_load", json!( { "name": "fixture" } ) ).await;
	assert_eq!( load[ "state" ], "ready" );
	assert_eq!( load[ "health_checked" ], true );
	let acquired = result( &manager, session, "model_aiws_acquire", json!( { "name": "fixture", "ttl_seconds": 3600 } ) ).await;
	let Some( lease_id ) = acquired[ "id" ].as_str() else { panic!( "租约缺少 ID" ); };
	assert_eq!( acquired[ "holder" ], format!( "session:{session}" ) );
	let wrong_session = SessionId::new();
	assert!( tool( &manager, wrong_session, "model_aiws_renew", json!( { "lease_id": lease_id } ) ).await.is_err() );
	let foreign_release = result( &manager, wrong_session, "model_aiws_release", json!( { "lease_id": lease_id } ) ).await;
	assert_eq!( foreign_release[ "released" ], false );
	assert!( matches!( tool( &manager, session, "model_aiws_unload", json!( { "name": "fixture" } ) ).await, Err( AgentError::Busy( _ ) ) ) );
	result( &manager, session, "model_aiws_release", json!( { "lease_id": lease_id } ) ).await;
	let unloaded = result( &manager, session, "model_aiws_unload", json!( { "name": "fixture" } ) ).await;
	assert_eq!( unloaded[ "state" ], "stopped" );
	let marker_text = match std::fs::read_to_string( &marker ) { Ok( text ) => text, Err( error ) => panic!( "{error}" ) };
	assert!( marker_text.starts_with( "stopper-fixture-" ) );
	assert!( tokio::net::TcpStream::connect( ( "127.0.0.1", port ) ).await.is_err() );
	result( &manager, session, "model_aiws_load", json!( { "name": "fixture" } ) ).await;
	result( &manager, session, "model_aiws_acquire", json!( { "name": "fixture", "ttl_seconds": 3600 } ) ).await;
	if let Err( error ) = manager.shutdown().await { panic!( "{error}" ); }
	assert!( tokio::net::TcpStream::connect( ( "127.0.0.1", port ) ).await.is_err() );
	let snapshot = match fixture.store.resource_snapshot().await { Ok( snapshot ) => snapshot, Err( error ) => panic!( "{error}" ) };
	assert!( snapshot.leases.is_empty() );
	drop( manager );
	let restarted = build_manager( &fixture, config ).await;
	result( &restarted, session, "model_aiws_load", json!( { "name": "fixture" } ) ).await;
	if let Err( error ) = restarted.shutdown().await { panic!( "{error}" ); }
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn existing_http_service_is_not_adopted_and_early_exit_stays_unknown() {
	let fixture = fixture();
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( listener ) => listener, Err( error ) => panic!( "{error}" ) };
	let port = match listener.local_addr() { Ok( addr ) => addr.port(), Err( error ) => panic!( "{error}" ) };
	let mut existing = server_spec( port );
	existing.launcher = Some( command( "Start-Sleep -Seconds 30" ) );
	let mut early = server_spec( unused_port() );
	early.launcher = Some( command( "exit 0" ) );
	let manager = build_manager( &fixture, LocalModelsConfig { models: BTreeMap::from( [ ( "existing".into(), existing ), ( "early".into(), early ) ] ), ..LocalModelsConfig::default() } ).await;
	assert!( matches!( tool( &manager, SessionId::new(), "model_aiws_load", json!( { "name": "existing" } ) ).await, Err( AgentError::Busy( _ ) ) ) );
	drop( listener );
	assert!( tool( &manager, SessionId::new(), "model_aiws_load", json!( { "name": "early" } ) ).await.is_err() );
	let status = result( &manager, SessionId::new(), "model_aiws_status", json!( {} ) ).await;
	assert_eq!( status[ "resources" ][ 0 ][ "name" ], "early" );
	assert_eq!( status[ "resources" ][ 0 ][ "state" ], "unknown" );
	assert_eq!( status[ "resources" ][ 1 ][ "state" ], "stopped" );
	assert_eq!( status[ "vram" ][ "used_by_managed_estimate" ], 64 );
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn cancelled_start_waits_for_owned_process_cleanup() {
	let fixture = fixture();
	let pid_path = fixture.directory.root.join( "pid.txt" );
	let path_text = pid_path.to_string_lossy().replace( '"', "`\"" );
	let script = format!( "$PID | Set-Content -LiteralPath \"{path_text}\"; Start-Sleep -Seconds 30" );
	let mut waiting = server_spec( unused_port() );
	waiting.launcher = Some( command( &script ) );
	let manager = Arc::new( build_manager( &fixture, LocalModelsConfig { models: BTreeMap::from( [ ( "waiting".into(), waiting ) ] ), ..LocalModelsConfig::default() } ).await );
	let cancel = CancellationToken::new();
	let load = { let manager = manager.clone(); let cancel = cancel.clone(); tokio::spawn( async move { manager.load( "waiting", &cancel ).await } ) };
	let started = Instant::now();
	while !pid_path.exists() && started.elapsed() < Duration::from_secs( 10 ) { tokio::time::sleep( Duration::from_millis( 25 ) ).await; }
	assert!( pid_path.exists() );
	cancel.cancel();
	let outcome = match load.await { Ok( outcome ) => outcome, Err( error ) => panic!( "{error}" ) };
	assert!( matches!( outcome, Err( AgentError::Cancelled ) ) );
	let raw_pid = match std::fs::read_to_string( &pid_path ) { Ok( pid ) => pid, Err( error ) => panic!( "{error}" ) };
	let parsed_pid: u32 = match raw_pid.trim().parse() { Ok( pid ) => pid, Err( error ) => panic!( "{error}" ) };
	let mut check = Command::new( "powershell.exe" );
	check.args( [ "-NoProfile", "-NonInteractive", "-Command", &format!( "if( Get-Process -Id {parsed_pid} -ErrorAction SilentlyContinue ) {{ exit 1 }} else {{ exit 0 }}" ) ] ).creation_flags( 0x08000000 );
	let status = match check.status().await { Ok( status ) => status, Err( error ) => panic!( "{error}" ) };
	assert!( status.success(), "取消返回时资源进程仍然存活" );
	let snapshot = match fixture.store.resource_snapshot().await { Ok( snapshot ) => snapshot, Err( error ) => panic!( "{error}" ) };
	assert_eq!( snapshot.resources[ 0 ].state, ResourceState::Error );
	assert!( snapshot.leases.is_empty() );
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn stopper_that_exits_root_does_not_claim_unknown_descendants_are_stopped() {
	let fixture = fixture();
	let port = unused_port();
	let mut resource = server_spec( port );
	resource.stopper = Some( command( "Stop-Process -Id {pid} -Force -ErrorAction Stop" ) );
	let manager = build_manager( &fixture, LocalModelsConfig { total_vram_mb: Some( 128 ), models: BTreeMap::from( [ ( "fixture".into(), resource ) ] ) } ).await;
	let session = SessionId::new();
	result( &manager, session, "model_aiws_load", json!( { "name": "fixture" } ) ).await;
	assert!( tool( &manager, session, "model_aiws_unload", json!( { "name": "fixture" } ) ).await.is_err() );
	let snapshot = match fixture.store.resource_snapshot().await { Ok( snapshot ) => snapshot, Err( error ) => panic!( "{error}" ) };
	assert_eq!( snapshot.resources[ 0 ].state, ResourceState::Unknown );
	assert_eq!( snapshot.resources[ 0 ].vram_mb, 64 );
	assert!( tokio::net::TcpStream::connect( ( "127.0.0.1", port ) ).await.is_err() );
}

#[ test ]
fn health_check_rejects_remote_hosts_credentials_and_redirect_sources() {
	for url in [ "https://127.0.0.1:8000/health", "http://example.com/health", "http://127.0.0.1:8000/?key=value", "http://user@127.0.0.1:8000/health", "http://127.0.0.1:8000/#fragment" ] { assert!( health_url( url ).is_err(), "{url}" ); }
	assert!( health_url( "http://127.0.0.1:8000/health" ).is_ok() );
	assert!( health_url( "http://[::1]:8000/health" ).is_ok() );
}

#[ tokio::test ]
async fn scoped_lease_renews_excludes_competitors_and_releases_after_cancel() {
	let fixture = fixture(); let manager = Arc::new( build_manager( &fixture, LocalModelsConfig { models: BTreeMap::from( [ ( "fixture".into(), LocalModelSpec::default() ) ] ), ..LocalModelsConfig::default() } ).await );
	if let Err( error ) = fixture.store.reserve_resource_start( "fixture", &manager.owner, None ).await { panic!( "{error}" ); }
	if let Err( error ) = fixture.store.set_owned_resource_state( "fixture", &manager.owner, ResourceState::Ready, None, "fixture" ).await { panic!( "{error}" ); }
	let cancel = CancellationToken::new(); let signal = cancel.clone(); let worker = manager.clone(); let ( entered, entered_rx ) = tokio::sync::oneshot::channel();
	let task = tokio::spawn( async move { worker.with_lease( SessionId::new(), "fixture", LeaseOptions { ttl_seconds: 3, renew_interval_seconds: Some( 1 ), ..LeaseOptions::default() }, &signal, move |lease, token| async move { if entered.send( lease ).is_err() { return Err( AgentError::Cancelled ); } token.cancelled().await; Ok( () ) } ).await } );
	let lease = match entered_rx.await { Ok( Some( lease ) ) => lease, _ => panic!( "lease did not start" ) };
	assert!( fixture.store.resource_acquire( "fixture", "competitor", true, 10, "" ).await.is_err() );
	tokio::time::sleep( Duration::from_millis( 1300 ) ).await;
	let snapshot = match fixture.store.resource_snapshot().await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( snapshot.leases.len(), 1 ); assert!( snapshot.leases[ 0 ].expires_at > lease.expires_at );
	cancel.cancel(); assert!( matches!( task.await, Ok( Err( AgentError::Cancelled ) ) ) );
	assert!( matches!( fixture.store.resource_snapshot().await, Ok( value ) if value.leases.is_empty() ) );
	let missing = manager.with_lease( SessionId::new(), "missing", LeaseOptions { missing_ok: true, ..LeaseOptions::default() }, &CancellationToken::new(), |lease, _| async move { assert!( lease.is_none() ); Ok( 17 ) } ).await;
	assert!( matches!( missing, Ok( 17 ) ) );
}

#[ tokio::test ]
async fn scoped_lease_releases_after_operation_error_and_aborted_future() {
	let fixture = fixture(); let manager = Arc::new( build_manager( &fixture, LocalModelsConfig { models: BTreeMap::from( [ ( "fixture".into(), LocalModelSpec::default() ) ] ), ..LocalModelsConfig::default() } ).await );
	if let Err( error ) = fixture.store.reserve_resource_start( "fixture", &manager.owner, None ).await { panic!( "{error}" ); }
	if let Err( error ) = fixture.store.set_owned_resource_state( "fixture", &manager.owner, ResourceState::Ready, None, "fixture" ).await { panic!( "{error}" ); }
	let result = manager.with_lease( SessionId::new(), "fixture", LeaseOptions::default(), &CancellationToken::new(), |_, _| async { Err::< (), _ >( AgentError::Tool( "fixture failure".into() ) ) } ).await; assert!( result.is_err() );
	assert!( matches!( fixture.store.resource_snapshot().await, Ok( value ) if value.leases.is_empty() ) );
	let ( entered, entered_rx ) = tokio::sync::oneshot::channel(); let worker = manager.clone();
	let task = tokio::spawn( async move { worker.with_lease( SessionId::new(), "fixture", LeaseOptions::default(), &CancellationToken::new(), |_, _| async { let _ = entered.send( () ); std::future::pending::< Result< (), AgentError > >().await } ).await } );
	assert!( entered_rx.await.is_ok() ); task.abort(); assert!( task.await.is_err() );
	let released = tokio::time::timeout( Duration::from_secs( 3 ), async { loop { if matches!( fixture.store.resource_snapshot().await, Ok( value ) if value.leases.is_empty() ) { break; } tokio::time::sleep( Duration::from_millis( 10 ) ).await; } } ).await; assert!( released.is_ok() );
}
