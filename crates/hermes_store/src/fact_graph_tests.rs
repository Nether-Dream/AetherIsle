//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/fact_graph_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:52:04 Mon

use super::*;

struct Fixture { store: SqliteStore, root: std::path::PathBuf }
impl Fixture {
	fn new() -> Self { let root = std::env::temp_dir().join( format!( "hermes-fact-graph-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); } let store = match SqliteStore::open( root.join( "state.db" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; Self { store, root } }
	async fn action( &self, value: Value ) -> Value { let action = match serde_json::from_value( value ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; match self.store.fact_graph_action( action ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }
	async fn put( &self, id: &str, content: &str, category: &str ) { if let Err( error ) = self.store.fact_put_record( FactRecord { id: id.into(), content: content.into(), category: category.into(), tags: String::new(), trust_score: 0.5, entities: Vec::new() } ).await { panic!( "{error}" ); } }
	fn finish( self ) { drop( self.store ); if self.root.parent() == Some( std::env::temp_dir().as_path() ) && matches!( self.root.file_name().and_then( |name| name.to_str() ), Some( name ) if name.starts_with( "hermes-fact-graph-" ) ) && let Err( error ) = std::fs::remove_dir_all( self.root ) { panic!( "{error}" ); } }
}

#[ tokio::test ]
async fn alias_resolution_and_fact_updates_keep_links_and_banks_consistent() {
	let fixture = Fixture::new();
	fixture.action( json!( { "action": "entity_put", "name": "Alice Smith", "entity_type": "person", "aliases": [ "Ally" ] } ) ).await;
	fixture.put( "one", "\"Ally\" works on Rust.", "work" ).await;
	let first = fixture.action( json!( { "action": "get", "id": "one" } ) ).await; assert_eq!( first[ "entities" ], json!( [ "Alice Smith" ] ) );
	let graph = fixture.action( json!( { "action": "graph", "entity": "ally" } ) ).await; assert_eq!( graph[ "links" ][ 0 ][ "fact_id" ], "one" );
	let banks = fixture.action( json!( { "action": "banks" } ) ).await; assert_eq!( banks[ "banks" ][ 0 ][ "fact_count" ], 1 );
	fixture.action( json!( { "action": "update", "id": "one", "content": "\"Bob\" works on hardware.", "category": "hardware" } ) ).await;
	let old = fixture.action( json!( { "action": "graph", "entity": "Ally" } ) ).await; assert_eq!( old[ "links" ], json!( [] ) );
	let banks = fixture.action( json!( { "action": "banks" } ) ).await; assert_eq!( banks[ "banks" ].as_array().map( Vec::len ), Some( 1 ) ); assert_eq!( banks[ "banks" ][ 0 ][ "category" ], "hardware" );
	if let Err( error ) = fixture.store.fact_put( "one", "plain lower case text" ).await { panic!( "{error}" ); }
	let old = fixture.action( json!( { "action": "graph", "entity": "Bob" } ) ).await; assert_eq!( old[ "links" ], json!( [] ) );
	fixture.action( json!( { "action": "remove", "id": "one" } ) ).await; assert_eq!( fixture.action( json!( { "action": "banks" } ) ).await[ "banks" ], json!( [] ) );
	fixture.finish();
}

#[ tokio::test ]
async fn trust_feedback_is_bounded_and_bad_alias_batch_rolls_back() {
	let fixture = Fixture::new(); fixture.put( "one", "first", "general" ).await;
	let good = fixture.action( json!( { "action": "feedback", "id": "one", "helpful": true } ) ).await; assert_eq!( good[ "trust_score" ], 0.55 ); assert_eq!( good[ "helpful_count" ], 1 );
	let bad = fixture.action( json!( { "action": "feedback", "id": "one", "helpful": false } ) ).await; assert_eq!( bad[ "helpful_count" ], 1 ); assert!( matches!( bad[ "trust_score" ].as_f64(), Some( value ) if ( value - 0.45 ).abs() < 1e-12 ) );
	fixture.action( json!( { "action": "update", "id": "one", "trust_delta": -100.0 } ) ).await; assert_eq!( fixture.action( json!( { "action": "get", "id": "one" } ) ).await[ "trust_score" ], 0.0 );
	fixture.action( json!( { "action": "entity_put", "name": "Original", "aliases": [ "reserved" ] } ) ).await;
	let conflict = FactGraphAction::EntityPut { name: "Other".into(), entity_type: None, aliases: vec![ "new alias".into(), "reserved".into() ] }; assert!( fixture.store.fact_graph_action( conflict ).await.is_err() );
	assert_eq!( fixture.action( json!( { "action": "entities", "query": "new alias" } ) ).await[ "entities" ], json!( [] ) );
	assert_eq!( fixture.action( json!( { "action": "entities", "query": "Other" } ) ).await[ "entities" ], json!( [] ) );
	fixture.finish();
}

#[ tokio::test ]
async fn structural_queries_use_category_banks_and_never_mutate_fact_trust() {
	let fixture = Fixture::new(); fixture.put( "yes", "\"Alice\" prefers red.", "people" ).await; fixture.put( "no", "\"Alice\" dislikes red.", "people" ).await; fixture.put( "else", "\"Bob\" likes blue.", "other" ).await;
	for action in [ json!( { "action": "probe", "entity": "Alice", "category": "people" } ), json!( { "action": "related", "entity": "Alice", "category": "people" } ), json!( { "action": "reason", "entities": [ "Alice" ], "category": "people" } ) ] { let result = fixture.action( action ).await; assert_eq!( result[ "facts" ].as_array().map( Vec::len ), Some( 2 ) ); assert!( result[ "notice" ].as_str().is_some_and( |value| value.contains( "不是" ) ) ); if result[ "mode" ] == "probe" { assert_eq!( result[ "used_category_bank" ], true ); } }
	let contradictions = fixture.action( json!( { "action": "contradict", "category": "people", "threshold": 0.0 } ) ).await; assert_eq!( contradictions[ "pairs" ].as_array().map( Vec::len ), Some( 1 ) ); assert_eq!( contradictions[ "pairs" ][ 0 ][ "shared_entities" ], json!( [ "alice" ] ) );
	assert_eq!( fixture.action( json!( { "action": "get", "id": "yes" } ) ).await[ "trust_score" ], 0.5 );
	fixture.finish();
}

#[ test ]
fn schema_four_facts_are_backfilled_without_changing_content() {
	let connection = match Connection::open_in_memory() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = connection.execute_batch( "PRAGMA foreign_keys=ON; CREATE TABLE facts(id TEXT PRIMARY KEY,content TEXT); INSERT INTO facts VALUES('old','\"Ada Lovelace\" writes notes.');" ) { panic!( "{error}" ); }
	if let Err( error ) = connection.execute_batch( super::super::FACT_SEARCH_SCHEMA ) { panic!( "{error}" ); }
	if let Err( error ) = initialize_fact_graph( &connection ) { panic!( "{error}" ); }
	let record = match fact( &connection, "old" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( record.content, "\"Ada Lovelace\" writes notes." ); assert_eq!( record.entities, vec![ "Ada Lovelace" ] );
	let value = match banks( &connection, None ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( value[ "banks" ][ 0 ][ "fact_count" ], 1 );
}
