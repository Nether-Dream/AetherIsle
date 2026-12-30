//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/db.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:55:00 Sun

use std::fs::{ File, OpenOptions };
use std::path::{ Path, PathBuf };
use std::time::{ Duration, SystemTime, UNIX_EPOCH };
use fs2::FileExt;
use hermes_core::AgentError;
use rusqlite::{ Connection, TransactionBehavior };

pub(crate) const APPLICATION_ID: i32 = 0x48525354;
pub(crate) const SCHEMA_VERSION: i32 = 7;

pub(crate) fn failure( error: rusqlite::Error ) -> AgentError { AgentError::Storage( error.to_string() ) }

pub(crate) fn now() -> Result< i64, AgentError > {
	let elapsed = match SystemTime::now().duration_since( UNIX_EPOCH ) {
		Ok( elapsed ) => elapsed,
		Err( error ) => return Err( AgentError::Storage( format!( "系统时钟早于 Unix 纪元：{error}" ) ) ),
	};
	match i64::try_from( elapsed.as_millis() ) {
		Ok( timestamp ) => Ok( timestamp ),
		Err( error ) => Err( AgentError::Storage( format!( "时间戳超出范围：{error}" ) ) ),
	}
}

fn absolute_path( path: &Path ) -> Result< PathBuf, AgentError > {
	if( path.as_os_str().is_empty() ) { return Err( AgentError::InvalidInput( "数据库路径不能为空".into() ) ); }
	let path = if( path.is_absolute() ) { path.to_path_buf() } else {
		let current = match std::env::current_dir() {
			Ok( current ) => current,
			Err( error ) => return Err( AgentError::Io( error.to_string() ) ),
		};
		current.join( path )
	};
	if( path.exists() ) {
		return match std::fs::canonicalize( path ) {
			Ok( path ) => Ok( path ),
			Err( error ) => Err( AgentError::Io( error.to_string() ) ),
		};
	}
	let parent = match path.parent() {
		Some( parent ) => parent,
		None => return Err( AgentError::InvalidInput( "数据库路径缺少父目录".into() ) ),
	};
	if let Err( error ) = std::fs::create_dir_all( parent ) { return Err( AgentError::Io( error.to_string() ) ); }
	let parent = match std::fs::canonicalize( parent ) {
		Ok( parent ) => parent,
		Err( error ) => return Err( AgentError::Io( error.to_string() ) ),
	};
	match path.file_name() {
		Some( name ) => Ok( parent.join( name ) ),
		None => Err( AgentError::InvalidInput( "数据库路径缺少文件名".into() ) ),
	}
}

pub(crate) fn open( path: &Path ) -> Result< ( Connection, File ), AgentError > {
	let path = match absolute_path( path ) {
		Ok( path ) => path,
		Err( error ) => return Err( error ),
	};
	let mut lock_path = path.as_os_str().to_os_string();
	lock_path.push( ".lock" );
	let lock = match OpenOptions::new().create( true ).truncate( false ).read( true ).write( true ).open( lock_path ) {
		Ok( lock ) => lock,
		Err( error ) => return Err( AgentError::Io( format!( "无法打开数据库占用锁：{error}" ) ) ),
	};
	if let Err( error ) = FileExt::try_lock_exclusive( &lock ) {
		let native_contention = match ( error.raw_os_error(), fs2::lock_contended_error().raw_os_error() ) {
			( Some( actual ), Some( expected ) ) => actual == expected,
			_ => false,
		};
		return if( error.kind() == std::io::ErrorKind::WouldBlock || native_contention ) {
			Err( AgentError::Busy( format!( "数据库已被另一个进程使用：{}", path.display() ) ) )
		} else { Err( AgentError::Io( format!( "无法取得数据库占用锁：{error}" ) ) ) };
	}
	let mut connection = match Connection::open( &path ) {
		Ok( connection ) => connection,
		Err( error ) => return Err( failure( error ) ),
	};
	if let Err( error ) = connection.busy_timeout( Duration::from_secs( 5 ) ) { return Err( failure( error ) ); }
	let application_id: i32 = match connection.pragma_query_value( None, "application_id", |row| row.get( 0 ) ) {
		Ok( value ) => value,
		Err( error ) => return Err( failure( error ) ),
	};
	let schema_version: i32 = match connection.pragma_query_value( None, "user_version", |row| row.get( 0 ) ) {
		Ok( value ) => value,
		Err( error ) => return Err( failure( error ) ),
	};
	match ( application_id, schema_version ) {
		( APPLICATION_ID, SCHEMA_VERSION ) => (),
		( APPLICATION_ID, 1..=6 ) => {
			let mut backup = path.as_os_str().to_os_string();
			backup.push( format!( ".pre-v{SCHEMA_VERSION}-{}.bak", uuid::Uuid::new_v4() ) );
			let backup = PathBuf::from( backup );
			if let Err( error ) = connection.execute( "VACUUM INTO ?1", [ backup.to_string_lossy().as_ref() ] ) { return Err( AgentError::Storage( format!( "升级前备份失败：{error}" ) ) ); }
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( failure( error ) ) };
			if schema_version == 1 && let Err( error ) = additional_schema( &transaction ) { return Err( error ); }
			if schema_version < 3 && let Err( error ) = extension_schema( &transaction ) { return Err( error ); }
			if schema_version < 4 && let Err( error ) = round_three_schema( &transaction ) { return Err( error ); }
			if schema_version < 5 && let Err( error ) = round_four_schema( &transaction ) { return Err( error ); }
			// v7 兼容旧的内联附件，打开档案时不批量改写历史。
			if schema_version < 6 && let Err( error ) = transaction.execute_batch( crate::session_model::SCHEMA ) { return Err( failure( error ) ); }
			if let Err( error ) = transaction.pragma_update( None, "user_version", SCHEMA_VERSION ) { return Err( failure( error ) ); }
			if let Err( error ) = transaction.commit() { return Err( failure( error ) ); }
		},
		( 0, 0 ) => {
			let objects: i64 = match connection.query_row( "SELECT COUNT(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'", [], |row| row.get( 0 ) ) {
				Ok( count ) => count,
				Err( error ) => return Err( failure( error ) ),
			};
			if( objects != 0 ) { return Err( AgentError::Storage( "此文件不是空库，拒绝写入未识别的旧数据库".into() ) ); }
			if let Err( error ) = initialize( &mut connection ) { return Err( error ); }
		}
		_ => return Err( AgentError::Storage( format!( "不支持的数据库标识或版本：application_id={application_id}, user_version={schema_version}" ) ) ),
	}
	if let Err( error ) = connection.execute_batch( "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;" ) { return Err( failure( error ) ); }
	let integrity: String = match connection.query_row( "PRAGMA quick_check", [], |row| row.get( 0 ) ) {
		Ok( value ) => value,
		Err( error ) => return Err( failure( error ) ),
	};
	if( integrity != "ok" ) { return Err( AgentError::Storage( format!( "数据库完整性检查失败：{integrity}" ) ) ); }
	Ok( ( connection, lock ) )
}

fn initialize( connection: &mut Connection ) -> Result< (), AgentError > {
	let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) {
		Ok( transaction ) => transaction,
		Err( error ) => return Err( failure( error ) ),
	};
	let schema = "
		CREATE TABLE sessions (
			id TEXT PRIMARY KEY NOT NULL,
			title TEXT NOT NULL,
			workspace TEXT NOT NULL,
			created_at INTEGER NOT NULL,
			updated_at INTEGER NOT NULL
		);
		CREATE TABLE turns (
			id TEXT PRIMARY KEY NOT NULL,
			session_id TEXT NOT NULL REFERENCES sessions(id),
			status TEXT NOT NULL CHECK(status IN ('running', 'completed', 'cancelled', 'failed', 'interrupted')),
			started_at INTEGER NOT NULL,
			finished_at INTEGER,
			UNIQUE(id, session_id)
		);
		CREATE UNIQUE INDEX one_running_turn ON turns(session_id) WHERE status = 'running';
		CREATE TABLE messages (
			sequence INTEGER PRIMARY KEY AUTOINCREMENT,
			session_id TEXT NOT NULL REFERENCES sessions(id),
			turn_id TEXT NOT NULL,
			body TEXT NOT NULL,
			FOREIGN KEY(turn_id, session_id) REFERENCES turns(id, session_id)
		);
		CREATE INDEX messages_session_order ON messages(session_id, sequence);
		CREATE INDEX messages_turn_order ON messages(turn_id, sequence);
		CREATE TABLE facts (
			id TEXT PRIMARY KEY NOT NULL,
			content TEXT NOT NULL
		);
		CREATE TABLE feedback (
			id TEXT PRIMARY KEY NOT NULL,
			detail TEXT NOT NULL,
			status TEXT NOT NULL CHECK(status IN ('open', 'fixed', 'verified')),
			occurrences INTEGER NOT NULL CHECK(occurrences > 0)
		);
	";
	if let Err( error ) = transaction.execute_batch( schema ) { return Err( failure( error ) ); }
	if let Err( error ) = additional_schema( &transaction ) { return Err( error ); }
	if let Err( error ) = extension_schema( &transaction ) { return Err( error ); }
	if let Err( error ) = round_three_schema( &transaction ) { return Err( error ); }
	if let Err( error ) = round_four_schema( &transaction ) { return Err( error ); }
	if let Err( error ) = transaction.execute_batch( crate::session_model::SCHEMA ) { return Err( failure( error ) ); }
	if let Err( error ) = transaction.pragma_update( None, "application_id", APPLICATION_ID ) { return Err( failure( error ) ); }
	if let Err( error ) = transaction.pragma_update( None, "user_version", SCHEMA_VERSION ) { return Err( failure( error ) ); }
	match transaction.commit() {
		Ok( () ) => Ok( () ),
		Err( error ) => Err( failure( error ) ),
	}
}

fn additional_schema( connection: &Connection ) -> Result< (), AgentError > {
	if let Err( error ) = connection.execute_batch( crate::legacy::LEGACY_SCHEMA ) { return Err( failure( error ) ); }
	match connection.execute_batch( "CREATE TABLE context_checkpoints(session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id), through_messages INTEGER NOT NULL CHECK(through_messages > 0), source_digest TEXT NOT NULL, summary TEXT NOT NULL);" ) {
		Ok( () ) => Ok( () ),
		Err( error ) => Err( failure( error ) ),
	}
}

fn extension_schema( connection: &Connection ) -> Result< (), AgentError > {
	if let Err( error ) = crate::feedback::upgrade_feedback( connection ) { return Err( error ); }
	match connection.execute_batch( crate::resources::RESOURCE_SCHEMA ) { Ok( () ) => Ok( () ), Err( error ) => Err( failure( error ) ) }
}

fn round_three_schema( connection: &Connection ) -> Result< (), AgentError > {
	if let Err( error ) = connection.execute_batch( crate::FACT_SEARCH_SCHEMA ) { return Err( failure( error ) ); }
	if let Err( error ) = connection.execute_batch( crate::AIWS_IMPORT_SCHEMA ) { return Err( failure( error ) ); }
	match connection.execute_batch( crate::management::MANAGEMENT_SCHEMA ) { Ok( () ) => Ok( () ), Err( error ) => Err( failure( error ) ) }
}

fn round_four_schema( connection: &Connection ) -> Result< (), AgentError > {
	if let Err( error ) = crate::initialize_fact_graph( connection ) { return Err( error ); }
	if let Err( error ) = connection.execute_batch( crate::session_ops::SESSION_OPS_SCHEMA ) { return Err( failure( error ) ); }
	match connection.execute_batch( crate::usage::USAGE_SCHEMA ) { Ok( () ) => Ok( () ), Err( error ) => Err( failure( error ) ) }
}

#[ cfg( test ) ]
mod migration_tests {
	use super::*;
	use crate::SqliteStore;
	use hermes_core::SessionStore;

	const REMOVE_V4: &str = "DROP TABLE model_usage; DROP TABLE session_links; DROP TABLE archived_sessions; DROP TRIGGER facts_rank_insert; DROP TRIGGER facts_rank_update; DROP TRIGGER facts_rank_delete; DROP TRIGGER facts_rank_metadata; DROP TABLE facts_rank_fts; DROP TABLE fact_metadata; DROP TABLE aiws_legacy_rows; DROP TABLE aiws_imports;";
	const REMOVE_V5: &str = "DROP TABLE fact_entity_links; DROP TABLE fact_entity_aliases; DROP TABLE fact_entities_graph; DROP TABLE fact_banks; DROP TABLE auxiliary_usage; DROP TABLE session_revisions; DROP TABLE session_queue; DROP TABLE session_todos;";
	const REMOVE_V3: &str = "DROP TABLE feedback_occurrences; DROP TABLE tool_observations; DROP TABLE tool_counts; DROP TABLE local_model_leases; DROP TABLE local_model_resources; DROP TABLE feedback; CREATE TABLE feedback(id TEXT PRIMARY KEY NOT NULL, detail TEXT NOT NULL, status TEXT NOT NULL CHECK(status IN ('open','fixed','verified')), occurrences INTEGER NOT NULL CHECK(occurrences > 0));";

	#[ tokio::test ]
	async fn version_three_upgrade_rebuilds_fact_index_without_losing_old_records() {
		let root = std::env::temp_dir().join( format!( "hermes-upgrade-three-{}", uuid::Uuid::new_v4() ) );
		if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
		let path = root.join( "state.db" );
		let store = match SqliteStore::open( &path ) { Ok( store ) => store, Err( error ) => panic!( "{error}" ) };
		if let Err( error ) = store.fact_put( "fixture", "保留的中文事实" ).await { panic!( "{error}" ); }
		drop( store );
		let connection = match Connection::open( &path ) { Ok( connection ) => connection, Err( error ) => panic!( "{error}" ) };
		if let Err( error ) = connection.execute_batch( REMOVE_V5 ) { panic!( "{error}" ); }
		if let Err( error ) = connection.execute_batch( REMOVE_V4 ) { panic!( "{error}" ); }
		if let Err( error ) = connection.execute_batch( "PRAGMA user_version=3;" ) { panic!( "{error}" ); }
		drop( connection );
		let store = match SqliteStore::open( &path ) { Ok( store ) => store, Err( error ) => panic!( "{error}" ) };
		let records = match store.fact_search_ranked( crate::FactQuery { query: "中文".into(), category: None, min_trust: 0.0, limit: 10, mode: crate::FactSearchMode::Lexical, half_life_days: None } ).await { Ok( records ) => records, Err( error ) => panic!( "{error}" ) };
		assert_eq!( records.len(), 1 );
		assert_eq!( records[ 0 ].fact.id, "fixture" );
		drop( store );
		if root.parent() == Some( std::env::temp_dir().as_path() ) && let Err( error ) = std::fs::remove_dir_all( &root ) { panic!( "{error}" ); }
	}

	#[ tokio::test ]
	async fn version_one_upgrade_keeps_sessions_and_creates_readable_backup() {
		let root = std::env::temp_dir().join( format!( "hermes-upgrade-{}", uuid::Uuid::new_v4() ) );
		if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
		let path = root.join( "state.db" );
		let store = match SqliteStore::open( &path ) { Ok( store ) => store, Err( error ) => panic!( "{error}" ) };
		let session = match store.create_session( "fixture", "原有会话" ).await { Ok( session ) => session, Err( error ) => panic!( "{error}" ) };
		drop( store );
		let connection = match Connection::open( &path ) { Ok( connection ) => connection, Err( error ) => panic!( "{error}" ) };
		if let Err( error ) = connection.execute_batch( REMOVE_V5 ) { panic!( "{error}" ); }
		if let Err( error ) = connection.execute_batch( REMOVE_V4 ) { panic!( "{error}" ); }
		if let Err( error ) = connection.execute_batch( REMOVE_V3 ) { panic!( "{error}" ); }
		if let Err( error ) = connection.execute_batch( "DROP TABLE legacy_imports; DROP TABLE context_checkpoints; PRAGMA user_version = 1;" ) { panic!( "{error}" ); }
		drop( connection );
		let upgraded = match SqliteStore::open( &path ) { Ok( store ) => store, Err( error ) => panic!( "{error}" ) };
		let sessions = match upgraded.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => panic!( "{error}" ) };
		assert_eq!( sessions.len(), 1 );
		assert_eq!( sessions[ 0 ].id, session.id );
		drop( upgraded );
		let entries = match std::fs::read_dir( &root ) { Ok( entries ) => entries, Err( error ) => panic!( "{error}" ) };
		let mut backups = Vec::new();
		for entry in entries {
			let entry = match entry { Ok( entry ) => entry, Err( error ) => panic!( "{error}" ) };
			if entry.path().extension().is_some_and( |extension| extension == "bak" ) { backups.push( entry.path() ); }
		}
		assert_eq!( backups.len(), 1 );
		let backup = match Connection::open_with_flags( &backups[ 0 ], rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY ) { Ok( backup ) => backup, Err( error ) => panic!( "{error}" ) };
		let version: i32 = match backup.pragma_query_value( None, "user_version", |row| row.get( 0 ) ) { Ok( version ) => version, Err( error ) => panic!( "{error}" ) };
		let title: String = match backup.query_row( "SELECT title FROM sessions", [], |row| row.get( 0 ) ) { Ok( title ) => title, Err( error ) => panic!( "{error}" ) };
		assert_eq!( version, 1 );
		assert_eq!( title, "原有会话" );
		drop( backup );
		if let Err( error ) = std::fs::remove_dir_all( &root ) { panic!( "{error}" ); }
	}

	#[ test ]
	fn failed_upgrade_rolls_back_version_and_new_tables() {
		let root = std::env::temp_dir().join( format!( "hermes-upgrade-failure-{}", uuid::Uuid::new_v4() ) );
		if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
		let path = root.join( "state.db" );
		let store = match SqliteStore::open( &path ) { Ok( store ) => store, Err( error ) => panic!( "{error}" ) };
		drop( store );
		let connection = match Connection::open( &path ) { Ok( connection ) => connection, Err( error ) => panic!( "{error}" ) };
		if let Err( error ) = connection.execute_batch( REMOVE_V5 ) { panic!( "{error}" ); }
		if let Err( error ) = connection.execute_batch( REMOVE_V4 ) { panic!( "{error}" ); }
		if let Err( error ) = connection.execute_batch( REMOVE_V3 ) { panic!( "{error}" ); }
		if let Err( error ) = connection.execute_batch( "DROP TABLE legacy_imports; PRAGMA user_version = 1;" ) { panic!( "{error}" ); }
		drop( connection );
		assert!( SqliteStore::open( &path ).is_err() );
		let connection = match Connection::open( &path ) { Ok( connection ) => connection, Err( error ) => panic!( "{error}" ) };
		let version: i32 = match connection.pragma_query_value( None, "user_version", |row| row.get( 0 ) ) { Ok( version ) => version, Err( error ) => panic!( "{error}" ) };
		let count: i64 = match connection.query_row( "SELECT COUNT(*) FROM sqlite_master WHERE name = 'legacy_imports'", [], |row| row.get( 0 ) ) { Ok( count ) => count, Err( error ) => panic!( "{error}" ) };
		assert_eq!( version, 1 );
		assert_eq!( count, 0 );
		drop( connection );
		if let Err( error ) = std::fs::remove_dir_all( &root ) { panic!( "{error}" ); }
	}
}
