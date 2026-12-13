//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/tests/support/queue_flow.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:12:00 Mon

use super::*;
use hermes_core::{ ModelProvider, ModelResponse, ToolOutput, ToolSpec };
use hermes_store::QueuedInputMode;

struct BoundaryProvider;
#[ async_trait::async_trait ]
impl ModelProvider for BoundaryProvider {
	async fn complete( &self, messages: &[ Message ], _tools: &[ ToolSpec ], _events: &mpsc::Sender< AgentEvent >, _cancel: &CancellationToken ) -> Result< ModelResponse, AgentError > {
		let tool_count = messages.iter().filter( |message| matches!( message, Message::Tool { .. } ) ).count();
		if tool_count == 0 { return Ok( ModelResponse { content: String::new(), tool_calls: [ "first", "second" ].iter().map( |name| ToolCall { id: ( *name ).into(), name: "boundary".into(), arguments: json!( {} ) } ).collect(), reasoning: Vec::new(), usage: None } ); }
		assert_eq!( tool_count, 2 ); assert!( matches!( messages.last(), Some( Message::User { content } ) if content == "steered input" ) );
		Ok( ModelResponse { content: "done".into(), tool_calls: Vec::new(), reasoning: Vec::new(), usage: None } )
	}
}

struct BoundaryTools( Arc< SqliteStore > );
#[ async_trait::async_trait ]
impl ToolExecutor for BoundaryTools {
	fn specifications( &self ) -> Vec< ToolSpec > { vec![ ToolSpec { name: "boundary".into(), description: "fixture".into(), parameters: json!( { "type": "object" } ) } ] }
	async fn execute( &self, session: SessionId, call: &ToolCall, _cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if call.id == "first" && let Err( error ) = self.0.queue_add( session, Message::User { content: "steered input".into() }, QueuedInputMode::Steer ).await { return Err( error ); }
		let history = match self.0.load_messages( session ).await { Ok( history ) => history, Err( error ) => return Err( error ) };
		assert!( !history.iter().any( |message| message.text() == "steered input" ) );
		Ok( ToolOutput { content: "complete".into(), is_error: false } )
	}
}

#[ tokio::test ]
async fn steering_is_applied_after_the_entire_tool_batch_and_regular_queue_survives() {
	let directory = TestDirectory::new(); let store = open( &directory ); let config = directory.config( "http://127.0.0.1:1/v1" ); let session = session( &store, &config ).await;
	let queued = match store.queue_add( session, Message::User { content: "next turn".into() }, QueuedInputMode::Queue ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let agent = Engine::new( Arc::new( BoundaryProvider ), Arc::new( BoundaryTools( store.clone() ) ), store.clone(), EngineOptions { system_prompt: "fixture".into(), max_tool_rounds: 4 } );
	let ( result, events ) = run( &agent, session, "initial" ).await; assert!( result.is_ok() );
	assert_eq!( events.iter().filter( |event| matches!( event, AgentEvent::InputApplied { .. } ) ).count(), 1 );
	let history = match store.load_messages( session ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( history.iter().filter( |message| message.text() == "steered input" ).count(), 1 );
	assert!( matches!( &history[ 2 ], Message::Tool { tool_call_id, .. } if tool_call_id == "first" ) ); assert!( matches!( &history[ 3 ], Message::Tool { tool_call_id, .. } if tool_call_id == "second" ) ); assert_eq!( history[ 4 ].text(), "steered input" );
	let pending = match store.queue_list( session ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( pending.as_array().map( Vec::len ), Some( 1 ) ); assert_eq!( pending[ 0 ][ "id" ], queued[ "id" ] );
}

#[ tokio::test ]
async fn queued_http_turn_is_consumed_once_and_preflight_cancel_keeps_it_durable() {
	let directory = TestDirectory::new(); let server = ReplayServer::start( Scenario::Conversation ).await; let config = directory.config( &server.url ); let store = open( &directory ); let session = session( &store, &config ).await; let agent = engine( &config, store.clone() );
	let queued = match store.queue_add( session, Message::User { content: "durable input".into() }, QueuedInputMode::Queue ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let id = match queued[ "id" ].as_str() { Some( value ) => value, None => panic!( "id" ) };
	let cancel = CancellationToken::new(); cancel.cancel(); let ( sender, mut receiver ) = mpsc::channel( 64 ); assert!( matches!( agent.run_queued_turn( session, id, sender, cancel ).await, Err( AgentError::Cancelled ) ) );
	assert!( matches!( receiver.recv().await, Some( AgentEvent::Cancelled { .. } ) ) ); assert!( server.state.requests.lock().await.is_empty() ); assert!( store.queued_input( session, id ).await.is_ok() );
	let ( sender, _receiver ) = mpsc::channel( 64 ); assert!( agent.run_queued_turn( session, id, sender, CancellationToken::new() ).await.is_ok() );
	let ( sender, mut receiver ) = mpsc::channel( 64 ); assert!( matches!( agent.run_queued_turn( session, id, sender, CancellationToken::new() ).await, Err( AgentError::NotFound( _ ) ) ) ); assert!( matches!( receiver.recv().await, Some( AgentEvent::Failed { .. } ) ) );
	assert_eq!( server.state.requests.lock().await.len(), 1 ); drop( agent ); drop( store );
	let reopened = open( &directory ); let history = match reopened.load_messages( session ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( history.iter().filter( |message| message.text() == "durable input" ).count(), 1 ); assert!( matches!( reopened.queue_list( session ).await, Ok( value ) if value == json!( [] ) ) );
}
