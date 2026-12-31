//! ::  Project Path  ->  AetherIsle :: crates/store/src/work.rs :: main
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2027-01-01

use crate::{ SqliteStore, db, drafts, sessions };
use aetherisle_core::{ AgentError, SessionId };
use rusqlite::{ OptionalExtension, params };
use serde::{ Deserialize, Serialize };
use sha2::{ Digest, Sha256 };
use uuid::Uuid;

// 任务与会话共用一个 ID。关联表只保存来路和投递凭据，不复制聊天历史或另建执行队列。
const SCHEMA: &str = "
	CREATE TABLE IF NOT EXISTS work_v1 (
		session_id TEXT PRIMARY KEY REFERENCES sessions(id),
		origin TEXT REFERENCES sessions(id),
		channel TEXT NOT NULL,
		request_id TEXT UNIQUE NOT NULL,
		fingerprint TEXT NOT NULL
	);";

#[ derive( Deserialize, Serialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct WorkRequest {
	pub request_id: Uuid,
	pub origin: Option< SessionId >,
	pub channel: String,
	pub title: String,
	pub text: String,
}

#[ derive( Serialize ) ]
pub struct WorkItem {
	pub id: String,
	pub origin: Option< String >,
	pub channel: String,
	pub status: String,
	pub updated: i64,
	pub archived: bool,
}

impl SqliteStore {
	// 来自本机授权适配器的任务也只写入可见草稿，不能通过入参指定工具、模型或执行指令。
	pub async fn publish_work( &self, workspace: &str, request: WorkRequest ) -> Result< SessionId, AgentError > {
		if request.channel.is_empty() || request.channel.len() > 48
			|| !request.channel.bytes().all( |b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!( b, b'_' | b'-' ) )
			|| ( request.origin.is_some() && request.channel != "chat" )
			|| request.request_id.is_nil() || workspace.trim().is_empty()
			|| request.title.trim().is_empty() || request.title.chars().count() > 120
			|| request.text.trim().is_empty() || request.text.len() > 65536 {
			return Err( AgentError::InvalidInput( "请检查任务来源、标题（最多 120 字）和内容（最多 64 KiB）".into() ) );
		}
		let workspace = workspace.to_owned();
		let hash = match serde_json::to_vec( &request ) {
			Ok( bytes ) => format!( "{:x}", Sha256::digest( bytes ) ),
			Err( _ ) => return Err( AgentError::InvalidInput( "无法读取任务".into() ) ),
		};
		self.run( move |connection| {
			let tx = match connection.transaction() { Ok( tx ) => tx, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = tx.execute_batch( SCHEMA ) { return Err( db::failure( error ) ); }
			let key = request.request_id.to_string();
			// 重发只回执原任务。尤其不能把已经改写或发出的草稿覆盖回最初的内容。
			match tx.query_row( "SELECT session_id,fingerprint FROM work_v1 WHERE request_id=?1", [ &key ],
				|row| Ok( ( match row.get::< _, String >( 0 ) { Ok( value ) => value, Err( error ) => return Err( error ) }, match row.get::< _, String >( 1 ) { Ok( value ) => value, Err( error ) => return Err( error ) } ) ) ).optional() {
				Ok( Some( ( id, old ) ) ) if old == hash => return match id.parse::< SessionId >() {
					Ok( id ) => Ok( id ), Err( _ ) => Err( AgentError::Storage( "任务记录损坏".into() ) ),
				},
				Ok( Some( _ ) ) => return Err( AgentError::Busy( "同一投递编号已对应另一项内容".into() ) ),
				Ok( None ) => {},
				Err( error ) => return Err( db::failure( error ) ),
			}
			if let Some( id ) = request.origin && let Err( error ) = sessions::require_session( &tx, id ) { return Err( error ); }
			let id = SessionId::new();
			let stamp = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = tx.execute( "INSERT INTO sessions(id,title,workspace,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",
				params![ id.to_string(), request.title.trim(), workspace, stamp ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = tx.execute_batch( drafts::SCHEMA ) { return Err( db::failure( error ) ); }
			if let Err( error ) = tx.execute( "INSERT INTO drafts_v1(slot,revision,body) VALUES(?1,?2,?3)",
				params![ id.to_string(), Uuid::new_v4().to_string(), request.text ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = tx.execute( "INSERT INTO work_v1(session_id,origin,channel,request_id,fingerprint) VALUES(?1,?2,?3,?4,?5)",
				params![ id.to_string(), request.origin.map( |id| id.to_string() ), request.channel, key, hash ] ) { return Err( db::failure( error ) ); }
			match tx.commit() { Ok( () ) => Ok( id ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn work_items( &self ) -> Result< Vec< WorkItem >, AgentError > {
		self.run( |connection| {
			match connection.table_exists( None, "work_v1" ) {
				Ok( false ) => return Ok( Vec::new() ), Ok( true ) => {},
				Err( error ) => return Err( db::failure( error ) ),
			}
			// 直接读取引擎记录的最近一轮，完成一轮不等于整个任务交付。
			let mut query = match connection.prepare( "
				SELECT w.session_id,w.origin,w.channel,
					coalesce((SELECT status FROM turns WHERE session_id=w.session_id ORDER BY rowid DESC LIMIT 1),'pending'),
					s.updated_at,EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=w.session_id)
				FROM work_v1 w JOIN sessions s ON s.id=w.session_id ORDER BY s.updated_at DESC,s.rowid DESC" ) {
				Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ),
			};
			let rows = match query.query_map( [], |row| {
				Ok( WorkItem { id: match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( error ) }, origin: match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( error ) }, channel: match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( error ) },
					status: match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( error ) }, updated: match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( error ) }, archived: match row.get( 5 ) { Ok( value ) => value, Err( error ) => return Err( error ) } } )
			} ) {
				Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ),
			};
			match rows.collect() { Ok( items ) => Ok( items ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}
}
