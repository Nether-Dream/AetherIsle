//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/management.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:05:00 Mon

use hermes_core::{ AgentError, ModelUsage, Session, SessionId, TurnId };
use rusqlite::{ Connection, TransactionBehavior, params };
use serde::Serialize;
use crate::{ SqliteStore, db, sessions };

pub(crate) const MANAGEMENT_SCHEMA: &str = "
	CREATE TABLE model_usage(sequence INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL REFERENCES sessions(id), turn_id TEXT NOT NULL REFERENCES turns(id), body TEXT NOT NULL);
	CREATE INDEX usage_session ON model_usage(session_id, sequence);
	CREATE TABLE session_links(child_id TEXT PRIMARY KEY REFERENCES sessions(id), parent_id TEXT NOT NULL REFERENCES sessions(id), kind TEXT NOT NULL, through_messages INTEGER NOT NULL, CHECK(child_id != parent_id));
	CREATE TABLE archived_sessions(session_id TEXT PRIMARY KEY REFERENCES sessions(id), archived_at INTEGER NOT NULL);
";

#[ derive( Debug, Serialize ) ]
pub struct SessionLink { pub child: SessionId, pub parent: SessionId, pub kind: String, pub through_messages: usize }

#[ derive( Debug, Serialize ) ]
pub struct UsageReport { pub requests_with_usage: usize, pub usage: ModelUsage, pub scope: &'static str }

pub(crate) fn idle( connection: &Connection, id: SessionId ) -> Result< (), AgentError > {
	if let Err( error ) = sessions::require_session( connection, id ) { return Err( error ); }
	let running: bool = match connection.query_row( "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND status='running')", [ id.to_string() ], |row| row.get( 0 ) ) { Ok( running ) => running, Err( error ) => return Err( db::failure( error ) ) };
	if running { return Err( AgentError::Busy( "会话仍在运行，请先停止".into() ) ); }
	Ok( () )
}

impl SqliteStore {
	pub async fn rename_session( &self, id: SessionId, title: &str ) -> Result< (), AgentError > {
		let title = title.trim().to_owned();
		if title.is_empty() || title.chars().count() > 120 { return Err( AgentError::InvalidInput( "会话名称须为 1..120 个字符".into() ) ); }
		self.run( move |connection| {
			if let Err( error ) = idle( connection, id ) { return Err( error ); }
			match connection.execute( "UPDATE sessions SET title=?1 WHERE id=?2", params![ title, id.to_string() ] ) { Ok( _ ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn archive_session( &self, id: SessionId, archived: bool ) -> Result< (), AgentError > {
		self.run( move |connection| {
			if let Err( error ) = idle( connection, id ) { return Err( error ); }
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			let result = if archived { connection.execute( "INSERT INTO archived_sessions(session_id, archived_at) VALUES (?1,?2) ON CONFLICT(session_id) DO UPDATE SET archived_at=excluded.archived_at", params![ id.to_string(), now ] ) } else { connection.execute( "DELETE FROM archived_sessions WHERE session_id=?1", [ id.to_string() ] ) };
			match result { Ok( _ ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn archived_ids( &self ) -> Result< Vec< SessionId >, AgentError > {
		self.run( |connection| {
			let mut statement = match connection.prepare( "SELECT session_id FROM archived_sessions ORDER BY archived_at DESC" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( [] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
			let mut ids = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let value: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				match value.parse() { Ok( id ) => ids.push( id ), Err( error ) => return Err( error ) }
			}
			Ok( ids )
		} ).await
	}

	pub async fn fork_session( &self, parent: SessionId, through: Option< usize >, title: &str ) -> Result< Session, AgentError > {
		let title = title.trim().to_owned();
		if title.is_empty() || title.chars().count() > 120 { return Err( AgentError::InvalidInput( "分支名称须为 1..120 个字符".into() ) ); }
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = idle( &transaction, parent ) { return Err( error ); }
			let mut messages = match sessions::read_messages( &transaction, parent, None ) { Ok( messages ) => messages, Err( error ) => return Err( error ) };
			let count = match through { Some( count ) => count, None => messages.len() };
			if count > messages.len() || ( count < messages.len() && !messages[ count ].is_user() ) { return Err( AgentError::InvalidInput( "分支边界须位于下一条用户消息之前或完整历史末尾".into() ) ); }
			messages.truncate( count );
			match sessions::pending_calls( &messages ) { Ok( pending ) if pending.is_empty() => {}, Ok( _ ) => return Err( AgentError::InvalidInput( "分支不能截断工具调用与结果".into() ) ), Err( error ) => return Err( error ) }
			let workspace: String = match transaction.query_row( "SELECT workspace FROM sessions WHERE id=?1", [ parent.to_string() ], |row| row.get( 0 ) ) { Ok( workspace ) => workspace, Err( error ) => return Err( db::failure( error ) ) };
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			let child = Session { id: SessionId::new(), title, workspace, created_at: now, updated_at: now };
			if let Err( error ) = transaction.execute( "INSERT INTO sessions(id,title,workspace,created_at,updated_at) VALUES (?1,?2,?3,?4,?4)", params![ child.id.to_string(), child.title, child.workspace, now ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = crate::session_model::inherit( &transaction, parent, child.id ) { return Err( error ); }
			if !messages.is_empty() {
				let turn = TurnId::new();
				let status = match messages.last() { Some( hermes_core::Message::Assistant { tool_calls, .. } | hermes_core::Message::AssistantRich { tool_calls, .. } ) if tool_calls.is_empty() => "completed", _ => "interrupted" };
				if let Err( error ) = transaction.execute( "INSERT INTO turns(id,session_id,status,started_at,finished_at) VALUES (?1,?2,?3,?4,?4)", params![ turn.to_string(), child.id.to_string(), status, now ] ) { return Err( db::failure( error ) ); }
				for message in &messages {
					let body = match serde_json::to_string( message ) { Ok( body ) => body, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
					if let Err( error ) = transaction.execute( "INSERT INTO messages(session_id,turn_id,body) VALUES (?1,?2,?3)", params![ child.id.to_string(), turn.to_string(), body ] ) { return Err( db::failure( error ) ); }
				}
			}
			let count = match i64::try_from( count ) { Ok( count ) => count, Err( _ ) => return Err( AgentError::LimitExceeded( "分支消息数量溢出".into() ) ) };
			if let Err( error ) = transaction.execute( "INSERT INTO session_links(child_id,parent_id,kind,through_messages) VALUES (?1,?2,'fork',?3)", params![ child.id.to_string(), parent.to_string(), count ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( child )
		} ).await
	}

	pub async fn session_links( &self ) -> Result< Vec< SessionLink >, AgentError > {
		self.run( |connection| {
			let mut statement = match connection.prepare( "SELECT child_id,parent_id,kind,through_messages FROM session_links ORDER BY child_id" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( [] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
			let mut links = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let child: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let parent: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let child = match child.parse() { Ok( value ) => value, Err( error ) => return Err( error ) };
				let parent = match parent.parse() { Ok( value ) => value, Err( error ) => return Err( error ) };
				let kind = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let count: i64 = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let through_messages = match usize::try_from( count ) { Ok( count ) => count, Err( _ ) => return Err( AgentError::Storage( "会话关系消息数量无效".into() ) ) };
				links.push( SessionLink { child, parent, kind, through_messages } );
			}
			Ok( links )
		} ).await
	}

	pub async fn session_usage( &self, id: SessionId ) -> Result< UsageReport, AgentError > {
		self.run( move |connection| {
			if let Err( error ) = sessions::require_session( connection, id ) { return Err( error ); }
			read_usage(
				connection,
				"SELECT body FROM model_usage WHERE session_id=?1 UNION ALL SELECT body FROM auxiliary_usage WHERE session_id=?1",
				[ id.to_string() ],
				"本会话已回报用量的回答与摘要请求，含捕获到用量后失败的请求；未回报用量的请求无法计量，分支不继承费用",
			)
		} ).await
	}

	/// 当前档案独享一个数据库，归档不会移除用量记录。
	pub async fn profile_usage( &self ) -> Result< UsageReport, AgentError > {
		self.run( |connection| {
			read_usage(
				connection,
				"SELECT body FROM model_usage UNION ALL SELECT body FROM auxiliary_usage",
				[],
				"当前档案全部会话（含归档）中，统计模型已回报用量的回答与摘要请求，含失败请求。未回报用量的不计，分支不继承费用。",
			)
		} ).await
	}
}

fn read_usage( connection: &Connection, sql: &'static str, parameters: impl rusqlite::Params, scope: &'static str ) -> Result< UsageReport, AgentError > {
	let mut statement = match connection.prepare( sql ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( parameters ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	let mut report = UsageReport { requests_with_usage: 0, usage: ModelUsage::default(), scope };
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let body: String = match row.get( 0 ) { Ok( body ) => body, Err( error ) => return Err( db::failure( error ) ) };
		let usage: ModelUsage = match serde_json::from_str( &body ) {
			Ok( usage ) => usage,
			Err( _ ) => return Err( AgentError::Storage( "用量记录格式无效".into() ) ),
		};
		// 首条记录直接作为起点，避免默认的未知值让已知用量也变成未知。
		if report.requests_with_usage == 0 { report.usage = usage; } else { report.usage = sum_usage( &report.usage, &usage ); }
		report.requests_with_usage += 1;
	}
	Ok( report )
}

fn sum( left: Option< u64 >, right: Option< u64 > ) -> Option< u64 > { match ( left, right ) { ( Some( left ), Some( right ) ) => left.checked_add( right ), _ => None } }

pub fn sum_usage( left: &ModelUsage, right: &ModelUsage ) -> ModelUsage {
	ModelUsage { input_tokens: sum( left.input_tokens, right.input_tokens ), output_tokens: sum( left.output_tokens, right.output_tokens ), cached_input_tokens: sum( left.cached_input_tokens, right.cached_input_tokens ), cache_creation_input_tokens: sum( left.cache_creation_input_tokens, right.cache_creation_input_tokens ), reasoning_tokens: sum( left.reasoning_tokens, right.reasoning_tokens ), cost: crate::usage::sum_cost( left.cost.as_ref(), right.cost.as_ref() ) }
}
