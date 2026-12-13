//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/fact_search.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:15:46 Mon

use std::collections::{ BTreeMap, BTreeSet };
use hermes_core::AgentError;
use rusqlite::{ Connection, Row, TransactionBehavior, params };
use serde::{ Deserialize, Serialize };
use crate::{ SqliteStore, db, hrr };

#[ path = "fact_graph.rs" ]
mod graph;
pub use graph::{ FactGraphAction, initialize_fact_graph };
pub(crate) use graph::{ import_entity, synchronize_fact };
pub(crate) fn get_record( connection: &Connection, id: &str ) -> Result< FactRecord, AgentError > { graph::fact( connection, id ) }

pub const FACT_SEARCH_SCHEMA: &str = "
	CREATE TABLE fact_metadata(id TEXT PRIMARY KEY NOT NULL REFERENCES facts(id) ON DELETE CASCADE, category TEXT NOT NULL DEFAULT 'general', tags TEXT NOT NULL DEFAULT '', trust_score REAL NOT NULL DEFAULT 0.5 CHECK(trust_score >= 0 AND trust_score <= 1), entities TEXT NOT NULL DEFAULT '[]', hrr_vector BLOB, created_at INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL DEFAULT 0);
	INSERT INTO fact_metadata(id) SELECT id FROM facts;
	CREATE VIRTUAL TABLE facts_rank_fts USING fts5(id UNINDEXED, content, tags);
	INSERT INTO facts_rank_fts(id,content,tags) SELECT id,content,'' FROM facts;
	CREATE TRIGGER facts_rank_insert AFTER INSERT ON facts BEGIN INSERT INTO fact_metadata(id) VALUES(new.id); INSERT INTO facts_rank_fts(id,content,tags) VALUES(new.id,new.content,''); END;
	CREATE TRIGGER facts_rank_update AFTER UPDATE OF content ON facts BEGIN UPDATE fact_metadata SET hrr_vector=NULL WHERE id=new.id; DELETE FROM facts_rank_fts WHERE id=old.id; INSERT INTO facts_rank_fts(id,content,tags) SELECT new.id,new.content,tags FROM fact_metadata WHERE id=new.id; END;
	CREATE TRIGGER facts_rank_delete AFTER DELETE ON facts BEGIN DELETE FROM facts_rank_fts WHERE id=old.id; DELETE FROM fact_metadata WHERE id=old.id; END;
	CREATE TRIGGER facts_rank_metadata AFTER UPDATE OF tags ON fact_metadata BEGIN DELETE FROM facts_rank_fts WHERE id=new.id; INSERT INTO facts_rank_fts(id,content,tags) SELECT new.id,content,new.tags FROM facts WHERE id=new.id; END;
	CREATE INDEX fact_metadata_category ON fact_metadata(category,trust_score);
";

fn default_category() -> String { "general".into() }
fn default_trust() -> f64 { 0.5 }
fn default_limit() -> usize { 10 }

#[ derive( Clone, Debug, Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct FactRecord {
	pub id: String,
	pub content: String,
	#[ serde( default = "default_category" ) ]
	pub category: String,
	#[ serde( default ) ]
	pub tags: String,
	#[ serde( default = "default_trust" ) ]
	pub trust_score: f64,
	#[ serde( default ) ]
	pub entities: Vec< String >,
}

#[ derive( Clone, Copy, Debug, Default, Serialize, Deserialize ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum FactSearchMode { #[ default ] Lexical, Hybrid }

#[ derive( Debug, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct FactQuery {
	pub query: String,
	#[ serde( default ) ]
	pub category: Option< String >,
	#[ serde( default ) ]
	pub min_trust: f64,
	#[ serde( default = "default_limit" ) ]
	pub limit: usize,
	#[ serde( default ) ]
	pub mode: FactSearchMode,
	#[ serde( default ) ]
	pub half_life_days: Option< u32 >,
}

#[ derive( Debug, Serialize ) ]
pub struct RankedFact {
	#[ serde( flatten ) ]
	pub fact: FactRecord,
	pub score: f64,
	pub matched_by: Vec< String >,
	pub hrr_similarity: Option< f64 >,
}

struct Candidate { fact: FactRecord, vector: Option< Vec< u8 > >, updated_at: i64, fts: f64, reasons: Vec< String > }

pub(crate) fn validate_record( fact: &FactRecord ) -> Result< (), AgentError > {
	if fact.id.trim().is_empty() || fact.id.len() > 256 || fact.content.trim().is_empty() || fact.content.len() > 65536 || fact.category.len() > 256 || fact.tags.len() > 8192 || !fact.trust_score.is_finite() || !( 0.0..=1.0 ).contains( &fact.trust_score ) || fact.entities.len() > 64 || fact.entities.iter().any( |value| value.is_empty() || value.len() > 256 ) { return Err( AgentError::InvalidInput( "事实字段长度、实体或信任分数无效".into() ) ); }
	Ok( () )
}

pub(crate) fn put_record( connection: &Connection, fact: &FactRecord, now: i64, vector: &[ u8 ] ) -> Result< (), AgentError > {
	let old_category: Option< String > = match connection.query_row( "SELECT category FROM fact_metadata WHERE id=?1", [ &fact.id ], |row| row.get( 0 ) ) { Ok( value ) => Some( value ), Err( rusqlite::Error::QueryReturnedNoRows ) => None, Err( error ) => return Err( db::failure( error ) ) };
	let entities = match serde_json::to_string( &fact.entities ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
	if let Err( error ) = connection.execute( "INSERT INTO facts(id,content) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET content=excluded.content", params![ fact.id, fact.content ] ) { return Err( db::failure( error ) ); }
	if let Err( error ) = connection.execute( "UPDATE fact_metadata SET category=?2,tags=?3,trust_score=?4,entities=?5,hrr_vector=?6,created_at=CASE WHEN created_at=0 THEN ?7 ELSE created_at END,updated_at=?7 WHERE id=?1", params![ fact.id, fact.category, fact.tags, fact.trust_score, entities, vector, now ] ) { return Err( db::failure( error ) ); }
	synchronize_fact( connection, fact, old_category.as_deref(), now )
}

fn tokens( text: &str ) -> BTreeSet< String > {
	let text = text.to_lowercase();
	let mut output = BTreeSet::new();
	for word in text.split( |value: char| !( value.is_ascii_alphanumeric() || matches!( value, '_' | '#' | '.' ) ) ) { if !word.is_empty() { output.insert( word.to_owned() ); } }
	let mut previous = None;
	for value in text.chars() {
		if ( '\u{4e00}'..='\u{9fff}' ).contains( &value ) {
			output.insert( value.to_string() );
			if let Some( previous ) = previous { output.insert( format!( "{previous}{value}" ) ); }
			previous = Some( value );
		} else { previous = None; }
	}
	output
}

fn ranking_tokens( text: &str, mode: FactSearchMode ) -> BTreeSet< String > {
	match mode {
		FactSearchMode::Lexical => tokens( text ),
		FactSearchMode::Hybrid => text.to_lowercase().split_whitespace().map( |word| word.trim_matches( [ '.', ',', ';', ':', '!', '?', '"', '\'', '(', ')', '[', ']', '{', '}', '#', '@', '<', '>' ] ) ).filter( |word| !word.is_empty() ).map( str::to_owned ).collect(),
	}
}

fn fts_expression( query: &str ) -> String {
	query.split( |value: char| !( value.is_ascii_alphanumeric() || matches!( value, '_' | '#' | '.' | '+' | '-' ) ) ).filter( |word| word.len() >= 2 ).take( 12 ).map( |word| format!( "\"{word}\"" ) ).collect::< Vec< _ > >().join( " OR " )
}

fn decode_candidate( row: &Row< '_ >, reason: &str ) -> Result< Candidate, AgentError > {
	let id = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let content = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let category = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let tags = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let trust_score = match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let entities: String = match row.get( 5 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let entities = match serde_json::from_str( &entities ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
	let vector = match row.get( 6 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let updated_at = match row.get( 7 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let fts = match row.get::< _, f64 >( 8 ) { Ok( value ) => value.abs(), Err( error ) => return Err( db::failure( error ) ) };
	Ok( Candidate { fact: FactRecord { id, content, category, tags, trust_score, entities }, vector, updated_at, fts, reasons: vec![ reason.into() ] } )
}

impl SqliteStore {
	pub async fn fact_put_record( &self, fact: FactRecord ) -> Result< FactRecord, AgentError > {
		if let Err( error ) = validate_record( &fact ) { return Err( error ); }
		self.run( move |connection| {
			let vector = hrr::encode( &hrr::fact( &fact.content, &fact.entities ) );
			let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = put_record( &transaction, &fact, now, &vector ) { return Err( error ); }
			let fact = match graph::fact( &transaction, &fact.id ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( fact )
		} ).await
	}

	pub async fn fact_search_ranked( &self, query: FactQuery ) -> Result< Vec< RankedFact >, AgentError > {
		if query.query.trim().is_empty() || query.query.len() > 4096 || !( 1..=100 ).contains( &query.limit ) || !query.min_trust.is_finite() || !( 0.0..=1.0 ).contains( &query.min_trust ) || matches!( query.half_life_days, Some( 0 | 36501.. ) ) { return Err( AgentError::InvalidInput( "事实查询为空、过长，或数量/信任分数/半衰期无效".into() ) ); }
		self.run( move |connection| {
			let expression = fts_expression( &query.query );
			let limit = ( query.limit * 3 ) as i64;
			let mut candidates = BTreeMap::new();
			for ( sql, term, reason ) in [
				( "SELECT f.id,f.content,m.category,m.tags,m.trust_score,m.entities,m.hrr_vector,m.updated_at,bm25(facts_rank_fts) FROM facts_rank_fts JOIN facts f ON f.id=facts_rank_fts.id JOIN fact_metadata m ON m.id=f.id WHERE facts_rank_fts MATCH ?1 AND (?2 IS NULL OR m.category=?2) AND m.trust_score>=?3 ORDER BY bm25(facts_rank_fts),f.id LIMIT ?4", expression.as_str(), "fts" ),
				( "SELECT f.id,f.content,m.category,m.tags,m.trust_score,m.entities,m.hrr_vector,m.updated_at,0.0 FROM facts f JOIN fact_metadata m ON m.id=f.id WHERE (instr(lower(f.content),lower(?1))>0 OR instr(lower(m.tags),lower(?1))>0 OR instr(lower(f.id),lower(?1))>0) AND (?2 IS NULL OR m.category=?2) AND m.trust_score>=?3 ORDER BY m.trust_score DESC,f.id LIMIT ?4", query.query.as_str(), "literal" ),
			] {
				if term.is_empty() { continue; }
				let mut statement = match connection.prepare( sql ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let mut rows = match statement.query( params![ term, query.category, query.min_trust, limit ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				loop {
					let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
					let candidate = match decode_candidate( row, reason ) { Ok( value ) => value, Err( error ) => return Err( error ) };
					match candidates.get_mut( &candidate.fact.id ) { Some( Candidate { reasons, .. } ) => reasons.push( reason.into() ), None => { candidates.insert( candidate.fact.id.clone(), candidate ); } }
				}
			}
			let query_tokens = ranking_tokens( &query.query, query.mode );
			let max_rank = candidates.values().map( |value| value.fts ).fold( 1e-6_f64, f64::max );
			let query_vector = if matches!( query.mode, FactSearchMode::Hybrid ) { Some( hrr::text( &query.query ) ) } else { None };
			let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			let mut output = Vec::new();
			for candidate in candidates.into_values() {
				let mut fact_tokens = ranking_tokens( &candidate.fact.content, query.mode );
				fact_tokens.extend( ranking_tokens( &candidate.fact.tags, query.mode ) );
				let overlap = query_tokens.intersection( &fact_tokens ).count() as f64;
				let hrr_similarity = match ( &query_vector, &candidate.vector ) { ( Some( query ), Some( bytes ) ) => match hrr::decode( bytes ) { Some( vector ) => Some( ( hrr::similarity( query, &vector ) + 1.0 ) * 0.5 ), None => None }, _ => None };
				let mut score = match query.mode {
					FactSearchMode::Lexical => {
						let proportion = if query_tokens.is_empty() { 0.0 } else { overlap / query_tokens.len() as f64 };
						let bonus = if candidate.fact.content.to_lowercase().contains( &query.query.to_lowercase() ) { 0.25 } else { 0.0 };
						( 0.45 + 0.55 * proportion ) * candidate.fact.trust_score + bonus
					},
					FactSearchMode::Hybrid => {
						let union = query_tokens.union( &fact_tokens ).count();
						let jaccard = if union == 0 { 0.0 } else { overlap / union as f64 };
						let similarity = match hrr_similarity { Some( value ) => value, None => 0.5 };
						( 0.4 * candidate.fts / max_rank + 0.3 * jaccard + 0.3 * similarity ) * candidate.fact.trust_score
					},
				};
				if let Some( half_life ) = query.half_life_days && candidate.updated_at > 0 { let age_days = now.saturating_sub( candidate.updated_at ).max( 0 ) as f64 / 86400000.0; score *= 0.5_f64.powf( age_days / f64::from( half_life ) ); }
				output.push( RankedFact { fact: candidate.fact, score, matched_by: candidate.reasons, hrr_similarity } );
			}
			output.sort_by( |left, right| right.score.total_cmp( &left.score ).then_with( || left.fact.id.cmp( &right.fact.id ) ) );
			output.truncate( query.limit );
			Ok( output )
		} ).await
	}
}

#[ cfg( test ) ]
#[ path = "fact_search_tests.rs" ]
mod tests;
