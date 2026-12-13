//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/profiles_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:25:30 Mon

use super::*;

struct Fixture( PathBuf );
impl Fixture {
	fn new() -> Self { let root = std::env::temp_dir().join( format!( "hermes-profiles-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); } Self( root ) }
	fn service( &self ) -> ProfileService { match ProfileService::open( self.0.clone() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }
}
impl Drop for Fixture { fn drop( &mut self ) { if matches!( self.0.parent(), Some( path ) if path == std::env::temp_dir() ) && matches!( self.0.file_name(), Some( value ) if value.to_string_lossy().starts_with( "hermes-profiles-" ) ) { let _ = std::fs::remove_dir_all( &self.0 ); } } }

#[ test ]
fn profiles_keep_runtime_state_isolated_and_leases_block_moves() {
	let fixture = Fixture::new(); let service = fixture.service();
	for ( path, text ) in [ ( "rust-config.toml", "# original comment\nmodel = 'fixture'\nbase_url = 'http://127.0.0.1:1/v1'\n" ), ( "SOUL.md", "中文角色" ), ( ".env", "private-fixture" ), ( "rust-state-v1.db", "original-state" ), ( "accounts.json", "private-account" ) ] { if let Err( error ) = std::fs::write( fixture.0.join( path ), text ) { panic!( "{error}" ); } }
	assert!( service.create( "coding", Some( "default" ), Some( &fixture.0 ) ).is_ok() );
	let selected = match service.select( Some( "coding" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( selected.home.join( "SOUL.md" ).exists() ); assert!( !selected.home.join( ".env" ).exists() ); assert!( !selected.home.join( "accounts.json" ).exists() ); assert!( !selected.home.join( "rust-state-v1.db" ).exists() );
	assert!( matches!( std::fs::read_to_string( selected.home.join( "rust-config.toml" ) ), Ok( value ) if value.starts_with( "# original comment" ) ) );
	assert!( matches!( service.rename( "coding", "changed" ), Err( AgentError::Busy( _ ) ) ) ); assert!( matches!( service.archive( "coding" ), Err( AgentError::Busy( _ ) ) ) );
	assert!( service.activate( "coding" ).is_ok() ); drop( selected ); assert!( service.archive( "coding" ).is_err() );
	let selected = match service.select( None ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( selected.name, "coding" ); assert_eq!( selected.workspace.as_deref(), Some( selected.root.as_path() ) ); drop( selected );
	assert!( service.activate( "default" ).is_ok() ); if let Err( error ) = service.rename( "coding", "renamed" ) { panic!( "{error}" ); }
	let archived = match service.archive( "renamed" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let path = match archived[ "recoverable_path" ].as_str() { Some( value ) => Path::new( value ), None => panic!( "path" ) }; assert!( path.join( "SOUL.md" ).exists() ); assert!( !fixture.0.join( "profiles/renamed" ).exists() );
	assert!( matches!( std::fs::read_to_string( fixture.0.join( "rust-state-v1.db" ) ), Ok( value ) if value == "original-state" ) );
	let archives = match service.archives() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let id = match archives[ 0 ][ "id" ].as_str() { Some( value ) => value, None => panic!( "archive id" ) };
	assert!( service.restore( id, "default" ).is_err() ); assert!( service.restore( "../outside", "restored" ).is_err() );
	assert!( service.restore( id, "restored" ).is_ok() ); assert!( service.restore( id, "restored" ).is_err() ); assert!( fixture.0.join( "profiles/restored/SOUL.md" ).exists() ); assert!( !path.exists() );
	assert!( matches!( service.archives(), Ok( value ) if value == json!( [] ) ) );
}

#[ test ]
fn profile_bundles_validate_paths_reject_secrets_and_do_not_overwrite() {
	let fixture = Fixture::new(); let service = fixture.service(); let archive = fixture.0.join( "bundle.json" );
	assert!( service.create( "empty", None, None ).is_ok() ); assert!( service.export( "empty", &archive ).is_ok() ); assert!( service.export( "empty", &archive ).is_err() ); assert!( service.import( "imported", &archive, None ).is_ok() ); assert!( service.import( "imported", &archive, None ).is_err() );
	for bad in [ "../outside.md", "skills/../../outside.md", "skills/NUL.md", "skills/part:stream.md", "skills/../SOUL.md", "skills/part /bad.md", ".env", "rust-state-v1.db" ] {
		let text = json!( { "format": FORMAT, "files": { bad: "literal" } } ).to_string(); if let Err( error ) = std::fs::write( &archive, text ) { panic!( "{error}" ); } assert!( service.import( "bad", &archive, None ).is_err(), "{bad}" ); assert!( !fixture.0.join( "profiles/bad" ).exists() );
	}
	for bad in [ "default", "../bad", "CON", "nul", "com1", "name.", "NAME" ] { assert!( service.create( bad, None, None ).is_err(), "{bad}" ); }
	let config = "model = 'fixture'\n[provider]\n[provider.routing.headers]\nAuthorization = 'Bearer sentinel'\n";
	let mut files = BTreeMap::new(); files.insert( "rust-config.toml".into(), config.into() ); assert!( validate_bundle( &files ).is_err() );
	assert!( !fixture.0.join( "outside.md" ).exists() );
}
