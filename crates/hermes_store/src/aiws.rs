//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/aiws.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:02:00 Sun

use hermes_core::AgentError;
use rusqlite::{ Connection, TransactionBehavior, params };
use serde::{ Deserialize, Serialize };
use crate::{ SqliteStore, db };

#[ derive( Debug, Clone, Serialize, Deserialize, PartialEq, Eq ) ]
pub struct Fact {
	pub id: String,
	pub content: String,
}

#[ derive( Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum FeedbackStatus { Open, Fixed, Verified }

#[ derive( Debug, Clone, Serialize, Deserialize, PartialEq, Eq ) ]
pub struct Feedback {
	pub id: String,
	pub detail: String,
	pub status: FeedbackStatus,
	pub occurrences: u64,
}

fn status_name( status: FeedbackStatus ) -> &'static str {
	match status {
		FeedbackStatus::Open => "open",
		FeedbackStatus::Fixed => "fixed",
		FeedbackStatus::Verified => "verified",
	}
}

fn read_feedback( connection: &Connection, id: &str ) -> Result< Feedback, AgentError > {
	let mut statement = match connection.prepare( "SELECT id, detail, status, occurrences FROM feedback WHERE id = ?1" ) {
		Ok( statement ) => statement,
		Err( error ) => return Err( db::failure( error ) ),
	};
	let mut rows = match statement.query( [ id ] ) {
		Ok( rows ) => rows,
		Err( error ) => return Err( db::failure( error ) ),
	};
	let row = match rows.next() {
		Ok( Some( row ) ) => row,
		Ok( None ) => return Err( AgentError::NotFound( format!( "反馈 {id}" ) ) ),
		Err( error ) => return Err( db::failure( error ) ),
	};
	decode_feedback( row )
}

fn decode_feedback( row: &rusqlite::Row< '_ > ) -> Result< Feedback, AgentError > {
	let id = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let detail = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let status: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let status = match status.as_str() {
		"open" => FeedbackStatus::Open,
		"fixed" => FeedbackStatus::Fixed,
		"verified" => FeedbackStatus::Verified,
		_ => return Err( AgentError::Storage( format!( "未知反馈状态：{status}" ) ) ),
	};
	let occurrences: i64 = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let occurrences = match u64::try_from( occurrences ) {
		Ok( value ) if( value > 0 ) => value,
		_ => return Err( AgentError::Storage( "反馈次数无效".into() ) ),
	};
	Ok( Feedback { id, detail, status, occurrences } )
}

impl SqliteStore {
	pub async fn fact_put( &self, id: &str, content: &str ) -> Result< Fact, AgentError > {
		if( id.trim().is_empty() || content.trim().is_empty() ) { return Err( AgentError::InvalidInput( "事实 ID 和内容不能为空".into() ) ); }
		let fact = Fact { id: id.to_owned(), content: content.to_owned() };
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut record = match crate::fact_search::get_record( &transaction, &fact.id ) { Ok( value ) => value, Err( AgentError::NotFound( _ ) ) => crate::FactRecord { id: fact.id.clone(), content: fact.content.clone(), category: "general".into(), tags: String::new(), trust_score: 0.5, entities: Vec::new() }, Err( error ) => return Err( error ) };
			record.content = fact.content.clone(); record.entities.clear();
			if let Err( error ) = crate::fact_search::validate_record( &record ) { return Err( error ); }
			let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = crate::fact_search::put_record( &transaction, &record, now, &[] ) { return Err( error ); }
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( fact )
		} ).await
	}

	pub async fn fact_search( &self, query: &str, limit: usize ) -> Result< Vec< Fact >, AgentError > {
		if( limit == 0 ) { return Ok( Vec::new() ); }
		if( limit > 1000 ) { return Err( AgentError::InvalidInput( "事实查询上限不能超过 1000".into() ) ); }
		let limit = match i64::try_from( limit ) {
			Ok( limit ) => limit,
			Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ),
		};
		let query = query.to_owned();
		self.run( move |connection| {
			let mut statement = match connection.prepare( "SELECT id, content FROM facts WHERE ?1 = '' OR instr(lower(id), lower(?1)) > 0 OR instr(lower(content), lower(?1)) > 0 ORDER BY id LIMIT ?2" ) {
				Ok( statement ) => statement,
				Err( error ) => return Err( db::failure( error ) ),
			};
			let mut rows = match statement.query( params![ query, limit ] ) {
				Ok( rows ) => rows,
				Err( error ) => return Err( db::failure( error ) ),
			};
			let mut facts = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let id = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let content = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				facts.push( Fact { id, content } );
			}
			Ok( facts )
		} ).await
	}

	pub async fn feedback_record( &self, id: &str, detail: &str ) -> Result< Feedback, AgentError > {
		if( id.trim().is_empty() || detail.trim().is_empty() ) { return Err( AgentError::InvalidInput( "反馈 ID 和内容不能为空".into() ) ); }
		let id = id.to_owned();
		let detail = detail.to_owned();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) {
				Ok( transaction ) => transaction,
				Err( error ) => return Err( db::failure( error ) ),
			};
			let changed = match transaction.execute( "INSERT INTO feedback(id, detail, status, occurrences) VALUES (?1, ?2, 'open', 1) ON CONFLICT(id) DO UPDATE SET detail = excluded.detail, status = 'open', occurrences = feedback.occurrences + 1 WHERE feedback.occurrences < 9223372036854775807", params![ id, detail ] ) {
				Ok( changed ) => changed,
				Err( error ) => return Err( db::failure( error ) ),
			};
			if( changed != 1 ) { return Err( AgentError::Storage( "反馈次数已达到存储上限".into() ) ); }
			let feedback = match read_feedback( &transaction, &id ) {
				Ok( feedback ) => feedback,
				Err( error ) => return Err( error ),
			};
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( feedback )
		} ).await
	}

	pub async fn feedback_list( &self ) -> Result< Vec< Feedback >, AgentError > {
		self.run( |connection| {
			let mut statement = match connection.prepare( "SELECT id, detail, status, occurrences FROM feedback ORDER BY id" ) {
				Ok( statement ) => statement,
				Err( error ) => return Err( db::failure( error ) ),
			};
			let mut rows = match statement.query( [] ) {
				Ok( rows ) => rows,
				Err( error ) => return Err( db::failure( error ) ),
			};
			let mut feedback = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				match decode_feedback( row ) {
					Ok( item ) => feedback.push( item ),
					Err( error ) => return Err( error ),
				}
			}
			Ok( feedback )
		} ).await
	}

	pub async fn feedback_set_status( &self, id: &str, status: FeedbackStatus ) -> Result< Feedback, AgentError > {
		let id = id.to_owned();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) {
				Ok( transaction ) => transaction,
				Err( error ) => return Err( db::failure( error ) ),
			};
			let mut feedback = match read_feedback( &transaction, &id ) {
				Ok( feedback ) => feedback,
				Err( error ) => return Err( error ),
			};
			if( matches!( ( feedback.status, status ), ( FeedbackStatus::Open, FeedbackStatus::Verified ) ) ) { return Err( AgentError::InvalidInput( "反馈必须先标记 fixed，再显式验证为 verified".into() ) ); }
			if let Err( error ) = transaction.execute( "UPDATE feedback SET status = ?1 WHERE id = ?2", params![ status_name( status ), id ] ) { return Err( db::failure( error ) ); }
			feedback.status = status;
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( feedback )
		} ).await
	}
}
