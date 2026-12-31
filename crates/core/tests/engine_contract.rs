//! ::  Project Path  ->  AetherIsle :: crates/core/tests/engine_contract.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:05:00 Sun

use std::{ collections::VecDeque, sync::{ Arc, atomic::{ AtomicUsize, Ordering } }, time::Duration };
use async_trait::async_trait;
use aetherisle_core::{ AgentError, AgentEvent, ContextBlock, ContextProvider, ContextRow, Engine, EngineOptions, Message, ModelProvider, ModelResponse, Session, SessionId, SessionStore, ToolCall, ToolExecutor, ToolOutput, ToolSpec, TurnId, TurnStatus };
use tokio::sync::{ Mutex, mpsc };
use tokio_util::sync::CancellationToken;

#[ derive( Default ) ]
struct Stored {
	messages: Vec< Message >,
	statuses: Vec< TurnStatus >,
	busy: bool,
	append_count: usize,
	usage: Vec< aetherisle_core::ModelUsage >,
}

struct Store {
	id: SessionId,
	data: Mutex< Stored >,
	fail_append_at: Option< usize >,
	fail_finish: bool,
	trace: Arc< Mutex< Vec< String > > >,
}

impl Store {
	fn new( trace: Arc< Mutex< Vec< String > > >, fail_append_at: Option< usize > ) -> Self {
		Self { id: SessionId::new(), data: Mutex::new( Stored::default() ), fail_append_at, fail_finish: false, trace }
	}
}

#[ async_trait ]
impl SessionStore for Store {
	async fn create_session( &self, workspace: &str, title: &str ) -> Result< Session, AgentError > {
		Ok( Session { id: self.id, title: title.to_owned(), workspace: workspace.to_owned(), created_at: 0, updated_at: 0 } )
	}

	async fn list_sessions( &self ) -> Result< Vec< Session >, AgentError > { Ok( Vec::new() ) }

	async fn load_messages( &self, _session: SessionId ) -> Result< Vec< Message >, AgentError > { Ok( self.data.lock().await.messages.clone() ) }

	async fn begin_turn( &self, _session: SessionId, _turn: TurnId, input: &str ) -> Result< Vec< Message >, AgentError > {
		let mut data = self.data.lock().await;
		if data.busy { return Err( AgentError::Busy( "session".to_owned() ) ); }
		data.busy = true;
		data.messages.push( Message::User { content: input.to_owned() } );
		self.trace.lock().await.push( "begin".to_owned() );
		Ok( data.messages.clone() )
	}

	async fn append_messages( &self, _session: SessionId, _turn: TurnId, messages: &[ Message ] ) -> Result< (), AgentError > {
		let mut data = self.data.lock().await;
		data.append_count += 1;
		if self.fail_append_at == Some( data.append_count ) {
			self.trace.lock().await.push( "storage-failed".to_owned() );
			return Err( AgentError::Storage( "injected".to_owned() ) );
		}
		for message in messages {
			let kind = match message {
				Message::Assistant { .. } => "assistant",
				Message::Tool { .. } => "tool",
				_ => "other",
			};
			self.trace.lock().await.push( kind.to_owned() );
		}
		data.messages.extend_from_slice( messages );
		Ok( () )
	}

	async fn finish_turn( &self, _session: SessionId, _turn: TurnId, status: TurnStatus ) -> Result< (), AgentError > {
		if self.fail_finish { return Err( AgentError::Storage( "finish-injected".to_owned() ) ); }
		let mut data = self.data.lock().await;
		data.busy = false;
		data.statuses.push( status );
		self.trace.lock().await.push( format!( "finish:{status:?}" ) );
		Ok( () )
	}

	async fn recover_interrupted( &self ) -> Result< usize, AgentError > { Ok( 0 ) }
	async fn record_usage( &self, _session: SessionId, _turn: TurnId, usage: &aetherisle_core::ModelUsage ) -> Result< (), AgentError > { self.data.lock().await.usage.push( usage.clone() ); Ok( () ) }
}

struct Lifecycle( AtomicUsize );

#[ async_trait ]
impl aetherisle_core::SessionLifecycle for Lifecycle {
	async fn session_end( &self, _session: SessionId, messages: &[ Message ], _reason: aetherisle_core::SessionEndReason ) -> Result< (), AgentError > { assert!( !messages.is_empty() ); self.0.fetch_add( 1, Ordering::SeqCst ); Ok( () ) }
}

#[ tokio::test ]
async fn lifecycle_runs_on_close_not_each_turn_and_shutdown_does_not_repeat_closed_session() {
	let ( engine, store, _, _ ) = setup( vec![ answer(), answer() ], None, 2 );
	let lifecycle = Arc::new( Lifecycle( AtomicUsize::new( 0 ) ) );
	let engine = engine.with_lifecycle( lifecycle.clone() );
	assert!( run( &engine, store.id ).await.0.is_ok() );
	assert!( run( &engine, store.id ).await.0.is_ok() );
	assert_eq!( lifecycle.0.load( Ordering::SeqCst ), 0 );
	if let Err( error ) = engine.close_session( store.id, aetherisle_core::SessionEndReason::Close ).await { panic!( "{error}" ); }
	assert_eq!( lifecycle.0.load( Ordering::SeqCst ), 1 );
	if let Err( error ) = engine.shutdown().await { panic!( "{error}" ); }
	assert_eq!( lifecycle.0.load( Ordering::SeqCst ), 1 );
	assert!( matches!( run( &engine, store.id ).await.0, Err( AgentError::Busy( _ ) ) ) );
}

struct UsageThenFailure;

#[ async_trait ]
impl ModelProvider for UsageThenFailure {
	async fn complete( &self, _messages: &[ Message ], _tools: &[ ToolSpec ], _events: &mpsc::Sender< AgentEvent >, _cancel: &CancellationToken ) -> Result< ModelResponse, AgentError > { Err( AgentError::Provider( "injected failure".into() ) ) }
	async fn complete_tracked( &self, _messages: &[ Message ], _tools: &[ ToolSpec ], _events: &mpsc::Sender< AgentEvent >, _cancel: &CancellationToken, capture: &aetherisle_core::UsageCapture ) -> Result< ModelResponse, AgentError > {
		for count in [ 10, 12 ] { if let Err( error ) = capture.record( &aetherisle_core::ModelUsage { input_tokens: Some( count ), ..aetherisle_core::ModelUsage::default() } ) { return Err( error ); } }
		Err( AgentError::Provider( "failed after usage".into() ) )
	}
}

#[ tokio::test ]
async fn failed_request_keeps_last_usage_snapshot_once() {
	let ( _, store, _, tools ) = setup( vec![], None, 2 );
	let engine = Engine::new( Arc::new( UsageThenFailure ), tools, store.clone(), EngineOptions::default() );
	let ( result, _ ) = run( &engine, store.id ).await;
	assert!( matches!( result, Err( AgentError::Provider( _ ) ) ) );
	let data = store.data.lock().await;
	assert_eq!( data.usage.len(), 1 );
	assert_eq!( data.usage[ 0 ].input_tokens, Some( 12 ) );
}

#[ tokio::test ]
async fn rejected_model_output_still_records_actual_usage() {
	let mut response = tool_response( vec![ call( "" ) ] );
	response.usage = Some( aetherisle_core::ModelUsage { input_tokens: Some( 15 ), ..aetherisle_core::ModelUsage::default() } );
	let ( engine, store, _, tools ) = setup( vec![ response ], None, 2 );
	assert!( run( &engine, store.id ).await.0.is_err() );
	assert_eq!( store.data.lock().await.usage.len(), 1 );
	assert_eq!( tools.executed.load( Ordering::SeqCst ), 0 );
}

struct Provider {
	responses: Mutex< VecDeque< ModelResponse > >,
	requests: Mutex< Vec< Vec< Message > > >,
	trace: Arc< Mutex< Vec< String > > >,
	delay: bool,
}

impl Provider {
	fn new( responses: Vec< ModelResponse >, trace: Arc< Mutex< Vec< String > > > ) -> Self {
		Self { responses: Mutex::new( responses.into() ), requests: Mutex::new( Vec::new() ), trace, delay: false }
	}
}

#[ async_trait ]
impl ModelProvider for Provider {
	async fn complete( &self, messages: &[ Message ], _tools: &[ ToolSpec ], _events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken ) -> Result< ModelResponse, AgentError > {
		self.trace.lock().await.push( "model".to_owned() );
		self.requests.lock().await.push( messages.to_vec() );
		if self.delay { cancel.cancelled().await; return Err( AgentError::Cancelled ); }
		match self.responses.lock().await.pop_front() {
			Some( response ) => Ok( response ),
			None => Err( AgentError::Provider( "没有准备响应".to_owned() ) ),
		}
	}
}

struct Tools {
	executed: AtomicUsize,
	trace: Arc< Mutex< Vec< String > > >,
	cancel_after_first: bool,
}

#[ async_trait ]
impl ToolExecutor for Tools {
	fn specifications( &self ) -> Vec< ToolSpec > { Vec::new() }

	async fn execute( &self, _session: SessionId, _call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		self.executed.fetch_add( 1, Ordering::SeqCst );
		self.trace.lock().await.push( "execute".to_owned() );
		if self.cancel_after_first { cancel.cancel(); }
		Ok( ToolOutput { content: "saved".to_owned(), is_error: false } )
	}
}

struct Context;

#[ async_trait ]
impl ContextProvider for Context {
	async fn context( &self, _session: SessionId, _messages: &[ Message ] ) -> Result< Vec< ContextBlock >, AgentError > {
		Ok( vec![ ContextBlock::new( "记忆提示", vec![ ContextRow::field( "事实", "immutable-context" ) ] ) ] )
	}
}

fn call( id: &str ) -> ToolCall {
	ToolCall { id: id.to_owned(), name: "write_file".to_owned(), arguments: serde_json::json!( { "path": "a.txt" } ) }
}

fn tool_response( calls: Vec< ToolCall > ) -> ModelResponse {
	ModelResponse { content: String::new(), tool_calls: calls, usage: None, reasoning: Vec::new() }
}

fn answer() -> ModelResponse { ModelResponse { content: "done".to_owned(), tool_calls: Vec::new(), usage: None, reasoning: Vec::new() } }

fn setup( responses: Vec< ModelResponse >, fail_append_at: Option< usize >, budget: usize ) -> ( Engine, Arc< Store >, Arc< Provider >, Arc< Tools > ) {
	let trace = Arc::new( Mutex::new( Vec::new() ) );
	let store = Arc::new( Store::new( trace.clone(), fail_append_at ) );
	let provider = Arc::new( Provider::new( responses, trace.clone() ) );
	let tools = Arc::new( Tools { executed: AtomicUsize::new( 0 ), trace, cancel_after_first: false } );
	let engine = Engine::new( provider.clone(), tools.clone(), store.clone(), EngineOptions { system_prompt: "system".to_owned(), max_tool_rounds: budget } );
	( engine, store, provider, tools )
}

async fn run( engine: &Engine, session: SessionId ) -> ( Result< aetherisle_core::TurnOutcome, AgentError >, Vec< AgentEvent > ) {
	let ( sender, mut receiver ) = mpsc::channel( 64 );
	let result = engine.run_turn( session, "hello", sender, CancellationToken::new() ).await;
	let mut events = Vec::new();
	while let Some( event ) = receiver.recv().await { events.push( event ); }
	( result, events )
}

fn terminal_count( events: &[ AgentEvent ] ) -> usize {
	events.iter().filter( |event| matches!( event, AgentEvent::Completed { .. } | AgentEvent::Cancelled { .. } | AgentEvent::Failed { .. } ) ).count()
}

#[ tokio::test ]
async fn tool_side_effect_follows_durable_call_and_result_precedes_next_model() {
	let ( engine, store, provider, tools ) = setup( vec![ tool_response( vec![ call( "one" ) ] ), answer() ], None, 2 );
	let ( result, events ) = run( &engine, store.id ).await;
	assert!( result.is_ok() );
	assert_eq!( tools.executed.load( Ordering::SeqCst ), 1 );
	assert_eq!( provider.requests.lock().await.len(), 2 );
	assert_eq!( *store.trace.lock().await, vec![ "begin", "model", "assistant", "execute", "tool", "model", "assistant", "finish:Completed" ] );
	assert_eq!( terminal_count( &events ), 1 );
	let messages = &provider.requests.lock().await[ 1 ];
	assert!( matches!( messages.last(), Some( Message::Tool { tool_call_id, is_error: false, .. } ) if tool_call_id == "one" ) );
}

#[ tokio::test ]
async fn failed_call_persistence_prevents_side_effect_and_tool_started_event() {
	let ( engine, store, provider, tools ) = setup( vec![ tool_response( vec![ call( "one" ) ] ) ], Some( 1 ), 2 );
	let ( result, events ) = run( &engine, store.id ).await;
	assert!( matches!( result, Err( AgentError::Storage( _ ) ) ) );
	assert_eq!( tools.executed.load( Ordering::SeqCst ), 0 );
	assert_eq!( provider.requests.lock().await.len(), 1 );
	assert!( !events.iter().any( |event| matches!( event, AgentEvent::ToolStarted { .. } ) ) );
	assert_eq!( terminal_count( &events ), 1 );
}

#[ tokio::test ]
async fn failed_result_persistence_prevents_remaining_tools_and_next_model() {
	let ( engine, store, provider, tools ) = setup( vec![ tool_response( vec![ call( "one" ), call( "two" ) ] ), answer() ], Some( 2 ), 2 );
	let ( result, events ) = run( &engine, store.id ).await;
	assert!( matches!( result, Err( AgentError::Storage( _ ) ) ) );
	assert_eq!( tools.executed.load( Ordering::SeqCst ), 1 );
	assert_eq!( provider.requests.lock().await.len(), 1 );
	assert!( !events.iter().any( |event| matches!( event, AgentEvent::ToolFinished { .. } ) ) );
	assert_eq!( terminal_count( &events ), 1 );
}

#[ tokio::test ]
async fn cancellation_preserves_finished_result_and_closes_unstarted_calls() {
	let trace = Arc::new( Mutex::new( Vec::new() ) );
	let store = Arc::new( Store::new( trace.clone(), None ) );
	let provider = Arc::new( Provider::new( vec![ tool_response( vec![ call( "one" ), call( "two" ) ] ) ], trace.clone() ) );
	let tools = Arc::new( Tools { executed: AtomicUsize::new( 0 ), trace, cancel_after_first: true } );
	let engine = Engine::new( provider.clone(), tools.clone(), store.clone(), EngineOptions::default() );
	let ( result, events ) = run( &engine, store.id ).await;
	assert!( matches!( result, Err( AgentError::Cancelled ) ) );
	assert_eq!( tools.executed.load( Ordering::SeqCst ), 1 );
	assert_eq!( provider.requests.lock().await.len(), 1 );
	let data = store.data.lock().await;
	assert!( data.messages.iter().any( |message| matches!( message, Message::Tool { tool_call_id, is_error: false, .. } if tool_call_id == "one" ) ) );
	assert!( data.messages.iter().any( |message| matches!( message, Message::Tool { tool_call_id, is_error: true, .. } if tool_call_id == "two" ) ) );
	assert_eq!( data.statuses, vec![ TurnStatus::Cancelled ] );
	assert_eq!( terminal_count( &events ), 1 );
}

#[ tokio::test ]
async fn duplicate_and_empty_call_ids_are_rejected_before_persistence() {
	for calls in [ vec![ call( "duplicate" ), call( "duplicate" ) ], vec![ call( "" ) ] ] {
		let ( engine, store, _provider, tools ) = setup( vec![ tool_response( calls ) ], None, 2 );
		let ( result, events ) = run( &engine, store.id ).await;
		assert!( matches!( result, Err( AgentError::Provider( _ ) ) ) );
		assert_eq!( store.data.lock().await.append_count, 0 );
		assert_eq!( tools.executed.load( Ordering::SeqCst ), 0 );
		assert_eq!( terminal_count( &events ), 1 );
	}
}

#[ tokio::test ]
async fn tool_round_budget_never_executes_over_budget_call() {
	let ( engine, store, provider, tools ) = setup( vec![ tool_response( vec![ call( "one" ) ] ), tool_response( vec![ call( "two" ) ] ) ], None, 1 );
	let ( result, events ) = run( &engine, store.id ).await;
	assert!( matches!( result, Err( AgentError::LimitExceeded( _ ) ) ) );
	assert_eq!( tools.executed.load( Ordering::SeqCst ), 1 );
	assert_eq!( provider.requests.lock().await.len(), 2 );
	assert!( !store.data.lock().await.messages.iter().any( |message| matches!( message, Message::Assistant { tool_calls, .. } if tool_calls.iter().any( |call| call.id == "two" ) ) ) );
	assert_eq!( terminal_count( &events ), 1 );
}

#[ tokio::test ]
async fn reused_call_id_from_history_is_rejected() {
	let ( engine, store, _provider, tools ) = setup( vec![ tool_response( vec![ call( "one" ) ] ) ], None, 2 );
	store.data.lock().await.messages.extend( [ Message::Assistant { content: String::new(), tool_calls: vec![ call( "one" ) ] }, Message::Tool { tool_call_id: "one".to_owned(), name: "write_file".to_owned(), content: "already done".to_owned(), is_error: false } ] );
	let ( result, _events ) = run( &engine, store.id ).await;
	assert!( matches!( result, Err( AgentError::Provider( _ ) ) ) );
	assert_eq!( tools.executed.load( Ordering::SeqCst ), 0 );
}

#[ tokio::test ]
async fn context_is_transient_and_user_input_is_preserved() {
	let ( engine, store, provider, _tools ) = setup( vec![ answer() ], None, 2 );
	let engine = engine.with_context_provider( Arc::new( Context ) );
	let ( sender, _receiver ) = mpsc::channel( 64 );
	let result = engine.run_turn( store.id, "  original\ninput  ", sender, CancellationToken::new() ).await;
	assert!( result.is_ok() );
	let persisted = &store.data.lock().await.messages;
	assert!( matches!( persisted.first(), Some( Message::User { content } ) if content == "  original\ninput  " ) );
	assert!( !persisted.iter().any( |message| matches!( message, Message::System { .. } ) ) );
	assert!( provider.requests.lock().await[ 0 ].iter().any( |message| matches!( message, Message::System { content } if content.contains( "immutable-context" ) ) ) );
}

#[ tokio::test ]
async fn cancelled_model_request_finishes_once_and_releases_session() {
	let trace = Arc::new( Mutex::new( Vec::new() ) );
	let store = Arc::new( Store::new( trace.clone(), None ) );
	let mut provider = Provider::new( Vec::new(), trace.clone() );
	provider.delay = true;
	let tools = Arc::new( Tools { executed: AtomicUsize::new( 0 ), trace, cancel_after_first: false } );
	let engine = Engine::new( Arc::new( provider ), tools, store.clone(), EngineOptions::default() );
	let token = CancellationToken::new();
	let cancel = token.clone();
	let cancellation = tokio::spawn( async move { tokio::time::sleep( Duration::from_millis( 20 ) ).await; cancel.cancel(); } );
	let ( sender, mut receiver ) = mpsc::channel( 64 );
	let result = engine.run_turn( store.id, "hello", sender, token ).await;
	assert!( matches!( result, Err( AgentError::Cancelled ) ) );
	assert!( cancellation.await.is_ok() );
	let mut events = Vec::new();
	while let Some( event ) = receiver.recv().await { events.push( event ); }
	assert_eq!( terminal_count( &events ), 1 );
	assert_eq!( store.data.lock().await.statuses, vec![ TurnStatus::Cancelled ] );
	assert!( !store.data.lock().await.busy );
}

#[ tokio::test ]
async fn failed_terminal_commit_cannot_emit_completed() {
	let trace = Arc::new( Mutex::new( Vec::new() ) );
	let mut store = Store::new( trace.clone(), None );
	store.fail_finish = true;
	let store = Arc::new( store );
	let provider = Arc::new( Provider::new( vec![ answer() ], trace.clone() ) );
	let tools = Arc::new( Tools { executed: AtomicUsize::new( 0 ), trace, cancel_after_first: false } );
	let engine = Engine::new( provider, tools, store.clone(), EngineOptions::default() );
	let ( result, events ) = run( &engine, store.id ).await;
	assert!( matches!( result, Err( AgentError::Storage( _ ) ) ) );
	assert!( !events.iter().any( |event| matches!( event, AgentEvent::Completed { .. } ) ) );
	assert_eq!( terminal_count( &events ), 1 );
}

#[ tokio::test ]
async fn slow_event_consumer_does_not_prevent_cancellation() {
	let ( engine, store, _provider, _tools ) = setup( vec![ answer() ], None, 1 );
	let ( sender, _receiver ) = mpsc::channel( 1 );
	let token = CancellationToken::new();
	match sender.send( AgentEvent::TextDelta { text: "occupied".to_owned() } ).await {
		Ok( () ) => {}
		Err( error ) => panic!( "{error}" ),
	}
	let cancel = token.clone();
	let cancellation = tokio::spawn( async move { tokio::time::sleep( Duration::from_millis( 10 ) ).await; cancel.cancel(); } );
	let bounded = tokio::time::timeout( Duration::from_secs( 2 ), engine.run_turn( store.id, "hello", sender, token ) ).await;
	assert!( matches!( bounded, Ok( Err( AgentError::Cancelled ) ) ) );
	assert!( cancellation.await.is_ok() );
	assert_eq!( store.data.lock().await.statuses, vec![ TurnStatus::Cancelled ] );
}

#[ tokio::test ]
async fn disconnected_consumer_cancels_a_silent_model_request() {
	let trace = Arc::new( Mutex::new( Vec::new() ) );
	let store = Arc::new( Store::new( trace.clone(), None ) );
	let mut provider = Provider::new( Vec::new(), trace.clone() );
	provider.delay = true;
	let tools = Arc::new( Tools { executed: AtomicUsize::new( 0 ), trace, cancel_after_first: false } );
	let engine = Engine::new( Arc::new( provider ), tools, store.clone(), EngineOptions::default() );
	let ( sender, mut receiver ) = mpsc::channel( 64 );
	let session = store.id;
	let running = tokio::spawn( async move { engine.run_turn( session, "hello", sender, CancellationToken::new() ).await } );
	assert!( matches!( receiver.recv().await, Some( AgentEvent::Started { .. } ) ) );
	drop( receiver );
	let bounded = tokio::time::timeout( Duration::from_secs( 1 ), running ).await;
	assert!( matches!( bounded, Ok( Ok( Err( AgentError::Cancelled ) ) ) ) );
	assert_eq!( store.data.lock().await.statuses, vec![ TurnStatus::Cancelled ] );
}

#[ tokio::test ]
async fn concurrent_turns_cannot_append_a_second_user_message() {
	let trace = Arc::new( Mutex::new( Vec::new() ) );
	let store = Arc::new( Store::new( trace.clone(), None ) );
	let mut provider = Provider::new( Vec::new(), trace.clone() );
	provider.delay = true;
	let tools = Arc::new( Tools { executed: AtomicUsize::new( 0 ), trace, cancel_after_first: false } );
	let engine = Arc::new( Engine::new( Arc::new( provider ), tools, store.clone(), EngineOptions::default() ) );
	let first = engine.clone();
	let cancel = CancellationToken::new();
	let token = cancel.clone();
	let session = store.id;
	let ( first_sender, mut first_receiver ) = mpsc::channel( 64 );
	let running = tokio::spawn( async move { first.run_turn( session, "first", first_sender, token ).await } );
	assert!( matches!( first_receiver.recv().await, Some( AgentEvent::Started { .. } ) ) );
	let ( result, events ) = run( &engine, store.id ).await;
	assert!( matches!( result, Err( AgentError::Busy( _ ) ) ) );
	assert_eq!( terminal_count( &events ), 1 );
	cancel.cancel();
	assert!( matches!( running.await, Ok( Err( AgentError::Cancelled ) ) ) );
	let data = store.data.lock().await;
	assert_eq!( data.messages.len(), 1 );
	assert!( matches!( data.messages.first(), Some( Message::User { content } ) if content == "first" ) );
}

struct CleanupTools {
	started: tokio::sync::Notify,
	cleaned: AtomicUsize,
	trace: Arc< Mutex< Vec< String > > >,
}

#[ async_trait ]
impl ToolExecutor for CleanupTools {
	fn specifications( &self ) -> Vec< ToolSpec > { Vec::new() }

	async fn execute( &self, _session: SessionId, _call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		self.started.notify_one();
		cancel.cancelled().await;
		tokio::time::sleep( Duration::from_millis( 20 ) ).await;
		self.cleaned.store( 1, Ordering::SeqCst );
		self.trace.lock().await.push( "cleanup".to_owned() );
		Err( AgentError::Cancelled )
	}
}

#[ tokio::test ]
async fn cancellation_awaits_tool_cleanup_before_persisting_terminal_state() {
	let trace = Arc::new( Mutex::new( Vec::new() ) );
	let store = Arc::new( Store::new( trace.clone(), None ) );
	let provider = Arc::new( Provider::new( vec![ tool_response( vec![ call( "one" ) ] ) ], trace.clone() ) );
	let tools = Arc::new( CleanupTools { started: tokio::sync::Notify::new(), cleaned: AtomicUsize::new( 0 ), trace } );
	let engine = Engine::new( provider, tools.clone(), store.clone(), EngineOptions::default() );
	let ( sender, mut receiver ) = mpsc::channel( 64 );
	let token = CancellationToken::new();
	let cancel = token.clone();
	let session = store.id;
	let running = tokio::spawn( async move { engine.run_turn( session, "hello", sender, token ).await } );
	tools.started.notified().await;
	cancel.cancel();
	let bounded = tokio::time::timeout( Duration::from_secs( 1 ), running ).await;
	assert!( matches!( bounded, Ok( Ok( Err( AgentError::Cancelled ) ) ) ) );
	assert_eq!( tools.cleaned.load( Ordering::SeqCst ), 1 );
	assert_eq!( *store.trace.lock().await, vec![ "begin", "model", "assistant", "cleanup", "tool", "finish:Cancelled" ] );
	let mut events = Vec::new();
	while let Some( event ) = receiver.recv().await { events.push( event ); }
	assert_eq!( terminal_count( &events ), 1 );
}
