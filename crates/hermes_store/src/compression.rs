//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/compression.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:49:00 Sun

use async_trait::async_trait;
use hermes_core::{ AgentError, CompressionCheckpoint, CompressionStore, Message, SessionId, validate_compression_checkpoint };
use rusqlite::{ Connection, TransactionBehavior, params };
use crate::{ SqliteStore, db };

fn read_checkpoint( connection: &Connection, session: SessionId ) -> Result< Option< CompressionCheckpoint >, AgentError > {
	let mut statement = match connection.prepare( "SELECT through_messages, source_digest, summary FROM context_checkpoints WHERE session_id = ?1" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [ session.to_string() ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => return Ok( None ), Err( error ) => return Err( db::failure( error ) ) };
	let through_messages: i64 = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let through_messages = match usize::try_from( through_messages ) { Ok( value ) => value, Err( _ ) => return Err( AgentError::Storage( "压缩检查点消息数量无效".into() ) ) };
	let source_digest = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let summary = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	Ok( Some( CompressionCheckpoint { through_messages, source_digest, summary } ) )
}

#[ async_trait ]
impl CompressionStore for SqliteStore {
	async fn load_checkpoint( &self, session: SessionId ) -> Result< Option< CompressionCheckpoint >, AgentError > {
		self.run( move | connection | read_checkpoint( connection, session ) ).await
	}

	async fn save_checkpoint( &self, session: SessionId, previous: Option< &CompressionCheckpoint >, checkpoint: &CompressionCheckpoint ) -> Result< (), AgentError > {
		let previous = previous.cloned();
		let checkpoint = checkpoint.clone();
		self.run( move | connection | {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let current = match read_checkpoint( &transaction, session ) { Ok( checkpoint ) => checkpoint, Err( error ) => return Err( error ) };
			if current.as_ref() != Some( &checkpoint ) && current != previous { return Err( AgentError::Busy( "压缩检查点已被另一操作更新，请重新读取会话".into() ) ); }
			if let Some( current ) = &current && checkpoint.through_messages < current.through_messages { return Err( AgentError::Storage( "拒绝将压缩检查点倒退".into() ) ); }
			let messages = {
				let mut statement = match transaction.prepare( "SELECT body FROM messages WHERE session_id = ?1 ORDER BY sequence" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
				let mut rows = match statement.query( [ session.to_string() ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
				let mut messages = Vec::< Message >::new();
				loop {
					let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
					let body: String = match row.get( 0 ) { Ok( body ) => body, Err( error ) => return Err( db::failure( error ) ) };
					let message = match crate::objects::decode( &transaction, &body ) { Ok( message ) => message, Err( error ) => return Err( AgentError::Storage( format!( "压缩来源消息格式无效：{error}" ) ) ) };
					messages.push( message );
				}
				messages
			};
			if let Err( error ) = validate_compression_checkpoint( &checkpoint, &messages ) { return Err( error ); }
			let count = match i64::try_from( checkpoint.through_messages ) { Ok( count ) => count, Err( _ ) => return Err( AgentError::Storage( "压缩检查点消息数量超出范围".into() ) ) };
			if let Err( error ) = transaction.execute( "INSERT INTO context_checkpoints(session_id, through_messages, source_digest, summary) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(session_id) DO UPDATE SET through_messages = excluded.through_messages, source_digest = excluded.source_digest, summary = excluded.summary", params![ session.to_string(), count, checkpoint.source_digest, checkpoint.summary ] ) { return Err( db::failure( error ) ); }
			match transaction.commit() { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}
}

#[ cfg( test ) ]
#[ path = "compression_tests.rs" ]
mod tests;
