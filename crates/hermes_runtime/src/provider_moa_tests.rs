//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider_moa_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:04:00 Mon

use super::*;
use std::sync::atomic::{ AtomicUsize, Ordering };

struct Fake { calls: AtomicUsize, text: String, fail: bool, seen: Mutex< Vec< Message > > }
impl Fake { fn new( text: &str, fail: bool ) -> Arc< Self > { Arc::new( Self { calls: AtomicUsize::new( 0 ), text: text.into(), fail, seen: Mutex::new( Vec::new() ) } ) } }
#[ async_trait ]
impl ModelProvider for Fake {
	async fn complete( &self, messages: &[ Message ], _tools: &[ ToolSpec ], _events: &mpsc::Sender< AgentEvent >, _cancel: &CancellationToken ) -> Result< ModelResponse, AgentError > { self.calls.fetch_add( 1, Ordering::SeqCst ); *self.seen.lock().await = messages.to_vec(); if self.fail { return Err( AgentError::Provider( "fixture failure".into() ) ); } Ok( ModelResponse { content: self.text.clone(), tool_calls: Vec::new(), usage: Some( ModelUsage { input_tokens: Some( 10 ), output_tokens: Some( 2 ), ..ModelUsage::default() } ), reasoning: Vec::new() } ) }
}
async fn request( provider: &MoaProvider, session: SessionId, messages: &[ Message ] ) -> ModelResponse { let ( events, _receiver ) = mpsc::channel( 16 ); match provider.complete_for_session( session, None, messages, &[], &events, &CancellationToken::new(), &UsageCapture::default() ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }
fn reference( label: &str, provider: Arc< Fake > ) -> MoaReference { MoaReference { label: label.into(), provider, context_chars: 4096 } }

#[ tokio::test ]
async fn references_run_once_per_user_turn_usage_is_not_recounted_and_sessions_are_isolated() {
	let advisor = Fake::new( "check the input", false ); let aggregator = Fake::new( "answer", false ); let moa = match MoaProvider::new( aggregator.clone(), vec![ reference( "advisor", advisor.clone() ) ], MoaConfig::default() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let session = SessionId::new(); let mut messages = vec![ Message::System { content: "PRIVATE ACTING PROMPT".into() }, Message::User { content: "task".into() } ];
	let first = request( &moa, session, &messages ).await; assert_eq!( first.usage.and_then( |usage| usage.input_tokens ), Some( 20 ) ); assert!( !advisor.seen.lock().await.iter().any( |message| message.text().contains( "PRIVATE ACTING PROMPT" ) ) );
	messages.push( Message::Tool { tool_call_id: "a".into(), name: "read".into(), content: "evidence".into(), is_error: false } ); let second = request( &moa, session, &messages ).await; assert_eq!( second.usage.and_then( |usage| usage.input_tokens ), Some( 10 ) ); assert_eq!( advisor.calls.load( Ordering::SeqCst ), 1 );
	request( &moa, SessionId::new(), &messages ).await; assert_eq!( advisor.calls.load( Ordering::SeqCst ), 2 );
	messages.push( Message::User { content: "follow-up".into() } ); request( &moa, session, &messages ).await; assert_eq!( advisor.calls.load( Ordering::SeqCst ), 3 );
}

#[ tokio::test ]
async fn failed_advisors_are_marked_and_privacy_modes_do_not_change_aggregator_in_display_mode() {
	for privacy in [ MoaPrivacy::Display, MoaPrivacy::Full ] {
		let advisor = Fake::new( "contact alice@example.com", false ); let aggregator = Fake::new( "answer", false ); let failed = Fake::new( "", true ); let config = MoaConfig { privacy_filter: privacy, ..MoaConfig::default() };
		let moa = match MoaProvider::new( aggregator.clone(), vec![ reference( "good", advisor ), reference( "bad", failed ) ], config ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let session = SessionId::new(); request( &moa, session, &[ Message::User { content: "task".into() } ] ).await;
		let seen = aggregator.seen.lock().await; assert!( seen.iter().any( |message| message.text().contains( "Reference bad unavailable" ) ) ); assert_eq!( seen.iter().any( |message| message.text().contains( "alice@example.com" ) ), privacy == MoaPrivacy::Display );
		let reports = moa.reports( session ).await; assert!( !reports[ 0 ].text.contains( "alice@example.com" ) ); assert_eq!( reports[ 1 ].status, "failed" );
	}
}

#[ tokio::test ]
async fn every_n_cadence_does_not_advance_on_identical_retry() {
	let advisor = Fake::new( "advice", false ); let moa = match MoaProvider::new( Fake::new( "answer", false ), vec![ reference( "one", advisor.clone() ) ], MoaConfig { fanout: "every_n:2".into(), ..MoaConfig::default() } ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let session = SessionId::new(); let mut messages = vec![ Message::User { content: "task".into() } ];
	request( &moa, session, &messages ).await; request( &moa, session, &messages ).await; assert_eq!( advisor.calls.load( Ordering::SeqCst ), 1 );
	messages.push( Message::Assistant { content: "iteration two".into(), tool_calls: Vec::new() } ); request( &moa, session, &messages ).await; assert_eq!( advisor.calls.load( Ordering::SeqCst ), 1 );
	messages.push( Message::Tool { tool_call_id: "x".into(), name: "read".into(), content: "iteration three".into(), is_error: false } ); request( &moa, session, &messages ).await; assert_eq!( advisor.calls.load( Ordering::SeqCst ), 2 );
}
