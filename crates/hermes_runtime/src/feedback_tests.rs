//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/feedback_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:59:00 Sun

use super::*;
use uuid::Uuid;

struct Fixture { home: PathBuf }

impl Fixture {
	fn new() -> Result< Self, AgentError > {
		let home = std::env::temp_dir().join( format!( "hermes-feedback-runtime-test-{}", Uuid::new_v4() ) );
		match std::fs::create_dir( &home ) { Ok( () ) => Ok( Self { home } ), Err( error ) => Err( AgentError::Io( error.to_string() ) ) }
	}
}

impl Drop for Fixture {
	fn drop( &mut self ) {
		let parent = matches!( self.home.parent(), Some( parent ) if parent == std::env::temp_dir() );
		let name = matches!( self.home.file_name().and_then( |name| name.to_str() ), Some( name ) if name.starts_with( "hermes-feedback-runtime-test-" ) );
		if( parent && name ) && let Err( error ) = std::fs::remove_dir_all( &self.home ) { eprintln!( "反馈运行测试目录清理失败：{error}" ); }
	}
}

fn call( name: &str, arguments: Value ) -> ToolCall { ToolCall { id: Uuid::new_v4().to_string(), name: name.into(), arguments } }

#[ tokio::test ]
async fn feedback_hints_wait_for_evidence_then_emit_once_per_session() {
	let fixture = match Fixture::new() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let store = match SqliteStore::open( fixture.home.join( "state.db" ) ) { Ok( value ) => Arc::new( value ), Err( error ) => panic!( "{error}" ) };
	let tools = AetherIsleFeedback::new( fixture.home.clone(), store.clone() );
	let session = SessionId::new();
	assert!( matches!( tools.feedback_hints( session ).await, Ok( None ) ) );
	for index in 0..3 {
		let entry = FeedbackRecord { side: FeedbackSide::Model, kind: format!( "kind-{index}" ), what: "private full text".into(), evidence: "private evidence".into(), source: FeedbackSource::User, fix: "changed".into(), status: FeedbackStatus::Fixed, notes: String::new() };
		if let Err( error ) = store.feedback_record_entry( entry ).await { panic!( "{error}" ); }
	}
	let hint = match tools.feedback_hints( session ).await { Ok( Some( value ) ) => value, result => panic!( "{result:?}" ) };
	assert!( hint.contains( "kind-" ) );
	assert!( !hint.contains( "private" ) );
	assert!( matches!( tools.feedback_hints( session ).await, Ok( None ) ) );
	assert!( matches!( tools.feedback_hints( SessionId::new() ).await, Ok( Some( _ ) ) ) );
}

#[ tokio::test ]
async fn feedback_tools_record_list_close_and_export_through_real_storage() -> Result< (), AgentError > {
	let fixture = match Fixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( fixture.home.join( "state.db" ) ) { Ok( store ) => Arc::new( store ), Err( error ) => return Err( error ) };
	let tools = AetherIsleFeedback::new( fixture.home.clone(), store );
	let cancel = CancellationToken::new();
	let noted = match tools.execute( &call( "feedback_aiws_note", json!( { "text": "快速记一笔" } ) ), &cancel ).await { Ok( output ) => output, Err( error ) => return Err( error ) };
	let noted: Value = match serde_json::from_str( &noted.content ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	assert_eq!( noted[ "entry" ][ "side" ], "unknown" );
	assert_eq!( noted[ "entry" ][ "kind" ], "未归类" );
	let id = noted[ "entry" ][ "entry_id" ].clone();
	if let Err( error ) = tools.execute( &call( "feedback_aiws_close", json!( { "entry_id": id, "fix": "已修改" } ) ), &cancel ).await { return Err( error ); }
	if let Err( error ) = tools.execute( &call( "feedback_aiws_export", json!( {} ) ), &cancel ).await { return Err( error ); }
	let content = match tokio::fs::read_to_string( fixture.home.join( "feedback/AetherIsle反馈账.md" ) ).await { Ok( content ) => content, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	assert!( content.contains( "快速记一笔" ) && content.contains( "已修改" ) );
	let list = match tools.execute( &call( "feedback_aiws_list", json!( { "detail": true } ) ), &cancel ).await { Ok( output ) => output, Err( error ) => return Err( error ) };
	let list: Value = match serde_json::from_str( &list.content ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	assert_eq!( list[ "entries" ][ 0 ][ "status" ], "fixed" );
	Ok( () )
}

#[ tokio::test ]
async fn feedback_export_rejects_paths_devices_invalid_arguments_and_cancellation() -> Result< (), AgentError > {
	let fixture = match Fixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( fixture.home.join( "state.db" ) ) { Ok( store ) => Arc::new( store ), Err( error ) => return Err( error ) };
	let tools = AetherIsleFeedback::new( fixture.home.clone(), store );
	let cancel = CancellationToken::new();
	for filename in [ "../outside.md", "D:/outside.md", "a\\b.md", "report.txt", "CON.md", "file.md:stream", " report.md", ".md", "a?.md" ] {
		assert!( tools.execute( &call( "feedback_aiws_export", json!( { "filename": filename } ) ), &cancel ).await.is_err() );
	}
	assert!( !fixture.home.join( "feedback" ).exists() );
	assert!( tools.execute( &call( "feedback_aiws_note", json!( { "text": "a", "unexpected": true } ) ), &cancel ).await.is_err() );
	cancel.cancel();
	assert!( matches!( tools.execute( &call( "feedback_aiws_export", json!( {} ) ), &cancel ).await, Err( AgentError::Cancelled ) ) );
	Ok( () )
}
