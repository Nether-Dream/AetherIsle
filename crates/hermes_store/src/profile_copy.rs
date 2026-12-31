//! ::  Project Path  ->  AetherIsle :: crates/hermes_store/src/profile_copy.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-31
//! 只操作尚未发布的副本。先核对库标识，再升级副本，最后逐条验证消息与外置对象。
use crate::{ SqliteStore, db, objects };
use hermes_core::AgentError;
use rusqlite::{ Connection, OpenFlags };
use std::path::Path;

impl SqliteStore {
	pub fn prepare_profile_copy( database: &Path, source: &Path ) -> Result< ( i64, usize ), AgentError > {
		// 拒绝把空文件当成首次启动的空档案，也不在来源目录生成 WAL 或锁。
		let copy = match Connection::open_with_flags( database, OpenFlags::SQLITE_OPEN_READ_ONLY ) {
			Ok( conn ) => conn, Err( error ) => return Err( db::failure( error ) ),
		};
		let app = copy.pragma_query_value( None, "application_id", |row| row.get::< _, i32 >( 0 ) );
		let schema = copy.pragma_query_value( None, "user_version", |row| row.get::< _, i32 >( 0 ) );
		if !matches!( app, Ok( db::APPLICATION_ID ) ) || !matches!( schema, Ok( version ) if ( 1..=db::SCHEMA_VERSION ).contains( &version ) ) {
			return Err( AgentError::InvalidInput( "无法识别旧档案数据库或版本过新，未导入".into() ) );
		}
		drop( copy );
		let ( connection, _lock ) = match db::open( database ) { Ok( pair ) => pair, Err( error ) => return Err( error ) };
		if let Err( error ) = connection.pragma_update( None, "trusted_schema", false ) { return Err( db::failure( error ) ); }
		let healthy = connection.query_row( "PRAGMA integrity_check", [], |row| row.get::< _, String >( 0 ) );
		let foreign = connection.query_row( "SELECT count(*) FROM pragma_foreign_key_check", [], |row| row.get::< _, i64 >( 0 ) );
		if !matches!( healthy, Ok( result ) if result == "ok" ) || !matches!( foreign, Ok( 0 ) ) {
			return Err( AgentError::Storage( "旧档案完整性或外键检查失败，未导入".into() ) );
		}
		let sessions = match connection.query_row( "SELECT count(*) FROM sessions", [], |row| row.get( 0 ) ) {
			Ok( count ) => count, Err( error ) => return Err( db::failure( error ) ),
		};
		let mut statement = match connection.prepare( "SELECT body FROM messages ORDER BY sequence" ) {
			Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ),
		};
		let rows = match statement.query_map( [], |row| row.get::< _, String >( 0 ) ) {
			Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ),
		};
		let mut count = 0;
		for row in rows {
			let body = match row { Ok( body ) => body, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = objects::decode_from( &connection, &body, Some( source ) ) { return Err( error ); }
			count += 1;
		}
		Ok( ( sessions, count ) )
	}
}
