//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/snapshots.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:28:35 Mon

use std::{ fs::{ File, OpenOptions }, io::Read, path::{ Path, PathBuf } };
use hermes_core::AgentError;
use rusqlite::{ Connection, OpenFlags };
use serde_json::{ Value, json };
use sha2::{ Digest, Sha256 };
use crate::{ SqliteStore, db };

const LIMIT: u64 = 1024 * 1024 * 1024;

fn failure( error: std::io::Error ) -> AgentError { AgentError::Io( error.to_string() ) }
fn ordinary( path: &Path ) -> Result< (), AgentError > {
	let metadata = match std::fs::symlink_metadata( path ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) };
	if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > LIMIT { return Err( AgentError::InvalidInput( "状态快照必须是最多1GiB的普通数据库文件".into() ) ); }
	#[ cfg( windows ) ] { use std::os::windows::fs::MetadataExt; if metadata.file_attributes() & 0x400 != 0 { return Err( AgentError::InvalidInput( "状态快照不能是重解析点".into() ) ); } }
	Ok( () )
}
fn inspect( path: &Path ) -> Result< Value, AgentError > {
	if let Err( error ) = ordinary( path ) { return Err( error ); }
	let connection = match Connection::open_with_flags( path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	if let Err( error ) = connection.busy_timeout( std::time::Duration::from_secs( 2 ) ) { return Err( db::failure( error ) ); }
	if let Err( error ) = connection.pragma_update( None, "trusted_schema", false ) { return Err( db::failure( error ) ); }
	let application: i32 = match connection.pragma_query_value( None, "application_id", |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let schema: i32 = match connection.pragma_query_value( None, "user_version", |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	if application != db::APPLICATION_ID || !( 1..=db::SCHEMA_VERSION ).contains( &schema ) { return Err( AgentError::InvalidInput( "不是支持版本的Hermes Rust状态快照".into() ) ); }
	let external: bool = match connection.query_row( "SELECT EXISTS(SELECT 1 FROM messages WHERE json_type(body,'$._objects_v1') IS NOT NULL)", [], |row| row.get( 0 ) ) { Ok( found ) => found, Err( error ) => return Err( db::failure( error ) ) };
	if external { return Err( AgentError::InvalidInput( "此数据库仍引用档案附件，请先在原档案创建完整快照".into() ) ); }
	let check: String = match connection.query_row( "PRAGMA quick_check", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; if check != "ok" { return Err( AgentError::Storage( "状态快照完整性检查失败".into() ) ); }
	let broken: i64 = match connection.query_row( "SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; if broken != 0 { return Err( AgentError::Storage( "状态快照包含断裂的记录关系".into() ) ); }
	// ND-Astralan：从已检查的快照读取计数，恢复时不打开或修改正在使用的数据库。
	let counts = match connection.query_row(
		"SELECT (SELECT count(*) FROM sessions), (SELECT count(*) FROM messages), (SELECT count(*) FROM facts)",
		[], |row| Ok( ( row.get::< _, i64 >( 0 ), row.get::< _, i64 >( 1 ), row.get::< _, i64 >( 2 ) ) )
	) {
		Ok( ( Ok( sessions ), Ok( messages ), Ok( facts ) ) ) => json!( { "sessions": sessions, "messages": messages, "facts": facts } ),
		_ => return Err( AgentError::Storage( "无法核对快照中的会话、消息和事实".into() ) ),
	};
	drop( connection );
	let mut file = match File::open( path ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; let mut hash = Sha256::new(); let mut bytes = 0_u64; let mut buffer = [ 0_u8; 64 * 1024 ];
	loop { let count = match file.read( &mut buffer ) { Ok( 0 ) => break, Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; bytes += count as u64; if bytes > LIMIT { return Err( AgentError::LimitExceeded( "状态快照超过1GiB".into() ) ); } hash.update( &buffer[ ..count ] ); }
	Ok( json!( { "format": "hermes-rust-state-snapshot-v1", "schema": schema, "counts": counts, "bytes": bytes, "sha256": format!( "{:x}", hash.finalize() ), "scope": "SQLite中的会话（含附件）、事实、反馈、资源账目与队列；不含配置、凭据文件、工作区或文件型记忆候选" } ) )
}
fn temporary( output: &Path ) -> Result< PathBuf, AgentError > {
	if output.exists() { return Err( AgentError::InvalidInput( "目标文件已存在，不覆盖".into() ) ); }
	let absolute = match std::path::absolute( output ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; let parent = match absolute.parent() { Some( value ) => value, None => return Err( AgentError::InvalidInput( "目标目录无效".into() ) ) };
	match std::fs::canonicalize( parent ) { Ok( parent ) if parent.is_dir() => Ok( parent.join( format!( ".state-{}.tmp", uuid::Uuid::new_v4() ) ) ), Ok( _ ) => Err( AgentError::InvalidInput( "目标目录无效".into() ) ), Err( error ) => Err( failure( error ) ) }
}
// 快照必须离开原档案也能恢复。只在临时副本中逐条还原附件，避免整库同时进入内存。
fn embed_objects( original: &Connection, path: &Path, page_size: u32 ) -> Result< (), AgentError > {
	let mut copy = match Connection::open( path ) { Ok( db ) => db, Err( error ) => return Err( db::failure( error ) ) };
	let limit = LIMIT / u64::from( page_size.max( 1 ) );
	if let Err( error ) = copy.execute_batch( &format!( "PRAGMA journal_mode=DELETE; PRAGMA max_page_count={limit};" ) ) { return Err( db::failure( error ) ); }
	let tx = match copy.transaction() { Ok( tx ) => tx, Err( error ) => return Err( db::failure( error ) ) };
	let mut last = 0_i64;
	let sql = "SELECT sequence,body FROM messages WHERE sequence > ?1 AND json_type(body,'$._objects_v1') IS NOT NULL ORDER BY sequence LIMIT 1";
	loop {
		let body = match tx.query_row( sql, [ last ], |row| Ok( ( row.get::< _, i64 >( 0 ), row.get::< _, String >( 1 ) ) ) ) {
			Ok( ( Ok( seq ), Ok( body ) ) ) => { last = seq; body },
			Err( rusqlite::Error::QueryReturnedNoRows ) => break,
			_ => return Err( AgentError::Storage( "无法读取快照中的附件引用".into() ) ),
		};
		let message = match crate::objects::decode( original, &body ) { Ok( message ) => message, Err( error ) => return Err( error ) };
		let inline = match serde_json::to_string( &message ) { Ok( raw ) => raw, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
		if let Err( error ) = tx.execute( "UPDATE messages SET body=?1 WHERE sequence=?2", rusqlite::params![ inline, last ] ) { return Err( db::failure( error ) ); }
	}
	tx.commit().map_err( db::failure )
}

fn publish( staged: &Path, output: &Path ) -> Result< Value, AgentError > {
	let mut result = match inspect( staged ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let file = match OpenOptions::new().write( true ).open( staged ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; if let Err( error ) = file.sync_all() { return Err( failure( error ) ); } drop( file );
	if let Err( error ) = std::fs::hard_link( staged, output ) { return Err( failure( error ) ); } result[ "path" ] = json!( output ); Ok( result )
}

impl SqliteStore {
	pub async fn create_snapshot( &self, output: &Path ) -> Result< Value, AgentError > {
		let output = output.to_owned(); self.run( move |connection| {
			let pages: u32 = match connection.pragma_query_value( None, "page_count", |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let page_size: u32 = match connection.pragma_query_value( None, "page_size", |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if u64::from( pages ).saturating_mul( u64::from( page_size ) ) > LIMIT { return Err( AgentError::LimitExceeded( "状态库超过1GiB，未开始快照".into() ) ); }
			let temporary = match temporary( &output ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let reserved = match OpenOptions::new().create_new( true ).write( true ).open( &temporary ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; drop( reserved );
			let result = match connection.execute( "VACUUM INTO ?1", [ temporary.to_string_lossy().as_ref() ] ) { Ok( _ ) => embed_objects( connection, &temporary, page_size ).and_then( |()| publish( &temporary, &output ) ), Err( error ) => Err( db::failure( error ) ) };
			let _ = std::fs::remove_file( &temporary ); result
		} ).await
	}
	pub fn inspect_snapshot( source: &Path ) -> Result< Value, AgentError > { inspect( source ) }
	pub fn restore_snapshot( source: &Path, output: &Path ) -> Result< Value, AgentError > {
		if let Err( error ) = ordinary( source ) { return Err( error ); }
		let temporary = match temporary( output ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut source = match File::open( source ) { Ok( value ) => value.take( LIMIT + 1 ), Err( error ) => return Err( failure( error ) ) }; let mut destination = match OpenOptions::new().create_new( true ).write( true ).open( &temporary ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) };
		let copied = std::io::copy( &mut source, &mut destination ); drop( destination );
		let result = match copied { Ok( bytes ) if bytes <= LIMIT => publish( &temporary, output ), Ok( _ ) => Err( AgentError::LimitExceeded( "状态快照超过1GiB".into() ) ), Err( error ) => Err( failure( error ) ) }; let _ = std::fs::remove_file( &temporary ); result
	}
}
