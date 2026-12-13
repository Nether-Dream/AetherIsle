//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/usage.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 03:15:00 Mon

use hermes_core::{ AgentError, CostStatus, ModelCost, ModelUsage, SessionId };
use rusqlite::params;
use crate::{ SqliteStore, db, sessions };

pub(crate) const USAGE_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS auxiliary_usage(sequence INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL REFERENCES sessions(id), purpose TEXT NOT NULL, body TEXT NOT NULL, created_at INTEGER NOT NULL); CREATE INDEX IF NOT EXISTS auxiliary_usage_session ON auxiliary_usage(session_id,sequence);";

impl SqliteStore {
	pub async fn record_auxiliary_usage( &self, session: SessionId, purpose: &str, usage: &ModelUsage ) -> Result< (), AgentError > {
		let purpose = purpose.to_owned();
		if purpose.is_empty() || purpose.len() > 64 { return Err( AgentError::InvalidInput( "用量用途必须为1..64字节".into() ) ); }
		let body = match serde_json::to_string( usage ) { Ok( body ) => body, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
		self.run( move |connection| {
			if let Err( error ) = sessions::require_session( connection, session ) { return Err( error ); }
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			match connection.execute( "INSERT INTO auxiliary_usage(session_id,purpose,body,created_at) VALUES (?1,?2,?3,?4)", params![ session.to_string(), purpose, body, now ] ) { Ok( _ ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}
}

// Monetary values remain decimal strings. Unknown components never become zero.
fn decimal( value: &str ) -> Option< i128 > {
	let mut split = value.split( '.' );
	let whole = match split.next() { Some( whole ) if !whole.is_empty() && whole.bytes().all( |byte| byte.is_ascii_digit() ) => whole, _ => return None };
	let fraction = match split.next() { Some( fraction ) if fraction.len() <= 18 && fraction.bytes().all( |byte| byte.is_ascii_digit() ) => fraction, None => "", _ => return None };
	if split.next().is_some() { return None; }
	let whole: i128 = match whole.parse() { Ok( whole ) => whole, Err( _ ) => return None };
	let mut result = match whole.checked_mul( 1_000_000_000_000_000_000 ) { Some( result ) => result, None => return None };
	if !fraction.is_empty() {
		let part: i128 = match fraction.parse() { Ok( part ) => part, Err( _ ) => return None };
		let scaled = match part.checked_mul( 10i128.pow( ( 18 - fraction.len() ) as u32 ) ) { Some( scaled ) => scaled, None => return None };
		result = match result.checked_add( scaled ) { Some( result ) => result, None => return None };
	}
	Some( result )
}

pub(crate) fn sum_cost( left: Option< &ModelCost >, right: Option< &ModelCost > ) -> Option< ModelCost > {
	if left.is_none() && right.is_none() { return None; }
	let amount = match ( left.and_then( |cost| cost.amount_usd.as_deref() ).and_then( decimal ), right.and_then( |cost| cost.amount_usd.as_deref() ).and_then( decimal ) ) { ( Some( left ), Some( right ) ) => left.checked_add( right ), _ => None };
	let mut notes = Vec::new();
	for cost in [ left, right ].into_iter().flatten() { for note in &cost.notes { if !notes.contains( note ) { notes.push( note.clone() ); } } }
	let known = matches!( ( left, right ), ( Some( left ), Some( right ) ) if left.status == CostStatus::Known && right.status == CostStatus::Known );
	let amount_usd = amount.map( |value| {
		let whole = value / 1_000_000_000_000_000_000;
		let fraction = format!( "{:018}", value % 1_000_000_000_000_000_000 );
		let fraction = fraction.trim_end_matches( '0' );
		if fraction.is_empty() { whole.to_string() } else { format!( "{whole}.{fraction}" ) }
	} );
	let status = if amount_usd.is_none() { notes.push( "至少一项费用未知、数值无效或超出可累计范围，合计不显示为零".into() ); CostStatus::Unknown } else if known { CostStatus::Known } else { CostStatus::Partial };
	Some( ModelCost { amount_usd, status, source: "request_ledger".into(), pricing_version: None, notes } )
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	fn cost( value: &str ) -> ModelCost { ModelCost { amount_usd: Some( value.into() ), status: CostStatus::Known, source: "fixture".into(), pricing_version: None, notes: Vec::new() } }
	#[ test ]
	fn money_is_exact_and_missing_is_not_zero() {
		let result = match sum_cost( Some( &cost( "0.1" ) ), Some( &cost( "0.2" ) ) ) { Some( result ) => result, None => panic!( "missing total" ) };
		assert_eq!( result.amount_usd.as_deref(), Some( "0.3" ) );
		assert_eq!( result.status, CostStatus::Known );
		let unknown = match sum_cost( Some( &cost( "1" ) ), None ) { Some( result ) => result, None => panic!( "missing status" ) };
		assert!( unknown.amount_usd.is_none() );
		assert_eq!( unknown.status, CostStatus::Unknown );
		assert_eq!( decimal( "NaN" ), None );
		assert_eq!( decimal( "-1" ), None );
	}
}
