//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/aiws_import_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:15:46 Mon

use super::*;

struct Fixture { root: std::path::PathBuf }
impl Fixture {
	fn new() -> Self {
		let root = std::env::temp_dir().join( format!( "hermes-aiws-import-{}", uuid::Uuid::new_v4() ) );
		for directory in [ "feedback", "cache/aiws-local-model", "memories/待形成" ] { if let Err( error ) = std::fs::create_dir_all( root.join( directory ) ) { panic!( "{error}" ); } }
		Self { root }
	}
	fn sql( &self, relative: &str, sql: &str ) { let connection = match Connection::open( self.root.join( relative ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; if let Err( error ) = connection.execute_batch( sql ) { panic!( "{error}" ); } }
}
impl Drop for Fixture {
	fn drop( &mut self ) {
		if self.root.parent() == Some( std::env::temp_dir().as_path() ) && matches!( self.root.file_name().and_then( |name| name.to_str() ), Some( name ) if name.starts_with( "hermes-aiws-import-" ) ) && let Err( error ) = std::fs::remove_dir_all( &self.root ) { eprintln!( "{error}" ); }
	}
}

#[ test ]
fn source_recheck_detects_changes_to_either_database_or_markdown() {
	let fixture = Fixture::new();
	fixture.sql( "memory_store.db", "CREATE TABLE facts(fact_id INTEGER,content TEXT); INSERT INTO facts VALUES(1,'first');" );
	let home = match std::fs::canonicalize( &fixture.root ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let ( snapshot, _ ) = match capture( &home ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	fixture.sql( "memory_store.db", "UPDATE facts SET content='second';" );
	assert!( matches!( ensure_unchanged( &home, &snapshot ), Err( AgentError::Busy( _ ) ) ) );
	let ( snapshot, _ ) = match capture( &home ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = std::fs::write( fixture.root.join( "memories/new.md" ), "new content" ) { panic!( "{error}" ); }
	assert!( matches!( ensure_unchanged( &home, &snapshot ), Err( AgentError::Busy( _ ) ) ) );
}

#[ tokio::test ]
async fn imports_real_legacy_layout_read_only_with_preview_and_idempotence() {
	let fixture = Fixture::new();
	fixture.sql( "memory_store.db", "CREATE TABLE facts(fact_id INTEGER PRIMARY KEY,content TEXT,category TEXT,tags TEXT,trust_score REAL,created_at TEXT,updated_at TEXT,hrr_vector BLOB); INSERT INTO facts VALUES(1,'显存8GB','hardware','GPU',0.7,'2026-10-01 10:00:00','2026-10-02 10:00:00',NULL);" );
	fixture.sql( "feedback/state.db", "CREATE TABLE entries(entry_id TEXT PRIMARY KEY,ts TEXT,side TEXT,kind TEXT,what TEXT,evidence TEXT,source TEXT,fix TEXT,status TEXT,notes TEXT,updated_at TEXT); CREATE TABLE occurrences(occ_id TEXT,entry_id TEXT,ts TEXT,what TEXT,reopened INTEGER); INSERT INTO entries VALUES('a','2026-10-01T10:00:00+08:00','model','path','wrong path','evidence','user','fixed','fixed','','2026-10-02T10:00:00+08:00'); INSERT INTO occurrences VALUES('o','a','2026-10-02T10:00:00+08:00','again',1);" );
	fixture.sql( "feedback/observations.db", "CREATE TABLE observations(obs_id TEXT,tool TEXT); CREATE TABLE tool_counts(tool TEXT,status TEXT,n INTEGER,total_ms INTEGER,last_ts TEXT); INSERT INTO observations VALUES('o','read_file'); INSERT INTO tool_counts VALUES('read_file','failure',3,100,'2026-10-02T10:00:00+08:00');" );
	fixture.sql( "cache/aiws-local-model/state.db", "CREATE TABLE resources(name TEXT,kind TEXT,state TEXT,pid INTEGER,port INTEGER,vram_mb INTEGER,detail TEXT,updated_at TEXT); CREATE TABLE leases(lease_id TEXT,name TEXT,holder TEXT); INSERT INTO resources VALUES('test','model','ready',999,8080,1024,'old','2026-10-01T10:00:00Z'); INSERT INTO leases VALUES('lease','test','old-session');" );
	if let Err( error ) = std::fs::write( fixture.root.join( "memories/待形成/pointer.json" ), "{\"session_id\":\"legacy-id\",\"status\":\"formed\"}" ) { panic!( "{error}" ); }
	if let Err( error ) = std::fs::write( fixture.root.join( "memories/note.md" ), "# old memory\n显存8GB" ) { panic!( "{error}" ); }
	let original = match std::fs::read( fixture.root.join( "memory_store.db" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let store = match SqliteStore::open( fixture.root.join( "rust.db" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let preview = match store.import_aiws( &fixture.root, true ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( preview.facts, 1 );
	assert!( matches!( store.fact_search( "显存", 10 ).await, Ok( rows ) if rows.is_empty() ) );
	let report = match store.import_aiws( &fixture.root, false ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( report.files, 2 );
	assert_eq!( report.feedback_entries, 1 );
	assert_eq!( report.resource_records, 1 );
	assert!( matches!( store.fact_search( "显存", 10 ).await, Ok( rows ) if rows.len() == 1 ) );
	let resources = match store.resource_snapshot().await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( resources.resources[ 0 ].state, crate::ResourceState::Unknown );
	assert_eq!( resources.resources[ 0 ].pid, None );
	assert!( resources.leases.is_empty() );
	let analysis = match store.feedback_analysis( None, 3 ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( analysis[ "chronic" ][ 0 ][ "times" ], 3 );
	let archive = match store.aiws_import_archive( None, Some( "file/memories/待形成/pointer.json".into() ), 0, 10 ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( matches!( archive[ "rows" ][ 0 ][ "body" ][ "content" ].as_str(), Some( value ) if value.contains( "legacy-id" ) ) );
	let second = match store.import_aiws( &fixture.root, false ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( second.skipped );
	let after = match std::fs::read( fixture.root.join( "memory_store.db" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( original, after );
	fixture.sql( "memory_store.db", "UPDATE facts SET content='changed';" );
	assert!( store.import_aiws( &fixture.root, false ).await.is_err() );
}

#[ tokio::test ]
async fn malformed_later_plugin_rolls_back_earlier_facts_and_archive() {
	let fixture = Fixture::new();
	fixture.sql( "memory_store.db", "CREATE TABLE facts(fact_id INTEGER,content TEXT); INSERT INTO facts VALUES(1,'valid');" );
	fixture.sql( "cache/aiws-local-model/state.db", "CREATE TABLE resources(name TEXT,kind TEXT,state TEXT); INSERT INTO resources VALUES('bad','model','invented');" );
	let store = match SqliteStore::open( fixture.root.join( "rust.db" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( store.import_aiws( &fixture.root, false ).await.is_err() );
	assert!( matches!( store.fact_search( "valid", 10 ).await, Ok( rows ) if rows.is_empty() ) );
	let archive = match store.aiws_import_archive( None, None, 0, 10 ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( archive[ "rows" ], json!( [] ) );
}

#[ tokio::test ]
async fn imported_entities_aliases_counters_and_banks_are_live() {
	let fixture = Fixture::new();
	fixture.sql( "memory_store.db", "CREATE TABLE facts(fact_id INTEGER,content TEXT,category TEXT,retrieval_count INTEGER,helpful_count INTEGER); CREATE TABLE entities(entity_id INTEGER,name TEXT,entity_type TEXT,aliases TEXT); CREATE TABLE fact_entities(fact_id INTEGER,entity_id INTEGER); INSERT INTO entities VALUES(7,'Ada Lovelace','person','Ada,Countess'); INSERT INTO facts VALUES(1,'Notes by Ada','history',12,3); INSERT INTO fact_entities VALUES(1,7);" );
	let store = match SqliteStore::open( fixture.root.join( "rust.db" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; if let Err( error ) = store.import_aiws( &fixture.root, false ).await { panic!( "{error}" ); }
	let entities = match store.fact_graph_action( crate::FactGraphAction::Entities { query: Some( "Countess".into() ), limit: None } ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( entities[ "entities" ][ 0 ][ "name" ], "Ada Lovelace" ); assert_eq!( entities[ "entities" ][ 0 ][ "entity_type" ], "person" ); assert_eq!( entities[ "entities" ][ 0 ][ "fact_count" ], 1 );
	let facts = match store.fact_graph_action( crate::FactGraphAction::List { category: Some( "history".into() ), min_trust: None, limit: None } ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( facts[ "facts" ][ 0 ][ "retrieval_count" ], 12 ); assert_eq!( facts[ "facts" ][ 0 ][ "helpful_count" ], 3 );
	let banks = match store.fact_graph_action( crate::FactGraphAction::Banks { category: None } ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( banks[ "banks" ][ 0 ][ "category" ], "history" ); assert_eq!( banks[ "banks" ][ 0 ][ "fact_count" ], 1 );
}

#[ test ]
fn schema_four_archived_entities_are_restored_before_graph_backfill() {
	let connection = match Connection::open_in_memory() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = connection.execute_batch( "PRAGMA foreign_keys=ON; CREATE TABLE facts(id TEXT PRIMARY KEY,content TEXT);" ) { panic!( "{error}" ); }
	for schema in [ crate::FACT_SEARCH_SCHEMA, AIWS_IMPORT_SCHEMA ] { if let Err( error ) = connection.execute_batch( schema ) { panic!( "{error}" ); } }
	let source = "legacy-fixture"; let prefix = format!( "{:x}", Sha256::digest( source.as_bytes() ) ); let id = format!( "aiws:{}:fact:1", &prefix[ ..16 ] );
	if let Err( error ) = connection.execute( "INSERT INTO facts VALUES(?1,'\"Ada\" writes notes')", [ &id ] ) { panic!( "{error}" ); }
	if let Err( error ) = connection.execute( "INSERT INTO aiws_imports VALUES(?1,'snapshot',0)", [ source ] ) { panic!( "{error}" ); }
	for ( area, body ) in [ ( "memory_store.db/entities", json!( { "entity_id": 1, "name": "Ada Lovelace", "aliases": "Ada", "entity_type": "person" } ) ), ( "memory_store.db/facts", json!( { "fact_id": 1, "retrieval_count": 9, "helpful_count": 2 } ) ) ] { if let Err( error ) = connection.execute( "INSERT INTO aiws_legacy_rows VALUES(?1,?2,0,?3)", params![ source, area, body.to_string() ] ) { panic!( "{error}" ); } }
	if let Err( error ) = crate::initialize_fact_graph( &connection ) { panic!( "{error}" ); }
	let record = match fact_search::get_record( &connection, &id ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( record.entities, vec![ "Ada Lovelace" ] );
	let helpful: i64 = match connection.query_row( "SELECT helpful_count FROM fact_metadata WHERE id=?1", [ &id ], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( helpful, 2 );
}
