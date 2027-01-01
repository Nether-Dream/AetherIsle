//! ::  Project Path  ->  AetherIsle :: crates/store/src/work_tests.rs :: main
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2027-01-01

use super::*;
use crate::{ WorkReceiptRequest, WorkRequest, WorkUpdate };

fn task( request_id: Uuid ) -> WorkRequest {
	WorkRequest {
		request_id, origin: None, channel: "qq".into(), title: "内部标题".into(),
		text: "原文留在工作台".into(), binding: Some( "a".repeat( 64 ) ), workspace_id: None,
	}
}

fn progress( revision: Uuid, previous: Option< Uuid >, note: &str ) -> WorkUpdate {
	WorkUpdate { revision, previous, phase: "working".into(), note: note.into() }
}

#[ tokio::test ]
async fn work_delivery_survives_retry_restart_and_wrong_binding() {
	let Ok( directory ) = TestDirectory::new() else { panic!( "无法建立临时目录" ); };
	let Ok( store ) = SqliteStore::open( directory.database() ) else { panic!( "打开测试库失败" ); };
	let request = Uuid::new_v4();
	let Ok( id ) = store.publish_work( "test", task( request ) ).await else { panic!( "投递失败" ); };
	let Ok( draft ) = store.load_draft( Some( id ) ).await else { panic!( "读取草稿失败" ); };
	assert_eq!( draft.text, "原文留在工作台" );
	assert!( store.save_draft( Some( id ), draft.revision, "本机编辑过".into(), None ).await.is_ok() );
	let revision = Uuid::new_v4();
	assert!( store.report_work( id, progress( revision, None, "已核对" ) ).await.is_ok() );
	drop( store );

	let Ok( store ) = SqliteStore::open( directory.database() ) else { panic!( "重开测试库失败" ); };
	assert!( matches!( store.publish_work( "test", task( request ) ).await, Ok( again ) if again == id ) );
	assert!( matches!( store.load_draft( Some( id ) ).await, Ok( data ) if data.text == "本机编辑过" ) );
	let other = WorkRequest { binding: Some( "b".repeat( 64 ) ), ..task( request ) };
	assert!( matches!( store.publish_work( "test", other ).await, Err( AgentError::Busy( _ ) ) ) );
	let lookup = |channel: &str, value: &str| WorkReceiptRequest { id, channel: channel.into(), binding: value.repeat( 64 ) };
	for invalid in [ lookup( "telegram", "a" ), lookup( "qq", "b" ), lookup( "qq", "z" ) ] {
		assert!( matches!( store.work_receipt( invalid ).await, Err( AgentError::NotFound( _ ) ) ) );
	}
	let Ok( receipt ) = store.work_receipt( lookup( "qq", "a" ) ).await else { panic!( "未找到合法回执" ); };
	assert!( matches!( receipt.progress, Some( item ) if item.note == "已核对" ) );
	assert_eq!( receipt.status, "pending" );
	assert!( matches!( store.work_items().await, Ok( items ) if items.len() == 1 && items[0].bound && items[0].phase.as_deref() == Some( "working" ) ) );
}

#[ tokio::test ]
async fn work_progress_preserves_history_and_detects_stale_edits() {
	let Ok( directory ) = TestDirectory::new() else { panic!( "临时目录" ); };
	let Ok( store ) = SqliteStore::open( directory.database() ) else { panic!( "初始化" ); };
	let Ok( chat ) = store.create_session( "test", "日常" ).await else { panic!( "创建日常" ); };
	let first = Uuid::new_v4();
	let second = Uuid::new_v4();
	assert!( matches!( store.report_work( chat.id, progress( first, None, "无任务" ) ).await, Err( AgentError::NotFound( _ ) ) ) );
	let local = WorkRequest { origin: Some( chat.id ), channel: "chat".into(), binding: None, ..task( Uuid::new_v4() ) };
	let Ok( id ) = store.publish_work( "test", local ).await else { panic!( "发布失败" ); };
	assert!( matches!( store.work_receipt( WorkReceiptRequest { id, channel: "chat".into(), binding: "a".repeat( 64 ) } ).await, Err( AgentError::NotFound( _ ) ) ) );
	assert!( matches!( store.report_work( id, progress( first, None, &"超".repeat( 1025 ) ) ).await, Err( AgentError::InvalidInput( _ ) ) ) );
	assert!( store.report_work( id, progress( first, None, "第一条" ) ).await.is_ok() );
	assert!( matches!( store.report_work( id, progress( first, None, "冲突" ) ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.report_work( id, progress( second, None, "过期" ) ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( store.report_work( id, progress( second, Some( first ), "第二条" ) ).await.is_ok() );
	assert!( matches!( store.report_work( id, progress( first, None, "第一条" ) ).await, Ok( value ) if value == first ) );
	let turn = TurnId::new();
	assert!( store.begin_turn( id, turn, "独立回合" ).await.is_ok() );
	assert!( store.finish_turn( id, turn, TurnStatus::Completed ).await.is_ok() );
	let Ok( items ) = store.work_items().await else { panic!( "读取任务失败" ); };
	assert!( matches!( items.first(), Some( item ) if item.message_seq > 0 && item.status == "completed"
		&& item.phase.as_deref() == Some( "working" ) && item.origin == Some( chat.id.to_string() ) ) );
	assert!( store.archive_session( id, true ).await.is_ok() );
	assert!( matches!( store.report_work( id, progress( Uuid::new_v4(), Some( second ), "归档后" ) ).await, Err( AgentError::Busy( _ ) ) ) );
	let Ok( entries ) = store.work_progress( id ).await else { panic!( "读取历史失败" ); };
	assert_eq!( entries.iter().map( |item| item.note.as_str() ).collect::< Vec< _ > >(), [ "第二条", "第一条" ] );
	assert!( matches!( store.load_messages( chat.id ).await, Ok( messages ) if messages.is_empty() ) );
}

#[ tokio::test ]
async fn workspace_binding_is_atomic_scoped_and_preserves_history() {
	let Ok( directory ) = TestDirectory::new() else { panic!( "临时目录" ); };
	let Ok( store ) = SqliteStore::open( directory.database() ) else { panic!( "初始化" ); };
	let Ok( old ) = store.publish_work( "original", task( Uuid::new_v4() ) ).await else { panic!( "旧任务" ); };
	assert!( matches!( store.task_workspace( old ).await, Ok( None ) ) );
	let Ok( path ) = std::env::current_dir() else { panic!( "工作区目录" ); };
	let path = path.to_string_lossy().into_owned();
	let Ok( project ) = store.add_workspace( "演示", path.clone() ).await else { panic!( "登记" ); };
	assert!( store.add_workspace( "重复", path.clone() ).await.is_err() );
	let request = Uuid::new_v4();
	let post = |id, workspace_id| WorkRequest { channel: "work".into(), binding: None, workspace_id, ..task( id ) };
	assert!( store.publish_work( "base", WorkRequest { workspace_id: Some( project ), ..task( request ) } ).await.is_err() );
	assert!( store.publish_work( "base", post( request, Some( Uuid::new_v4() ) ) ).await.is_err() );
	let Ok( id ) = store.publish_work( "base", post( request, Some( project ) ) ).await else { panic!( "发布" ); };
	assert!( matches!( store.publish_work( "base", post( request, None ) ).await, Err( AgentError::Busy( _ ) ) ) );
	drop( store );
	let Ok( store ) = SqliteStore::open( directory.database() ) else { panic!( "重启" ); };
	assert!( matches!( store.task_workspace( id ).await, Ok( Some( value ) ) if value == path ) );
	assert!( store.assign_workspace( old, project ).await.is_ok() );
	assert!( store.assign_workspace( old, project ).await.is_err() );
	assert!( matches!( store.task_workspace( old ).await, Ok( Some( value ) ) if value == path ) );
	let Ok( items ) = store.workspaces().await else { panic!( "工作区列表" ); };
	let Ok( version ) = Uuid::parse_str( &items[0].revision ) else { panic!( "版本" ); };
	assert!( store.update_workspace( project, version, "新名字", true ).await.is_ok() );
	assert!( matches!( store.update_workspace( project, version, "旧版本", false ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( store.task_workspace( id ).await.is_err() );
	assert!( matches!( store.publish_work( "base", post( request, Some( project ) ) ).await, Ok( retry ) if retry == id ) );
	assert!( store.publish_work( "base", post( Uuid::new_v4(), Some( project ) ) ).await.is_err() );
	assert!( matches!( store.work_items().await, Ok( rows ) if rows.len() == 2 && rows.iter().any( |row| row.workspace_id == Some( project.to_string() ) ) ) );
	assert!( matches!( store.load_draft( Some( id ) ).await, Ok( draft ) if draft.text == "原文留在工作台" ) );
}
