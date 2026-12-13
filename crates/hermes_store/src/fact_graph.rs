//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/fact_graph.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:42:00 Mon

use std::{ collections::BTreeSet, sync::OnceLock };
use hermes_core::AgentError;
use rusqlite::{ Connection, TransactionBehavior, params };
use serde::Deserialize;
use serde_json::{ Value, json };
use crate::{ SqliteStore, db, hrr };
use super::{ FactRecord, decode_candidate, validate_record, put_record };

pub const FACT_GRAPH_SCHEMA: &str = "
	ALTER TABLE fact_metadata ADD COLUMN retrieval_count INTEGER NOT NULL DEFAULT 0 CHECK(retrieval_count>=0);
	ALTER TABLE fact_metadata ADD COLUMN helpful_count INTEGER NOT NULL DEFAULT 0 CHECK(helpful_count>=0);
	CREATE TABLE fact_entities_graph(id TEXT PRIMARY KEY,name TEXT NOT NULL,normalized TEXT NOT NULL UNIQUE,entity_type TEXT NOT NULL,created_at INTEGER NOT NULL);
	CREATE TABLE fact_entity_aliases(normalized TEXT PRIMARY KEY,name TEXT NOT NULL,entity_id TEXT NOT NULL REFERENCES fact_entities_graph(id) ON DELETE CASCADE);
	CREATE TABLE fact_entity_links(fact_id TEXT NOT NULL REFERENCES facts(id) ON DELETE CASCADE,entity_id TEXT NOT NULL REFERENCES fact_entities_graph(id) ON DELETE CASCADE,PRIMARY KEY(fact_id,entity_id));
	CREATE INDEX fact_entity_links_entity ON fact_entity_links(entity_id,fact_id);
	CREATE TABLE fact_banks(category TEXT PRIMARY KEY,vector BLOB NOT NULL,dimensions INTEGER NOT NULL,fact_count INTEGER NOT NULL,updated_at INTEGER NOT NULL);
";

const SELECT_FACTS: &str = "SELECT f.id,f.content,m.category,m.tags,m.trust_score,m.entities,m.hrr_vector,m.updated_at,0.0 FROM facts f JOIN fact_metadata m ON m.id=f.id";

#[ derive( Debug, Deserialize ) ]
#[ serde( tag = "action", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum FactGraphAction {
	Get { id: String },
	List { category: Option< String >, min_trust: Option< f64 >, limit: Option< usize > },
	Update { id: String, content: Option< String >, category: Option< String >, tags: Option< String >, trust_delta: Option< f64 >, entities: Option< Vec< String > > },
	Remove { id: String },
	Feedback { id: String, helpful: bool },
	EntityPut { name: String, entity_type: Option< String >, #[ serde( default ) ] aliases: Vec< String > },
	Entities { query: Option< String >, limit: Option< usize > },
	Graph { entity: Option< String >, limit: Option< usize > },
	Banks { category: Option< String > },
	Probe { entity: String, category: Option< String >, limit: Option< usize > },
	Related { entity: String, category: Option< String >, limit: Option< usize > },
	Reason { entities: Vec< String >, category: Option< String >, limit: Option< usize > },
	Contradict { category: Option< String >, threshold: Option< f64 >, limit: Option< usize > },
}

fn fail( message: impl Into< String > ) -> AgentError { AgentError::InvalidInput( message.into() ) }
fn limit( value: Option< usize > ) -> Result< usize, AgentError > { match value { Some( value @ 1..=1000 ) => Ok( value ), None => Ok( 50 ), _ => Err( fail( "事实操作limit须在1..1000内" ) ) } }
fn valid_name( name: &str ) -> Result< (), AgentError > { if name.trim().is_empty() || name.len() > 256 || name.chars().any( char::is_control ) { Err( fail( "实体名称须为1..256字节且无控制字符" ) ) } else { Ok( () ) } }

fn extract_entities( content: &str ) -> Result< Vec< String >, AgentError > {
	static PATTERNS: OnceLock< Result< Vec< regex::Regex >, String > > = OnceLock::new();
	let expressions = match PATTERNS.get_or_init( || {
		let mut expressions = Vec::new();
		for pattern in [ r"\b([A-Z][a-z]+(?:\s+[A-Z][a-z]+)+)\b", r#""([^"\r\n]+)""#, r"'([^'\r\n]+)'", r"(?i)(\w+(?:\s+\w+)*)\s+(?:aka|also known as)\s+(\w+(?:\s+\w+)*)" ] { match regex::Regex::new( pattern ) { Ok( value ) => expressions.push( value ), Err( error ) => return Err( error.to_string() ) } }
		Ok( expressions )
	} ) { Ok( value ) => value, Err( error ) => return Err( fail( error ) ) };
	let mut output = Vec::new();
	let mut seen = BTreeSet::new();
	for expression in expressions {
		for captures in expression.captures_iter( content ) { for captured in captures.iter().skip( 1 ).flatten() { let name = captured.as_str().trim(); if name.len() <= 256 && !name.is_empty() && seen.insert( name.to_lowercase() ) { output.push( name.to_owned() ); } } }
	}
	if output.len() > 64 { return Err( AgentError::LimitExceeded( "单事实抽取实体超过64个".into() ) ); }
	Ok( output )
}

fn find_entity( connection: &Connection, name: &str ) -> Result< Option< ( String, String ) >, AgentError > {
	match connection.query_row( "SELECT e.id,e.name FROM fact_entities_graph e WHERE e.normalized=?1 UNION ALL SELECT e.id,e.name FROM fact_entity_aliases a JOIN fact_entities_graph e ON e.id=a.entity_id WHERE a.normalized=?1 LIMIT 1", [ name.trim().to_lowercase() ], |row| {
		let id = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; match row.get( 1 ) { Ok( name ) => Ok( ( id, name ) ), Err( error ) => Err( error ) }
	} ) { Ok( value ) => Ok( Some( value ) ), Err( rusqlite::Error::QueryReturnedNoRows ) => Ok( None ), Err( error ) => Err( db::failure( error ) ) }
}

pub(crate) fn import_entity( connection: &Connection, name: &str, entity_type: &str, aliases: &[ String ], now: i64 ) -> Result< String, AgentError > {
	if let Err( error ) = valid_name( name ) { return Err( error ); }
	if entity_type.len() > 128 || aliases.len() > 128 { return Err( fail( "实体种类或别名数量超出限制" ) ); }
	let ( id, canonical ) = match find_entity( connection, name ) {
		Ok( Some( value ) ) => value,
		Ok( None ) => {
			let id = uuid::Uuid::new_v4().to_string();
			if let Err( error ) = connection.execute( "INSERT INTO fact_entities_graph(id,name,normalized,entity_type,created_at) VALUES(?1,?2,?3,?4,?5)", params![ id, name.trim(), name.trim().to_lowercase(), entity_type, now ] ) { return Err( db::failure( error ) ); }
			( id, name.trim().to_owned() )
		},
		Err( error ) => return Err( error ),
	};
	if entity_type != "unknown" && let Err( error ) = connection.execute( "UPDATE fact_entities_graph SET entity_type=?2 WHERE id=?1", params![ id, entity_type ] ) { return Err( db::failure( error ) ); }
	for alias in aliases {
		if let Err( error ) = valid_name( alias ) { return Err( error ); }
		match find_entity( connection, alias ) { Ok( Some( ( existing, _ ) ) ) if existing != id => return Err( fail( format!( "实体别名 {alias} 已归属于其他实体，拒绝含糊合并" ) ) ), Ok( _ ) => {}, Err( error ) => return Err( error ) }
		if alias.trim().to_lowercase() != canonical.to_lowercase() && let Err( error ) = connection.execute( "INSERT INTO fact_entity_aliases(normalized,name,entity_id) VALUES(?1,?2,?3) ON CONFLICT(normalized) DO UPDATE SET name=excluded.name", params![ alias.trim().to_lowercase(), alias.trim(), id ] ) { return Err( db::failure( error ) ); }
	}
	Ok( id )
}

pub(crate) fn synchronize_fact( connection: &Connection, fact: &FactRecord, previous_category: Option< &str >, now: i64 ) -> Result< (), AgentError > {
	if let Err( error ) = synchronize_entities( connection, fact, now ) { return Err( error ); }
	if let Err( error ) = rebuild_bank( connection, &fact.category, now ) { return Err( error ); }
	if let Some( category ) = previous_category && category != fact.category && let Err( error ) = rebuild_bank( connection, category, now ) { return Err( error ); }
	Ok( () )
}

fn synchronize_entities( connection: &Connection, fact: &FactRecord, now: i64 ) -> Result< (), AgentError > {
	let mut entities = match extract_entities( &fact.content ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	entities.extend( fact.entities.iter().cloned() );
	let mut names = BTreeSet::new();
	if let Err( error ) = connection.execute( "DELETE FROM fact_entity_links WHERE fact_id=?1", [ &fact.id ] ) { return Err( db::failure( error ) ); }
	for entity in entities {
		let id = match import_entity( connection, &entity, "unknown", &[], now ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let name: String = match connection.query_row( "SELECT name FROM fact_entities_graph WHERE id=?1", [ &id ], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		names.insert( name );
		if let Err( error ) = connection.execute( "INSERT OR IGNORE INTO fact_entity_links(fact_id,entity_id) VALUES(?1,?2)", params![ fact.id, id ] ) { return Err( db::failure( error ) ); }
	}
	if names.len() > 64 { return Err( AgentError::LimitExceeded( "单事实关联实体超过64个".into() ) ); }
	let names: Vec< String > = names.into_iter().collect();
	let encoded = match serde_json::to_string( &names ) { Ok( value ) => value, Err( error ) => return Err( fail( error.to_string() ) ) };
	let vector = hrr::encode( &hrr::fact( &fact.content, &names ) );
	if let Err( error ) = connection.execute( "UPDATE fact_metadata SET entities=?2,hrr_vector=?3 WHERE id=?1", params![ fact.id, encoded, vector ] ) { return Err( db::failure( error ) ); }
	Ok( () )
}

fn rebuild_bank( connection: &Connection, category: &str, now: i64 ) -> Result< (), AgentError > {
	let mut statement = match connection.prepare( "SELECT hrr_vector FROM fact_metadata WHERE category=?1 AND hrr_vector IS NOT NULL ORDER BY id" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [ category ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut sine = vec![ 0.0; hrr::DIMENSION ];
	let mut cosine = vec![ 0.0; hrr::DIMENSION ];
	let mut count = 0_i64;
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let bytes: Vec< u8 > = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let Some( vector ) = hrr::decode( &bytes ) else { continue; };
		for ( index, value ) in vector.iter().enumerate() { sine[ index ] += value.sin(); cosine[ index ] += value.cos(); }
		count += 1;
	}
	if count == 0 { return match connection.execute( "DELETE FROM fact_banks WHERE category=?1", [ category ] ) { Ok( _ ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }; }
	let phases: Vec< f64 > = sine.into_iter().zip( cosine ).map( |( sine, cosine )| sine.atan2( cosine ).rem_euclid( std::f64::consts::TAU ) ).collect();
	match connection.execute( "INSERT INTO fact_banks(category,vector,dimensions,fact_count,updated_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(category) DO UPDATE SET vector=excluded.vector,dimensions=excluded.dimensions,fact_count=excluded.fact_count,updated_at=excluded.updated_at", params![ category, hrr::encode( &phases ), hrr::DIMENSION as i64, count, now ] ) { Ok( _ ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
}

pub(crate) fn rebuild_all_banks( connection: &Connection, now: i64 ) -> Result< (), AgentError > {
	let mut statement = match connection.prepare( "SELECT DISTINCT category FROM fact_metadata UNION SELECT category FROM fact_banks" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut categories = Vec::new();
	loop { match rows.next() { Ok( Some( row ) ) => match row.get::< _, String >( 0 ) { Ok( value ) => categories.push( value ), Err( error ) => return Err( db::failure( error ) ) }, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) } }
	for category in categories { if let Err( error ) = rebuild_bank( connection, &category, now ) { return Err( error ); } }
	Ok( () )
}

pub fn initialize_fact_graph( connection: &Connection ) -> Result< (), AgentError > {
	if let Err( error ) = connection.execute_batch( FACT_GRAPH_SCHEMA ) { return Err( db::failure( error ) ); }
	if let Err( error ) = crate::aiws_import::restore_archived_graph( connection ) { return Err( error ); }
	let mut statement = match connection.prepare( &format!( "{SELECT_FACTS} ORDER BY f.id" ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let candidate = match decode_candidate( row, "upgrade" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Err( error ) = synchronize_entities( connection, &candidate.fact, candidate.updated_at ) { return Err( error ); }
	}
	let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
	rebuild_all_banks( connection, now )
}

fn read_facts( connection: &Connection, category: Option< &str >, min_trust: f64, maximum: usize ) -> Result< Vec< super::Candidate >, AgentError > {
	let mut statement = match connection.prepare( &format!( "{SELECT_FACTS} WHERE (?1 IS NULL OR m.category=?1) AND m.trust_score>=?2 ORDER BY m.updated_at DESC,f.id LIMIT ?3" ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( params![ category, min_trust, maximum as i64 + 1 ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut output = Vec::new();
	let mut bytes = 0;
	loop { match rows.next() { Ok( Some( row ) ) => { if output.len() >= maximum { return Err( AgentError::LimitExceeded( format!( "事实候选超过{maximum}条，请按类别缩小范围" ) ) ); } let value = match decode_candidate( row, "graph" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; bytes += value.fact.content.len() + value.fact.tags.len() + value.fact.entities.iter().map( String::len ).sum::< usize >() + match &value.vector { Some( vector ) => vector.len(), None => 0 }; if bytes > 64 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "事实图查询超过64MiB预算，请按类别缩小范围".into() ) ); } output.push( value ); }, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) } }
	Ok( output )
}

pub(super) fn fact( connection: &Connection, id: &str ) -> Result< FactRecord, AgentError > {
	let mut statement = match connection.prepare( &format!( "{SELECT_FACTS} WHERE f.id=?1" ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [ id ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	match rows.next() { Ok( Some( row ) ) => match decode_candidate( row, "id" ) { Ok( value ) => Ok( value.fact ), Err( error ) => Err( error ) }, Ok( None ) => Err( AgentError::NotFound( format!( "事实 {id}" ) ) ), Err( error ) => Err( db::failure( error ) ) }
}

fn fact_value( connection: &Connection, fact: &FactRecord ) -> Result< Value, AgentError > {
	let mut value = match serde_json::to_value( fact ) { Ok( value ) => value, Err( error ) => return Err( fail( error.to_string() ) ) };
	let ( retrievals, helpful, created, updated ): ( i64, i64, i64, i64 ) = match connection.query_row( "SELECT retrieval_count,helpful_count,created_at,updated_at FROM fact_metadata WHERE id=?1", [ &fact.id ], |row| {
		let a = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let b = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let c = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; match row.get( 3 ) { Ok( d ) => Ok( ( a, b, c, d ) ), Err( error ) => Err( error ) }
	} ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	value[ "retrieval_count" ] = json!( retrievals ); value[ "helpful_count" ] = json!( helpful ); value[ "created_at" ] = json!( created ); value[ "updated_at" ] = json!( updated );
	Ok( value )
}

fn entity_listing( connection: &Connection, query: Option< &str >, maximum: usize ) -> Result< Value, AgentError > {
	let query = match query { Some( value ) => value.to_lowercase(), None => String::new() };
	let mut statement = match connection.prepare( "SELECT e.id,e.name,e.entity_type,(SELECT COUNT(*) FROM fact_entity_links l WHERE l.entity_id=e.id) FROM fact_entities_graph e WHERE ?1='' OR instr(e.normalized,?1)>0 OR EXISTS(SELECT 1 FROM fact_entity_aliases a WHERE a.entity_id=e.id AND instr(a.normalized,?1)>0) ORDER BY e.normalized LIMIT ?2" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( params![ query, maximum as i64 + 1 ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut output = Vec::new();
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let id: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let name: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let kind: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let count: i64 = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let mut aliases_statement = match connection.prepare( "SELECT name FROM fact_entity_aliases WHERE entity_id=?1 ORDER BY normalized" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let mut aliases_rows = match aliases_statement.query( [ &id ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let mut aliases = Vec::new();
		loop { match aliases_rows.next() { Ok( Some( row ) ) => match row.get::< _, String >( 0 ) { Ok( value ) => aliases.push( value ), Err( error ) => return Err( db::failure( error ) ) }, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) } }
		output.push( json!( { "id": id, "name": name, "entity_type": kind, "aliases": aliases, "fact_count": count } ) );
	}
	let truncated = output.len() > maximum; output.truncate( maximum );
	Ok( json!( { "entities": output, "truncated": truncated } ) )
}

fn banks( connection: &Connection, category: Option< &str > ) -> Result< Value, AgentError > {
	let mut statement = match connection.prepare( "SELECT category,dimensions,fact_count,updated_at FROM fact_banks WHERE ?1 IS NULL OR category=?1 ORDER BY category" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [ category ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut output = Vec::new();
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let category: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let dimensions: i64 = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let count: i64 = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let updated: i64 = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let snr = ( dimensions as f64 / count.max( 1 ) as f64 ).sqrt();
		output.push( json!( { "category": category, "dimensions": dimensions, "fact_count": count, "updated_at": updated, "snr_estimate": snr, "capacity_warning": snr < 2.0 } ) );
	}
	Ok( json!( { "banks": output, "representation": "HRR deterministic phase binding; not learned semantic embeddings" } ) )
}

fn canonical_names( connection: &Connection, names: &[ String ] ) -> Result< Vec< String >, AgentError > {
	if names.is_empty() || names.len() > 64 { return Err( fail( "实体检索须提供1..64个实体" ) ); }
	let mut output = Vec::new();
	for name in names { if let Err( error ) = valid_name( name ) { return Err( error ); } match find_entity( connection, name ) { Ok( Some( ( _, name ) ) ) => output.push( name ), Ok( None ) => output.push( name.trim().to_owned() ), Err( error ) => return Err( error ) } }
	Ok( output )
}

fn structural( connection: &Connection, mode: &str, names: &[ String ], category: Option< &str >, maximum: usize ) -> Result< Value, AgentError > {
	let names = match canonical_names( connection, names ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let content_role = hrr::atom( "__hrr_role_content__" );
	let entity_role = hrr::atom( "__hrr_role_entity__" );
	let atoms: Vec< _ > = names.iter().map( |name| hrr::atom( &name.to_lowercase() ) ).collect();
	let keys: Vec< _ > = atoms.iter().map( |atom| hrr::bind( atom, &entity_role ) ).collect();
	let bank = if mode == "probe" { if let Some( category ) = category { match connection.query_row( "SELECT vector FROM fact_banks WHERE category=?1", [ category ], |row| row.get::< _, Vec< u8 > >( 0 ) ) { Ok( bytes ) => hrr::decode( &bytes ), Err( rusqlite::Error::QueryReturnedNoRows ) => None, Err( error ) => return Err( db::failure( error ) ) } } else { None } } else { None };
	let extracted = match bank { Some( bank ) => Some( hrr::unbind( &bank, &keys[ 0 ] ) ), None => None };
	let candidates = match read_facts( connection, category, 0.0, 10000 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let mut output = Vec::new();
	for candidate in candidates {
		let vector = match candidate.vector.as_deref().and_then( hrr::decode ) { Some( value ) => value, None => hrr::fact( &candidate.fact.content, &candidate.fact.entities ) };
		let similarity = match ( mode, &extracted ) {
			( "probe", Some( extracted ) ) => hrr::similarity( extracted, &vector ),
			( "probe", None ) => hrr::similarity( &hrr::unbind( &vector, &keys[ 0 ] ), &hrr::bind( &hrr::text( &candidate.fact.content ), &content_role ) ),
			( "related", _ ) => { let residual = hrr::unbind( &vector, &atoms[ 0 ] ); hrr::similarity( &residual, &content_role ).max( hrr::similarity( &residual, &entity_role ) ) },
			( "reason", _ ) => keys.iter().map( |key| hrr::similarity( &hrr::unbind( &vector, key ), &content_role ) ).fold( 1.0, f64::min ),
			_ => return Err( fail( "未知结构检索模式" ) ),
		};
		let mut value = match fact_value( connection, &candidate.fact ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		value[ "score" ] = json!( ( similarity + 1.0 ) * 0.5 * candidate.fact.trust_score ); value[ "hrr_similarity" ] = json!( similarity );
		output.push( ( ( similarity + 1.0 ) * 0.5 * candidate.fact.trust_score, candidate.fact.id, value ) );
	}
	output.sort_by( |left, right| right.0.total_cmp( &left.0 ).then_with( || left.1.cmp( &right.1 ) ) ); output.truncate( maximum );
	Ok( json!( { "mode": mode, "entities": names, "used_category_bank": extracted.is_some(), "facts": output.into_iter().map( |( _, _, value )| value ).collect::< Vec< _ > >(), "notice": "HRR结构相位关联分数，不是自然语言推理或事实真实性证明。" } ) )
}

fn contradictions( connection: &Connection, category: Option< &str >, threshold: f64, maximum: usize ) -> Result< Value, AgentError > {
	if !threshold.is_finite() || !( 0.0..=1.0 ).contains( &threshold ) { return Err( fail( "矛盾候选阈值须在0..1内" ) ); }
	let candidates = match read_facts( connection, category, 0.0, 10000 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let truncated = candidates.len() > 500;
	let mut facts = Vec::new();
	for candidate in candidates.into_iter().take( 500 ) { let vector = match candidate.vector.as_deref().and_then( hrr::decode ) { Some( value ) => value, None => hrr::fact( &candidate.fact.content, &candidate.fact.entities ) }; let entities: BTreeSet< _ > = candidate.fact.entities.iter().map( |value| value.to_lowercase() ).collect(); facts.push( ( candidate.fact, vector, entities ) ); }
	let mut output = Vec::new();
	for ( index, ( left, left_vector, left_entities ) ) in facts.iter().enumerate() {
		for ( right, right_vector, right_entities ) in facts.iter().skip( index + 1 ) {
			let union = left_entities.union( right_entities ).count(); if union == 0 { continue; }
			let overlap = left_entities.intersection( right_entities ).count() as f64 / union as f64; if overlap < 0.3 { continue; }
			let similarity = hrr::similarity( left_vector, right_vector ); let score = overlap * ( 1.0 - ( similarity + 1.0 ) * 0.5 );
			if score >= threshold { output.push( ( score, json!( { "fact_a": left, "fact_b": right, "entity_overlap": overlap, "content_similarity": similarity, "contradiction_score": score, "shared_entities": left_entities.intersection( right_entities ).collect::< Vec< _ > >() } ) ) ); }
		}
	}
	output.sort_by( |left, right| right.0.total_cmp( &left.0 ) ); output.truncate( maximum );
	Ok( json!( { "pairs": output.into_iter().map( |( _, value )| value ).collect::< Vec< _ > >(), "facts_truncated": truncated, "notice": "共享实体但结构相似度低的人工复核候选，不是已证实的逻辑矛盾；没有自动删除或降低信任。" } ) )
}

impl SqliteStore {
	pub async fn fact_graph_action( &self, action: FactGraphAction ) -> Result< Value, AgentError > {
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			let result = match action {
				FactGraphAction::Get { id } => match fact( &transaction, &id ) { Ok( fact ) => fact_value( &transaction, &fact ), Err( error ) => Err( error ) },
				FactGraphAction::List { category, min_trust, limit: requested } => {
					let maximum = match limit( requested ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let trust = match min_trust { Some( value ) => value, None => 0.0 };
					if !trust.is_finite() || !( 0.0..=1.0 ).contains( &trust ) { return Err( fail( "min_trust须在0..1内" ) ); }
					let mut candidates = match read_facts( &transaction, category.as_deref(), trust, 100000 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; candidates.sort_by( |left, right| right.fact.trust_score.total_cmp( &left.fact.trust_score ).then_with( || left.fact.id.cmp( &right.fact.id ) ) ); let truncated = candidates.len() > maximum; candidates.truncate( maximum );
					let mut values = Vec::new(); for candidate in candidates { match fact_value( &transaction, &candidate.fact ) { Ok( value ) => values.push( value ), Err( error ) => return Err( error ) } } Ok( json!( { "facts": values, "truncated": truncated } ) )
				},
				FactGraphAction::Update { id, content, category, tags, trust_delta, entities } => {
					let mut record = match fact( &transaction, &id ) { Ok( value ) => value, Err( error ) => return Err( error ) };
					if let Some( value ) = content { record.content = value; record.entities.clear(); }
					if let Some( value ) = category { record.category = value; }
					if let Some( value ) = tags { record.tags = value; }
					if let Some( value ) = entities { record.entities = value; }
					if let Some( delta ) = trust_delta { if !delta.is_finite() { return Err( fail( "trust_delta须为有限值" ) ); } record.trust_score = ( record.trust_score + delta ).clamp( 0.0, 1.0 ); }
					if let Err( error ) = validate_record( &record ) { return Err( error ); }
					if let Err( error ) = put_record( &transaction, &record, now, &[] ) { return Err( error ); }
					match fact( &transaction, &id ) { Ok( record ) => fact_value( &transaction, &record ), Err( error ) => Err( error ) }
				},
				FactGraphAction::Remove { id } => { let record = match fact( &transaction, &id ) { Ok( value ) => value, Err( AgentError::NotFound( _ ) ) => return Ok( json!( { "removed": false } ) ), Err( error ) => return Err( error ) }; if let Err( error ) = transaction.execute( "DELETE FROM facts WHERE id=?1", [ &id ] ) { return Err( db::failure( error ) ); }
					if let Err( error ) = rebuild_bank( &transaction, &record.category, now ) { return Err( error ); } Ok( json!( { "removed": true, "id": id } ) ) },
				FactGraphAction::Feedback { id, helpful } => { let old = match fact( &transaction, &id ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let trust = ( old.trust_score + if helpful { 0.05 } else { -0.1 } ).clamp( 0.0, 1.0 ); match transaction.execute( "UPDATE fact_metadata SET trust_score=?2,helpful_count=helpful_count+?3,updated_at=?4 WHERE id=?1 AND helpful_count<=9223372036854775807-?3", params![ id, trust, i64::from( helpful ), now ] ) { Ok( 1 ) => {}, Ok( _ ) => return Err( fail( "helpful_count溢出" ) ), Err( error ) => return Err( db::failure( error ) ) } let record = match fact( &transaction, &id ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let mut value = match fact_value( &transaction, &record ) { Ok( value ) => value, Err( error ) => return Err( error ) }; value[ "old_trust" ] = json!( old.trust_score ); Ok( value ) },
				FactGraphAction::EntityPut { name, entity_type, aliases } => { let kind = match entity_type { Some( value ) => value, None => "unknown".into() }; if let Err( error ) = import_entity( &transaction, &name, &kind, &aliases, now ) { return Err( error ); } entity_listing( &transaction, Some( &name ), 1 ) },
				FactGraphAction::Entities { query, limit: requested } => { let maximum = match limit( requested ) { Ok( value ) => value, Err( error ) => return Err( error ) }; entity_listing( &transaction, query.as_deref(), maximum ) },
				FactGraphAction::Banks { category } => banks( &transaction, category.as_deref() ),
				FactGraphAction::Probe { entity, category, limit: requested } => {
					let maximum = match limit( requested ) { Ok( value ) => value, Err( error ) => return Err( error ) };
					structural( &transaction, "probe", &[ entity ], category.as_deref(), maximum )
				},
				FactGraphAction::Related { entity, category, limit: requested } => { let maximum = match limit( requested ) { Ok( value ) => value, Err( error ) => return Err( error ) }; structural( &transaction, "related", &[ entity ], category.as_deref(), maximum ) },
				FactGraphAction::Reason { entities, category, limit: requested } => { let maximum = match limit( requested ) { Ok( value ) => value, Err( error ) => return Err( error ) }; structural( &transaction, "reason", &entities, category.as_deref(), maximum ) },
				FactGraphAction::Contradict { category, threshold, limit: requested } => { let maximum = match limit( requested ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let threshold = match threshold { Some( value ) => value, None => 0.3 }; contradictions( &transaction, category.as_deref(), threshold, maximum ) },
				FactGraphAction::Graph { entity, limit: requested } => {
					let maximum = match limit( requested ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let resolved = match entity { Some( name ) => match find_entity( &transaction, &name ) { Ok( Some( ( id, _ ) ) ) => Some( id ), Ok( None ) => return Ok( json!( { "links": [] } ) ), Err( error ) => return Err( error ) }, None => None };
					let mut statement = match transaction.prepare( "SELECT l.fact_id,e.id,e.name FROM fact_entity_links l JOIN fact_entities_graph e ON e.id=l.entity_id WHERE ?1 IS NULL OR e.id=?1 ORDER BY l.fact_id,e.normalized LIMIT ?2" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let mut rows = match statement.query( params![ resolved, maximum as i64 + 1 ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let mut links = Vec::new(); loop { match rows.next() { Ok( Some( row ) ) => { let fact: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let entity: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let name: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; links.push( json!( { "fact_id": fact, "entity_id": entity, "name": name } ) ); }, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) } } let truncated = links.len() > maximum; links.truncate( maximum ); Ok( json!( { "links": links, "truncated": truncated } ) )
				},
		};
			let value = match result { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( value )
		} ).await
	}
}

#[ cfg( test ) ]
#[ path = "fact_graph_tests.rs" ]
mod tests;
