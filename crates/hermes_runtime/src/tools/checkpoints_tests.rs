//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/checkpoints_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 14:06:20 Mon

use super::*;

fn get( result: Result< Value, AgentError > ) -> Value { match result { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }
fn id( value: &Value ) -> String { match value[ "checkpoints" ][ 0 ][ "id" ].as_str() { Some( value ) => value.into(), None => panic!( "checkpoint id" ) } }

#[ tokio::test ]
async fn checkpoints_restore_changes_keep_manual_edits_and_preserve_recovery_before_forcing() {
	let root = std::env::temp_dir().join( format!( "hermes-checkpoint-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir_all( root.join( "home" ) ) { panic!( "{error}" ); }
	let workspace = match std::fs::canonicalize( &root ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let service = match FileCheckpoints::open( &root.join( "home" ), &workspace ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let owner = SessionId::new();
	for ( path, text ) in [ ( "changed.txt", "original" ), ( "deleted.txt", "delete-original" ) ] { if let Err( error ) = std::fs::write( root.join( path ), text ) { panic!( "{error}" ); } }
	let call = ToolCall { id: "patch-call".into(), name: "patch".into(), arguments: json!( { "mode": "patch", "patch": "*** Begin Patch\n*** Update File: changed.txt\n@@\n-original\n+changed\n*** Delete File: deleted.txt\n*** Add File: new.txt\n+new-file\n*** End Patch" } ) };
	let pending = match service.capture( owner, &call ).await { Ok( Some( value ) ) => value, _ => panic!( "capture" ) }; assert!( service.list( owner ).is_err() );
	if let Err( error ) = super::super::patch::execute( &workspace, &call.arguments, &CancellationToken::new() ).await { panic!( "{error}" ); }
	if let Err( error ) = service.finish( pending, true ).await { panic!( "{error}" ); }
	let checkpoint = id( &get( service.list( owner ) ) ); assert!( service.restore( SessionId::new(), &checkpoint, true ).await.is_err() );
	if let Err( error ) = std::fs::write( root.join( "changed.txt" ), "manual-edit" ) { panic!( "{error}" ); }
	let report = get( service.restore( owner, &checkpoint, false ).await ); assert_eq!( report[ "complete" ], false ); assert!( matches!( std::fs::read_to_string( root.join( "changed.txt" ) ), Ok( value ) if value == "manual-edit" ) ); assert!( root.join( "deleted.txt" ).exists() ); assert!( !root.join( "new.txt" ).exists() );
	let report = get( service.restore( owner, &checkpoint, true ).await ); assert_eq!( report[ "complete" ], true ); assert!( matches!( std::fs::read_to_string( root.join( "changed.txt" ) ), Ok( value ) if value == "original" ) );
	let recovery = match report[ "recovery_checkpoint" ].as_str() { Some( value ) => value, None => panic!( "recovery" ) }; assert_eq!( get( service.restore( owner, recovery, false ).await )[ "complete" ], true ); assert!( matches!( std::fs::read_to_string( root.join( "changed.txt" ) ), Ok( value ) if value == "manual-edit" ) );
	let call = ToolCall { id: "outside".into(), name: "write_file".into(), arguments: json!( { "path": "../outside.txt", "content": "outside" } ) }; assert!( service.capture( owner, &call ).await.is_err() ); assert!( service.restore( owner, "../outside", true ).await.is_err() );
	assert_eq!( get( service.set_archived( owner, &checkpoint, true ) )[ "archived" ], true ); assert!( service.restore( owner, &checkpoint, false ).await.is_err() ); assert_eq!( id( &get( service.list_area( owner, true ) ) ), checkpoint ); assert!( service.set_archived( SessionId::new(), &checkpoint, false ).is_err() ); assert_eq!( get( service.set_archived( owner, &checkpoint, false ) )[ "archived" ], false ); assert_eq!( get( service.list_area( owner, true ) )[ "checkpoints" ], json!( [] ) );
	if let Err( error ) = std::fs::remove_dir_all( &root ) { panic!( "{error}" ); }
}

#[ tokio::test ]
async fn unfinished_checkpoints_survive_restart_and_do_not_guess_after_state() {
	let root = std::env::temp_dir().join( format!( "hermes-checkpoint-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir_all( root.join( "home" ) ) { panic!( "{error}" ); }
	let service = match FileCheckpoints::open( &root.join( "home" ), &root ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let owner = SessionId::new(); let call = ToolCall { id: "lost-after-state".into(), name: "write_file".into(), arguments: json!( { "path": "created.txt", "content": "from-tool" } ) };
	let pending = match service.capture( owner, &call ).await { Ok( Some( value ) ) => value, _ => panic!( "capture" ) }; if let Err( error ) = std::fs::write( root.join( "created.txt" ), "uncertain" ) { panic!( "{error}" ); } drop( pending ); drop( service );
	let service = match FileCheckpoints::open( &root.join( "home" ), &root ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let listed = get( service.list( owner ) ); assert_eq!( listed[ "checkpoints" ][ 0 ][ "status" ], "prepared" ); let checkpoint = id( &listed );
	let report = get( service.restore( owner, &checkpoint, false ).await ); assert_eq!( report[ "complete" ], false ); assert!( root.join( "created.txt" ).exists() ); assert_eq!( get( service.restore( owner, &checkpoint, true ).await )[ "complete" ], true ); assert!( !root.join( "created.txt" ).exists() );
	if let Err( error ) = std::fs::remove_dir_all( &root ) { panic!( "{error}" ); }
}
