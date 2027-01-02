//! ::  Project Path  ->  AetherIsle :: crates/store/src/social_tests.rs :: main
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2027-01-02

use super::*;
use crate::SocialMessage;

fn mail( sender: &str, message_id: &str ) -> SocialMessage {
	SocialMessage {
		channel: "example-chat".into(), instance: "account".into(), sender: sender.into(), message_id: message_id.into(),
		display_name: Some( "同名".into() ), text: "默认工作区和项目都被提到了".into(),
	}
}

#[ tokio::test ]
async fn social_isolates_contacts_accounts_channels_and_profiles_without_matching_text() {
	let Ok( dir ) = TestDirectory::new() else { panic!( "临时目录" ); };
	let Ok( store ) = SqliteStore::open( dir.database() ) else { panic!( "建库" ); };
	let profile = Uuid::new_v4();
	assert!( matches!( store.social_sessions().await, Ok( rows ) if rows.is_empty() ) );
	let Ok( a ) = store.receive_social( profile, ".", mail( "a", "one" ) ).await else { panic!( "收件" ); };
	for ( agent, input ) in [
		( profile, mail( "b", "one" ) ),
		( profile, SocialMessage { instance: "another".into(), ..mail( "a", "one" ) } ),
		( profile, SocialMessage { channel: "other".into(), ..mail( "a", "one" ) } ),
		( Uuid::new_v4(), mail( "a", "one" ) ),
	] {
		assert!( matches!( store.receive_social( agent, ".", input ).await, Ok( id ) if id != a ) );
	}
	assert!( matches!( store.social_sessions().await, Ok( rows ) if rows.len() == 5 && rows.iter().all( |item| item.link_id.is_none() ) ) );
	assert!( matches!( store.work_items().await, Ok( rows ) if rows.is_empty() ) );
	assert!( store.receive_social( profile, ".", mail( "", "one" ) ).await.is_err() );
	assert!( store.receive_social( profile, ".", SocialMessage { channel: "local".into(), ..mail( "a", "one" ) } ).await.is_err() );
	drop( store );
	let Ok( store ) = SqliteStore::open( dir.database() ) else { panic!( "重开" ); };
	assert!( matches!( store.receive_social( profile, ".", mail( "a", "one" ) ).await, Ok( id ) if id == a ) );
	let conflict = SocialMessage { text: "替换".into(), ..mail( "a", "one" ) };
	assert!( matches!( store.receive_social( profile, ".", conflict ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( store.load_messages( a ).await, Ok( rows ) if rows.len() == 1 ) );
	let turn = TurnId::new();
	assert!( store.begin_turn( a, turn, "在本机输入" ).await.is_ok() );
	assert!( matches!( store.receive_social( profile, ".", mail( "a", "two" ) ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( store.finish_turn( a, turn, TurnStatus::Completed ).await.is_ok() );
	let renamed = SocialMessage { display_name: Some( "换昵称".into() ), ..mail( "a", "two" ) };
	assert!( matches!( store.receive_social( profile, ".", renamed ).await, Ok( id ) if id == a ) );
	assert!( matches!( store.conversation_preview( a ).await, Ok( ( rows, incoming ) ) if rows.len() == 3 && incoming == [ 0, 2 ] ) );
}

#[ tokio::test ]
async fn social_links_survive_restart_without_changing_history_draft_or_access() {
	let Ok( dir ) = TestDirectory::new() else { panic!( "临时目录" ); };
	let Ok( store ) = SqliteStore::open( dir.database() ) else { panic!( "建库" ); };
	let Ok( local ) = store.create_session( ".", "已有本地对话" ).await else { panic!( "旧档案" ); };
	let Ok( default ) = store.link_social( local.id, None ).await else { panic!( "默认工作区" ); };
	assert!( matches!( store.social_sessions().await, Ok( rows ) if rows.len() == 1 && rows[0].channel == "local"
		&& rows[0].link_id.is_some() && rows[0].workspace_id.is_none() ) );
	assert!( store.unlink_social( local.id, default ).await.is_ok() );
	assert!( store.archive_session( local.id, true ).await.is_ok() );
	assert!( store.link_social( local.id, None ).await.is_err() );
	let profile = Uuid::new_v4();
	let Ok( id ) = store.receive_social( profile, ".", mail( "a", "one" ) ).await else { panic!( "来信" ); };
	let Ok( root ) = std::env::current_dir() else { panic!( "工作目录" ); };
	let Ok( project ) = store.add_workspace( "项目", root.to_string_lossy().into_owned() ).await else { panic!( "登记" ); };
	assert!( store.save_draft( Some( id ), None, "草稿".into(), None ).await.is_ok() );
	assert!( store.link_social( id, Some( Uuid::new_v4() ) ).await.is_err() );
	let Ok( link ) = store.link_social( id, Some( project ) ).await else { panic!( "链接" ); };
	assert!( store.link_social( id, None ).await.is_err() );
	drop( store );
	let Ok( store ) = SqliteStore::open( dir.database() ) else { panic!( "重开" ); };
	assert!( matches!( store.social_sessions().await, Ok( rows ) if rows.len() == 1 && rows[0].id == id.to_string()
		&& rows[0].channel == "example-chat" && rows[0].workspace_id == Some( project.to_string() ) ) );
	assert!( matches!( store.task_workspace( id ).await, Ok( None ) ) );
	assert!( matches!( store.receive_social( profile, ".", mail( "a", "two" ) ).await, Ok( again ) if again == id ) );
	assert!( store.unlink_social( id, link ).await.is_ok() );
	let Ok( current ) = store.link_social( id, None ).await else { panic!( "重新链接" ); };
	assert!( matches!( store.unlink_social( id, link ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( store.unlink_social( id, current ).await.is_ok() );
	assert!( matches!( store.social_sessions().await, Ok( rows ) if rows.len() == 1 && rows[0].link_id.is_none() && rows[0].channel == "example-chat" ) );
	assert!( matches!( store.load_draft( Some( id ) ).await, Ok( draft ) if draft.text == "草稿" ) );
	assert!( matches!( store.conversation_preview( id ).await, Ok( ( rows, incoming ) ) if rows.len() == 2 && incoming == [ 0, 1 ] ) );
}
