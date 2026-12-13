//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/backup_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 14:27:39 Mon

use super::*;
use hermes_core::SessionStore;

fn value< T >( result: Result< T, AgentError > ) -> T { match result { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }
fn write( path: &Path, bytes: &[ u8 ] ) {
	if let Some( parent ) = path.parent() && let Err( error ) = std::fs::create_dir_all( parent ) { panic!( "{error}" ); }
	if let Err( error ) = std::fs::write( path, bytes ) { panic!( "{error}" ); }
}

#[ tokio::test ]
async fn full_backup_preserves_binary_skills_memory_database_and_explicit_credential_choice() {
	let directory = value( Temporary::new( &std::env::temp_dir() ) ); let home = directory.path.join( "home" ); write( &home.join( "SOUL.md" ), "中文资料".as_bytes() ); write( &home.join( "skills/draw/assets/icon.bin" ), &[ 0, 1, 255, 2 ] ); write( &home.join( "rust-memory-lifecycle.json" ), b"{\"candidate\":\"pending\"}" ); write( &home.join( "auth/test.json" ), b"{\"access_token\":\"synthetic-fixture-only\"}" ); write( &home.join( ".env" ), b"TEST=synthetic-fixture-only" ); write( &home.join( "models/ignored.bin" ), b"excluded" ); write( &home.join( "rust-config.toml" ), b"model = \"fixture\"\n" );
	let store = value( SqliteStore::open( home.join( DATABASE ) ) ); let session = value( store.create_session( "original-workspace", "备份会话" ).await );
	let output = directory.path.join( "backup.zip" ); let report = value( create_profile_backup( &home, &store, &output, false ).await ); assert_eq!( report[ "credentials_included" ], false ); assert!( create_profile_backup( &home, &store, &output, false ).await.is_err() );
	let checked = value( inspect_profile_backup( &output ) ); assert_eq!( checked[ "verified" ], true ); let restored = directory.path.join( "restored" ); value( restore_profile_backup( &output, &restored ) ); assert!( !restored.join( "auth" ).exists() && !restored.join( ".env" ).exists() && !restored.join( "models" ).exists() ); assert!( matches!( std::fs::read( restored.join( "skills/draw/assets/icon.bin" ) ), Ok( bytes ) if bytes == [ 0, 1, 255, 2 ] ) ); assert!( restored.join( "rust-memory-lifecycle.json" ).exists() ); let restored_store = value( SqliteStore::open( restored.join( DATABASE ) ) ); assert_eq!( value( restored_store.list_sessions().await )[ 0 ].id, session.id ); assert!( restore_profile_backup( &output, &restored ).is_err() ); drop( restored_store );
	let secret_output = directory.path.join( "private.zip" ); value( create_profile_backup( &home, &store, &secret_output, true ).await ); let private = directory.path.join( "private" ); value( restore_profile_backup( &secret_output, &private ) ); assert!( private.join( "auth/test.json" ).exists() && private.join( ".env" ).exists() );
	write( &home.join( "rust-config.toml" ), b"api_key = \"synthetic-fixture-only\"\n" ); assert!( create_profile_backup( &home, &store, &directory.path.join( "blocked.zip" ), false ).await.is_err() ); assert!( !directory.path.join( "blocked.zip" ).exists() ); drop( store );
	write( &private.join( ".restore-incomplete" ), b"fixture" ); assert!( crate::RuntimeConfig::load( Some( private ), Some( directory.path.clone() ), None, None ).is_err() );
}

#[ test ]
fn backup_rejects_traversal_duplicates_and_tampered_checksums_before_publishing() {
	let directory = value( Temporary::new( &std::env::temp_dir() ) );
	for ( index, name ) in [ "../outside.txt", "skills/../../outside.txt", "skills/CON/file", "skills/corrupt.bin" ].into_iter().enumerate() {
		let path = directory.path.join( format!( "bad-{index}.zip" ) ); let file = match File::create( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let mut archive = ZipWriter::new( file ); let options = SimpleFileOptions::default(); let mut manifest = Manifest { format: FORMAT.into(), credentials: false, files: BTreeMap::new() }; manifest.files.insert( DATABASE.into(), Entry { bytes: 1, sha256: "invalid".into() } ); manifest.files.insert( name.into(), Entry { bytes: 1, sha256: "invalid".into() } );
		for entry in [ name, DATABASE, "manifest.json" ] {
			if let Err( error ) = archive.start_file( entry, options ) { panic!( "{error}" ); }
			if entry == "manifest.json" { if let Err( error ) = serde_json::to_writer( &mut archive, &manifest ) { panic!( "{error}" ); } } else if let Err( error ) = archive.write_all( b"x" ) { panic!( "{error}" ); }
		}
		if let Err( error ) = archive.finish() { panic!( "{error}" ); }
		let output = directory.path.join( format!( "restore-{index}" ) ); assert!( restore_profile_backup( &path, &output ).is_err() ); assert!( !output.exists() ); assert!( !directory.path.join( "outside.txt" ).exists() );
	}
	assert!( !relative( "skills/A:stream" ) && !relative( "/absolute" ) && !relative( "skills\\escape" ) );
}
