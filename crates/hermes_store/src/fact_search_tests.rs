//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/fact_search_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:15:46 Mon

use super::*;
use uuid::Uuid;

fn store() -> ( SqliteStore, std::path::PathBuf ) {
	let path = std::env::temp_dir().join( format!( "hermes-facts-{}.db", Uuid::new_v4() ) );
	let store = match SqliteStore::open( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	( store, path )
}

fn query( text: &str ) -> FactQuery { FactQuery { query: text.into(), category: None, min_trust: 0.0, limit: 10, mode: FactSearchMode::Lexical, half_life_days: None } }
fn record( id: &str, content: &str, trust_score: f64 ) -> FactRecord { FactRecord { id: id.into(), content: content.into(), category: "hardware".into(), tags: "GPU".into(), trust_score, entities: vec![ "NVIDIA".into() ] } }

fn cleanup( store: SqliteStore, path: std::path::PathBuf ) {
	drop( store );
	if let Err( error ) = std::fs::remove_file( &path ) { panic!( "{error}" ); }
	let mut lock = path.as_os_str().to_owned(); lock.push( ".lock" );
	if let Err( error ) = std::fs::remove_file( lock ) { panic!( "{error}" ); }
}

#[ tokio::test ]
async fn fts_chinese_literal_trust_and_update_remain_consistent() {
	let ( store, path ) = store();
	for fact in [ record( "low", "显存 8GB，GPU memory", 0.0 ), record( "high", "显存 8GB，GPU memory", 0.9 ), record( "other", "CPU RAM", 1.0 ) ] { if let Err( error ) = store.fact_put_record( fact ).await { panic!( "{error}" ); } }
	let found = match store.fact_search_ranked( query( "显存" ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( found.len(), 2 );
	assert_eq!( found[ 0 ].fact.id, "high" );
	assert_eq!( found[ 1 ].score, 0.25 );
	assert_eq!( found[ 0 ].matched_by, vec![ "literal" ] );
	let found = match store.fact_search_ranked( query( "memory" ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( found[ 0 ].matched_by.contains( &"fts".into() ) );
	let mut hybrid = query( "GPU" ); hybrid.mode = FactSearchMode::Hybrid;
	let found = match store.fact_search_ranked( hybrid ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( found.iter().all( |fact| fact.hrr_similarity.is_some() ) );
	assert!( matches!( store.fact_search_ranked( query( "%" ) ).await, Ok( facts ) if facts.is_empty() ) );
	if let Err( error ) = store.fact_put( "high", "CPU only" ).await { panic!( "{error}" ); }
	let found = match store.fact_search_ranked( query( "显存" ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( found.len(), 1 );
	assert_eq!( found[ 0 ].fact.id, "low" );
	assert!( store.fact_search_ranked( query( "" ) ).await.is_err() );
	cleanup( store, path );
}

#[ tokio::test ]
async fn metadata_filters_and_fts_survive_reopen() {
	let ( store, path ) = store();
	if let Err( error ) = store.fact_put_record( record( "entry", "GPU memory", 0.7 ) ).await { panic!( "{error}" ); }
	drop( store );
	let store = match SqliteStore::open( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let mut request = query( "memory" ); request.category = Some( "software".into() );
	assert!( matches!( store.fact_search_ranked( request ).await, Ok( facts ) if facts.is_empty() ) );
	let mut request = query( "memory" ); request.min_trust = 0.8;
	assert!( matches!( store.fact_search_ranked( request ).await, Ok( facts ) if facts.is_empty() ) );
	let found = match store.fact_search_ranked( query( "memory" ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( found.len(), 1 );
	assert_eq!( found[ 0 ].fact.entities, vec![ "NVIDIA" ] );
	cleanup( store, path );
}
