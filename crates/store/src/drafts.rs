//! ::  Project Path  ->  AetherIsle :: crates/store/src/drafts.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-27

use crate::{ SqliteStore, db, sessions };
use aetherisle_core::{ AgentError, InputAttachment, SessionId };
use rusqlite::{ Connection, Transaction, params };
use serde::Serialize;
use uuid::Uuid;

// 只在第一次写草稿时建表。正文和附件分开，打字时不重写大文件。
// new 代表尚未创建会话的输入框。它不占会话列表，也不会参与上下文、搜索或导出。
pub(crate) const SCHEMA: &str = "
	CREATE TABLE IF NOT EXISTS drafts_v1 (
		slot TEXT PRIMARY KEY NOT NULL, revision TEXT NOT NULL, body TEXT NOT NULL
	);
	CREATE TABLE IF NOT EXISTS draft_files_v1 (
		slot TEXT PRIMARY KEY NOT NULL REFERENCES drafts_v1(slot) ON UPDATE CASCADE ON DELETE CASCADE,
		files TEXT NOT NULL
	);";

#[ derive( Default, Serialize ) ]
pub struct Draft {
	pub revision: Option< Uuid >,
	pub text: String,
	pub attachments: Vec< InputAttachment >,
}

fn slot( connection: &Connection, session: Option< SessionId > ) -> Result< String, AgentError > {
	let Some( id ) = session else { return Ok( "new".into() ); };
	match sessions::require_session( connection, id ) {
		Ok( () ) => Ok( id.to_string() ),
		Err( error ) => Err( error ),
	}
}

pub fn draft_conflict() -> AgentError {
	AgentError::Busy( "草稿已在其他窗口更改或发送，本窗口没有覆盖它。".into() )
}

// 与新建会话、写入首条消息或入队共用调用方的事务。失败会一起回滚。
pub(crate) fn transfer( tx: &Transaction< '_ >, session: SessionId, revision: Uuid, from_new: bool ) -> Result< (), AgentError > {
	let sql = if from_new {
		"UPDATE drafts_v1 SET slot=?1 WHERE slot='new' AND revision=?2"
	} else {
		"DELETE FROM drafts_v1 WHERE slot=?1 AND revision=?2"
	};
	match tx.execute( sql, params![ session.to_string(), revision.to_string() ] ) {
		Ok( 1 ) => Ok( () ),
		Ok( _ ) => Err( draft_conflict() ),
		Err( error ) => Err( db::failure( error ) ),
	}
}

impl SqliteStore {
	pub async fn draft_keys( &self ) -> Result< Vec< String >, AgentError > {
		self.run( |connection| {
			match connection.table_exists( None, "drafts_v1" ) {
				Ok( false ) => return Ok( Vec::new() ),
				Ok( true ) => {},
				Err( error ) => return Err( db::failure( error ) ),
			}
			let mut query = match connection.prepare( "SELECT slot FROM drafts_v1" ) {
				Ok( query ) => query, Err( error ) => return Err( db::failure( error ) ),
			};
			let rows = match query.query_map( [], |row| row.get( 0 ) ) {
				Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ),
			};
			match rows.collect() { Ok( keys ) => Ok( keys ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn load_draft( &self, session: Option< SessionId > ) -> Result< Draft, AgentError > {
		self.run( move |connection| {
			let key = match slot( connection, session ) { Ok( key ) => key, Err( error ) => return Err( error ) };
			match connection.table_exists( None, "drafts_v1" ) {
				Ok( false ) => return Ok( Draft::default() ),
				Ok( true ) => {},
				Err( error ) => return Err( db::failure( error ) ),
			}
			let sql = "SELECT revision, body, files FROM drafts_v1 LEFT JOIN draft_files_v1 USING(slot) WHERE slot=?1";
			let ( revision, text, files ): ( String, String, Option< String > ) = match connection.query_row( sql, [ key ], |row| {
				let revision = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let text = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				match row.get( 2 ) { Ok( files ) => Ok( ( revision, text, files ) ), Err( error ) => Err( error ) }
			} ) {
				Ok( record ) => record,
				Err( rusqlite::Error::QueryReturnedNoRows ) => return Ok( Draft::default() ),
				Err( error ) => return Err( db::failure( error ) ),
			};
			let Ok( revision ) = Uuid::parse_str( &revision ) else { return Err( AgentError::Storage( "无法读取草稿版本".into() ) ); };
			let attachments = match files {
				None => Vec::new(),
				Some( files ) => match serde_json::from_str( &files ) {
					Ok( files ) => files,
					Err( _ ) => return Err( AgentError::Storage( "无法读取草稿附件，已保留原记录".into() ) ),
				},
			};
			Ok( Draft { revision: Some( revision ), text, attachments } )
		} ).await
	}

	// revision 是读到的版本。None 只允许新建，防止另一个窗口把旧内容写回。
	// attachments 缺省时沿用上一次的文件，空数组才表示用户移除了全部附件。
	pub async fn save_draft( &self, session: Option< SessionId >, revision: Option< Uuid >, text: String, attachments: Option< Vec< InputAttachment > > ) -> Result< Option< Uuid >, AgentError > {
		if text.len() > 1024 * 1024 { return Err( AgentError::LimitExceeded( "草稿正文最多 1 MiB".into() ) ); }
		if let Some( files ) = &attachments && let Err( error ) = InputAttachment::check_size( files ) { return Err( error ); }
		self.run( move |connection| {
			let tx = match connection.transaction() { Ok( tx ) => tx, Err( error ) => return Err( db::failure( error ) ) };
			let key = match slot( &tx, session ) { Ok( key ) => key, Err( error ) => return Err( error ) };
			if let Err( error ) = tx.execute_batch( SCHEMA ) { return Err( db::failure( error ) ); }
			let next = Uuid::new_v4();
			let changed = match revision {
				Some( old ) => tx.execute( "UPDATE drafts_v1 SET body=?2,revision=?3 WHERE slot=?1 AND revision=?4", params![ key, text, next.to_string(), old.to_string() ] ),
				None => tx.execute( "INSERT INTO drafts_v1(slot,body,revision) VALUES(?1,?2,?3) ON CONFLICT(slot) DO NOTHING", params![ key, text, next.to_string() ] ),
			};
			match changed {
				Ok( 1 ) => {},
				Ok( _ ) => return Err( draft_conflict() ),
				Err( error ) => return Err( db::failure( error ) ),
			}
			if let Some( files ) = attachments {
				if files.is_empty() {
					if let Err( error ) = tx.execute( "DELETE FROM draft_files_v1 WHERE slot=?1", [ &key ] ) { return Err( db::failure( error ) ); }
				} else {
					let files = match serde_json::to_string( &files ) { Ok( data ) => data, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
					let sql = "INSERT INTO draft_files_v1(slot,files) VALUES(?1,?2) ON CONFLICT(slot) DO UPDATE SET files=excluded.files";
					if let Err( error ) = tx.execute( sql, params![ key, files ] ) { return Err( db::failure( error ) ); }
				}
			}
			let mut saved = Some( next );
			if text.is_empty() {
				match tx.execute( "DELETE FROM drafts_v1 WHERE slot=?1 AND NOT EXISTS(SELECT 1 FROM draft_files_v1 WHERE slot=?1)", [ key ] ) {
					Ok( 1 ) => saved = None,
					Ok( _ ) => {},
					Err( error ) => return Err( db::failure( error ) ),
				}
			}
			match tx.commit() { Ok( () ) => Ok( saved ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}
}
