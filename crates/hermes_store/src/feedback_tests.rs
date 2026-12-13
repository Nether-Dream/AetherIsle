//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/feedback_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:58:00 Sun

use std::path::PathBuf;
use super::*;

struct Fixture { directory: PathBuf }

impl Fixture {
	fn new() -> Result< Self, AgentError > {
		let directory = std::env::temp_dir().join( format!( "hermes-feedback-test-{}", Uuid::new_v4() ) );
		match std::fs::create_dir( &directory ) { Ok( () ) => Ok( Self { directory } ), Err( error ) => Err( AgentError::Io( error.to_string() ) ) }
	}
	fn store( &self ) -> Result< SqliteStore, AgentError > { SqliteStore::open( self.directory.join( "state.db" ) ) }
}

impl Drop for Fixture {
	fn drop( &mut self ) {
		let parent = matches!( self.directory.parent(), Some( parent ) if parent == std::env::temp_dir() );
		let name = matches!( self.directory.file_name().and_then( |name| name.to_str() ), Some( name ) if name.starts_with( "hermes-feedback-test-" ) );
		if( parent && name ) && let Err( error ) = std::fs::remove_dir_all( &self.directory ) { eprintln!( "反馈测试目录清理失败：{error}" ); }
	}
}

fn record( side: FeedbackSide, kind: &str, what: &str ) -> FeedbackRecord { FeedbackRecord { side, kind: kind.into(), what: what.into(), evidence: "实测凭据".into(), source: FeedbackSource::User, fix: String::new(), status: FeedbackStatus::Open, notes: String::new() } }

#[ test ]
fn recurrence_analysis_preserves_interval_semantics() {
	let day = 86400000;
	let report = recurrence_gaps( "path", &[ 20 * day, 19 * day, 18 * day, 10 * day, 0 ] );
	assert_eq!( report[ "trend" ], "tightening" );
	assert_eq!( report[ "gaps_days" ], json!( [ 1.0, 1.0, 8.0, 10.0 ] ) );
	assert_eq!( recurrence_gaps( "path", &[ 0 ] )[ "gaps_days" ], json!( [] ) );
}

#[ tokio::test ]
async fn feedback_recurrence_is_atomic_and_verified_history_stays_intact() -> Result< (), AgentError > {
	let fixture = match Fixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	let store = match fixture.store() { Ok( store ) => store, Err( error ) => return Err( error ) };
	let first = match store.feedback_record_entry( record( FeedbackSide::Model, "anchor", "首次" ) ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	let id = first.entry.entry_id;
	assert!( !first.recurred );
	assert!( store.feedback_close_entry( &id, FeedbackStatus::Verified, "" ).await.is_err() );
	if let Err( error ) = store.feedback_close_entry( &id, FeedbackStatus::Fixed, "已改" ).await { return Err( error ); }
	let repeated = match store.feedback_record_entry( record( FeedbackSide::Model, "anchor", "复发" ) ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert!( repeated.recurred && repeated.reopened );
	assert_eq!( repeated.entry.entry_id, id );
	assert_eq!( repeated.entry.what, "首次" );
	assert_eq!( repeated.entry.occurrences, 2 );
	assert_eq!( repeated.entry.status, FeedbackStatus::Open );
	let occurrences = match store.feedback_occurrences( Some( id.clone() ), None, 30 ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( occurrences[ 0 ][ "what" ], "复发" );
	assert_eq!( occurrences[ 0 ][ "reopened" ], true );
	if let Err( error ) = store.feedback_close_entry( &id, FeedbackStatus::Fixed, "再次修复" ).await { return Err( error ); }
	if let Err( error ) = store.feedback_close_entry( &id, FeedbackStatus::Verified, "已实测" ).await { return Err( error ); }
	let next = match store.feedback_record_entry( record( FeedbackSide::Model, "anchor", "新的问题" ) ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert!( !next.recurred );
	assert_ne!( next.entry.entry_id, id );
	let report = match store.feedback_report( FeedbackFilter { limit: Some( 1 ), ..FeedbackFilter::default() } ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( report[ "kinds" ][ 0 ][ "entries" ], 2 );
	assert_eq!( report[ "kinds" ][ 0 ][ "verified_n" ], 1 );
	assert_eq!( report[ "kinds" ][ 0 ][ "open_n" ], 1 );
	assert_eq!( report[ "kinds" ][ 0 ][ "recurred" ], 1 );
	assert_eq!( report[ "stats" ][ "by_source" ][ "user" ], 2 );
	assert_eq!( report[ "verified" ][ "n_watching" ], 1 );
	Ok( () )
}

#[ tokio::test ]
async fn feedback_verified_window_requires_elapsed_time_and_does_not_auto_close() -> Result< (), AgentError > {
	let fixture = match Fixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	let store = match fixture.store() { Ok( store ) => store, Err( error ) => return Err( error ) };
	let first = match store.feedback_record_entry( record( FeedbackSide::Unknown, "未归类", "现象" ) ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	let id = first.entry.entry_id;
	if let Err( error ) = store.feedback_close_entry( &id, FeedbackStatus::Fixed, "修复" ).await { return Err( error ); }
	if let Err( error ) = store.feedback_close_entry( &id, FeedbackStatus::Verified, "验证" ).await { return Err( error ); }
	let report = match store.feedback_report( FeedbackFilter::default() ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( report[ "verified" ][ "n_watching" ], 1 );
	assert_eq!( report[ "verified" ][ "n_passed" ], 0 );
	let stamp_id = id.clone();
	if let Err( error ) = store.run( move |connection| {
		match connection.execute( "UPDATE feedback SET updated_at = 1000 WHERE id = ?1", [ stamp_id ] ) { Ok( _ ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
	} ).await { return Err( error ); }
	let report = match store.feedback_report( FeedbackFilter { window_days: Some( 0 ), ..FeedbackFilter::default() } ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( report[ "verified" ][ "window_days" ], 7 );
	assert_eq!( report[ "verified" ][ "n_passed" ], 1 );
	let repeated_close = match store.feedback_close_entry( &id, FeedbackStatus::Verified, "" ).await { Ok( entry ) => entry, Err( error ) => return Err( error ) };
	assert_eq!( repeated_close.updated_at, 1000 );
	Ok( () )
}

#[ test ]
fn feedback_upgrade_keeps_legacy_values_and_does_not_fabricate_dates_or_occurrences() -> Result< (), AgentError > {
	let connection = match Connection::open_in_memory() { Ok( connection ) => connection, Err( error ) => return Err( db::failure( error ) ) };
	if let Err( error ) = connection.execute_batch( "CREATE TABLE feedback(id TEXT PRIMARY KEY, detail TEXT NOT NULL, status TEXT NOT NULL, occurrences INTEGER NOT NULL); INSERT INTO feedback VALUES ('old', '{\"side\":\"model\",\"kind\":\"bug\",\"what\":\"旧现象\",\"evidence\":\"旧凭据\"}', 'fixed', 3);" ) { return Err( db::failure( error ) ); }
	if let Err( error ) = upgrade_feedback( &connection ) { return Err( error ); }
	let entry = match get_entry( &connection, "old" ) { Ok( entry ) => entry, Err( error ) => return Err( error ) };
	assert_eq!( entry.side, FeedbackSide::Model );
	assert_eq!( entry.kind, "bug" );
	assert_eq!( entry.what, "旧现象" );
	assert_eq!( entry.evidence, "旧凭据" );
	assert_eq!( entry.source, FeedbackSource::Legacy );
	assert_eq!( entry.occurrences, 3 );
	assert_eq!( entry.updated_at, 0 );
	let count: i64 = match connection.query_row( "SELECT COUNT(*) FROM feedback_occurrences", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	assert_eq!( count, 0 );
	let detail: String = match connection.query_row( "SELECT detail FROM feedback WHERE id = 'old'", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	assert!( detail.contains( "\"what\"" ) );
	Ok( () )
}

#[ tokio::test ]
async fn observation_counts_cover_successes_while_details_filter_and_survive_reopen() -> Result< (), AgentError > {
	let fixture = match Fixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	let store = match fixture.store() { Ok( store ) => store, Err( error ) => return Err( error ) };
	let session = SessionId::new();
	for ( call, status, duration ) in [ ( "fast", ToolObservationStatus::Ok, 2 ), ( "slow", ToolObservationStatus::Ok, 30_000 ), ( "failed", ToolObservationStatus::Error, 5 ) ] {
		let record = ToolObservationRecord { session_id: session, call_id: call.into(), tool: "terminal".into(), status, duration_ms: duration, result_chars: 80 };
		if let Err( error ) = store.observe_tool( record, false ).await { return Err( error ); }
	}
	drop( store );
	let store = match fixture.store() { Ok( store ) => store, Err( error ) => return Err( error ) };
	let report = match store.tool_observation_report( ObservationFilter::default() ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( report[ "summary" ][ "total_calls" ], 3 );
	assert_eq!( report[ "summary" ][ "detail_rows" ], 2 );
	assert_eq!( report[ "rows" ][ 0 ][ "call_id" ], "failed" );
	assert_eq!( report[ "rows" ][ 1 ][ "call_id" ], "slow" );
	assert_eq!( report[ "summary" ][ "success_rate" ], json!( 2.0 / 3.0 ) );
	assert!( report[ "rows" ][ 0 ].get( "args" ).is_none() );
	let filtered = match store.tool_observation_report( ObservationFilter { status: Some( ToolObservationStatus::Ok ), session_id: Some( session ), ..ObservationFilter::default() } ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( filtered[ "rows" ][ 0 ][ "call_id" ], "slow" );
	assert_eq!( filtered[ "rows" ].as_array().map( Vec::len ), Some( 1 ) );
	Ok( () )
}

#[ tokio::test ]
async fn feedback_validation_and_export_keep_evidence_without_executable_html() -> Result< (), AgentError > {
	let fixture = match Fixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	let store = match fixture.store() { Ok( store ) => store, Err( error ) => return Err( error ) };
	let mut issue = record( FeedbackSide::Space, "<script>", "中文问题" );
	issue.notes = "多行\n补充".into();
	if let Err( error ) = store.feedback_record_entry( issue.clone() ).await { return Err( error ); }
	issue.status = FeedbackStatus::Verified;
	assert!( store.feedback_record_entry( issue ).await.is_err() );
	assert!( store.feedback_report( FeedbackFilter { limit: Some( 501 ), ..FeedbackFilter::default() } ).await.is_err() );
	let exported = match store.feedback_export_markdown( 200 ).await { Ok( exported ) => exported, Err( error ) => return Err( error ) };
	assert!( exported.contains( "中文问题" ) && exported.contains( "实测凭据" ) );
	assert!( exported.contains( "&lt;script&gt;" ) && !exported.contains( "<script>" ) );
	assert!( exported.contains( "多行 补充" ) );
	Ok( () )
}
