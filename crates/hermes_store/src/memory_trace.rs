//! ::  Project Path  ->  AetherIsle :: crates/hermes_store/src/memory_trace.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15

use crate::{ SqliteStore, db };
use hermes_core::{ AgentError, SessionId, TurnId };
use serde_json::Value;

// 仅在显式启用后按需建表。绑定原回合，删除回合时一并清除。每个档案只留最近 256 次。
impl SqliteStore {
	pub async fn record_memory_trace( &self, session: SessionId, turn: TurnId, data: Value ) -> Result< (), AgentError > {
		let body = data.to_string();
		if body.len() > 8192 { return Err( AgentError::LimitExceeded( "记忆诊断超过 8 KiB".into() ) ); }
		self.run( move |connection| {
			let tx = match connection.transaction() { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = tx.execute_batch(
				"CREATE TABLE IF NOT EXISTS memory_trace_v1 (
					seq INTEGER PRIMARY KEY, session_id TEXT NOT NULL, turn_id TEXT NOT NULL,
					at INTEGER NOT NULL DEFAULT (unixepoch()), detail TEXT NOT NULL,
					FOREIGN KEY(turn_id,session_id) REFERENCES turns(id,session_id) ON DELETE CASCADE
				);"
			) { return Err( db::failure( error ) ); }
			if let Err( error ) = tx.execute(
				"INSERT INTO memory_trace_v1(session_id,turn_id,detail) VALUES(?1,?2,?3)",
				[session.to_string(), turn.to_string(), body]
			) { return Err( db::failure( error ) ); }
			if let Err( error ) = tx.execute(
				"DELETE FROM memory_trace_v1 WHERE seq <= (SELECT seq FROM memory_trace_v1 ORDER BY seq DESC LIMIT 1 OFFSET 256)", []
			) { return Err( db::failure( error ) ); }
			match tx.commit() { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn memory_traces( &self ) -> Result< Vec< Value >, AgentError > {
		self.run( |connection| {
			match connection.table_exists( None, "memory_trace_v1" ) {
				Ok( false ) => return Ok( Vec::new() ),
				Ok( true ) => {},
				Err( error ) => return Err( db::failure( error ) ),
			}
			let mut query = match connection.prepare(
				"SELECT json_object('seq',seq,'session',session_id,'turn',turn_id,'at',at,'detail',json(detail))
				 FROM memory_trace_v1 ORDER BY seq DESC LIMIT 256"
			) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let rows = match query.query_map( [], |row| row.get::< _, String >( 0 ) ) {
				Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ),
			};
			let mut output = Vec::new();
			for row in rows {
				let raw = match row { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				match serde_json::from_str( &raw ) {
					Ok( value ) => output.push( value ),
					Err( _ ) => return Err( AgentError::Storage( "记忆诊断格式错误".into() ) ),
				}
			}
			Ok( output )
		} ).await
	}
}
