//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/backup_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 14:27:39 Mon

use super::*;
use aetherisle_core::SessionStore;

// ND-Astralan：用真实临时数据库验收身份延续，不读取用户档案，也不访问模型服务。
#[ tokio::test ]
async fn identity_survives_move_and_restore_while_clones_branch() {
	let temp = value( Temporary::new( &std::env::temp_dir() ) );
	let root = temp.path.join( "root" );
	let service = value( crate::ProfileService::open( root.clone() ) );
	let created = value( service.create_agent( "alpha", "甲", Some( &temp.path ) ) );
	let selected = value( service.select( Some( "alpha" ) ) );
	let id = selected.agent_id;
	assert_eq!( created["agent_id"], json!( id ) );
	write( &selected.home.join( "rust-config.toml" ), b"model = 'offline-a'\n" );
	let config = value( crate::RuntimeConfig::load( Some( selected.home.clone() ), selected.workspace.clone(), Some( "offline-a".into() ), None ) );
	assert_eq!( config.model, "offline-a" );
	let store = value( SqliteStore::open( selected.home.join( DATABASE ) ) );
	let session = value( store.create_session( "fixture", "test" ).await );
	let turn = aetherisle_core::TurnId::new();
	value( store.begin_turn( session.id, turn, "reports/" ).await );
	value( store.finish_turn( session.id, turn, aetherisle_core::TurnStatus::Completed ).await );
	value( store.fact_put( "path", "reports" ).await );
	let messages = value( store.load_messages( session.id ).await );
	assert!( !messages.is_empty() );
	drop( store );
	drop( selected );
	value( service.rename( "alpha", "moved" ) );
	let clone = value( service.create( "copy", Some( "moved" ), None ) );
	assert_eq!( clone["cloned_from"], json!( id ) );
	assert_ne!( clone["agent_id"], json!( id ) );
	value( service.create_agent( "beta", "乙", None ) );
	let other = value( service.select( Some( "beta" ) ) );
	assert_ne!( other.agent_id, id );
	let other_store = value( SqliteStore::open( other.home.join( DATABASE ) ) );
	value( other_store.fact_put( "path", "drafts" ).await );
	assert!( value( other_store.fact_search( "reports", 5 ).await ).is_empty() );
	let home = root.join( "profiles/moved" );
	write( &home.join( "rust-config.toml" ), b"model = 'offline-b'\n" );
	write( &home.join( "plugins/demo/plugin.json" ), b"ignored" );
	write( &home.join( "mcp-servers/test/server.json" ), b"ignored" );
	let reopened = value( crate::ProfileService::open( root ) );
	let moved = value( reopened.select( Some( "moved" ) ) );
	assert_eq!( moved.agent_id, id );
	let config = value( crate::RuntimeConfig::load( Some( moved.home.clone() ), moved.workspace.clone(), Some( "offline-b".into() ), None ) );
	assert_eq!( config.model, "offline-b" );
	let store = value( SqliteStore::open( moved.home.join( DATABASE ) ) );
	assert!( value( store.fact_search( "drafts", 5 ).await ).is_empty() );
	let archive = temp.path.join( "backup.zip" );
	value( create_profile_backup( &home, &store, &archive, false ).await );
	let output = temp.path.join( "restored" );
	let checked = value( inspect_profile_backup( &archive ) );
	let report = value( restore_profile_backup( &archive, &output ) );
	assert_eq!( checked["recovery"], report["recovery"] );
	let info = &report["recovery"];
	assert_eq!( info["inventory"]["plugins"], json!( ["demo"] ) );
	assert_eq!( info["inventory"]["mcp_servers"], json!( ["test"] ) );
	assert_eq!( info["counts"], json!( { "messages": messages.len(), "sessions": 1, "facts": 1 } ) );
	assert!( !output.join( "plugins" ).exists() && !output.join( "mcp-servers" ).exists() );
	let restored = value( crate::ProfileService::open( output.clone() ) );
	let selected = value( restored.select( None ) );
	assert_eq!( selected.agent_id, id );
	assert!( selected.workspace.is_none() );
	drop( selected );
	value( restored.set_workspace( "default", &temp.path ) );
	let rebound = value( restored.select( None ) );
	assert_eq!( rebound.workspace, Some( value( std::fs::canonicalize( &temp.path ) ) ) );
	assert_eq!( rebound.agent_id, id );
	assert_eq!( value( std::fs::read( home.join( "SOUL.md" ) ) ), value( std::fs::read( output.join( "SOUL.md" ) ) ) );
	let recovered = value( SqliteStore::open( output.join( DATABASE ) ) );
	assert_eq!( json!( value( recovered.load_messages( session.id ).await ) ), json!( messages ) );
	assert_eq!( value( recovered.fact_search( "reports", 5 ).await ).len(), 1 );
}

#[ test ]
fn legacy_profile_upgrades_once_and_invalid_identity_is_not_replaced() {
	let temp = value( Temporary::new( &std::env::temp_dir() ) );
	let service = value( crate::ProfileService::open( temp.path.clone() ) );
	let path = temp.path.join( "profiles/old/profile.json" );
	let original = br#"{"format":"hermes-rust-profile-v1","name":"old","workspace":null}"#;
	write( &path, original );
	value( service.list() );
	assert_eq!( value( std::fs::read( &path ) ), original );
	let first = value( service.select( Some( "old" ) ) ).agent_id;
	assert_eq!( value( service.select( Some( "old" ) ) ).agent_id, first );
	let broken = br#"{"format":"hermes-rust-profile-v1","name":"old","agent_id":"broken"}"#;
	write( &path, broken );
	assert!( service.select( Some( "old" ) ).is_err() );
	assert_eq!( value( std::fs::read( &path ) ), broken );
	write( &path, br#"{"format":"hermes-rust-profile-v2","name":"old","workspace":null}"# );
	assert!( service.select( Some( "old" ) ).is_err() );
}

fn value< T >( result: Result< T, impl std::fmt::Display > ) -> T { match result { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }

#[ tokio::test ]
async fn old_backup_without_identity_and_corrupt_v2_have_distinct_results() {
	let temp = value( Temporary::new( &std::env::temp_dir() ) );
	let db = temp.path.join( DATABASE );
	let store = value( SqliteStore::open( temp.path.join( "source.db" ) ) );
	value( store.create_snapshot( &db ).await );
	for format in [ LEGACY_FORMAT, FORMAT ] {
		let source = temp.path.join( format!( "{format}.zip" ) );
		let output = temp.path.join( format );
		let mut zip = ZipWriter::new( value( File::create( &source ) ) );
		let options = SimpleFileOptions::default();
		let mut files = BTreeMap::new();
		value( zip.start_file( DATABASE, options ) );
		files.insert( DATABASE.into(), value( transfer( &mut value( File::open( &db ) ), &mut zip, DATABASE_LIMIT ) ) );
		if format == FORMAT {
			value( zip.start_file( RECOVERY, options ) );
			value( zip.write_all( b"{}" ) );
			files.insert( RECOVERY.into(), Entry { bytes: 2, sha256: "bad".into() } );
		}
		value( zip.start_file( "manifest.json", options ) );
		value( serde_json::to_writer( &mut zip, &Manifest { format: format.into(), credentials: false, files } ) );
		drop( value( zip.finish() ) );
		let result = restore_profile_backup( &source, &output );
		if format == LEGACY_FORMAT {
			assert_eq!( value( result )["recovery"]["preserves_identity"], false );
			assert!( output.join( DATABASE ).exists() );
		} else {
			assert!( result.is_err() && !output.exists() );
		}
	}
}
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
		let path = directory.path.join( format!( "bad-{index}.zip" ) ); let file = match File::create( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let mut archive = ZipWriter::new( file ); let options = SimpleFileOptions::default(); let mut manifest = Manifest { format: LEGACY_FORMAT.into(), credentials: false, files: BTreeMap::new() }; manifest.files.insert( DATABASE.into(), Entry { bytes: 1, sha256: "invalid".into() } ); manifest.files.insert( name.into(), Entry { bytes: 1, sha256: "invalid".into() } );
		for entry in [ name, DATABASE, "manifest.json" ] {
			if let Err( error ) = archive.start_file( entry, options ) { panic!( "{error}" ); }
			if entry == "manifest.json" { if let Err( error ) = serde_json::to_writer( &mut archive, &manifest ) { panic!( "{error}" ); } } else if let Err( error ) = archive.write_all( b"x" ) { panic!( "{error}" ); }
		}
		if let Err( error ) = archive.finish() { panic!( "{error}" ); }
		let output = directory.path.join( format!( "restore-{index}" ) ); assert!( restore_profile_backup( &path, &output ).is_err() ); assert!( !output.exists() ); assert!( !directory.path.join( "outside.txt" ).exists() );
	}
	assert!( !relative( "skills/A:stream" ) && !relative( "/absolute" ) && !relative( "skills\\escape" ) );
}
