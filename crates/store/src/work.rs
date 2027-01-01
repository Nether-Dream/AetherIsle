//! ::  Project Path  ->  AetherIsle :: crates/store/src/work.rs :: main
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2027-01-01

use crate::{ SqliteStore, db, drafts, sessions };
use aetherisle_core::{ AgentError, SessionId };
use rusqlite::{ Connection, OptionalExtension, params };
use serde::{ Deserialize, Serialize };
use sha2::{ Digest, Sha256 };
use uuid::Uuid;

// 任务复用会话 ID、草稿和执行队列。另表保存来源与进度，原来的 work_v1 仍可直接读取。
pub(super) const SCHEMA: &str = "
	CREATE TABLE IF NOT EXISTS work_v1 (
		session_id TEXT PRIMARY KEY REFERENCES sessions(id),
		origin TEXT REFERENCES sessions(id),
		channel TEXT NOT NULL,
		request_id TEXT UNIQUE NOT NULL,
		fingerprint TEXT NOT NULL
	);
	CREATE TABLE IF NOT EXISTS workspaces_v1 (
		id TEXT PRIMARY KEY,
		name TEXT NOT NULL,
		path TEXT UNIQUE NOT NULL,
		archived INTEGER NOT NULL DEFAULT 0 CHECK(archived IN (0,1)),
		revision TEXT NOT NULL
	);
	CREATE TABLE IF NOT EXISTS work_locations_v1 (
		session_id TEXT PRIMARY KEY REFERENCES work_v1(session_id),
		workspace_id TEXT NOT NULL REFERENCES workspaces_v1(id)
	);
	CREATE INDEX IF NOT EXISTS work_turns_by_session ON turns(session_id);
	CREATE TABLE IF NOT EXISTS work_bindings_v1 (
		session_id TEXT PRIMARY KEY REFERENCES work_v1(session_id),
		binding TEXT NOT NULL
	);
	CREATE TABLE IF NOT EXISTS work_reports_v1 (
		seq INTEGER PRIMARY KEY,
		session_id TEXT NOT NULL REFERENCES work_v1(session_id),
		revision TEXT UNIQUE NOT NULL,
		previous TEXT,
		phase TEXT NOT NULL CHECK(phase IN ('pending','working','blocked','done')),
		note TEXT NOT NULL,
		at INTEGER NOT NULL
	);
	CREATE INDEX IF NOT EXISTS work_reports_by_session ON work_reports_v1(session_id,seq);";

// 老版本若已有工作台，在打开时补表。没有任务的档案仍然到首次发布时才建表。
pub(super) fn prepare( connection: &Connection ) -> Result< (), AgentError > {
	match connection.table_exists( None, "work_v1" ) {
		Ok( false ) => Ok( () ),
		Ok( true ) => match connection.execute_batch( SCHEMA ) {
			Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ),
		},
		Err( error ) => Err( db::failure( error ) ),
	}
}

#[ derive( Deserialize, Serialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct WorkRequest {
	pub request_id: Uuid,
	pub origin: Option< SessionId >,
	pub channel: String,
	pub title: String,
	pub text: String,
	// 未绑定的旧投递按原字节计算指纹，重试时不能改变旧任务归属。
	#[ serde( default, skip_serializing_if = "Option::is_none" ) ]
	pub binding: Option< String >,
	#[ serde( default, skip_serializing_if = "Option::is_none" ) ]
	pub workspace_id: Option< Uuid >,
}

#[ derive( Serialize ) ]
pub struct WorkItem {
	pub id: String,
	pub origin: Option< String >,
	pub channel: String,
	pub status: String,
	pub updated: i64,
	pub archived: bool,
	pub bound: bool,
	pub revision: Option< String >,
	pub phase: Option< String >,
	pub message_seq: i64,
	pub workspace_id: Option< String >,
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct WorkReceiptRequest {
	pub id: SessionId,
	pub channel: String,
	pub binding: String,
}

#[ derive( Serialize ) ]
pub struct WorkReceipt {
	pub id: SessionId,
	pub status: String,
	pub archived: bool,
	pub progress: Option< WorkProgress >,
}

#[ derive( Serialize ) ]
pub struct WorkProgress {
	pub revision: String,
	pub phase: String,
	pub note: String,
	pub at: i64,
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct WorkUpdate {
	pub revision: Uuid,
	pub previous: Option< Uuid >,
	pub phase: String,
	pub note: String,
}

fn valid_binding( value: &str ) -> bool {
	value.len() == 64 && value.bytes().all( |byte| byte.is_ascii_digit() || ( b'a'..=b'f' ).contains( &byte ) )
}

fn no_task() -> AgentError { AgentError::NotFound( "没有对应的任务".into() ) }

fn require_work( connection: &Connection, key: &str ) -> Result< (), AgentError > {
	match connection.table_exists( None, "work_v1" ) {
		Ok( false ) => return Err( no_task() ), Ok( true ) => {},
		Err( error ) => return Err( db::failure( error ) ),
	}
	match connection.query_row( "SELECT 1 FROM work_v1 WHERE session_id=?1", [ key ], |_| Ok( () ) ).optional() {
		Ok( Some( () ) ) => Ok( () ), Ok( None ) => Err( no_task() ),
		Err( error ) => Err( db::failure( error ) ),
	}
}

impl SqliteStore {
	// 来自本机授权适配器的任务也只写入可见草稿，不能通过入参指定工具、模型或执行指令。
	pub async fn publish_work( &self, workspace: &str, request: WorkRequest ) -> Result< SessionId, AgentError > {
		if request.channel.is_empty() || request.channel.len() > 48
			|| !request.channel.bytes().all( |b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!( b, b'_' | b'-' ) )
			|| request.binding.as_ref().is_some_and( |value| matches!( request.channel.as_str(), "work" | "chat" ) || !valid_binding( value ) )
			|| ( request.workspace_id.is_some() && !matches!( request.channel.as_str(), "work" | "chat" ) )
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
			let old_task: Option< ( String, String ) > = match tx.query_row(
				"SELECT session_id,fingerprint FROM work_v1 WHERE request_id=?1", [ &key ], |row| row.try_into() ).optional() {
				Ok( row ) => row, Err( error ) => return Err( db::failure( error ) ),
			};
			if let Some( ( id, old ) ) = old_task {
				if old != hash { return Err( AgentError::Busy( "同一投递编号已对应另一项内容".into() ) ); }
				return match id.parse::< SessionId >() {
					Ok( id ) => Ok( id ), Err( _ ) => Err( AgentError::Storage( "任务记录损坏".into() ) ),
				};
			}
			if let Some( id ) = request.origin && let Err( error ) = sessions::require_session( &tx, id ) { return Err( error ); }
			// 先查重复投递，再检查目录。已接收的请求即使后来归档了工作区，仍应回执原编号。
			let workspace = match request.workspace_id {
				Some( key ) => match crate::workspaces::lookup( &tx, key ) { Ok( path ) => path, Err( error ) => return Err( error ) },
				None => workspace,
			};
			let id = SessionId::new();
			let stamp = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = tx.execute( "INSERT INTO sessions(id,title,workspace,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",
				params![ id.to_string(), request.title.trim(), workspace, stamp ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = tx.execute_batch( drafts::SCHEMA ) { return Err( db::failure( error ) ); }
			if let Err( error ) = tx.execute( "INSERT INTO drafts_v1(slot,revision,body) VALUES(?1,?2,?3)",
				params![ id.to_string(), Uuid::new_v4().to_string(), request.text ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = tx.execute( "INSERT INTO work_v1(session_id,origin,channel,request_id,fingerprint) VALUES(?1,?2,?3,?4,?5)",
				params![ id.to_string(), request.origin.map( |id| id.to_string() ), request.channel, key, hash ] ) { return Err( db::failure( error ) ); }
			if let Some( key ) = request.workspace_id
				&& let Err( error ) = tx.execute( "INSERT INTO work_locations_v1(session_id,workspace_id) VALUES(?1,?2)", params![ id.to_string(), key.to_string() ] ) {
				return Err( db::failure( error ) );
			}
			if let Some( binding ) = request.binding
				&& let Err( error ) = tx.execute( "INSERT INTO work_bindings_v1(session_id,binding) VALUES(?1,?2)", params![ id.to_string(), binding ] ) {
				return Err( db::failure( error ) );
			}
			match tx.commit() { Ok( () ) => Ok( id ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn work_items( &self ) -> Result< Vec< WorkItem >, AgentError > {
		self.run( |connection| {
			match connection.table_exists( None, "work_v1" ) {
				Ok( false ) => return Ok( Vec::new() ), Ok( true ) => {},
				Err( error ) => return Err( db::failure( error ) ),
			}
			// 列表只带状态和版本。消息序号能捕获两次轮询之间完成的短回合，即便时间戳相同。
			let mut query = match connection.prepare( "
				SELECT w.session_id,w.origin,w.channel,
					coalesce((SELECT status FROM turns WHERE session_id=w.session_id ORDER BY rowid DESC LIMIT 1),'pending'),
					max(s.updated_at,coalesce(r.at,0)) AS updated,
					EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=w.session_id),
					EXISTS(SELECT 1 FROM work_bindings_v1 WHERE session_id=w.session_id),
					r.revision,r.phase,
					coalesce((SELECT max(sequence) FROM messages WHERE session_id=w.session_id),0),l.workspace_id
				FROM work_v1 w JOIN sessions s ON s.id=w.session_id
				LEFT JOIN work_locations_v1 l ON l.session_id=w.session_id
				LEFT JOIN work_reports_v1 r ON r.seq=(SELECT max(seq) FROM work_reports_v1 WHERE session_id=w.session_id)
				ORDER BY updated DESC,s.rowid DESC" ) {
				Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ),
			};
			let rows = match query.query_map( [], |row| {
				let ( id, origin, channel, status, updated, archived, bound, revision, phase, message_seq, workspace_id ) = match row.try_into() {
					Ok( fields ) => fields, Err( error ) => return Err( error ),
				};
				Ok( WorkItem { id, origin, channel, status, updated, archived, bound, revision, phase, message_seq, workspace_id } )
			} ) {
				Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ),
			};
			match rows.collect() { Ok( items ) => Ok( items ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	// 只有本机界面可以提交进度，绝不把整轮模型输出自动转发给渠道。
	pub async fn report_work( &self, id: SessionId, update: WorkUpdate ) -> Result< Uuid, AgentError > {
		if update.revision.is_nil() || !matches!( update.phase.as_str(), "pending" | "working" | "blocked" | "done" )
			|| update.note.chars().count() > 1024 || update.note.contains( '\0' ) {
			return Err( AgentError::InvalidInput( "请检查任务状态、更新编号和进度说明（最多 1024 字）".into() ) );
		}
		self.run( move |connection| {
			let key = id.to_string();
			let tx = match connection.transaction() { Ok( tx ) => tx, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = require_work( &tx, &key ) { return Err( error ); }
			let revision = update.revision.to_string();
			let previous = update.previous.map( |id| id.to_string() );
			// 断线重试时识别已落盘的相同版本，不把它移到后续进度之前，也不重复写入。
			match tx.query_row( "SELECT session_id=?2 AND previous IS ?3 AND phase=?4 AND note=?5
				FROM work_reports_v1 WHERE revision=?1",
				params![ revision, key, previous, update.phase, update.note ], |row| row.get::< _, bool >( 0 ) ).optional() {
				Ok( Some( true ) ) => return Ok( update.revision ),
				Ok( Some( false ) ) => return Err( AgentError::Busy( "更新编号已被使用，请重新查看进度".into() ) ),
				Ok( None ) => {}, Err( error ) => return Err( db::failure( error ) ),
			}
			match tx.query_row( "SELECT EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=?1)", [ &key ], |row| row.get::< _, bool >( 0 ) ) {
				Ok( true ) => return Err( AgentError::Busy( "请先恢复已归档的任务".into() ) ),
				Ok( false ) => {}, Err( error ) => return Err( db::failure( error ) ),
			}
			match tx.query_row( "SELECT revision FROM work_reports_v1 WHERE session_id=?1 ORDER BY seq DESC LIMIT 1",
				[ &key ], |row| row.get::< _, String >( 0 ) ).optional() {
				Ok( current ) if current != previous => return Err( AgentError::Busy( "另一窗口已更新，请先读取最新进度".into() ) ),
				Ok( _ ) => {}, Err( error ) => return Err( db::failure( error ) ),
			}
			let at = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			if let Err( error ) = tx.execute( "INSERT INTO work_reports_v1(session_id,revision,previous,phase,note,at) VALUES(?1,?2,?3,?4,?5,?6)",
				params![ key, revision, previous, update.phase, update.note, at ] ) { return Err( db::failure( error ) ); }
			match tx.commit() { Ok( () ) => Ok( update.revision ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn work_progress( &self, id: SessionId ) -> Result< Vec< WorkProgress >, AgentError > {
		self.run( move |connection| {
			let key = id.to_string();
			if let Err( error ) = require_work( connection, &key ) { return Err( error ); }
			read_progress( connection, &key, 30 )
		} ).await
	}

	// 来路不符、旧任务无绑定、任务不存在都用同一错误。只有匹配之后才读取该任务的最新说明。
	pub async fn work_receipt( &self, request: WorkReceiptRequest ) -> Result< WorkReceipt, AgentError > {
		self.run( move |connection| {
			let key = request.id.to_string();
			if !valid_binding( &request.binding ) { return Err( no_task() ); }
			if let Err( error ) = require_work( connection, &key ) { return Err( error ); }
			let ( status, archived ): ( String, bool ) = match connection.query_row( "
				SELECT coalesce((SELECT status FROM turns WHERE session_id=w.session_id ORDER BY rowid DESC LIMIT 1),'pending'),
					EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=w.session_id)
				FROM work_v1 w JOIN work_bindings_v1 b ON b.session_id=w.session_id
				WHERE w.session_id=?1 AND w.channel=?2 AND b.binding=?3",
				params![ key, request.channel, request.binding ], |row| row.try_into() ).optional() {
				Ok( Some( row ) ) => row, Ok( None ) => return Err( no_task() ),
				Err( error ) => return Err( db::failure( error ) ),
			};
			let progress = match read_progress( connection, &key, 1 ) {
				Ok( mut entries ) => entries.pop(), Err( error ) => return Err( error ),
			};
			Ok( WorkReceipt { id: request.id, status, archived, progress } )
		} ).await
	}
}

fn read_progress( connection: &Connection, key: &str, limit: i64 ) -> Result< Vec< WorkProgress >, AgentError > {
	let mut query = match connection.prepare(
		"SELECT revision,phase,note,at FROM work_reports_v1 WHERE session_id=?1 ORDER BY seq DESC LIMIT ?2" ) {
		Ok( query ) => query, Err( error ) => return Err( db::failure( error ) ),
	};
	let rows = match query.query_map( params![ key, limit ], |row| {
		let ( revision, phase, note, at ) = match row.try_into() {
			Ok( fields ) => fields, Err( error ) => return Err( error ),
		};
		Ok( WorkProgress { revision, phase, note, at } )
	} ) {
		Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ),
	};
	match rows.collect() { Ok( entries ) => Ok( entries ), Err( error ) => Err( db::failure( error ) ) }
}
