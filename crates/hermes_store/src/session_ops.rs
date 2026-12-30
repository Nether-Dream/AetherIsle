//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/session_ops.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:40:00 Mon

use hermes_core::{ AgentError, Message, Session, SessionId, TurnId };
use rusqlite::{ TransactionBehavior, params };
use serde_json::{ Value, json };
use crate::{ SqliteStore, db, management::idle, sessions };

pub(crate) const SESSION_OPS_SCHEMA: &str = "CREATE TABLE session_revisions(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES sessions(id),created_at INTEGER NOT NULL,reason TEXT NOT NULL,body TEXT NOT NULL); CREATE TABLE session_queue(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES sessions(id),position INTEGER NOT NULL,body TEXT NOT NULL,created_at INTEGER NOT NULL); CREATE INDEX session_queue_order ON session_queue(session_id,position,created_at); CREATE TABLE session_todos(session_id TEXT PRIMARY KEY REFERENCES sessions(id),body TEXT NOT NULL);";

impl SqliteStore {
	pub async fn session_todos( &self, session: SessionId, replacement: Option< Value > ) -> Result< Value, AgentError > {
		if let Some( value ) = &replacement {
			let Some( items ) = value.as_array() else { return Err( AgentError::InvalidInput( "待办事项必须为数组".into() ) ); };
			if items.len() > 100 || value.to_string().len() > 64 * 1024 { return Err( AgentError::LimitExceeded( "待办事项最多100项、64KiB".into() ) ); }
			let mut ids = std::collections::HashSet::new();
			for item in items {
				let ( Some( id ), Some( content ), Some( status ) ) = ( item.get( "id" ).and_then( Value::as_str ), item.get( "content" ).and_then( Value::as_str ), item.get( "status" ).and_then( Value::as_str ) ) else { return Err( AgentError::InvalidInput( "待办事项必须包含id/content/status".into() ) ); };
				if id.is_empty() || id.len() > 128 || !ids.insert( id ) || content.trim().is_empty() || !matches!( status, "pending" | "in_progress" | "completed" ) { return Err( AgentError::InvalidInput( "待办ID重复、内容为空或状态无效".into() ) ); }
			}
		}
		self.run( move |connection| {
			if let Err( error ) = sessions::require_session( connection, session ) { return Err( error ); }
			if let Some( value ) = replacement {
				if let Err( error ) = connection.execute( "INSERT INTO session_todos(session_id,body) VALUES (?1,?2) ON CONFLICT(session_id) DO UPDATE SET body=excluded.body", params![ session.to_string(), value.to_string() ] ) { return Err( db::failure( error ) ); }
				return Ok( value );
			}
			match connection.query_row( "SELECT body FROM session_todos WHERE session_id=?1", [ session.to_string() ], |row| row.get::< _, String >( 0 ) ) { Ok( body ) => match serde_json::from_str( &body ) { Ok( value ) => Ok( value ), Err( error ) => Err( AgentError::Storage( error.to_string() ) ) }, Err( rusqlite::Error::QueryReturnedNoRows ) => Ok( json!( [] ) ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn search_sessions( &self, query: &str, limit: usize ) -> Result< Value, AgentError > {
		if query.len() > 1024 || !( 1..=200 ).contains( &limit ) { return Err( AgentError::InvalidInput( "搜索最多1024字节，条数1..200".into() ) ); }
		let query = query.to_owned();
		self.run( move |connection| {
			let mut statement = match connection.prepare( "SELECT s.id,s.title,s.workspace,s.updated_at,(SELECT COUNT(*) FROM messages m WHERE m.session_id=s.id),EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=s.id) FROM sessions s WHERE instr(lower(s.title),lower(?1))>0 OR instr(s.id,?1)>0 OR EXISTS(SELECT 1 FROM messages m WHERE m.session_id=s.id AND instr(lower(json_extract(m.body,'$.content')),lower(?1))>0) ORDER BY s.updated_at DESC LIMIT ?2" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( params![ query, limit as i64 ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
			let mut found = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let id: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let title: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let workspace: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let updated_at: i64 = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let count: i64 = match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let archived: bool = match row.get( 5 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				found.push( json!( { "id": id, "title": title, "workspace": workspace, "updated_at": updated_at, "message_count": count, "archived": archived } ) );
			}
			Ok( json!( found ) )
		} ).await
	}

	pub async fn undo_session( &self, id: SessionId, user_turns: usize ) -> Result< Value, AgentError > {
		if !( 1..=4096 ).contains( &user_turns ) { return Err( AgentError::InvalidInput( "回退回合数须为1..4096".into() ) ); }
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = idle( &transaction, id ) { return Err( error ); }
			let messages = match sessions::read_messages( &transaction, id, None ) { Ok( messages ) => messages, Err( error ) => return Err( error ) };
			let boundaries: Vec< usize > = messages.iter().enumerate().filter_map( |( index, message )| if message.is_user() { Some( index ) } else { None } ).collect();
			let index = match boundaries.len().checked_sub( user_turns ) { Some( index ) => index, None => return Err( AgentError::InvalidInput( "回退回合数超过现有用户回合数".into() ) ) };
			let through = boundaries[ index ];
			let prompt = messages[ through ].text().to_owned();
			let input = messages[ through ].clone();
			let body = match serde_json::to_string( &messages ) { Ok( body ) => body, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			let revision = uuid::Uuid::new_v4().to_string();
			if let Err( error ) = transaction.execute( "INSERT INTO session_revisions(id,session_id,created_at,reason,body) VALUES (?1,?2,?3,'undo',?4)", params![ revision, id.to_string(), now, body ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.execute( "DELETE FROM messages WHERE session_id=?1 AND sequence IN (SELECT sequence FROM messages WHERE session_id=?1 ORDER BY sequence LIMIT -1 OFFSET ?2)", params![ id.to_string(), through as i64 ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.execute( "DELETE FROM context_checkpoints WHERE session_id=?1", [ id.to_string() ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.execute( "UPDATE sessions SET updated_at=?1 WHERE id=?2", params![ now, id.to_string() ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( json!( { "session": id, "revision": revision, "remaining_messages": through, "prompt": prompt, "input": input, "notice": "历史已存入修订档；此前工具副作用和请求费用不会撤销。" } ) )
		} ).await
	}

	// ND-Astralan · 列表只读元数据。恢复时同时匹配会话和版本，原记录与费用归属不变。
	pub async fn revision_list( &self, id: SessionId ) -> Result< Value, AgentError > {
		self.run( move |connection| {
			if let Err( error ) = sessions::require_session( connection, id ) { return Err( error ); }
			let sql = "SELECT id,created_at,reason,json_array_length(body) FROM session_revisions WHERE session_id=?1 ORDER BY created_at DESC";
			let mut statement = match connection.prepare( sql ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( [ id.to_string() ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut revisions = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let ( revision, time, reason, count ) = match ( row.get::< _, String >( 0 ), row.get::< _, i64 >( 1 ), row.get::< _, String >( 2 ), row.get::< _, i64 >( 3 ) ) {
					( Ok( rev ), Ok( time ), Ok( reason ), Ok( count ) ) => ( rev, time, reason, count ),
					_ => return Err( AgentError::Storage( "历史版本元数据损坏".into() ) ),
				};
				revisions.push( json!( { "id": revision, "created_at": time, "reason": reason, "message_count": count } ) );
			}
			Ok( json!( revisions ) )
		} ).await
	}

	pub async fn restore_revision_copy( &self, id: SessionId, revision: uuid::Uuid, workspace: &str, title: &str ) -> Result< Session, AgentError > {
		self.copy_history( workspace, title, HistorySource::Revision( id, revision ) ).await
	}

	pub async fn session_revisions( &self, id: SessionId ) -> Result< Value, AgentError > {
		self.run( move |connection| {
			if let Err( error ) = sessions::require_session( connection, id ) { return Err( error ); }
			let mut statement = match connection.prepare( "SELECT id,created_at,reason,body FROM session_revisions WHERE session_id=?1 ORDER BY created_at DESC" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( [ id.to_string() ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
			let mut revisions = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let revision: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let created_at: i64 = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let reason: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let body: String = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let messages: Value = match serde_json::from_str( &body ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
				revisions.push( json!( { "id": revision, "created_at": created_at, "reason": reason, "messages": messages } ) );
			}
			Ok( json!( revisions ) )
		} ).await
	}

	pub async fn import_session( &self, workspace: &str, title: &str, messages: Vec< Message > ) -> Result< Session, AgentError > {
		self.copy_history( workspace, title, HistorySource::External( messages ) ).await
	}

	async fn copy_history( &self, workspace: &str, title: &str, source: HistorySource ) -> Result< Session, AgentError > {
		let workspace = workspace.to_owned(); let title = title.to_owned();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let ( messages, parent ) = match source {
				HistorySource::External( messages ) => ( messages, None ),
				HistorySource::Revision( id, revision ) => {
					let sql = "SELECT body FROM session_revisions WHERE session_id=?1 AND id=?2";
					let messages = match transaction.query_row( sql, params![id.to_string(), revision.to_string()], |row| row.get::< _, String >( 0 ) ) {
						Ok( raw ) => match serde_json::from_str::< Vec< Message > >( &raw ) {
							Ok( messages ) => messages, Err( _ ) => return Err( AgentError::Storage( "无法读取历史版本".into() ) ),
						},
						Err( rusqlite::Error::QueryReturnedNoRows ) => return Err( AgentError::NotFound( "未找到属于此会话的版本".into() ) ),
						Err( error ) => return Err( db::failure( error ) ),
					};
					( messages, Some( id ) )
				},
			};
			if workspace.is_empty() || title.trim().is_empty() || title.chars().count() > 120 || messages.len() > 100_000 { return Err( AgentError::InvalidInput( "导入工作区、标题或消息数量无效".into() ) ); }
			match sessions::pending_calls( &messages ) { Ok( pending ) if pending.is_empty() => {}, Ok( _ ) => return Err( AgentError::InvalidInput( "导入历史包含未配对的工具调用".into() ) ), Err( error ) => return Err( error ) }
			let body = match serde_json::to_vec( &messages ) { Ok( body ) => body, Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
			if body.len() > 64 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "单会话导入最多64MiB".into() ) ); }
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			let session = Session { id: SessionId::new(), title, workspace, created_at: now, updated_at: now };
			if let Err( error ) = transaction.execute( "INSERT INTO sessions(id,title,workspace,created_at,updated_at) VALUES (?1,?2,?3,?4,?4)", params![ session.id.to_string(), session.title, session.workspace, now ] ) { return Err( db::failure( error ) ); }
			if let Some( id ) = parent && let Err( error ) = crate::session_model::inherit( &transaction, id, session.id ) { return Err( error ); }
			if !messages.is_empty() {
				let turn = TurnId::new();
				let status = match messages.last() { Some( Message::Assistant { tool_calls, .. } | Message::AssistantRich { tool_calls, .. } ) if tool_calls.is_empty() => "completed", _ => "interrupted" };
				if let Err( error ) = transaction.execute( "INSERT INTO turns(id,session_id,status,started_at,finished_at) VALUES (?1,?2,?3,?4,?4)", params![ turn.to_string(), session.id.to_string(), status, now ] ) { return Err( db::failure( error ) ); }
				for message in messages {
					let body = match serde_json::to_string( &message ) { Ok( body ) => body, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
					if let Err( error ) = transaction.execute( "INSERT INTO messages(session_id,turn_id,body) VALUES (?1,?2,?3)", params![ session.id.to_string(), turn.to_string(), body ] ) { return Err( db::failure( error ) ); }
				}
			}
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( session )
		} ).await
	}
}

enum HistorySource {
	External( Vec< Message > ),
	Revision( SessionId, uuid::Uuid ),
}
