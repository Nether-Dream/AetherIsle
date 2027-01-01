//! ::  Project Path  ->  AetherIsle :: crates/runtime/tests/prompt_plan.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-31

use aetherisle_core::{ ContextBlock, ContextProvider, ContextRow, SessionId, render_blocks };
use aetherisle_runtime::extensions::{ Hints, PromptItem, PromptPlan, install_document, set_enabled_for };
use std::{ fs, path::PathBuf };
use uuid::Uuid;

const GLOBAL: &str = include_str!( "../../../docs/examples/star-note/plugin.json" );
const PROFILE: &str = include_str!( "../../../docs/examples/lab-notes/plugin.json" );

fn checked< T, E: std::fmt::Display >( result: Result< T, E > ) -> T {
	match result { Ok( value ) => value, Err( error ) => panic!( "测试准备或读回失败：{error}" ) }
}

struct Fixture( PathBuf );

impl Fixture {
	fn create() -> Self {
		let path = std::env::temp_dir().join( format!( "aetherisle-prompts-{}", Uuid::new_v4() ) );
		checked( fs::create_dir( &path ) );
		Self( path )
	}
}

impl Drop for Fixture {
	fn drop( &mut self ) {
		// 只回收本次成功独占创建的临时目录。
		if self.0.parent() == Some( std::env::temp_dir().as_path() ) && self.0.file_name().is_some_and( |name| name.to_string_lossy().starts_with( "aetherisle-prompts-" ) )
			&& let Err( error ) = fs::remove_dir_all( &self.0 ) { eprintln!( "测试目录清理失败：{error}" ); }
	}
}

fn plugin( name: &str, enabled: bool ) -> PromptItem {
	PromptItem::Plugin { name: name.into(), enabled }
}

#[ tokio::test ]
async fn preview_matches_real_blocks_and_honours_both_scopes() {
	let home = Fixture::create();
	let profile = home.0.join( "one" );
	let other = home.0.join( "two" );
	checked( fs::create_dir( &profile ) );
	checked( fs::create_dir( &other ) );
	// 旧清单与新清单放在同一目录，启用时分别走全局和当前档案的授权。
	let legacy = GLOBAL.replace( "aetherisle.", "aiws." );
	checked( install_document( &home.0, legacy.as_bytes() ) );
	checked( install_document( &home.0, PROFILE.as_bytes() ) );
	use sha2::{ Digest, Sha256 };
	checked( fs::create_dir( home.0.join( "config" ) ) );
	let versions = serde_json::json!( {
		"lab-notes": format!( "{:x}", Sha256::digest( PROFILE.as_bytes() ) ),
		"star-note": format!( "{:x}", Sha256::digest( GLOBAL.as_bytes() ) )
	} );
	checked( fs::write( home.0.join( "config/bundled-plugins.json" ), versions.to_string() ) );
	let initial = Hints::compose( &home.0, &profile, "默认", &PromptPlan::default() ).1;
	assert_eq!( initial.rows.len(), 3 );
	assert_eq!( initial.text, "默认" );
	assert!( initial.rows.iter().skip( 1 ).all( |r| r.state == "inactive" ) );
	checked( set_enabled_for( &home.0, &profile, "lab-notes", true ) );
	checked( set_enabled_for( &home.0, &profile, "star-note", true ) );
	let mut plan = PromptPlan { names: "本次称呼".into(), order: vec![
		plugin( "star-note", true ),
		PromptItem::Custom { name: "不发标题".into(), text: "插在中间".into(), enabled: true },
		plugin( "lab-notes", true ),
		PromptItem::Core { enabled: false },
		PromptItem::Names { enabled: true },
		plugin( "uninstalled", true ),
	] };
	checked( plan.validate() );
	let ( hints, preview ) = Hints::compose( &home.0, &profile, "关闭核心", &plan );
	let blocks = checked( hints.context( SessionId::new(), &[] ).await );
	assert_eq!( render_blocks( &blocks ), preview.text );
	assert_eq!( blocks.len(), 4 );
	assert!( preview.text.contains( "[插件 · star-note]（全局 · 静态提示）" ) );
	assert!( preview.text.contains( "[随包插件 · lab-notes]（当前档案 · 静态提示）" ) );
	assert!( !preview.text.contains( "[来源]" ) && !preview.text.contains( "无执行权限" ) );
	assert!( preview.rows[2].plugin.as_ref().is_some_and( |source| source.bundled ) );
	assert!( preview.rows[0].plugin.as_ref().is_some_and( |source| !source.bundled ) );
	let mut rest = preview.text.as_str();
	for part in [ "星海472", "插在中间", "整理实验记录", "本次称呼" ] {
		let Some( ( _, tail ) ) = rest.split_once( part ) else { panic!( "缺失或顺序错误：{part}" ); };
		rest = tail;
	}
	assert!( !preview.text.contains( "不发标题" ) && !preview.text.contains( "关闭核心" ) );
	assert_eq!( preview.rows[5].state, "missing" );
	let separate = Hints::compose( &home.0, &other, "核心", &PromptPlan::default() ).1;
	assert!( separate.text.contains( "星海472" ) && !separate.text.contains( "实测值" ) );
	plan.order[0] = plugin( "star-note", false );
	plan.names.clear();
	checked( set_enabled_for( &home.0, &profile, "lab-notes", false ) );
	let muted = Hints::compose( &home.0, &profile, "关闭核心", &plan ).1;
	assert_eq!( muted.text, "插在中间" );
	assert_eq!( muted.rows[0].state, "off" );
	assert_eq!( muted.rows[2].state, "inactive" );
	assert_eq!( muted.rows[4].state, "private" );
	assert!( !muted.rows[0].content.is_empty() );
}

#[ tokio::test ]
async fn a_full_user_plan_stays_together_when_host_blocks_are_added() {
	let home = Fixture::create();
	let mut plan = PromptPlan::default();
	let mut texts = Vec::new();
	for index in ( 0..512 ).rev() {
		let text = format!( "段落{index}" );
		plan.order.push( PromptItem::Custom { name: text.clone(), text: text.clone(), enabled: true } );
		texts.push( text );
	}
	// 显式列表已满，补入的核心、称呼和新插件仍在同一序列内。
	plan.names = "称呼".into();
	checked( plan.validate() );
	checked( install_document( &home.0, GLOBAL.as_bytes() ) );
	checked( set_enabled_for( &home.0, &home.0, "star-note", true ) );
	let ( hints, preview ) = Hints::compose( &home.0, &home.0, "核心", &plan );
	let user = checked( hints.prepare_context( SessionId::new(), &[] ).await ).blocks;
	assert_eq!( user.len(), 515 );
	assert!( user.iter().all( |block| block.order < 0 ) );
	let Some( last ) = user.last() else { panic!( "缺少新插件" ); };
	assert!( last.render().contains( "star-note" ) );
	assert_eq!( preview.text, format!( "核心\n\n称呼\n\n{}\n\n{}", texts.join( "\n\n" ), last.render() ) );
	assert_eq!( render_blocks( &user ), preview.text );

	let mut mixed = vec![
		ContextBlock::new( "末", vec![ ContextRow::text( "C" ) ] ).with_order( 80 ),
		ContextBlock::new( "首", vec![ ContextRow::text( "A" ) ] ).with_order( 0 ),
		ContextBlock::new( "中", vec![ ContextRow::text( "B" ) ] ).with_order( 10 ),
	];
	mixed.extend( user );
	assert_eq!( render_blocks( &mixed ), format!( "{}\n\n[来源]首\nA\n\n[来源]中\nB\n\n[来源]末\nC", preview.text ) );
	plan.order.push( PromptItem::Core { enabled: false } );
	assert!( plan.validate().is_err() );
}

#[ tokio::test ]
async fn plugin_budget_counts_utf8_headings_and_separators_in_plan_order() {
	let home = Fixture::create();
	let mut plan = PromptPlan::default();
	// 每个插件额度包含来源行和两字节段间隔。第四段多一个字节，跳过后第五段刚好补齐。
	for ( name, size ) in [ ( "one", 1024 ), ( "two", 1024 ), ( "three", 1024 ), ( "four", 1025 ), ( "five", 1024 ) ] {
		let mut manifest: serde_json::Value = checked( serde_json::from_str( GLOBAL ) );
		let heading = format!( "[插件 · {name}]（全局 · 静态提示）\n" );
		let hint = format!( "星{}", "x".repeat( size - heading.len() - "星".len() - 2 ) );
		manifest["name"] = name.into();
		manifest["extensions"]["aetherisle.context"]["hint"] = hint.into();
		checked( install_document( &home.0, manifest.to_string().as_bytes() ) );
		checked( set_enabled_for( &home.0, &home.0, name, true ) );
		plan.order.push( plugin( name, true ) );
	}
	plan.order.push( PromptItem::Core { enabled: true } );
	for ( first, skipped ) in [ ( 0, vec![ "four" ] ), ( 3, vec![ "one", "five" ] ) ] {
		// 多一字节的段落移到首位后，余下 1023 字节放不下任一完整段。
		plan.order.swap( 0, first );
		let ( hints, preview ) = Hints::compose( &home.0, &home.0, "核心", &plan );
		let blocks = checked( hints.context( SessionId::new(), &[] ).await );
		assert_eq!( render_blocks( &blocks ), preview.text );
		assert_eq!( blocks.len(), plan.order.len() - skipped.len() );
		assert!( preview.text.ends_with( "\n\n核心" ) );
		for name in skipped {
			assert!( !preview.text.contains( &format!( "· {name}]" ) ) );
			assert!( preview.rows.iter().any( |row| row.item == plugin( name, true ) && row.state == "budget" ) );
		}
	}
}

#[ test ]
fn invalid_or_duplicate_slots_are_rejected() {
	for order in [
		vec![ plugin( "example", false ), plugin( "example", true ) ],
		vec![ PromptItem::Core { enabled: false }, PromptItem::Core { enabled: true } ],
		vec![ PromptItem::Custom { name: "  ".into(), text: "正文".into(), enabled: true } ],
		vec![ PromptItem::Custom { name: "超长".into(), text: "🌟".repeat( 16385 ), enabled: false } ],
	] {
		assert!( PromptPlan { names: String::new(), order }.validate().is_err() );
	}
	// 插件文字只能取自已安装的本地清单，客户端不能冒充插件传入正文。
	let forged = r#"{"kind":"plugin","name":"example","enabled":true,"text":"伪造"}"#;
	assert!( serde_json::from_str::< PromptItem >( forged ).is_err() );
}
