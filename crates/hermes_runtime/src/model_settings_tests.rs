//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/model_settings_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-27 02:45:00 Tue

use super::*;
use axum::{ Json, Router, extract::State, http::{ HeaderMap, Uri }, routing::{ get, post } };
use hermes_core::{ SessionId, SessionStore };
use tokio::sync::{ Mutex, mpsc };
use tokio_util::sync::CancellationToken;

#[ derive( Default ) ]
struct Server { requests: Mutex< Vec< ( String, String, Value ) > >, entered: tokio::sync::Notify, resume: tokio::sync::Notify }
async fn answer( State( server ): State< Arc< Server > >, uri: Uri, headers: HeaderMap, Json( body ): Json< Value > ) -> Json< Value > {
	let key = match headers.get( "authorization" ).and_then( |value| value.to_str().ok() ) { Some( value ) => value.to_owned(), None => String::new() };
	let index = { let mut requests = server.requests.lock().await; let index = requests.len(); requests.push( ( uri.path().into(), key, body ) ); index };
	if index == 0 {
		server.entered.notify_one(); server.resume.notified().await;
		Json( json!( { "choices": [ { "message": { "role": "assistant", "content": null, "tool_calls": [ { "id": "config-tool", "type": "function", "function": { "name": "write_file", "arguments": "{\"path\":\"config-proof.txt\",\"content\":\"once\"}" } } ] }, "finish_reason": "tool_calls" } ] } ) )
	} else { Json( json!( { "choices": [ { "message": { "role": "assistant", "content": "configured" }, "finish_reason": "stop" } ] } ) ) }
}

async fn catalog( State( server ): State< Arc< Server > >, headers: HeaderMap ) -> Json< Value > {
	let key = match headers.get( "authorization" ).and_then( |value| value.to_str().ok() ) { Some( value ) => value.to_owned(), None => String::new() };
	let mut requests = server.requests.lock().await; requests.push( ( "/new/models".into(), key, json!( {} ) ) ); Json( json!( { "data": [ { "id": format!( "catalog-{}", requests.len() ) } ] } ) )
}

struct Directory { root: std::path::PathBuf, credentials: Vec< RuntimeConfig > }
impl Directory {
	fn new() -> Self { let root = std::env::temp_dir().join( format!( "hermes-config-test-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir_all( root.join( "home" ) ) { panic!( "{error}" ); } Self { root, credentials: Vec::new() } }
	fn track( &mut self, config: RuntimeConfig ) { self.credentials.push( config ); }
}
impl Drop for Directory {
	fn drop( &mut self ) {
		for config in &self.credentials { if let AuthConfig::Stored { id } = &config.provider.auth { let _removed = credentials::remove( config, id ); } }
		if self.root.parent() == Some( std::env::temp_dir().as_path() ) && self.root.file_name().is_some_and( |name| name.to_string_lossy().starts_with( "hermes-config-test-" ) ) { let _removed = std::fs::remove_dir_all( &self.root ); }
	}
}
async fn turn( engine: &Engine, session: SessionId ) {
	let ( sender, mut receiver ) = mpsc::channel( 64 );
	let drain = tokio::spawn( async move { while receiver.recv().await.is_some() {} } );
	if let Err( error ) = engine.run_turn( session, "test configuration", sender, CancellationToken::new() ).await { panic!( "{error}" ); }
	if let Err( error ) = drain.await { panic!( "{error}" ); }
}

#[ tokio::test ]
async fn configuration_refresh_persists_credentials_pins_turns_and_rejects_invalid_reloads() {
	let mut directory = Directory::new();
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let address = match listener.local_addr() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let state = Arc::new( Server::default() ); let server = state.clone();
	let task = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, Router::new().route( "/old/chat/completions", post( answer ) ).route( "/new/chat/completions", post( answer ) ).route( "/new/models", get( catalog ) ).with_state( server ) ).await { panic!( "{error}" ); } } );
	let config = match RuntimeConfig::load( Some( directory.root.join( "home" ) ), Some( directory.root.clone() ), Some( "old-model".into() ), Some( format!( "http://{address}/old" ) ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let ( engine, store, services ) = match build_engine_with_services( &config ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = services.models.apply( &engine, json!( {} ), Some( "fixture-key-old".into() ) ).await { panic!( "{error}" ); }
	let old = services.models.current().await; directory.track( old.clone() );
	let original = match store.create_session( "workspace", "old" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let next = match store.create_session( "workspace", "new" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let worker = engine.clone(); let running = tokio::spawn( async move { turn( &worker, original.id ).await; } );
	assert!( tokio::time::timeout( std::time::Duration::from_secs( 5 ), state.entered.notified() ).await.is_ok() );
	if let Err( error ) = services.models.apply( &engine, json!( { "model": "new-model", "base_url": format!( "http://{address}/new" ) } ), Some( "fixture-key-new".into() ) ).await { panic!( "{error}" ); }
	let latest = services.models.current().await; directory.track( latest.clone() );
	turn( &engine, next.id ).await; state.resume.notify_one(); if let Err( error ) = running.await { panic!( "{error}" ); }
	let requests = state.requests.lock().await;
	assert_eq!( requests.len(), 3 );
	for ( ( path, key, body ), ( expected_path, expected_key, expected_model ) ) in requests.iter().zip( [ ( "/old/chat/completions", "Bearer fixture-key-old", "old-model" ), ( "/new/chat/completions", "Bearer fixture-key-new", "new-model" ), ( "/old/chat/completions", "Bearer fixture-key-old", "old-model" ) ] ) { assert_eq!( path, expected_path ); assert_eq!( key, expected_key ); assert_eq!( body[ "model" ], expected_model ); }
	drop( requests );
	assert!( matches!( std::fs::read_to_string( directory.root.join( "config-proof.txt" ) ), Ok( value ) if value == "once" ) );
	let path = config.home.join( "rust-config.toml" ); let saved = match std::fs::read_to_string( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !saved.contains( "fixture-key" ) );
	assert!( services.models.apply( &engine, json!( { "base_url": "http://127.0.0.1:9/other" } ), None ).await.is_err() );
	assert!( matches!( std::fs::read_to_string( &path ), Ok( value ) if value == saved ) );
	let settings = SettingsService::new( config.home.clone() ); if let Err( error ) = settings.apply( json!( { "model": "disk-model" } ) ) { panic!( "{error}" ); }
	assert!( matches!( engine.runtime_info(), Ok( value ) if value[ "model" ] == "new-model" ) );
	if let Err( error ) = services.models.reload( &engine ).await { panic!( "{error}" ); }
	if let Err( error ) = services.models.change_model( &engine, "final-model" ).await { panic!( "{error}" ); }
	let final_saved = match std::fs::read_to_string( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = std::fs::write( &path, "invalid=[" ) { panic!( "{error}" ); }
	assert!( services.models.reload( &engine ).await.is_err() ); turn( &engine, next.id ).await;
	if let Err( error ) = std::fs::write( &path, final_saved ) { panic!( "{error}" ); }
	let view = match services.models.show( &engine ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !view.to_string().contains( "fixture-key" ) );
	if let Err( error ) = engine.shutdown().await { panic!( "{error}" ); } drop( services ); drop( engine ); drop( store );
	let restored = match RuntimeConfig::load( Some( config.home.clone() ), Some( directory.root.clone() ), None, None ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let ( engine, store, services ) = match build_engine_with_services( &restored ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	turn( &engine, next.id ).await;
	let requests = state.requests.lock().await; for ( path, key, body ) in &requests[ 3.. ] { assert_eq!( path, "/new/chat/completions" ); assert_eq!( key, "Bearer fixture-key-new" ); assert_eq!( body[ "model" ], "final-model" ); } drop( requests );
	let listed = match services.models.models( false ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let cached = match services.models.models( false ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( listed[ 0 ].id, cached[ 0 ].id );
	let refreshed = match services.models.models( true ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_ne!( listed[ 0 ].id, refreshed[ 0 ].id );
	let requests = state.requests.lock().await; for ( path, key, _ ) in requests.iter().rev().take( 2 ) { assert_eq!( path, "/new/models" ); assert_eq!( key, "Bearer fixture-key-new" ); } drop( requests );
	if let Err( error ) = services.models.apply( &engine, json!( { "provider": { "auth": { "type": "legacy" } } } ), None ).await { panic!( "{error}" ); }
	if let AuthConfig::Stored { id } = &latest.provider.auth { assert!( credentials::read( &latest, id ).is_err() ); }
	if let Err( error ) = engine.shutdown().await { panic!( "{error}" ); } drop( services ); drop( engine ); drop( store ); task.abort();
}
