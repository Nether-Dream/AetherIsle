//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/tests/support/model_switch.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:35:11 Mon

use super::*;

#[ derive( Default ) ]
struct SwitchServer { requests: Mutex< Vec< Value > >, entered: tokio::sync::Notify, resume: tokio::sync::Notify }

async fn answer( State( state ): State< Arc< SwitchServer > >, headers: HeaderMap, Json( request ): Json< Value > ) -> Response {
	assert!( headers.get( "authorization" ).is_none() );
	let index = { let mut requests = state.requests.lock().await; let index = requests.len(); requests.push( request ); index };
	let body = if index == 0 { state.entered.notify_one(); state.resume.notified().await; tool_frames( &json!( { "path": "model-proof.txt", "content": "written-once" } ).to_string() ) }
	else { format!( "{}{}data: [DONE]\r\n\r\n", text_frame( "finished" ), finished_frame( "stop" ) ) };
	let mut response = Response::new( Body::from( body ) ); response.headers_mut().insert( "content-type", HeaderValue::from_static( "text/event-stream" ) ); response
}

#[ tokio::test ]
async fn switching_model_pins_active_turn_and_context_while_new_turn_uses_new_model() {
	let directory = TestDirectory::new(); let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let address = match listener.local_addr() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let state = Arc::new( SwitchServer::default() ); let shutdown = CancellationToken::new(); let stop = shutdown.clone(); let router = Router::new().route( "/v1/chat/completions", post( answer ) ).with_state( state.clone() );
	let server = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, router ).with_graceful_shutdown( stop.cancelled_owned() ).await { panic!( "{error}" ); } } );
	let config = directory.config( &format!( "http://{address}/v1" ) );
	let ( engine, store, services ) = match hermes_runtime::build_engine_with_services( &config ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let original = match store.create_session( "workspace", "old turn" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let other = match store.create_session( "workspace", "new turn" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let agent = engine.clone(); let running = tokio::spawn( async move { run( &agent, original.id, "start old turn" ).await } );
	if tokio::time::timeout( Duration::from_secs( 3 ), state.entered.notified() ).await.is_err() { panic!( "old request not received" ); }
	let changed = match services.models.change_model( &engine, "replacement-model" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( changed[ "restart_required" ], false );
	assert!( run( &engine, other.id, "new turn while old request waits" ).await.0.is_ok() ); state.resume.notify_one();
	match running.await { Ok( ( Ok( _ ), events ) ) => assert_eq!( events.iter().filter( |event| matches!( event, AgentEvent::ToolStarted { .. } ) ).count(), 1 ), value => panic!( "{value:?}" ) }
	assert!( run( &engine, original.id, "continue same session with replacement" ).await.0.is_ok() );
	let requests = state.requests.lock().await; assert_eq!( requests.len(), 4 );
	for ( request, expected ) in requests.iter().zip( [ "replay-model", "replacement-model", "replay-model", "replacement-model" ] ) {
		assert_eq!( request[ "model" ], expected ); let messages = match request[ "messages" ].as_array() { Some( value ) => value, None => panic!( "messages" ) };
		let system = messages.iter().filter( |item| item[ "role" ] == "system" ).map( |item| match item[ "content" ].as_str() { Some( value ) => value, None => "" } ).collect::< Vec< _ > >().join( "\n" ); assert!( system.contains( expected ) );
	} drop( requests );
	assert!( matches!( std::fs::read_to_string( config.workspace.join( "model-proof.txt" ) ), Ok( value ) if value == "written-once" ) );
	let path = config.home.join( "rust-config.toml" ); let saved = match std::fs::read_to_string( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( saved.contains( "replacement-model" ) );
	assert!( services.models.change_model( &engine, "\n" ).await.is_err() );
	if let Err( error ) = std::fs::write( &path, "not-valid=[" ) { panic!( "{error}" ); }
	assert!( services.models.change_model( &engine, "must-not-activate" ).await.is_err() ); assert!( matches!( engine.runtime_info(), Ok( value ) if value[ "model" ] == "replacement-model" ) );
	if let Err( error ) = std::fs::write( &path, saved ) { panic!( "{error}" ); }
	if let Err( error ) = engine.shutdown().await { panic!( "{error}" ); } drop( services ); drop( engine ); drop( store ); shutdown.cancel(); if let Err( error ) = server.await { panic!( "{error}" ); }
}
