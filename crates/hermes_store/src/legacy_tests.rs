//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/legacy_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:46:00 Sun

use std::path::PathBuf;
use hermes_core::{ AgentError, Message, SessionId, SessionStore, TurnId, TurnStatus };
use rusqlite::{ Connection, params };
use serde_json::{ Value, json };
use uuid::Uuid;
use crate::SqliteStore;

struct ImportFixture { directory: PathBuf }

impl ImportFixture {
	fn new() -> Result< Self, AgentError > {
		let directory = std::env::temp_dir().join( format!( "hermes-legacy-test-{}", Uuid::new_v4() ) );
		if let Err( error ) = std::fs::create_dir( &directory ) { return Err( AgentError::Io( error.to_string() ) ); }
		let fixture = Self { directory };
		let connection = match Connection::open( fixture.source() ) { Ok( connection ) => connection, Err( error ) => return Err( crate::db::failure( error ) ) };
		let schema = "
			CREATE TABLE schema_version(version INTEGER NOT NULL);
			INSERT INTO schema_version VALUES (31);
			CREATE TABLE system_prompts(hash TEXT PRIMARY KEY, prompt TEXT NOT NULL);
			CREATE TABLE sessions(id TEXT PRIMARY KEY, source TEXT NOT NULL, started_at REAL NOT NULL, ended_at REAL, end_reason TEXT, model_config TEXT, system_prompt_hash TEXT, parent_session_id TEXT, cwd TEXT, title TEXT, last_activity_at REAL, compression_failure_error TEXT);
			CREATE TABLE messages(id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, role TEXT NOT NULL, content TEXT, tool_call_id TEXT, tool_calls TEXT, tool_name TEXT, effect_disposition TEXT, timestamp REAL NOT NULL, active INTEGER NOT NULL DEFAULT 1, compacted INTEGER NOT NULL DEFAULT 0, reasoning_content TEXT, display_identity BLOB);
			CREATE TABLE session_model_usage(session_id TEXT NOT NULL, model TEXT NOT NULL, billing_provider TEXT NOT NULL DEFAULT '', billing_base_url TEXT NOT NULL DEFAULT '', billing_mode TEXT NOT NULL DEFAULT '', input_tokens INTEGER NOT NULL DEFAULT 0);
		";
		if let Err( error ) = connection.execute_batch( schema ) { return Err( crate::db::failure( error ) ); }
		Ok( fixture )
	}

	fn source( &self ) -> PathBuf { self.directory.join( "state.db" ) }
	fn target( &self ) -> PathBuf { self.directory.join( "rust-state-v1.db" ) }

	fn sql( &self, sql: &str ) -> Result< (), AgentError > {
		let connection = match Connection::open( self.source() ) { Ok( connection ) => connection, Err( error ) => return Err( crate::db::failure( error ) ) };
		match connection.execute_batch( sql ) { Ok( () ) => Ok( () ), Err( error ) => Err( crate::db::failure( error ) ) }
	}

	fn bytes( &self ) -> Result< Vec< u8 >, AgentError > { match std::fs::read( self.source() ) { Ok( bytes ) => Ok( bytes ), Err( error ) => Err( AgentError::Io( error.to_string() ) ) } }
}

impl Drop for ImportFixture {
	fn drop( &mut self ) {
		let parent_safe = matches!( self.directory.parent(), Some( parent ) if parent == std::env::temp_dir() );
		let name_safe = matches!( self.directory.file_name().and_then( |name| name.to_str() ), Some( name ) if name.starts_with( "hermes-legacy-test-" ) );
		if( parent_safe && name_safe ) && let Err( error ) = std::fs::remove_dir_all( &self.directory ) { eprintln!( "导入测试目录清理失败：{error}" ); }
	}
}

fn mapped( report: &crate::LegacyImportReport, legacy: &str ) -> SessionId {
	match report.mappings.iter().find( |mapping| mapping.legacy_session_id == legacy ) { Some( mapping ) => mapping.session_id, None => panic!( "missing {legacy}" ) }
}

#[ tokio::test ]
async fn legacy_links_distinguish_compression_branches_and_preserve_user_archive_changes() {
	let fixture = match ImportFixture::new() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = fixture.sql( "
		ALTER TABLE sessions ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
		INSERT INTO sessions(id,source,started_at,end_reason,archived) VALUES('parent','cli',1,'compression',1),('other','cli',2,'done',0);
		INSERT INTO sessions(id,source,started_at,parent_session_id,model_config) VALUES('child','cli',3,'parent','{}'),('branch','cli',4,'parent','{\"_branched_from\":\"parent\"}'),('delegate','tool',5,'parent','{\"_delegate_from\":\"parent\"}'),('related','cli',6,'other',NULL),('orphan','cli',7,'missing',NULL);
		INSERT INTO messages(session_id,role,content,timestamp) VALUES('parent','user','parent input',1),('parent','assistant','parent result',2),('child','user','child summary only',3);
	" ) { panic!( "{error}" ); }
	let original = match fixture.bytes() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let store = match SqliteStore::open( fixture.target() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let report = match store.import_legacy( fixture.source(), "D:/workspace", false ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( report.imported_links, 4 );
	assert_eq!( report.imported_archived_sessions, 1 );
	assert!( report.warnings.iter().any( |value| value.contains( "missing" ) ) );
	let links = match store.session_links().await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	for ( legacy, expected ) in [ ( "child", "compression" ), ( "branch", "branch" ), ( "delegate", "legacy_parent" ), ( "related", "legacy_parent" ) ] {
		let id = mapped( &report, legacy );
		let Some( link ) = links.iter().find( |link| link.child == id ) else { panic!( "missing relation" ); };
		assert_eq!( link.kind, expected );
		if legacy == "child" { assert_eq!( link.through_messages, 2 ); }
	}
	let child = mapped( &report, "child" );
	let parent = mapped( &report, "parent" );
	let messages = match store.load_messages( child ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( messages, vec![ Message::User { content: "child summary only".into() } ] );
	assert!( matches!( store.archived_ids().await, Ok( ids ) if ids == vec![ parent ] ) );
	if let Err( error ) = store.archive_session( parent, false ).await { panic!( "{error}" ); }
	if let Err( error ) = store.archive_session( child, true ).await { panic!( "{error}" ); }
	if let Err( error ) = store.rename_session( child, "user renamed" ).await { panic!( "{error}" ); }
	let repeated = match store.import_legacy( fixture.source(), "D:/workspace", false ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( repeated.imported_links, 0 );
	assert_eq!( repeated.imported_archived_sessions, 0 );
	assert!( matches!( store.archived_ids().await, Ok( ids ) if ids == vec![ child ] ) );
	let sessions = match store.list_sessions().await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( sessions.iter().any( |session| session.id == child && session.title == "user renamed" ) );
	let after = match fixture.bytes() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( original, after );
}

#[ tokio::test ]
async fn legacy_self_and_multi_session_cycles_roll_back_the_whole_import() {
	for sql in [ "INSERT INTO sessions(id,source,started_at,parent_session_id) VALUES('self','cli',1,'self');", "INSERT INTO sessions(id,source,started_at,parent_session_id) VALUES('a','cli',1,'b'),('b','cli',2,'a');" ] {
		let fixture = match ImportFixture::new() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		if let Err( error ) = fixture.sql( sql ) { panic!( "{error}" ); }
		let original = match fixture.bytes() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		let store = match SqliteStore::open( fixture.target() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		assert!( matches!( store.import_legacy( fixture.source(), "D:/workspace", false ).await, Err( AgentError::InvalidInput( message ) ) if message.contains( "循环" ) ) );
		assert!( matches!( store.list_sessions().await, Ok( sessions ) if sessions.is_empty() ) );
		assert!( matches!( store.session_links().await, Ok( links ) if links.is_empty() ) );
		let after = match fixture.bytes() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		assert_eq!( original, after );
	}
}

#[ tokio::test ]
async fn legacy_preview_and_import_preserve_source_and_raw_history() -> Result< (), AgentError > {
	let fixture = match ImportFixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	if let Err( error ) = fixture.sql( "
		INSERT INTO system_prompts VALUES ('hash', '原系统提示');
		INSERT INTO sessions(id, source, started_at, ended_at, end_reason, model_config, system_prompt_hash, parent_session_id, cwd, title, last_activity_at, compression_failure_error) VALUES ('old-child', 'cli', 1700000000.125, 1700000001.5, 'compression', '{\"temperature\":0.3}', 'hash', 'old-parent', 'D:/旧工作区', '旧标题', 1700000002.5, '历史错误');
		INSERT INTO messages(session_id, role, content, timestamp, active, compacted) VALUES ('old-child', 'user', '已压缩的原文', 1700000000.2, 0, 1);
		INSERT INTO messages(session_id, role, content, timestamp) VALUES ('old-child', 'system', '旧运行指令', 1700000000.25);
		INSERT INTO messages(session_id, role, content, timestamp) VALUES ('old-child', 'user', ' 保留中文和空白 ', 1700000000.3);
		INSERT INTO messages(session_id, role, content, timestamp, tool_calls, reasoning_content, display_identity) VALUES ('old-child', 'assistant', '', 1700000000.4, '[{\"id\":\"call-a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.txt\\\"}\"}},{\"id\":\"call-b\",\"type\":\"function\",\"function\":{\"name\":\"write_file\",\"arguments\":\"{}\"}}]', '旧推理归档', X'00FF20');
		INSERT INTO messages(session_id, role, content, timestamp, tool_call_id, tool_name) VALUES ('old-child', 'tool', '已读', 1700000000.5, 'call-a', NULL);
		INSERT INTO session_model_usage(session_id, model, input_tokens) VALUES ('old-child', 'old-model', 123);
	" ) { return Err( error ); }
	let original = match fixture.bytes() { Ok( bytes ) => bytes, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( fixture.target() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let preview = match store.import_legacy( fixture.source(), "D:/fallback", true ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert!( preview.dry_run );
	assert_eq!( preview.imported_sessions, 1 );
	assert_eq!( preview.imported_messages, 4 );
	assert_eq!( preview.repaired_tool_results, 1 );
	assert_eq!( preview.archived_messages, 2 );
	let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
	assert!( sessions.is_empty() );
	let report = match store.import_legacy( fixture.source(), "D:/fallback", false ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( report.imported_sessions, 1 );
	assert_ne!( report.mappings[ 0 ].session_id, preview.mappings[ 0 ].session_id );
	let id = report.mappings[ 0 ].session_id;
	let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
	assert_eq!( sessions[ 0 ].title, "旧标题" );
	assert_eq!( sessions[ 0 ].workspace, "D:/旧工作区" );
	assert_eq!( sessions[ 0 ].created_at, 1_700_000_000_125 );
	assert_eq!( sessions[ 0 ].updated_at, 1_700_000_002_500 );
	let messages = match store.load_messages( id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	assert!( matches!( &messages[ 0 ], Message::User { content } if content == " 保留中文和空白 " ) );
	assert!( matches!( &messages[ 3 ], Message::Tool { tool_call_id, is_error: true, content, .. } if tool_call_id == "call-b" && content.contains( "未知" ) ) );
	let archive = match store.legacy_archive( id ).await { Ok( Some( archive ) ) => archive, Ok( None ) => return Err( AgentError::Storage( "缺少导入归档".into() ) ), Err( error ) => return Err( error ) };
	assert_eq!( archive[ "session" ][ "parent_session_id" ], "old-parent" );
	assert_eq!( archive[ "session" ][ "compression_failure_error" ], "历史错误" );
	assert_eq!( archive[ "messages" ][ 3 ][ "reasoning_content" ], "旧推理归档" );
	assert_eq!( archive[ "messages" ][ 3 ][ "display_identity" ][ "sqlite_blob_hex" ], "00ff20" );
	assert_eq!( archive[ "session_model_usage" ][ 0 ][ "input_tokens" ], 123 );
	assert_eq!( archive[ "system_prompts" ][ 0 ][ "prompt" ], "原系统提示" );
	drop( store );
	let store = match SqliteStore::open( fixture.target() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let recovered = match store.recover_interrupted().await { Ok( count ) => count, Err( error ) => return Err( error ) };
	assert_eq!( recovered, 0 );
	let restored = match store.load_messages( id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	assert_eq!( restored, messages );
	let unchanged = match fixture.bytes() { Ok( bytes ) => bytes, Err( error ) => return Err( error ) };
	assert_eq!( original, unchanged );
	Ok( () )
}

#[ tokio::test ]
async fn legacy_reimport_skips_identical_snapshot_and_never_overwrites_resumed_history() -> Result< (), AgentError > {
	let fixture = match ImportFixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	if let Err( error ) = fixture.sql( "INSERT INTO sessions(id, source, started_at) VALUES ('id', 'web', 1700000000); INSERT INTO messages(session_id, role, content, timestamp) VALUES ('id', 'user', 'old', 1700000001);" ) { return Err( error ); }
	let store = match SqliteStore::open( fixture.target() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let report = match store.import_legacy( fixture.source(), "D:/fallback", false ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	let id = report.mappings[ 0 ].session_id;
	let turn = TurnId::new();
	if let Err( error ) = store.begin_turn( id, turn, "new" ).await { return Err( error ); }
	if let Err( error ) = store.finish_turn( id, turn, TurnStatus::Cancelled ).await { return Err( error ); }
	let repeated = match store.import_legacy( fixture.source(), "D:/other", false ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( repeated.skipped_sessions, 1 );
	assert_eq!( repeated.imported_sessions, 0 );
	assert_eq!( repeated.mappings[ 0 ].session_id, id );
	if let Err( error ) = fixture.sql( "UPDATE messages SET content = 'changed' WHERE session_id = 'id'; INSERT INTO sessions(id, source, started_at) VALUES ('earlier', 'cli', 1600000000);" ) { return Err( error ); }
	let result = store.import_legacy( fixture.source(), "D:/fallback", false ).await;
	assert!( matches!( result, Err( AgentError::InvalidInput( _ ) ) ) );
	let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
	assert_eq!( sessions.len(), 1 );
	let messages = match store.load_messages( id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	assert_eq!( messages, vec![ Message::User { content: "old".into() }, Message::User { content: "new".into() } ] );
	Ok( () )
}

#[ tokio::test ]
async fn legacy_bad_later_session_rolls_back_all_destination_rows() -> Result< (), AgentError > {
	let fixture = match ImportFixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	if let Err( error ) = fixture.sql( "INSERT INTO sessions(id, source, started_at) VALUES ('valid', 'cli', 1), ('invalid', 'cli', 2); INSERT INTO messages(session_id, role, content, timestamp) VALUES ('valid', 'user', 'good', 1), ('invalid', 'unknown-role', 'bad', 2);" ) { return Err( error ); }
	let store = match SqliteStore::open( fixture.target() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	assert!( store.import_legacy( fixture.source(), "D:/fallback", false ).await.is_err() );
	let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
	assert!( sessions.is_empty() );
	if let Err( error ) = fixture.sql( "DELETE FROM messages WHERE session_id = 'invalid'; UPDATE sessions SET id = 'fixed' WHERE id = 'invalid';" ) { return Err( error ); }
	let report = match store.import_legacy( fixture.source(), "D:/fallback", false ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( report.imported_sessions, 2 );
	assert_eq!( report.skipped_sessions, 0 );
	Ok( () )
}

#[ tokio::test ]
async fn legacy_unknown_schema_orphan_results_and_oversized_values_fail_closed() -> Result< (), AgentError > {
	let fixture = match ImportFixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( fixture.target() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	if let Err( error ) = fixture.sql( "UPDATE schema_version SET version = 32;" ) { return Err( error ); }
	assert!( store.import_legacy( fixture.source(), "D:/fallback", false ).await.is_err() );
	if let Err( error ) = fixture.sql( "UPDATE schema_version SET version = 31; INSERT INTO sessions(id, source, started_at) VALUES ('id', 'cli', 0); INSERT INTO messages(session_id, role, content, tool_call_id, timestamp) VALUES ('id', 'tool', 'orphan', 'no-call', 0);" ) { return Err( error ); }
	assert!( store.import_legacy( fixture.source(), "D:/fallback", false ).await.is_err() );
	if let Err( error ) = fixture.sql( "UPDATE messages SET role = 'user', session_id = 'missing';" ) { return Err( error ); }
	assert!( store.import_legacy( fixture.source(), "D:/fallback", false ).await.is_err() );
	let connection = match Connection::open( fixture.source() ) { Ok( connection ) => connection, Err( error ) => return Err( crate::db::failure( error ) ) };
	if let Err( error ) = connection.execute( "UPDATE messages SET session_id = 'id', content = ?1", [ "x".repeat( 4 * 1024 * 1024 + 1 ) ] ) { return Err( crate::db::failure( error ) ); }
	drop( connection );
	assert!( matches!( store.import_legacy( fixture.source(), "D:/fallback", false ).await, Err( AgentError::LimitExceeded( _ ) ) ) );
	let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
	assert!( sessions.is_empty() );
	let unrecognized = fixture.directory.join( "unrecognized.db" );
	let connection = match Connection::open( &unrecognized ) { Ok( connection ) => connection, Err( error ) => return Err( crate::db::failure( error ) ) };
	if let Err( error ) = connection.execute_batch( "CREATE TABLE unrelated(id INTEGER);" ) { return Err( crate::db::failure( error ) ); }
	drop( connection );
	assert!( matches!( store.import_legacy( &unrecognized, "D:/fallback", false ).await, Err( AgentError::InvalidInput( _ ) ) ) );
	Ok( () )
}

#[ tokio::test ]
async fn legacy_multimodal_text_projection_retains_original_parts_without_attaching_remote_data() -> Result< (), AgentError > {
	let fixture = match ImportFixture::new() { Ok( fixture ) => fixture, Err( error ) => return Err( error ) };
	if let Err( error ) = fixture.sql( "INSERT INTO sessions(id, source, started_at) VALUES ('id', 'cli', 0);" ) { return Err( error ); }
	let connection = match Connection::open( fixture.source() ) { Ok( connection ) => connection, Err( error ) => return Err( crate::db::failure( error ) ) };
	let parts = json!( [ { "type": "text", "text": "图片说明" }, { "type": "image_url", "image_url": { "url": "https://example.invalid/private.png" } } ] );
	let content = format!( "\0json:{parts}" );
	if let Err( error ) = connection.execute( "INSERT INTO messages(session_id, role, content, timestamp) VALUES ('id', 'user', ?1, 1)", params![ content ] ) { return Err( crate::db::failure( error ) ); }
	drop( connection );
	let store = match SqliteStore::open( fixture.target() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let report = match store.import_legacy( fixture.source(), "D:/fallback", false ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	let id = report.mappings[ 0 ].session_id;
	let messages = match store.load_messages( id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	assert_eq!( messages, vec![ Message::User { content: "图片说明".into() } ] );
	let archive: Value = match store.legacy_archive( id ).await { Ok( Some( archive ) ) => archive, Ok( None ) => return Err( AgentError::Storage( "缺少归档".into() ) ), Err( error ) => return Err( error ) };
	assert_eq!( archive[ "messages" ][ 0 ][ "content" ], content );
	Ok( () )
}
