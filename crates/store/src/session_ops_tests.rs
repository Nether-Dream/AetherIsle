//! ::  Project Path  ->  AetherIsle :: crates/store/src/session_ops_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 11:30:00 Mon

use super::*;
use crate::QueuedInputMode;
use aetherisle_core::SessionId;

#[ tokio::test ]
async fn state_snapshot_is_consistent_preserves_queue_and_never_overwrites() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( value ) => value, Err( error ) => return Err( error ) }; let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let session = match store.create_session( "fixture", "快照会话" ).await { Ok( value ) => value.id, Err( error ) => return Err( error ) }; let turn = TurnId::new(); if let Err( error ) = store.begin_turn( session, turn, "已保存问题" ).await { return Err( error ); }
	if let Err( error ) = store.finish_turn( session, turn, TurnStatus::Completed ).await { return Err( error ); }
	if let Err( error ) = store.queue_add( session, Message::User { content: "待发消息".into() }, QueuedInputMode::Queue ).await { return Err( error ); }
	let snapshot = directory.database().with_extension( "snapshot" ); let restored = directory.database().with_extension( "restored" );
	let report = match store.create_snapshot( &snapshot ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( report[ "schema" ], crate::db::SCHEMA_VERSION );
	assert!( store.create_snapshot( &snapshot ).await.is_err() );
	if let Err( error ) = store.rename_session( session, "快照后的新名称" ).await { return Err( error ); }
	if let Err( error ) = store.queue_clear( session ).await { return Err( error ); }
	let copied = match SqliteStore::restore_snapshot( &snapshot, &restored ) { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( copied[ "sha256" ], report[ "sha256" ] ); assert!( SqliteStore::restore_snapshot( &snapshot, &restored ).is_err() );
	let restored = match SqliteStore::open( &restored ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert!( matches!( restored.list_sessions().await, Ok( entries ) if entries[ 0 ].title == "快照会话" ) ); assert!( matches!( restored.queue_list( session ).await, Ok( queue ) if queue[ 0 ][ "text" ] == "待发消息" ) ); assert!( matches!( restored.load_messages( session ).await, Ok( messages ) if messages[ 0 ].text() == "已保存问题" ) );
	let broken = directory.database().with_extension( "invalid" ); if let Err( error ) = std::fs::write( &broken, "not a database" ) { return Err( AgentError::Io( error.to_string() ) ); } let rejected = directory.database().with_extension( "rejected" ); assert!( SqliteStore::restore_snapshot( &broken, &rejected ).is_err() ); assert!( !rejected.exists() );
	Ok( () )
}

#[ tokio::test ]
async fn queue_edit_reorder_clear_and_stale_send_preserve_history_and_attachments() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( value ) => value, Err( error ) => return Err( error ) }; let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let session = match store.create_session( "fixture", "editable queue" ).await { Ok( value ) => value.id, Err( error ) => return Err( error ) };
	let attachment = aetherisle_core::InputAttachment::Image { mime_type: "image/png".into(), data: "aW1hZ2U=".into() }; let original = Message::UserRich { content: "原正文".into(), attachments: vec![ attachment.clone() ] };
	let mut ids = Vec::new(); for message in [ original.clone(), Message::User { content: "第二条".into() }, Message::User { content: "第三条".into() } ] {
		let item = match store.queue_add( session, message, QueuedInputMode::Queue ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let id = match item[ "id" ].as_str() { Some( value ) => value.to_owned(), None => panic!( "id" ) }; ids.push( id );
	}
	assert!( matches!( store.queue_edit( SessionId::new(), &ids[ 0 ], "其他会话", "原正文" ).await, Err( AgentError::NotFound( _ ) ) ) );
	if let Err( error ) = store.queue_edit( session, &ids[ 0 ], "中文新正文", "原正文" ).await { return Err( error ); }
	assert!( matches!( store.queue_edit( session, &ids[ 0 ], "过期编辑", "原正文" ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.queue_edit( session, &ids[ 0 ], &"中".repeat( 350_000 ), "中文新正文" ).await, Err( AgentError::LimitExceeded( _ ) ) ) );
	let current = match store.queued_input( session, &ids[ 0 ] ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( current, Message::UserRich { content: "中文新正文".into(), attachments: vec![ attachment ] } );
	assert!( matches!( store.begin_queued_turn( session, TurnId::new(), &ids[ 0 ], &original ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.load_messages( session ).await, Ok( history ) if history.is_empty() ) );
	if let Err( error ) = store.queue_remove( session, &ids[ 1 ] ).await { return Err( error ); }
	assert!( store.queue_move( session, &ids[ 2 ], 0 ).await.is_err() ); if let Err( error ) = store.queue_move( session, &ids[ 2 ], 1 ).await { return Err( error ); }
	drop( store ); let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let pending = match store.queue_list( session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( pending[ 0 ][ "id" ], ids[ 2 ] ); assert_eq!( pending[ 1 ][ "id" ], ids[ 0 ] ); assert_eq!( pending[ 1 ][ "position" ], 2 );
	let turn = TurnId::new(); if let Err( error ) = store.begin_queued_turn( session, turn, &ids[ 0 ], &current ).await { return Err( error ); }
	assert!( matches!( store.queue_edit( session, &ids[ 0 ], "已发送", "中文新正文" ).await, Err( AgentError::NotFound( _ ) ) ) );
	let cleared = match store.queue_clear( session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( cleared[ "removed" ], 1 );
	assert!( matches!( store.load_messages( session ).await, Ok( history ) if history == vec![ current ] ) );
	if let Err( error ) = store.finish_turn( session, turn, TurnStatus::Completed ).await { return Err( error ); } Ok( () )
}

#[ tokio::test ]
async fn queued_turn_is_atomic_session_bound_and_survives_reopen() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( value ) => value, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let session = match store.create_session( "fixture", "queue" ).await { Ok( value ) => value.id, Err( error ) => return Err( error ) };
	let queued = match store.queue_add( session, Message::User { content: "后续问题".into() }, QueuedInputMode::Queue ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	let id = match queued[ "id" ].as_str() { Some( id ) => id.to_owned(), None => return Err( AgentError::Storage( "没有queue id".into() ) ) };
	let active = TurnId::new();
	if let Err( error ) = store.begin_turn( session, active, "正在运行" ).await { return Err( error ); }
	assert!( matches!( store.begin_queued_turn( session, TurnId::new(), &id, &Message::User { content: "后续问题".into() } ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.queued_input( aetherisle_core::SessionId::new(), &id ).await, Err( AgentError::NotFound( _ ) ) ) );
	if let Err( error ) = store.finish_turn( session, active, TurnStatus::Cancelled ).await { return Err( error ); }
	drop( store );
	let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let turn = TurnId::new();
	let history = match store.begin_queued_turn( session, turn, &id, &Message::User { content: "后续问题".into() } ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( history.len(), 2 ); assert_eq!( history[ 1 ].text(), "后续问题" );
	assert!( store.queued_input( session, &id ).await.is_err() );
	if let Err( error ) = store.finish_turn( session, turn, TurnStatus::Completed ).await { return Err( error ); }
	assert!( store.begin_queued_turn( session, TurnId::new(), &id, &Message::User { content: "后续问题".into() } ).await.is_err() );
	let history = match store.load_messages( session ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( history.len(), 2 );
	Ok( () )
}

#[ tokio::test ]
async fn steering_waits_for_all_tool_results_and_preserves_normal_queue() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( value ) => value, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let session = match store.create_session( "fixture", "steer" ).await { Ok( value ) => value.id, Err( error ) => return Err( error ) };
	let turn = TurnId::new(); if let Err( error ) = store.begin_turn( session, turn, "执行" ).await { return Err( error ); }
	if let Err( error ) = store.append_messages( session, turn, &[ Message::Assistant { content: String::new(), tool_calls: vec![ call( "one" ), call( "two" ) ] } ] ).await { return Err( error ); }
	if let Err( error ) = store.queue_add( session, Message::User { content: "以后".into() }, QueuedInputMode::Queue ).await { return Err( error ); }
	if let Err( error ) = store.queue_add( session, Message::User { content: "追加要求".into() }, QueuedInputMode::Steer ).await { return Err( error ); }
	for id in [ "one", "two" ] {
		assert!( matches!( store.take_steering( session, turn ).await, Err( AgentError::Busy( _ ) ) ) );
		if let Err( error ) = store.append_messages( session, turn, &[ Message::Tool { tool_call_id: id.into(), name: "read_file".into(), content: "read".into(), is_error: false } ] ).await { return Err( error ); }
	}
	let applied = match store.take_steering( session, turn ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( applied, vec![ Message::User { content: "追加要求".into() } ] );
	assert!( matches!( store.take_steering( session, turn ).await, Ok( value ) if value.is_empty() ) );
	let queue = match store.queue_list( session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( queue[ 0 ][ "text" ], "以后" ); assert_eq!( queue.as_array().map( Vec::len ), Some( 1 ) );
	let history = match store.load_messages( session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( history.len(), 5 ); assert_eq!( history[ 4 ].text(), "追加要求" );
	if let Err( error ) = store.finish_turn( session, turn, TurnStatus::Completed ).await { return Err( error ); }
	Ok( () )
}

#[ tokio::test ]
async fn undo_keeps_attachment_revision_and_usage_and_invalid_import_is_atomic() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( value ) => value, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let session = match store.create_session( "fixture", "undo" ).await { Ok( value ) => value.id, Err( error ) => return Err( error ) };
	let turn = TurnId::new(); let attachment = aetherisle_core::InputAttachment::Image { mime_type: "image/png".into(), data: "aW1hZ2U=".into() };
	if let Err( error ) = store.begin_rich_turn( session, turn, "原问题", std::slice::from_ref( &attachment ) ).await { return Err( error ); }
	assert!( matches!( store.undo_session( session, 1 ).await, Err( AgentError::Busy( _ ) ) ) );
	if let Err( error ) = store.record_usage( session, turn, &aetherisle_core::ModelUsage { input_tokens: Some( 42 ), ..aetherisle_core::ModelUsage::default() } ).await { return Err( error ); }
	if let Err( error ) = store.append_messages( session, turn, &[ Message::Assistant { content: "原回答".into(), tool_calls: Vec::new() } ] ).await { return Err( error ); }
	if let Err( error ) = store.finish_turn( session, turn, TurnStatus::Completed ).await { return Err( error ); }
	let before = match store.load_messages( session ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	let result = match store.undo_session( session, 1 ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( result[ "input" ], json!( Message::UserRich { content: "原问题".into(), attachments: vec![ attachment ] } ) );
	assert!( matches!( store.load_messages( session ).await, Ok( messages ) if messages.is_empty() ) );
	let revisions = match store.session_revisions( session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( revisions[ 0 ][ "messages" ], json!( before ) );
	let usage = match store.session_usage( session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( usage.usage.input_tokens, Some( 42 ) );
	let bad = vec![ Message::User { content: "bad".into() }, Message::Assistant { content: String::new(), tool_calls: vec![ call( "missing" ) ] } ];
	assert!( store.import_session( "fixture", "bad import", bad ).await.is_err() );
	assert!( matches!( store.list_sessions().await, Ok( items ) if items.len() == 1 ) );
	let imported = match store.import_session( "fixture", "new copy", before.clone() ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_ne!( imported.id, session ); assert!( matches!( store.load_messages( imported.id ).await, Ok( messages ) if messages == before ) );
	let usage = match store.session_usage( imported.id ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert_eq!( usage.requests_with_usage, 0 );
	let todo = json!( [ { "id": "one", "content": "验证", "status": "pending" } ] );
	if let Err( error ) = store.session_todos( session, Some( todo.clone() ) ).await { return Err( error ); }
	assert!( store.session_todos( session, Some( json!( [ { "id": "one", "content": "验证", "status": "invalid" } ] ) ) ).await.is_err() );
	assert!( matches!( store.session_todos( session, None ).await, Ok( value ) if value == todo ) );
	Ok( () )
}
