//! ::  Project Path  ->  AetherIsle :: crates/runtime/tests/profile_import.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-31

use aetherisle_core::{ AgentError, InputAttachment, Message, SessionStore };
use aetherisle_runtime::PortableProfile;
use aetherisle_store::SqliteStore;
use std::{ fs, path::PathBuf };
use uuid::Uuid;

const DB: &str = "rust-state-v1.db";

fn checked< T, E: std::fmt::Display >( result: Result< T, E > ) -> T {
	match result { Ok( value ) => value, Err( error ) => panic!( "测试准备或读回失败：{error}" ) }
}

struct Fixture( PathBuf );

impl Fixture {
	fn create() -> Self {
		let path = std::env::temp_dir().join( format!( "aetherisle-profiles-{}", Uuid::new_v4() ) );
		checked( fs::create_dir( &path ) );
		Self( path )
	}
}

impl Drop for Fixture {
	fn drop( &mut self ) {
		// 只回收本次成功独占创建的临时目录。
		if self.0.parent() == Some( std::env::temp_dir().as_path() ) && self.0.file_name().is_some_and( |name| name.to_string_lossy().starts_with( "aetherisle-profiles-" ) )
			&& let Err( error ) = fs::remove_dir_all( &self.0 ) { eprintln!( "测试目录清理失败：{error}" ); }
	}
}

#[ test ]
fn repeated_rename_keeps_the_active_home_and_allows_reusing_a_label() {
	let dir = Fixture::create();
	let active = checked( PortableProfile::open( &dir.0 ) );
	let id = active.agent_id;
	let db = checked( SqliteStore::open( active.home.join( DB ) ) );
	let other = checked( PortableProfile::create( &dir.0, "乙" ) );
	for ( old, new ) in [ ( "default", "甲" ), ( "甲", "夏夜" ), ( "夏夜", "甲" ) ] {
		checked( PortableProfile::rename_display( &dir.0, id, old, new ) );
		let same = checked( PortableProfile::named( &dir.0, new ) );
		assert!( same.agent_id == id && same.home == active.home && same.primary );
	}
	assert!( PortableProfile::rename_display( &dir.0, id, "夏夜", "无效" ).is_err() );
	assert!( PortableProfile::rename_display( &dir.0, other.agent_id, "甲", "无效" ).is_err() );
	assert!( PortableProfile::rename_display( &dir.0, id, "甲", "乙" ).is_err() );
	let reused = checked( PortableProfile::create( &dir.0, "default" ) );
	assert!( reused.home != active.home && reused.agent_id != id );
	assert!( PortableProfile::create( &dir.0, "默认档案" ).is_err() );
	drop( db );
	assert_eq!( checked( PortableProfile::open( &dir.0 ) ).agent_id, id );
}

#[ test ]
fn availability_is_reversible_and_an_inactive_profile_cannot_be_selected() {
	let dir = Fixture::create();
	let active = checked( PortableProfile::open( &dir.0 ) );
	let second = checked( PortableProfile::create( &dir.0, "乙" ) );
	assert!( checked( PortableProfile::enabled( &second.home ) ) );
	assert!( PortableProfile::set_enabled( &dir.0, active.agent_id, &active.name, false ).is_err() );
	checked( PortableProfile::set_enabled( &dir.0, second.agent_id, "乙", false ) );
	checked( PortableProfile::rename_display( &dir.0, second.agent_id, "乙", "乙二" ) );
	assert!( second.activate().is_err() );
	assert_eq!( checked( PortableProfile::open( &dir.0 ) ).agent_id, active.agent_id );
	assert!( PortableProfile::set_enabled( &dir.0, active.agent_id, "乙二", true ).is_err() );
	checked( PortableProfile::set_enabled( &dir.0, second.agent_id, "乙二", true ) );
	checked( second.activate() );
	assert_eq!( checked( PortableProfile::open( &dir.0 ) ).name, "乙二" );
}

#[ tokio::test ]
async fn copy_preserves_original_id_messages_and_independent_attachment_bytes() {
	let dir = Fixture::create();
	let old = dir.0.join( "AiWS-Old" );
	let new = dir.0.join( "AetherIsle-New" );
	let primary = checked( PortableProfile::open( &old ) );
	let id = primary.agent_id;
	let original = primary.home.clone();
	let current = checked( PortableProfile::open( &new ) );
	let store = checked( SqliteStore::open( original.join( DB ) ) );
	let history = vec![
		Message::User { content: "_objects_v1".into() },
		Message::UserRich { content: "查看".into(), attachments: vec![ InputAttachment::Image { mime_type: "image/png".into(), data: "YWJj".into() } ] },
	];
	let session = checked( store.import_session( ".", "仅测试", history.clone() ).await );
	assert_eq!( checked( store.load_messages( session.id ).await ), history );
	drop( store );
	let config = old.join( "config" );
	checked( fs::create_dir_all( &config ) );
	checked( fs::write( config.join( "personal.json" ), id.to_string() ) );
	// 当前切到副档案时，主档案仍应读取程序根目录中的配置。
	let other = checked( PortableProfile::create( &old, "其他档案" ) );
	checked( other.activate() );
	checked( PortableProfile::set_enabled( &old, id, "default", false ) );
	drop( other );
	let migrate = || PortableProfile::import_profile( &new, &original, id, "default", "导入的档案", |raw, key| {
		assert_eq!( raw, key.to_string() );
		Ok( () )
	} );
	assert!( matches!( migrate(), Err( AgentError::Busy( _ ) ) ) );
	drop( primary );
	let before = checked( fs::read( original.join( DB ) ) );
	let object = original.join( "attachments/objects/ba/ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" );
	checked( fs::write( &object, b"xyz" ) );
	assert!( migrate().is_err() );
	assert_eq!( checked( PortableProfile::list( &new ) ).len(), 1 );
	checked( fs::write( &object, b"abc" ) );
	let preview = checked( PortableProfile::preview_import( &new, &original ) );
	assert_eq!( preview[ "profiles" ][0][ "suggestion" ], "默认档案-2" );
	let result = checked( migrate() );
	assert_eq!( result[ "messages" ], 2 );
	assert_eq!( result[ "sessions" ], 1 );
	assert_eq!( before, checked( fs::read( original.join( DB ) ) ) );
	assert!( migrate().is_err() );
	let imported = checked( PortableProfile::named( &new, "导入的档案" ) );
	assert_eq!( imported.agent_id, id );
	assert!( checked( PortableProfile::enabled( &imported.home ) ) );
	assert_eq!( checked( fs::read_to_string( imported.home.join( "config/personal.json" ) ) ), id.to_string() );
	assert_eq!( checked( PortableProfile::open( &new ) ).agent_id, current.agent_id );
	// 修改自建样本的原件，副本仍要能独立读回，防止误用硬链接。
	checked( fs::write( object, b"xyz" ) );
	let store = checked( SqliteStore::open( imported.home.join( DB ) ) );
	assert_eq!( checked( store.load_messages( session.id ).await ), history );
}

#[ test ]
fn reject_uncommitted_or_unknown_database_without_publishing_an_empty_profile() {
	let dir = Fixture::create();
	let old = dir.0.join( "old" );
	let new = dir.0.join( "new" );
	let current = checked( PortableProfile::open( &new ) );
	let profile = checked( PortableProfile::open( &old ) );
	let id = profile.agent_id;
	let db = profile.home.join( DB );
	drop( profile );
	let migrate = || PortableProfile::import_profile( &new, &old, id, "default", "测试", |_, _| Ok( () ) );
	checked( fs::write( &db, b"unrecognized" ) );
	assert!( migrate().is_err() );
	checked( fs::write( db.with_extension( "db-wal" ), b"pending" ) );
	assert!( matches!( migrate(), Err( AgentError::InvalidInput( message ) ) if message.contains( "日志" ) ) );
	assert!( PortableProfile::preview_import( &new, &new ).is_err() );
	assert_eq!( checked( fs::read( db ) ), b"unrecognized" );
	assert_eq!( checked( PortableProfile::list( &new ) ), vec![ ( "default".into(), current.agent_id ) ] );
}
