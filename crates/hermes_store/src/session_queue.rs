//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/session_queue.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 11:05:00 Mon

use hermes_core::{ AgentError, Message, SessionId, TurnId };
use rusqlite::{ Connection, TransactionBehavior, params };
use serde::{ Deserialize, Serialize };
use serde_json::{ Value, json };
use crate::{ SqliteStore, db, sessions };

#[ derive( Clone, Copy, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum QueuedInputMode { Queue, Steer }
#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Body { mode: QueuedInputMode, message: Message }

fn read( connection: &Connection, session: SessionId, id: &str ) -> Result< Body, AgentError > {
	let body: String = match connection.query_row( "SELECT body FROM session_queue WHERE session_id=?1 AND id=?2", params![ session.to_string(), id ], |row| row.get( 0 ) ) { Ok( body ) => body, Err( rusqlite::Error::QueryReturnedNoRows ) => return Err( AgentError::NotFound( "排队消息".into() ) ), Err( error ) => return Err( db::failure( error ) ) };
	decode( &body )
}

fn decode( body: &str ) -> Result< Body, AgentError > {
	match serde_json::from_str::< Body >( body ) { Ok( body ) if body.message.is_user() => Ok( body ), Ok( _ ) | Err( _ ) => Err( AgentError::Storage( "排队消息必须是有效的用户输入".into() ) ) }
}

impl SqliteStore {
	pub async fn queue_add( &self, session: SessionId, message: Message, mode: QueuedInputMode ) -> Result< Value, AgentError > {
		self.queue_input( session, message, mode, None ).await
	}
	pub async fn queue_input( &self, session: SessionId, message: Message, mode: QueuedInputMode, draft: Option< uuid::Uuid > ) -> Result< Value, AgentError > {
		if !message.is_user() || message.text().len() > 1024 * 1024 { return Err( AgentError::InvalidInput( "仅可排队用户输入，正文最多1MiB".into() ) ); }
		let body = match serde_json::to_string( &Body { mode, message } ) { Ok( value ) if value.len() <= 4 * 1024 * 1024 => value, Ok( _ ) => return Err( AgentError::LimitExceeded( "排队消息最多4MiB".into() ) ), Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = sessions::require_session( &transaction, session ) { return Err( error ); }
			if let Some( revision ) = draft && let Err( error ) = crate::drafts::transfer( &transaction, session, revision, false ) { return Err( error ); }
			let ( count, size, maximum ): ( i64, i64, i64 ) = match transaction.query_row( "SELECT COUNT(*),COALESCE(SUM(length(CAST(body AS BLOB))),0),COALESCE(MAX(position),0) FROM session_queue WHERE session_id=?1", [ session.to_string() ], |row| { let count = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let size = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let maximum = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; Ok( ( count, size, maximum ) ) } ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if count >= 64 || size.saturating_add( body.len() as i64 ) > 16 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "单会话队列最多64条、16MiB".into() ) ); }
			let position = match maximum.checked_add( 1 ) { Some( value ) => value, None => return Err( AgentError::LimitExceeded( "队列序号溢出".into() ) ) }; let id = uuid::Uuid::new_v4().to_string(); let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = transaction.execute( "INSERT INTO session_queue(id,session_id,position,body,created_at) VALUES (?1,?2,?3,?4,?5)", params![ id, session.to_string(), position, body, now ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); } Ok( json!( { "id": id, "mode": mode, "position": position, "status": "pending" } ) )
		} ).await
	}
	pub async fn queue_list( &self, session: SessionId ) -> Result< Value, AgentError > {
		self.run( move |connection| {
			if let Err( error ) = sessions::require_session( connection, session ) { return Err( error ); }
			let mut statement = match connection.prepare( "SELECT id,position,body,created_at FROM session_queue WHERE session_id=?1 ORDER BY position,id" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let mut rows = match statement.query( [ session.to_string() ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let mut entries = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let id: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let position: i64 = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let body: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let created_at: i64 = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let body = match decode( &body ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				entries.push( json!( { "id": id, "mode": body.mode, "text": body.message.text(), "has_attachments": matches!( body.message, Message::UserRich { .. } ), "position": position, "created_at": created_at } ) );
			} Ok( json!( entries ) )
		} ).await
	}
	pub async fn queue_remove( &self, session: SessionId, id: &str ) -> Result< Value, AgentError > { let id = id.to_owned(); self.run( move |connection| { match connection.execute( "DELETE FROM session_queue WHERE session_id=?1 AND id=?2", params![ session.to_string(), id ] ) { Ok( count ) => Ok( json!( { "removed": count == 1 } ) ), Err( error ) => Err( db::failure( error ) ) } } ).await }
	pub async fn queue_edit( &self, session: SessionId, id: &str, text: &str, expected_text: &str ) -> Result< Value, AgentError > {
		if text.len() > 1024 * 1024 { return Err( AgentError::LimitExceeded( "排队消息正文最多1MiB".into() ) ); }
		let ( id, text, expected_text ) = ( id.to_owned(), text.to_owned(), expected_text.to_owned() );
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut body = match read( &transaction, session, &id ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if body.message.text() != expected_text { return Err( AgentError::Busy( "待发消息已被修改，请刷新后重试".into() ) ); }
			match &mut body.message {
				Message::User { content } => { if text.trim().is_empty() { return Err( AgentError::InvalidInput( "正文不能为空".into() ) ); } *content = text; },
				Message::UserRich { content, attachments } => { if text.trim().is_empty() && attachments.is_empty() { return Err( AgentError::InvalidInput( "正文与附件不能同时为空".into() ) ); } *content = text; },
				_ => return Err( AgentError::Storage( "排队消息不是用户输入".into() ) ),
			}
			let encoded = match serde_json::to_string( &body ) { Ok( value ) if value.len() <= 4 * 1024 * 1024 => value, Ok( _ ) => return Err( AgentError::LimitExceeded( "排队消息最多4MiB".into() ) ), Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
			let other_size: i64 = match transaction.query_row( "SELECT COALESCE(SUM(length(CAST(body AS BLOB))),0) FROM session_queue WHERE session_id=?1 AND id<>?2", params![ session.to_string(), id ], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if other_size.saturating_add( encoded.len() as i64 ) > 16 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "单会话队列最多16MiB".into() ) ); }
			if let Err( error ) = transaction.execute( "UPDATE session_queue SET body=?1 WHERE session_id=?2 AND id=?3", params![ encoded, session.to_string(), id ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); } Ok( json!( { "id": id, "updated": true } ) )
		} ).await
	}
	pub async fn queue_move( &self, session: SessionId, id: &str, position: usize ) -> Result< Value, AgentError > {
		let id = id.to_owned(); self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut ids = Vec::< String >::new();
			{
				let mut statement = match transaction.prepare( "SELECT id FROM session_queue WHERE session_id=?1 ORDER BY position,id" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let mut rows = match statement.query( [ session.to_string() ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				loop { let row = match rows.next() { Ok( Some( value ) ) => value, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) }; let entry = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; ids.push( entry ); }
			}
			let previous = match ids.iter().position( |entry| entry == &id ) { Some( value ) => value, None => return Err( AgentError::NotFound( "排队消息".into() ) ) };
			if !( 1..=ids.len() ).contains( &position ) { return Err( AgentError::InvalidInput( format!( "位置必须为1到{}", ids.len() ) ) ); }
			let entry = ids.remove( previous ); ids.insert( position - 1, entry );
			for ( index, entry ) in ids.iter().enumerate() { if let Err( error ) = transaction.execute( "UPDATE session_queue SET position=?1 WHERE session_id=?2 AND id=?3", params![ ( index + 1 ) as i64, session.to_string(), entry ] ) { return Err( db::failure( error ) ); } }
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); } Ok( json!( { "id": id, "position": position } ) )
		} ).await
	}
	pub async fn queue_clear( &self, session: SessionId ) -> Result< Value, AgentError > {
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = sessions::require_session( &transaction, session ) { return Err( error ); }
			let removed = match transaction.execute( "DELETE FROM session_queue WHERE session_id=?1", [ session.to_string() ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); } Ok( json!( { "removed": removed } ) )
		} ).await
	}
	pub(crate) async fn queue_message( &self, session: SessionId, id: &str ) -> Result< Message, AgentError > { let id = id.to_owned(); self.run( move |connection| { match read( connection, session, &id ) { Ok( body ) => Ok( body.message ), Err( error ) => Err( error ) } } ).await }
	pub(crate) async fn queue_begin( &self, session: SessionId, turn: TurnId, id: &str, expected: &Message ) -> Result< Vec< Message >, AgentError > {
		let id = id.to_owned(); let expected = expected.clone(); self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = crate::management::idle( &transaction, session ) { return Err( error ); }
			let input = match read( &transaction, session, &id ) { Ok( value ) => value.message, Err( error ) => return Err( error ) };
			if input != expected { return Err( AgentError::Busy( "待发消息已被修改，请重新检查后发送".into() ) ); }
			let mut messages = match sessions::read_messages( &transaction, session, None ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			match sessions::pending_calls( &messages ) { Ok( pending ) if pending.is_empty() => {}, Ok( _ ) => return Err( AgentError::Storage( "存在未恢复的工具调用".into() ) ), Err( error ) => return Err( error ) }
			let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = transaction.execute( "INSERT INTO turns(id,session_id,status,started_at) VALUES (?1,?2,'running',?3)", params![ turn.to_string(), session.to_string(), now ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = sessions::insert_message( &transaction, session, turn, &input ) { return Err( error ); }
			if let Err( error ) = transaction.execute( "DELETE FROM session_queue WHERE session_id=?1 AND id=?2", params![ session.to_string(), id ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.execute( "UPDATE sessions SET updated_at=?1 WHERE id=?2", params![ now, session.to_string() ] ) { return Err( db::failure( error ) ); }
			messages.push( input ); if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); } Ok( messages )
		} ).await
	}
	pub(crate) async fn queue_steering( &self, session: SessionId, turn: TurnId ) -> Result< Vec< Message >, AgentError > {
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = sessions::require_turn( &transaction, session, turn ) { return Err( error ); }
			let history = match sessions::read_messages( &transaction, session, Some( turn ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			match sessions::pending_calls( &history ) { Ok( pending ) if pending.is_empty() => {}, Ok( _ ) => return Err( AgentError::Busy( "等待整批工具结果落库后才能采用补充输入".into() ) ), Err( error ) => return Err( error ) }
			let mut messages = Vec::new(); let mut ids = Vec::new();
			{
				let mut statement = match transaction.prepare( "SELECT id,body FROM session_queue WHERE session_id=?1 AND json_extract(body,'$.mode')='steer' ORDER BY position,id" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let mut rows = match statement.query( [ session.to_string() ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				loop { let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) }; let id: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let body: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let body = match decode( &body ) { Ok( value ) => value, Err( error ) => return Err( error ) }; ids.push( id ); messages.push( body.message ); }
			}
			for message in &messages { if let Err( error ) = sessions::insert_message( &transaction, session, turn, message ) { return Err( error ); } }
			for id in ids { if let Err( error ) = transaction.execute( "DELETE FROM session_queue WHERE session_id=?1 AND id=?2", params![ session.to_string(), id ] ) { return Err( db::failure( error ) ); } }
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); } Ok( messages )
		} ).await
	}
}
