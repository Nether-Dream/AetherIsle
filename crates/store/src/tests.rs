//! ::  Project Path  ->  AetherIsle :: crates/store/src/tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:05:00 Sun

use std::path::PathBuf;
use aetherisle_core::{ AgentError, Message, SessionStore, ToolCall, TurnId, TurnStatus };
use rusqlite::Connection;
use serde_json::json;
use uuid::Uuid;
use crate::{ FeedbackStatus, SqliteStore };

struct TestDirectory {
	path: PathBuf,
}

impl TestDirectory {
	fn new() -> Result< Self, AgentError > {
		let path = std::env::temp_dir().join( format!( "hermes-store-test-{}", Uuid::new_v4() ) );
		match std::fs::create_dir( &path ) {
			Ok( () ) => Ok( Self { path } ),
			Err( error ) => Err( AgentError::Io( error.to_string() ) ),
		}
	}

	fn database( &self ) -> PathBuf { self.path.join( "runtime.db" ) }
}

impl Drop for TestDirectory {
	fn drop( &mut self ) {
		let safe_parent = matches!( self.path.parent(), Some( parent ) if parent == std::env::temp_dir() );
		let safe_name = match self.path.file_name() {
			Some( name ) => matches!( name.to_str(), Some( name ) if name.starts_with( "hermes-store-test-" ) ),
			None => false,
		};
		if safe_parent && safe_name && let Err( error ) = std::fs::remove_dir_all( &self.path ) { eprintln!( "测试目录清理失败：{error}" ); }
	}
}

fn call( id: &str ) -> ToolCall { ToolCall { id: id.into(), name: "read_file".into(), arguments: json!( { "path": "example.txt" } ) } }

#[ path = "session_ops_tests.rs" ]
mod session_ops;

#[ path = "work_tests.rs" ]
mod work;

#[ path = "social_tests.rs" ]
mod social;

// ND-Astralan · 用户附件和工具图片共用对象，恢复不依赖原档案。
#[ tokio::test ]
async fn media_objects_deduplicate_and_snapshots_travel_without_original_directory() {
	let Ok( dir ) = TestDirectory::new() else { panic!( "临时目录" ); };
	let Ok( copy ) = TestDirectory::new() else { panic!( "独立恢复目录" ); };
	let Ok( store ) = SqliteStore::open( dir.database() ) else { panic!( "新建数据库" ); };
	let tool = r#"{ "content": [ {"type":"text","text":"前 🐟 YWJj"},{"type":"image", "data" : "YWJj","mimeType":"image/png"}, {"type":"image","mime_type":"image/png","data":"YWJj"} ], "isError": false }"#;
	let history = vec![
		Message::UserRich { content: "查看".into(), attachments: vec![ aetherisle_core::InputAttachment::Image { mime_type: "image/png".into(), data: "YWJj".into() } ] },
		Message::Assistant { content: String::new(), tool_calls: vec![ call( "one" ) ] },
		Message::Tool { tool_call_id: "one".into(), name: "read_file".into(), content: tool.into(), is_error: false },
	];
	let Ok( session ) = store.import_session( ".", "原件", history.clone() ).await else { panic!( "导入" ); };
	let folder = dir.path.join( "attachments/objects/ba" );
	let object = folder.join( "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" );
	assert!( matches!( folder.read_dir().map( |entries| entries.count() ), Ok( 1 ) ) );
	assert!( matches!( store.load_messages( session.id ).await, Ok( rows ) if rows == history ) );
	let snapshot = copy.path.join( "state.snapshot" );
	assert!( store.create_snapshot( &snapshot ).await.is_ok() );
	assert!( SqliteStore::restore_snapshot( &snapshot, &copy.database() ).is_ok() );
	let Ok( restored ) = SqliteStore::open( copy.database() ) else { panic!( "独立打开快照" ); };
	assert!( !copy.path.join( "attachments" ).exists() );
	assert!( matches!( restored.load_messages( session.id ).await, Ok( rows ) if rows == history ) );
	// 同样长度的错误内容也必须被发现。测试只修改自己新建的临时对象。
	assert!( std::fs::write( &object, b"xyz" ).is_ok() );
	assert!( store.load_messages( session.id ).await.is_err() );
	assert!( store.message_previews( session.id ).await.is_ok() );
	assert!( store.import_session( ".", "拒绝覆盖", history ).await.is_err() );
	let bad = copy.path.join( "bad.snapshot" );
	assert!( store.create_snapshot( &bad ).await.is_err() && !bad.exists() );
	assert!( matches!( std::fs::read( object ), Ok( data ) if data == b"xyz" ) );
}

fn schema_version( db: &Connection ) -> i32 {
	match db.pragma_query_value( None, "user_version", |row| row.get( 0 ) ) {
		Ok( version ) => version,
		Err( error ) => panic!( "{error}" ),
	}
}

fn test_model( endpoint: &str, effort: Option< &str > ) -> crate::SessionModel {
	crate::SessionModel {
		provider: "local".into(), endpoint: endpoint.into(), protocol: "chat_completions".into(),
		model: "fixture".into(), effort: effort.map( String::from ), version: Uuid::new_v4(),
	}
}

#[ tokio::test ]
async fn v5_upgrade_preserves_history_and_readable_original_backup() {
	let Ok( directory ) = TestDirectory::new() else { panic!( "临时目录" ); };
	let path = directory.database();
	let Ok( store ) = SqliteStore::open( &path ) else { panic!( "新建数据库" ); };
	let Ok( chat ) = store.create_session( ".", "原会话" ).await else { panic!( "创建会话" ); };
	let turn = TurnId::new();
	assert!( store.begin_turn( chat.id, turn, "升级前的消息" ).await.is_ok() );
	assert!( store.finish_turn( chat.id, turn, TurnStatus::Completed ).await.is_ok() );
	drop( store );
	// v5 与 v6 的差异为选型表，移除后再让真实打开流程执行迁移。
	let Ok( db ) = Connection::open( &path ) else { panic!( "读取新库" ); };
	assert_eq!( schema_version( &db ), crate::db::SCHEMA_VERSION );
	assert!( db.execute_batch( "DROP TABLE session_models; PRAGMA user_version=5;" ).is_ok() );
	assert_eq!( schema_version( &db ), 5 );
	drop( db );

	let Ok( store ) = SqliteStore::open( &path ) else { panic!( "升级 v5" ); };
	assert!( matches!( store.session_model( chat.id ).await, Ok( None ) ) );
	assert!( matches!( store.load_messages( chat.id ).await, Ok( rows ) if rows.len() == 1 && rows[0].text() == "升级前的消息" ) );
	let model = test_model( "http://127.0.0.1:32101/v1", None );
	assert!( store.set_session_model( chat.id, None, Some( model.clone() ) ).await.is_ok() );
	assert!( store.rename_session( chat.id, "升级后" ).await.is_ok() );
	drop( store );
	let Ok( store ) = SqliteStore::open( &path ) else { panic!( "重开 v6" ); };
	assert!( matches!( store.session_model( chat.id ).await, Ok( Some( saved ) ) if saved == model ) );
	drop( store );
	let Ok( db ) = Connection::open_with_flags( &path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY ) else { panic!( "读取升级库" ); };
	assert_eq!( schema_version( &db ), crate::db::SCHEMA_VERSION );
	let Ok( entries ) = directory.path.read_dir() else { panic!( "列出备份" ); };
	let mut backups = Vec::new();
	for entry in entries {
		let Ok( item ) = entry else { panic!( "读取目录项" ); };
		if item.path().extension().is_some_and( |ext| ext == "bak" ) { backups.push( item.path() ); }
	}
	let [ backup ] = backups.as_slice() else { panic!( "应只备份一次" ); };
	let Ok( original ) = Connection::open_with_flags( backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY ) else { panic!( "只读打开备份" ); };
	assert_eq!( schema_version( &original ), 5 );
	let sql = "SELECT s.title,m.body FROM sessions s JOIN messages m ON s.id=m.session_id WHERE s.id=?1";
	let Ok( ( title, body ) ) = original.query_row( sql, [ chat.id.to_string() ], |row| {
		match ( row.get::< _, String >( 0 ), row.get::< _, String >( 1 ) ) {
			( Ok( title ), Ok( body ) ) => Ok( ( title, body ) ),
			( Err( error ), _ ) | ( _, Err( error ) ) => Err( error ),
		}
	} ) else { panic!( "备份原会话" ); };
	assert_eq!( title, "原会话" );
	assert!( matches!( serde_json::from_str::< Message >( &body ), Ok( message ) if message.text() == "升级前的消息" ) );
}

#[ tokio::test ]
async fn session_model_atomic_draft_cas_and_independent_copies() {
	let Ok( directory ) = TestDirectory::new() else { panic!( "临时目录" ); };
	let Ok( store ) = SqliteStore::open( directory.database() ) else { panic!( "打开测试库" ); };
	let a = test_model( "http://127.0.0.1:32101/v1", None );
	let b = test_model( "http://127.0.0.1:32102/v1", Some( "none" ) );
	let mut invalid = json!( a );
	invalid["api_key"] = json!( "fixture" );
	assert!( serde_json::from_value::< crate::SessionModel >( invalid ).is_err() );
	let Ok( Some( draft ) ) = store.save_draft( None, None, "原草稿".into(), None ).await else { panic!( "写草稿" ); };
	assert!( matches!( store.create_session_with_draft_and_model( ".", "过期", Some( Uuid::new_v4() ), Some( a.clone() ) ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.list_sessions().await, Ok( list ) if list.is_empty() ) );
	let Ok( first ) = store.create_session_with_draft_and_model( ".", "甲", Some( draft ), Some( a.clone() ) ).await else { panic!( "绑定会话" ); };
	assert!( matches!( store.load_draft( Some( first.id ) ).await, Ok( saved ) if saved.text == "原草稿" ) );
	let Ok( second ) = store.create_session( ".", "乙" ).await else { panic!( "新会话" ); };
	let next = test_model( &a.endpoint, Some( "high" ) );
	let ( left, right ) = tokio::join!(
		store.set_session_model( first.id, Some( a.version ), Some( next.clone() ) ),
		store.set_session_model( second.id, None, Some( b.clone() ) )
	);
	assert!( left.is_ok() && right.is_ok() );
	assert!( matches!( store.set_session_model( first.id, Some( a.version ), None ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.session_model( first.id ).await, Ok( Some( saved ) ) if saved == next ) );
	assert!( matches!( store.session_model( second.id ).await, Ok( Some( saved ) ) if saved == b ) );
	let turn = TurnId::new();
	assert!( store.begin_turn( first.id, turn, "可恢复" ).await.is_ok() );
	assert!( store.finish_turn( first.id, turn, TurnStatus::Completed ).await.is_ok() );
	let Ok( child ) = store.fork_session( first.id, None, "分支" ).await else { panic!( "分支" ); };
	let Ok( undo ) = store.undo_session( first.id, 1 ).await else { panic!( "撤销" ); };
	let Ok( revision ) = serde_json::from_value::< Uuid >( undo["revision"].clone() ) else { panic!( "修订号" ); };
	let Ok( restored ) = store.restore_revision_copy( first.id, revision, ".", "恢复" ).await else { panic!( "恢复" ); };
	let mut versions = vec![ next.version ];
	for id in [ child.id, restored.id ] {
		let Ok( Some( saved ) ) = store.session_model( id ).await else { panic!( "副本缺少选型" ); };
		assert!( !versions.contains( &saved.version ) );
		versions.push( saved.version );
		assert_eq!( saved, crate::SessionModel { version: saved.version, ..next.clone() } );
	}
	let ( clear, change ) = tokio::join!(
		store.set_session_model( first.id, Some( next.version ), None ),
		store.set_session_model( first.id, Some( next.version ), Some( a.clone() ) )
	);
	assert!( matches!( ( clear, change ), ( Ok( () ), Err( AgentError::Busy( _ ) ) ) | ( Err( AgentError::Busy( _ ) ), Ok( () ) ) ) );
	assert!( matches!( store.session_model( second.id ).await, Ok( Some( saved ) ) if saved == b ) );
}

#[ tokio::test ]
async fn draft_moves_once_survives_restart_and_is_consumed_only_with_a_message() {
	let Ok( directory ) = TestDirectory::new() else { panic!( "临时目录" ); };
	let Ok( store ) = SqliteStore::open( directory.database() ) else { panic!( "打开测试库" ); };
	assert!( matches!( store.load_draft( None ).await, Ok( draft ) if draft.revision.is_none() ) );
	let file = aetherisle_core::InputAttachment::Text { name: "资料.md".into(), data: "YQ==".into(), text: String::new() };
	let Ok( Some( old ) ) = store.save_draft( None, None, "第一版".into(), Some( vec![ file.clone() ] ) ).await else { panic!( "存入草稿" ); };
	let Ok( Some( next ) ) = store.save_draft( None, Some( old ), "第二版".into(), None ).await else { panic!( "只改文字" ); };
	assert!( matches!( store.save_draft( None, None, "另一窗口".into(), None ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.create_session_with_draft( ".", "过期", Some( old ) ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.list_sessions().await, Ok( rows ) if rows.is_empty() ) );
	let Ok( chat ) = store.create_session_with_draft( ".", "写作", Some( next ) ).await else { panic!( "创建会话" ); };
	drop( store );
	let Ok( store ) = SqliteStore::open( directory.database() ) else { panic!( "重开测试库" ); };
	assert!( matches!( store.draft_keys().await, Ok( keys ) if keys == [ chat.id.to_string() ] ) );
	assert!( matches!( store.load_draft( None ).await, Ok( draft ) if draft.text.is_empty() && draft.attachments.is_empty() ) );
	let Ok( draft ) = store.load_draft( Some( chat.id ) ).await else { panic!( "读取草稿" ); };
	assert_eq!( draft.text, "第二版" );
	assert_eq!( draft.attachments, [ file ] );
	assert!( matches!( store.load_messages( chat.id ).await, Ok( rows ) if rows.is_empty() ) );
	let turn = TurnId::new();
	assert!( matches!( store.begin_input( chat.id, turn, &draft.text, &draft.attachments, Some( old ) ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.load_draft( Some( chat.id ) ).await, Ok( saved ) if saved.revision == Some( next ) ) );
	assert!( store.begin_input( chat.id, turn, &draft.text, &draft.attachments, Some( next ) ).await.is_ok() );
	assert!( matches!( store.load_messages( chat.id ).await, Ok( rows ) if rows.len() == 1 ) );
	assert!( matches!( store.draft_keys().await, Ok( keys ) if keys.is_empty() ) );
	assert!( matches!( store.save_draft( Some( chat.id ), Some( next ), "过期".into(), None ).await, Err( AgentError::Busy( _ ) ) ) );
}

#[ tokio::test ]
async fn draft_attachment_removal_and_queue_conflicts_do_not_affect_other_sessions() {
	let Ok( directory ) = TestDirectory::new() else { panic!( "临时目录" ); };
	let Ok( store ) = SqliteStore::open( directory.database() ) else { panic!( "测试库" ); };
	let Ok( chat ) = store.create_session( ".", "测试" ).await else { panic!( "会话" ); };
	let image = aetherisle_core::InputAttachment::Image { mime_type: "image/png".into(), data: "YQ==".into() };
	assert!( store.save_draft( None, None, String::new(), Some( vec![ image.clone(); 9 ] ) ).await.is_err() );
	let Ok( Some( a ) ) = store.save_draft( None, None, String::new(), Some( vec![ image ] ) ).await else { panic!( "图片草稿" ); };
	let id = Some( chat.id );
	let Ok( Some( b ) ) = store.save_draft( id, None, "队列".into(), None ).await else { panic!( "文字草稿" ); };
	let message = Message::User { content: "队列".into() };
	assert!( matches!( store.queue_input( chat.id, message.clone(), crate::QueuedInputMode::Queue, Some( a ) ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.queue_list( chat.id ).await, Ok( list ) if list == json!( [] ) ) );
	assert!( store.queue_input( chat.id, message, crate::QueuedInputMode::Queue, Some( b ) ).await.is_ok() );
	assert!( matches!( store.load_draft( id ).await, Ok( draft ) if draft.revision.is_none() ) );
	assert!( matches!( store.load_draft( None ).await, Ok( draft ) if draft.attachments.len() == 1 ) );
	assert!( matches!( store.save_draft( None, Some( a ), String::new(), Some( Vec::new() ) ).await, Ok( None ) ) );
	assert!( matches!( store.draft_keys().await, Ok( keys ) if keys.is_empty() ) );
}

#[ tokio::test ]
async fn rich_history_branch_archive_and_usage_survive_restart() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( directory ) => directory, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let session = match store.create_session( "D:/workspace", "parent" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	let turn = TurnId::new();
	let attachment = aetherisle_core::InputAttachment::Image { mime_type: "image/png".into(), data: "aW1hZ2U=".into() };
	if let Err( error ) = store.begin_rich_turn( session.id, turn, "看附件", &[ attachment ] ).await { return Err( error ); }
	assert!( matches!( store.fork_session( session.id, None, "busy" ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.archive_session( session.id, true ).await, Err( AgentError::Busy( _ ) ) ) );
	let usage = aetherisle_core::ModelUsage { input_tokens: Some( 20 ), output_tokens: Some( 4 ), cached_input_tokens: Some( 0 ), ..aetherisle_core::ModelUsage::default() };
	if let Err( error ) = store.record_usage( session.id, turn, &usage ).await { return Err( error ); }
	let assistant = Message::AssistantRich { content: "已看".into(), tool_calls: Vec::new(), reasoning: vec![ aetherisle_core::ReasoningBlock::Responses { issuer: "https://example.invalid/v1/responses".into(), model: "test".into(), id: Some( "reasoning1".into() ), encrypted_content: Some( "opaque".into() ), summary: Vec::new() } ] };
	if let Err( error ) = store.append_messages( session.id, turn, &[ assistant ] ).await { return Err( error ); }
	if let Err( error ) = store.finish_turn( session.id, turn, TurnStatus::Completed ).await { return Err( error ); }
	assert!( store.fork_session( session.id, Some( 1 ), "bad-boundary" ).await.is_err() );
	let branch = match store.fork_session( session.id, None, "child" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	if let Err( error ) = store.rename_session( branch.id, " child renamed " ).await { return Err( error ); }
	if let Err( error ) = store.archive_session( session.id, true ).await { return Err( error ); }
	drop( store );
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let parent = match store.load_messages( session.id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	let child = match store.load_messages( branch.id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	assert_eq!( child, parent );
	let reports = match store.session_usage( session.id ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( reports.requests_with_usage, 1 );
	assert_eq!( reports.usage, usage );
	let branch_usage = match store.session_usage( branch.id ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
	assert_eq!( branch_usage.requests_with_usage, 0 );
	assert_eq!( branch_usage.usage.input_tokens, None );
	let links = match store.session_links().await { Ok( links ) => links, Err( error ) => return Err( error ) };
	assert_eq!( links.len(), 1 );
	assert_eq!( links[ 0 ].parent, session.id );
	assert_eq!( links[ 0 ].through_messages, 2 );
	let archived = match store.archived_ids().await { Ok( ids ) => ids, Err( error ) => return Err( error ) };
	assert_eq!( archived, vec![ session.id ] );
	if let Err( error ) = store.archive_session( session.id, false ).await { return Err( error ); }
	let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
	assert!( sessions.iter().any( |session| session.id == branch.id && session.title == "child renamed" ) );
	Ok( () )
}

#[ tokio::test ]
async fn profile_usage_counts_archived_answers_summaries_and_new_branch_requests() -> Result< (), AgentError > {
	use aetherisle_core::{ CostStatus, ModelCost, ModelUsage };

	let directory = match TestDirectory::new() { Ok( value ) => value, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let empty = match store.profile_usage().await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( empty.requests_with_usage, 0 );
	assert_eq!( empty.usage, ModelUsage::default() );

	let cost = |amount: &str| ModelCost {
		amount_usd: Some( amount.into() ), status: CostStatus::Known, source: "fixture".into(), pricing_version: None, notes: Vec::new(),
	};
	let answer = ModelUsage {
		input_tokens: Some( 20 ), output_tokens: Some( 4 ), cached_input_tokens: Some( 2 ),
		reasoning_tokens: Some( 1 ), cost: Some( cost( "0.1" ) ), ..ModelUsage::default()
	};
	let summary = ModelUsage {
		input_tokens: Some( 9 ), output_tokens: Some( 2 ), cached_input_tokens: Some( 0 ),
		cost: Some( cost( "0.2" ) ), ..ModelUsage::default()
	};
	let parent = match store.create_session( ".", "原会话" ).await { Ok( chat ) => chat.id, Err( error ) => return Err( error ) };
	let turn = TurnId::new();
	if let Err( error ) = store.begin_turn( parent, turn, "问题" ).await { return Err( error ); }
	if let Err( error ) = store.record_usage( parent, turn, &answer ).await { return Err( error ); }
	let reply = Message::Assistant { content: "回答".into(), tool_calls: Vec::new() };
	if let Err( error ) = store.append_messages( parent, turn, &[ reply ] ).await { return Err( error ); }
	if let Err( error ) = store.finish_turn( parent, turn, TurnStatus::Completed ).await { return Err( error ); }
	if let Err( error ) = store.record_auxiliary_usage( parent, "compression", &summary ).await { return Err( error ); }
	let child = match store.fork_session( parent, None, "新分支" ).await { Ok( chat ) => chat.id, Err( error ) => return Err( error ) };
	if let Err( error ) = store.archive_session( parent, true ).await { return Err( error ); }

	// 分支只计算自己的请求。即使用量恰好相同，且请求随后失败，也不能丢掉服务已经回报的数据。
	let next = TurnId::new();
	if let Err( error ) = store.begin_turn( child, next, "追问" ).await { return Err( error ); }
	if let Err( error ) = store.record_usage( child, next, &answer ).await { return Err( error ); }
	if let Err( error ) = store.finish_turn( child, next, TurnStatus::Failed ).await { return Err( error ); }
	drop( store );
	let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let report = match store.profile_usage().await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( report.requests_with_usage, 3 );
	assert_eq!( report.usage.input_tokens, Some( 49 ) );
	assert_eq!( report.usage.output_tokens, Some( 10 ) );
	assert_eq!( report.usage.cached_input_tokens, Some( 4 ) );
	assert_eq!( report.usage.reasoning_tokens, None );
	let Some( total ) = report.usage.cost else { panic!( "三次请求均已报告费用" ); };
	assert_eq!( total.amount_usd.as_deref(), Some( "0.4" ) );
	assert_eq!( total.status, CostStatus::Known );
	assert!( report.scope.contains( "归档" ) );
	let branch = match store.session_usage( child ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( branch.requests_with_usage, 1 );
	assert_eq!( branch.usage, answer );
	Ok( () )
}

#[ tokio::test ]
async fn profile_usage_keeps_overflow_unknown_and_profiles_separate() -> Result< (), AgentError > {
	use aetherisle_core::ModelUsage;

	let directory = match TestDirectory::new() { Ok( value ) => value, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	// 仅有摘要用量的会话也要计入。某一列溢出不能影响其他列，后续记录也不能让它重新从零计数。
	for ( title, tokens ) in [ ( "甲", u64::MAX ), ( "乙", 1 ), ( "丙", 8 ) ] {
		let chat = match store.create_session( ".", title ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let usage = ModelUsage { input_tokens: Some( tokens ), output_tokens: Some( 2 ), ..ModelUsage::default() };
		if let Err( error ) = store.record_auxiliary_usage( chat.id, "compression", &usage ).await { return Err( error ); }
	}
	let report = match store.profile_usage().await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( report.requests_with_usage, 3 );
	assert_eq!( report.usage.input_tokens, None );
	assert_eq!( report.usage.output_tokens, Some( 6 ) );
	let other = match SqliteStore::open( directory.path.join( "other.db" ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let separate = match other.profile_usage().await { Ok( value ) => value, Err( error ) => return Err( error ) };
	assert_eq!( separate.requests_with_usage, 0 );
	assert_eq!( separate.usage, ModelUsage::default() );
	Ok( () )
}

#[ test ]
fn usage_sum_does_not_turn_missing_or_overflow_into_zero() {
	let known = aetherisle_core::ModelUsage { input_tokens: Some( u64::MAX ), output_tokens: Some( 0 ), ..aetherisle_core::ModelUsage::default() };
	let other = aetherisle_core::ModelUsage { input_tokens: Some( 1 ), output_tokens: Some( 2 ), ..aetherisle_core::ModelUsage::default() };
	let combined = crate::sum_usage( &known, &other );
	assert_eq!( combined.input_tokens, None );
	assert_eq!( combined.output_tokens, Some( 2 ) );
	assert_eq!( combined.cached_input_tokens, None );
}

#[ tokio::test ]
async fn committed_messages_survive_reopen() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( directory ) => directory, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let session = match store.create_session( "D:/workspace", "持久会话" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	let turn = TurnId::new();
	let input = " 保留 空白\n";
	if let Err( error ) = store.begin_turn( session.id, turn, input ).await { return Err( error ); }
	let assistant = Message::Assistant { content: "已保存".into(), tool_calls: Vec::new() };
	if let Err( error ) = store.append_messages( session.id, turn, std::slice::from_ref( &assistant ) ).await { return Err( error ); }
	if let Err( error ) = store.finish_turn( session.id, turn, TurnStatus::Completed ).await { return Err( error ); }
	drop( store );
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let recovered = match store.recover_interrupted().await { Ok( count ) => count, Err( error ) => return Err( error ) };
	assert_eq!( recovered, 0 );
	let messages = match store.load_messages( session.id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	assert_eq!( messages, vec![ Message::User { content: input.into() }, assistant ] );
	let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
	assert_eq!( sessions.len(), 1 );
	assert_eq!( sessions[ 0 ].id, session.id );
	assert_eq!( sessions[ 0 ].title, "持久会话" );
	Ok( () )
}

#[ tokio::test ]
async fn concurrent_turns_reject_same_session_and_preserve_other_sessions() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( directory ) => directory, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let first = match store.create_session( "D:/first", "first" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	let second = match store.create_session( "D:/second", "second" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	let turn_a = TurnId::new();
	let turn_b = TurnId::new();
	let ( result_a, result_b ) = tokio::join!( store.begin_turn( first.id, turn_a, "a" ), store.begin_turn( first.id, turn_b, "b" ) );
	let active = match ( result_a, result_b ) {
		( Ok( _ ), Err( AgentError::Busy( _ ) ) ) => turn_a,
		( Err( AgentError::Busy( _ ) ), Ok( _ ) ) => turn_b,
		_ => return Err( AgentError::Storage( "同会话并发没有恰好一个成功".into() ) ),
	};
	let other = TurnId::new();
	if let Err( error ) = store.begin_turn( second.id, other, "second message" ).await { return Err( error ); }
	let assistant = Message::Assistant { content: "隔离".into(), tool_calls: Vec::new() };
	assert!( matches!( store.append_messages( second.id, active, &[ assistant ] ).await, Err( AgentError::Storage( _ ) ) ) );
	if let Err( error ) = store.finish_turn( first.id, active, TurnStatus::Cancelled ).await { return Err( error ); }
	let second_messages = match store.load_messages( second.id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	assert_eq!( second_messages, vec![ Message::User { content: "second message".into() } ] );
	if let Err( error ) = store.finish_turn( second.id, other, TurnStatus::Cancelled ).await { return Err( error ); }
	Ok( () )
}

#[ tokio::test ]
async fn recovery_preserves_committed_result_and_closes_unknown_result_once() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( directory ) => directory, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let session = match store.create_session( "D:/workspace", "recovery" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	let turn = TurnId::new();
	if let Err( error ) = store.begin_turn( session.id, turn, "run two tools" ).await { return Err( error ); }
	let assistant = Message::Assistant { content: String::new(), tool_calls: vec![ call( "known" ), call( "unknown" ) ] };
	let known = Message::Tool { tool_call_id: "known".into(), name: "read_file".into(), content: "committed".into(), is_error: false };
	if let Err( error ) = store.append_messages( session.id, turn, &[ assistant, known.clone() ] ).await { return Err( error ); }
	drop( store );
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let recovered = match store.recover_interrupted().await { Ok( count ) => count, Err( error ) => return Err( error ) };
	assert_eq!( recovered, 1 );
	let messages = match store.load_messages( session.id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	assert_eq!( messages.len(), 4 );
	assert_eq!( messages[ 2 ], known );
	match &messages[ 3 ] {
		Message::Tool { tool_call_id, is_error, content, .. } => {
			assert_eq!( tool_call_id, "unknown" );
			assert!( is_error );
			assert!( content.contains( "执行状态未知" ) );
		}
		_ => return Err( AgentError::Storage( "恢复未生成对应工具错误结果".into() ) ),
	}
	let recovered_again = match store.recover_interrupted().await { Ok( count ) => count, Err( error ) => return Err( error ) };
	assert_eq!( recovered_again, 0 );
	let resumed = TurnId::new();
	let history = match store.begin_turn( session.id, resumed, "continue" ).await { Ok( history ) => history, Err( error ) => return Err( error ) };
	assert_eq!( history.len(), 5 );
	if let Err( error ) = store.finish_turn( session.id, resumed, TurnStatus::Cancelled ).await { return Err( error ); }
	Ok( () )
}

#[ tokio::test ]
async fn invalid_tool_batch_is_atomic_and_failed_turn_repairs_pairing() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( directory ) => directory, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	let session = match store.create_session( "D:/workspace", "atomic" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	let turn = TurnId::new();
	if let Err( error ) = store.begin_turn( session.id, turn, "tool" ).await { return Err( error ); }
	let duplicate = Message::Assistant { content: String::new(), tool_calls: vec![ call( "same" ), call( "same" ) ] };
	assert!( matches!( store.append_messages( session.id, turn, &[ duplicate ] ).await, Err( AgentError::Storage( _ ) ) ) );
	let history = match store.load_messages( session.id ).await { Ok( history ) => history, Err( error ) => return Err( error ) };
	assert_eq!( history.len(), 1 );
	let valid = Message::Assistant { content: String::new(), tool_calls: vec![ call( "pending" ) ] };
	if let Err( error ) = store.append_messages( session.id, turn, &[ valid ] ).await { return Err( error ); }
	assert!( matches!( store.finish_turn( session.id, turn, TurnStatus::Completed ).await, Err( AgentError::Storage( _ ) ) ) );
	assert!( matches!( store.finish_turn( session.id, turn, TurnStatus::Running ).await, Err( AgentError::InvalidInput( _ ) ) ) );
	if let Err( error ) = store.finish_turn( session.id, turn, TurnStatus::Failed ).await { return Err( error ); }
	let history = match store.load_messages( session.id ).await { Ok( history ) => history, Err( error ) => return Err( error ) };
	assert_eq!( history.len(), 3 );
	assert!( matches!( &history[ 2 ], Message::Tool { is_error: true, tool_call_id, .. } if tool_call_id == "pending" ) );
	assert!( matches!( store.append_messages( session.id, turn, &[] ).await, Err( AgentError::Storage( _ ) ) ) );
	Ok( () )
}

#[ tokio::test ]
async fn facts_use_literal_bound_parameters_and_feedback_recurrence_reopens() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( directory ) => directory, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	if let Err( error ) = store.fact_put( "用户偏好", "使用 Rust；查询字符 %_ 是普通文本" ).await { return Err( error ); }
	if let Err( error ) = store.fact_put( "other", "different" ).await { return Err( error ); }
	let chinese = match store.fact_search( "用户", 10 ).await { Ok( facts ) => facts, Err( error ) => return Err( error ) };
	assert_eq!( chinese.len(), 1 );
	let literal = match store.fact_search( "%_", 10 ).await { Ok( facts ) => facts, Err( error ) => return Err( error ) };
	assert_eq!( literal.len(), 1 );
	let injection = match store.fact_search( "' OR 1=1 --", 10 ).await { Ok( facts ) => facts, Err( error ) => return Err( error ) };
	assert!( injection.is_empty() );
	let issue = match store.feedback_record( "failure", "first occurrence" ).await { Ok( issue ) => issue, Err( error ) => return Err( error ) };
	assert_eq!( issue.status, FeedbackStatus::Open );
	assert_eq!( issue.occurrences, 1 );
	assert!( matches!( store.feedback_set_status( "failure", FeedbackStatus::Verified ).await, Err( AgentError::InvalidInput( _ ) ) ) );
	if let Err( error ) = store.feedback_set_status( "failure", FeedbackStatus::Fixed ).await { return Err( error ); }
	let issue = match store.feedback_set_status( "failure", FeedbackStatus::Verified ).await { Ok( issue ) => issue, Err( error ) => return Err( error ) };
	assert_eq!( issue.status, FeedbackStatus::Verified );
	let issue = match store.feedback_record( "failure", "regression" ).await { Ok( issue ) => issue, Err( error ) => return Err( error ) };
	assert_eq!( issue.status, FeedbackStatus::Open );
	assert_eq!( issue.occurrences, 2 );
	assert_eq!( issue.detail, "regression" );
	Ok( () )
}

#[ test ]
fn database_lock_and_unknown_schema_are_rejected() -> Result< (), AgentError > {
	let directory = match TestDirectory::new() { Ok( directory ) => directory, Err( error ) => return Err( error ) };
	let store = match SqliteStore::open( directory.database() ) { Ok( store ) => store, Err( error ) => return Err( error ) };
	assert!( matches!( SqliteStore::open( directory.database() ), Err( AgentError::Busy( _ ) ) ) );
	drop( store );
	let old_path = directory.path.join( "old.db" );
	let old = match Connection::open( &old_path ) { Ok( connection ) => connection, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
	if let Err( error ) = old.execute_batch( "CREATE TABLE sessions (legacy TEXT); INSERT INTO sessions VALUES ('preserved');" ) { return Err( AgentError::Storage( error.to_string() ) ); }
	drop( old );
	assert!( matches!( SqliteStore::open( &old_path ), Err( AgentError::Storage( _ ) ) ) );
	let old = match Connection::open( &old_path ) { Ok( connection ) => connection, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
	let original: String = match old.query_row( "SELECT legacy FROM sessions", [], |row| row.get( 0 ) ) { Ok( original ) => original, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
	assert_eq!( original, "preserved" );
	let future_path = directory.path.join( "future.db" );
	let future = match Connection::open( &future_path ) { Ok( connection ) => connection, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
	if let Err( error ) = future.execute_batch( "PRAGMA application_id = 1213354836; PRAGMA user_version = 999;" ) { return Err( AgentError::Storage( error.to_string() ) ); }
	drop( future );
	assert!( matches!( SqliteStore::open( future_path ), Err( AgentError::Storage( _ ) ) ) );
	Ok( () )
}
