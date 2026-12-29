//! ::  Project Path  ->  AetherIsle :: crates/hermes_runtime/src/memory_trace_tests.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15

use super::*;
use hermes_core::{ AgentEvent, CompressionOptions, ContextCompressor, Engine, EngineOptions, ModelProvider, ModelResponse, SessionStore };
use std::sync::atomic::{ AtomicBool, Ordering };
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn checked< T >( result: Result< T, AgentError > ) -> T {
	match result { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }
}

struct Offline( AtomicBool );

#[ async_trait ]
impl ModelProvider for Offline {
	async fn complete( &self, _: &[ Message ], _: &[ ToolSpec ], _: &mpsc::Sender< AgentEvent >, _: &CancellationToken ) -> Result< ModelResponse, AgentError > {
		if self.0.swap( false, Ordering::SeqCst ) { return Err( AgentError::ContextWindowExceeded ); }
		Ok( ModelResponse { content: "done".into(), tool_calls: Vec::new(), reasoning: Vec::new(), usage: None } )
	}
}

#[ async_trait ]
impl ContextCompressor for Offline {
	async fn summarize( &self, _: Option< &str >, _: &[ Message ], _: usize, _: &CancellationToken ) -> Result< String, AgentError > {
		Ok( "compact".into() )
	}
}

fn engine( sample: &Fixture, model: Arc< Offline > ) -> Engine {
	let tools = BuiltinTools::new( sample.config.workspace.clone(), sample.store.clone(), false );
	let options = EngineOptions { system_prompt: String::new(), max_tool_rounds: 2 };
	let engine = Engine::new( model.clone(), Arc::new( tools ), sample.store.clone(), options )
		.with_context_provider( Arc::new( context( sample ) ) );
	checked( engine.with_compression( model, sample.store.clone(), CompressionOptions {
		keep_recent_turns: 1, trigger_estimated_tokens: 200_000, max_estimated_tokens: 300_000, max_summary_chars: 500,
	} ) )
}

async fn ask( engine: &Engine, id: SessionId, input: &str ) {
	let ( tx, _rx ) = mpsc::channel( 64 );
	checked( engine.run_turn( id, input, tx, CancellationToken::new() ).await );
}

#[ tokio::test ]
async fn tracks_only_real_attempts_and_preserves_privacy() {
	let mut sample = fixture( false );
	let id = checked( sample.store.create_session( "local", "sample" ).await ).id;
	let model = Arc::new( Offline( AtomicBool::new( false ) ) );
	checked( sample.store.fact_put( "private-key", "needle private-body" ).await );
	ask( &engine( &sample, model.clone() ), id, "needle" ).await;
	assert!( checked( sample.store.memory_traces().await ).is_empty() );
	sample.config.launch.trace_memory = true;
	let active = engine( &sample, model.clone() );
	checked( active.inspect_context( id ).await );
	assert!( checked( sample.store.memory_traces().await ).is_empty() );
	ask( &active, id, "no-match" ).await;
	ask( &active, id, "needle" ).await;
	sample.config.launch.fact_budget_bytes = Some( 1 );
	ask( &engine( &sample, model.clone() ), id, "needle" ).await;
	sample.config.launch.fact_budget_bytes = Some( 0 );
	ask( &engine( &sample, model ), id, "needle" ).await;
	let rows = checked( sample.store.memory_traces().await );
	assert_eq!( rows.len(), 4 );
	assert_eq!( rows[0]["detail"]["retrieval"], "skipped" );
	assert_eq!( rows[1]["detail"]["candidates"][0]["status"], "budget_cut" );
	assert_eq!( rows[2]["detail"]["candidates"][0]["status"], "adapter_input" );
	assert_eq!( rows[3]["detail"]["retrieval"], "miss" );
	let text = json!( rows ).to_string();
	for secret in [ "private-key", "private-body", "needle", "no-match", "sentinel" ] { assert!( !text.contains( secret ) ); }
}

#[ tokio::test ]
async fn compression_retry_has_its_own_attempt_in_the_same_turn() {
	let mut sample = fixture( false );
	sample.config.launch.trace_memory = true;
	let id = checked( sample.store.create_session( "local", "retry" ).await ).id;
	let model = Arc::new( Offline( AtomicBool::new( false ) ) );
	let active = engine( &sample, model.clone() );
	for input in [ "first", &"history".repeat( 1000 ), "recent" ] { ask( &active, id, input ).await; }
	model.0.store( true, Ordering::SeqCst );
	ask( &active, id, "last" ).await;
	let rows = checked( sample.store.memory_traces().await );
	assert_eq!( rows.len(), 5 );
	assert_eq!( rows[0]["turn"], rows[1]["turn"] );
	assert_eq!( rows[1]["detail"]["adapter_outcome"], "context_exceeded" );
	assert_eq!( rows[1]["detail"]["compression_retry"], false );
	assert_eq!( rows[0]["detail"]["adapter_outcome"], "returned" );
	assert_eq!( rows[0]["detail"]["compression_retry"], true );
}
