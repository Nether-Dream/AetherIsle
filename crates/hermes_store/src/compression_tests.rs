//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/compression_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:53:00 Sun

use super::*;
use std::path::PathBuf;
use hermes_core::{ SessionStore, TurnId, TurnStatus, compression_digest };

struct Directory( PathBuf );

impl Directory {
	fn new() -> Result< Self, AgentError > {
		let path = std::env::temp_dir().join( format!( "hermes-compression-test-{}", uuid::Uuid::new_v4() ) );
		match std::fs::create_dir( &path ) { Ok( () ) => Ok( Self( path ) ), Err( error ) => Err( AgentError::Io( error.to_string() ) ) }
	}
}

impl Drop for Directory {
	fn drop( &mut self ) {
		let safe_parent = matches!( self.0.parent(), Some( parent ) if parent == std::env::temp_dir() );
		let safe_name = matches!( self.0.file_name().and_then( | name | name.to_str() ), Some( name ) if name.starts_with( "hermes-compression-test-" ) );
		if safe_parent && safe_name && let Err( error ) = std::fs::remove_dir_all( &self.0 ) { eprintln!( "测试目录清理失败：{error}" ); }
	}
}

async fn seed( store: &SqliteStore ) -> Result< ( SessionId, Vec< Message > ), AgentError > {
	let session = match store.create_session( "D:/workspace", "压缩持久性" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	for index in 0..4 {
		let turn = TurnId::new();
		if let Err( error ) = store.begin_turn( session.id, turn, &format!( "问题 {index}" ) ).await { return Err( error ); }
		if let Err( error ) = store.append_messages( session.id, turn, &[ Message::Assistant { content: format!( "回答 {index}" ), tool_calls: Vec::new() } ] ).await { return Err( error ); }
		if let Err( error ) = store.finish_turn( session.id, turn, TurnStatus::Completed ).await { return Err( error ); }
	}
	match store.load_messages( session.id ).await { Ok( messages ) => Ok( ( session.id, messages ) ), Err( error ) => Err( error ) }
}

fn checkpoint( messages: &[ Message ], count: usize ) -> Result< CompressionCheckpoint, AgentError > {
	let digest = match compression_digest( &messages[ ..count ] ) { Ok( digest ) => digest, Err( error ) => return Err( error ) };
	Ok( CompressionCheckpoint { through_messages: count, source_digest: digest, summary: "已完成历史摘要".into() } )
}

#[ tokio::test ]
async fn checkpoint_survives_reopen_without_changing_original_messages() -> Result< (), AgentError > {
	let directory = match Directory::new() { Ok( directory ) => directory, Err( error ) => return Err( error ) };
	let path = directory.0.join( "state.db" );
	let store = match SqliteStore::open( &path ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let ( session, messages ) = match seed( &store ).await { Ok( data ) => data, Err( error ) => return Err( error ) };
	let checkpoint = match checkpoint( &messages, 4 ) { Ok( checkpoint ) => checkpoint, Err( error ) => return Err( error ) };
	if let Err( error ) = store.save_checkpoint( session, None, &checkpoint ).await { return Err( error ); }
	if let Err( error ) = store.save_checkpoint( session, None, &checkpoint ).await { return Err( error ); }
	drop( store );
	let store = match SqliteStore::open( &path ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let actual = match store.load_checkpoint( session ).await { Ok( actual ) => actual, Err( error ) => return Err( error ) };
	assert_eq!( actual, Some( checkpoint ) );
	let actual_messages = match store.load_messages( session ).await { Ok( actual ) => actual, Err( error ) => return Err( error ) };
	assert_eq!( actual_messages, messages );
	Ok( () )
}

#[ tokio::test ]
async fn rejects_stale_source_boundary_and_optimistic_conflicts_transactionally() -> Result< (), AgentError > {
	let directory = match Directory::new() { Ok( directory ) => directory, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.0.join( "state.db" ) ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let ( session, messages ) = match seed( &store ).await { Ok( data ) => data, Err( error ) => return Err( error ) };
	let first = match checkpoint( &messages, 4 ) { Ok( checkpoint ) => checkpoint, Err( error ) => return Err( error ) };
	if let Err( error ) = store.save_checkpoint( session, None, &first ).await { return Err( error ); }
	let next = match checkpoint( &messages, 6 ) { Ok( checkpoint ) => checkpoint, Err( error ) => return Err( error ) };
	assert!( matches!( store.save_checkpoint( session, None, &next ).await, Err( AgentError::Busy( _ ) ) ) );
	let mut stale = next.clone();
	stale.source_digest = "stale".into();
	assert!( matches!( store.save_checkpoint( session, Some( &first ), &stale ).await, Err( AgentError::Storage( _ ) ) ) );
	let broken = match checkpoint( &messages, 5 ) { Ok( checkpoint ) => checkpoint, Err( error ) => return Err( error ) };
	assert!( matches!( store.save_checkpoint( session, Some( &first ), &broken ).await, Err( AgentError::Storage( _ ) ) ) );
	let saved = match store.load_checkpoint( session ).await { Ok( saved ) => saved, Err( error ) => return Err( error ) };
	assert_eq!( saved, Some( first.clone() ) );
	if let Err( error ) = store.save_checkpoint( session, Some( &first ), &next ).await { return Err( error ); }
	assert!( store.save_checkpoint( session, Some( &next ), &first ).await.is_err() );
	Ok( () )
}
