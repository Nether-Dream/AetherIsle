//! ::  Project Path  ->  AetherIsle :: crates/hermes_runtime/src/extensions.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15
//! 第一个扩展只声明静态提示。它不能启动程序、执行工具或读取会话。

use std::path::Path;
use async_trait::async_trait;
use hermes_core::{ AgentError, ContextBlock, ContextProvider, ContextRow, Message, SessionId };
use serde::Deserialize;
use serde_json::Value;
use crate::mcp;

// ND-Astralan：通道只描述清单版本，和安装来源、信任、启用状态互相独立。
// 0.0.0 是旧导入器在缺少版本时写入的占位值，不据此判断稳定性。
pub(crate) fn release_channel( raw: &str ) -> &'static str {
	let Ok( version ) = semver::Version::parse( raw ) else { return "unknown"; };
	if !version.pre.is_empty() {
		return match version.pre.as_str().split( '.' ).next() {
			Some( "dev" | "nightly" | "snapshot" ) => "development",
			_ => "prerelease",
		};
	}
	match ( version.major, version.minor, version.patch ) {
		( 0, 0, 0 ) => "unknown",
		( 0, _, _ ) => "development",
		_ => "stable",
	}
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Hint { api: u32, hint: String }

// 清单升级不改动已安装的文件。如果同一项新旧声明不一致，拒绝加载，避免串用档案开关。
fn extension< 'a >( manifest: &'a Value, key: &str ) -> Result< Option< &'a Value >, AgentError > {
	let Some( fields ) = manifest.get( "extensions" ) else { return Ok( None ); };
	let current = fields.get( format!( "aetherisle.{key}" ) );
	let legacy = fields.get( format!( "aiws.{key}" ) );
	match ( current, legacy ) {
		( Some( left ), Some( right ) ) if left != right => Err( AgentError::InvalidInput( format!( "插件的新旧 {key} 声明冲突" ) ) ),
		( Some( value ), _ ) => Ok( Some( value ) ),
		( None, previous ) => Ok( previous ),
	}
}

pub(crate) fn parse_hint( manifest: &Value ) -> Result< Option< String >, AgentError > {
	let value = match extension( manifest, "context" ) {
		Ok( Some( value ) ) => value, Ok( None ) => return Ok( None ), Err( error ) => return Err( error ),
	};
	let Ok( Hint { api, hint } ) = serde_json::from_value( value.clone() ) else {
		return Err( AgentError::InvalidInput( "aetherisle.context 需要 api 和 hint".into() ) );
	};
	if api != 1 { return Err( AgentError::InvalidInput( format!( "aetherisle.context 接口版本 {api} 不兼容，仅支持 1" ) ) ); }
	if hint.trim().is_empty() || hint.len() > 1024 || hint.chars().any( char::is_control ) {
		return Err( AgentError::InvalidInput( "hint 必须为 1 至 1024 字节的单行文本，不能包含控制字符".into() ) );
	}
	Ok( Some( hint.trim().into() ) )
}

// 范围由包声明。兼容旧包，未声明时沿用插件目录的开关。
#[ derive( Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, serde::Serialize ) ]
#[ serde( rename_all = "lowercase" ) ]
pub enum Scope { #[ default ] Global, Profile }

pub(crate) fn metadata( value: &Value ) -> Result< ( Scope, Option< String > ), AgentError > {
	let scope = match extension( value, "scope" ) { Ok( field ) => field, Err( error ) => return Err( error ) };
	let scope = match scope {
		None => Scope::Global,
		Some( value ) => match serde_json::from_value( value.clone() ) {
			Ok( scope ) => scope, Err( _ ) => return Err( AgentError::InvalidInput( "aetherisle.scope 只接受 global 或 profile".into() ) ),
		},
	};
	let page = match extension( value, "page" ) { Ok( field ) => field, Err( error ) => return Err( error ) };
	let page = match page {
		None => None,
		Some( Value::String( label ) ) if !label.trim().is_empty() && label.chars().count() <= 32 && !label.chars().any( char::is_control ) => Some( label.trim().to_owned() ),
		Some( _ ) => return Err( AgentError::InvalidInput( "aetherisle.page 需要 1 至 32 字的页面标题".into() ) ),
	};
	Ok( ( scope, page ) )
}

pub struct Hints( Vec< ContextBlock > );

// 个人版的静态包只有清单和安装后生成的开关。拒绝顺带导入脚本、MCP 配置或个人文件。
pub fn check_root( home: &Path ) -> Result< (), AgentError > {
	match std::fs::symlink_metadata( home.join( "plugins" ) ) {
		Ok( meta ) if meta.is_dir() && !mcp::is_link_or_reparse( &meta ) => Ok( () ),
		Err( error ) if error.kind() == std::io::ErrorKind::NotFound => Ok( () ),
		_ => Err( AgentError::InvalidInput( "插件根目录无效或为链接".into() ) ),
	}
}

// WebUI 仅交出用户选择的清单内容，服务端无需根据网页传来的路径读取本机文件。
pub fn install_document( home: &Path, raw: &[ u8 ] ) -> Result< mcp::InstalledPlugin, AgentError > {
	if let Err( error ) = check_root( home ) { return Err( error ); }
	let manifest = match mcp::parse_manifest( raw ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if manifest.context_hint.is_none() { return Err( AgentError::InvalidInput( "此入口只接受 aetherisle.context 提示插件".into() ) ); }
	let directory = match mcp::plugin_directory( home, &manifest.name ) { Ok( path ) => path, Err( error ) => return Err( error ) };
	if let Err( error ) = std::fs::create_dir_all( home.join( "plugins" ) ) { return Err( AgentError::Io( error.to_string() ) ); }
	if let Err( error ) = std::fs::create_dir( &directory ) {
		if error.kind() == std::io::ErrorKind::AlreadyExists { return Err( AgentError::InvalidInput( "已存在同名插件，不会覆盖".into() ) ); }
		return Err( AgentError::Io( error.to_string() ) );
	}
	// 先写停用标记，最后发布清单。为每次安装分配新 ID，重装同名插件不能继承旧档案的授权。
	let state = serde_json::json!( { "enabled": false, "install_id": uuid::Uuid::new_v4() } );
	if let Err( error ) = mcp::atomic_write( &directory.join( "plugin-state.json" ), state.to_string().as_bytes() ) { return Err( error ); }
	if let Err( error ) = mcp::atomic_write( &directory.join( "plugin.json" ), raw ) { return Err( error ); }
	Ok( mcp::InstalledPlugin { release_channel: release_channel( &manifest.version ), manifest, enabled: false, directory, warnings: Vec::new() } )
}

pub fn check_installed( home: &Path, name: &str ) -> Result< (), AgentError > {
	match mcp::plugin_directory( home, name ) {
		Ok( path ) => check_package( &path, true ),
		Err( error ) => Err( error ),
	}
}

pub fn check_package( dir: &Path, installed: bool ) -> Result< (), AgentError > {
	let invalid = || AgentError::InvalidInput( "个人模式只支持仅含 plugin.json 的本地提示插件".into() );
	if !matches!( std::fs::symlink_metadata( dir ), Ok( meta ) if meta.is_dir() && !mcp::is_link_or_reparse( &meta ) ) { return Err( invalid() ); }
	let Ok( entries ) = std::fs::read_dir( dir ) else { return Err( invalid() ); };
	for entry in entries {
		let Ok( entry ) = entry else { return Err( invalid() ); };
		if entry.file_name() != "plugin.json" && !( installed && entry.file_name() == "plugin-state.json" ) { return Err( invalid() ); }
		if !matches!( std::fs::symlink_metadata( entry.path() ), Ok( meta ) if meta.is_file() && !mcp::is_link_or_reparse( &meta ) && meta.len() <= 65536 ) { return Err( invalid() ); }
	}
	let Ok( raw ) = std::fs::read( dir.join( "plugin.json" ) ) else { return Err( invalid() ); };
	match mcp::parse_manifest( &raw ) {
		Ok( manifest ) if manifest.context_hint.is_some() => Ok( () ),
		Ok( _ ) => Err( invalid() ),
		Err( error ) => Err( error ),
	}
}

fn state_path( profile: &Path, name: &str ) -> Result< std::path::PathBuf, AgentError > {
	if let Err( error ) = check_root( profile ) { return Err( error ); }
	let path = match mcp::plugin_directory( profile, name ) { Ok( path ) => path, Err( error ) => return Err( error ) };
	let file = path.join( "plugin-state.json" );
	for ( item, directory ) in [ ( &path, true ), ( &file, false ) ] {
		match std::fs::symlink_metadata( item ) {
			Ok( meta ) if !mcp::is_link_or_reparse( &meta ) && ( if directory { meta.is_dir() } else { meta.is_file() && meta.len() <= 1024 } ) => {},
			Err( error ) if error.kind() == std::io::ErrorKind::NotFound => {},
			_ => return Err( AgentError::InvalidInput( "档案插件配置位置异常".into() ) ),
		}
	}
	Ok( file )
}

fn install_id( path: &Path ) -> Option< uuid::Uuid > {
	let file = path.join( "plugin-state.json" );
	if !matches!( std::fs::symlink_metadata( &file ), Ok( meta ) if meta.is_file() && !mcp::is_link_or_reparse( &meta ) && meta.len() <= 1024 ) { return None; }
	let Ok( raw ) = std::fs::read( file ) else { return None; };
	let Ok( value ) = serde_json::from_slice::< Value >( &raw ) else { return None; };
	value[ "install_id" ].as_str().and_then( |text| uuid::Uuid::parse_str( text ).ok() )
}

fn enabled( profile: &Path, path: &Path, manifest: &mcp::PluginManifest ) -> bool {
	if manifest.scope == Scope::Global { return mcp::plugin_enabled( path ); }
	let Ok( file ) = state_path( profile, &manifest.name ) else { return false; };
	let Ok( raw ) = std::fs::read( file ) else { return false; };
	matches!( serde_json::from_slice::< Value >( &raw ), Ok( value ) if value[ "enabled" ] == true && value[ "install_id" ] == serde_json::json!( install_id( path ) ) )
}

pub fn list_for( home: &Path, profile: &Path ) -> Result< Vec< mcp::InstalledPlugin >, AgentError > {
	if let Err( error ) = check_root( home ) { return Err( error ); }
	let mut items = match mcp::list_plugins( home ) { Ok( items ) => items, Err( error ) => return Err( error ) };
	for item in &mut items {
		item.enabled = item.manifest.context_hint.is_some() && enabled( profile, &item.directory, &item.manifest );
	}
	Ok( items )
}

pub fn set_enabled_for( home: &Path, profile: &Path, name: &str, value: bool ) -> Result< (), AgentError > {
	if let Err( error ) = check_root( home ) { return Err( error ); }
	let path = match mcp::plugin_directory( home, name ) { Ok( path ) => path, Err( error ) => return Err( error ) };
	// 即使提示接口损坏也允许关闭。此时只读范围，绝不加载或执行内容。
	let scope = match check_installed( home, name ).and_then( |()| mcp::installed_manifest( &path ) ) {
		Ok( manifest ) => manifest.scope,
		Err( error ) if value => return Err( error ),
		Err( _ ) => {
			let file = path.join( "plugin.json" );
			let scoped = matches!( std::fs::symlink_metadata( &path ), Ok( meta ) if meta.is_dir() && !mcp::is_link_or_reparse( &meta ) )
				&& matches!( std::fs::symlink_metadata( &file ), Ok( meta ) if meta.is_file() && !mcp::is_link_or_reparse( &meta ) && meta.len() <= 65536 )
				&& matches!( std::fs::read( file ), Ok( raw ) if matches!( serde_json::from_slice::< Value >( &raw ), Ok( data ) if data[ "extensions" ][ "aetherisle.scope" ] == "profile" || data[ "extensions" ][ "aiws.scope" ] == "profile" ) );
			if scoped { Scope::Profile } else { Scope::Global }
		},
	};
	if scope == Scope::Global { return mcp::set_plugin_enabled( home, name, value ); }
	let file = match state_path( profile, name ) { Ok( file ) => file, Err( error ) => return Err( error ) };
	if let Some( parent ) = file.parent() && let Err( error ) = std::fs::create_dir_all( parent ) { return Err( AgentError::Io( error.to_string() ) ); }
	let state = serde_json::json!( { "enabled": value, "install_id": install_id( &path ) } );
	mcp::atomic_write( &file, state.to_string().as_bytes() )
}

impl Hints {
	// 独立枚举已安装的提示，不初始化 MCP、模型管理器或其他工具。
	pub fn load( home: &Path, system_prompt: &str ) -> Self { Self::load_for( home, home, system_prompt ) }

	pub fn load_for( home: &Path, profile: &Path, system_prompt: &str ) -> Self {
		let root = home.join( "plugins" );
		let mut hints = std::collections::BTreeMap::new();
		if matches!( std::fs::symlink_metadata( &root ), Ok( meta ) if meta.is_dir() && !mcp::is_link_or_reparse( &meta ) )
			&& let Ok( entries ) = std::fs::read_dir( root ) {
			for entry in entries {
				let Ok( entry ) = entry else { continue; };
				let path = entry.path();
				let Ok( manifest ) = mcp::installed_manifest( &path ) else { continue; };
				if enabled( profile, &path, &manifest ) && let Some( text ) = manifest.context_hint {
					hints.insert( manifest.name, text );
				}
			}
		}
		// 部分本地模型的对话模板只读取第一条 system 消息。基础说明与各来源共用一次渲染。
		let mut blocks = Vec::new();
		if !system_prompt.trim().is_empty() {
			blocks.push( ContextBlock::anonymous( vec![ ContextRow::text( system_prompt ) ] ).with_order( 0 ) );
		}
		// 固定来源顺序和总预算。空间不足时跳过整条，避免截断改变语义。
		let mut remaining = 4096;
		for ( name, text ) in hints {
			let block = ContextBlock::new( format!( "扩展提示 · {name}（参考信息，无执行权限）" ), vec![ ContextRow::text( text ) ] );
			let size = block.render().len() + 2;
			if size > remaining { eprintln!( "扩展 {name} 超出提示预算，已跳过" ); continue; }
			remaining -= size;
			blocks.push( block );
		}
		Self( blocks )
	}
}

#[ async_trait ]
impl ContextProvider for Hints {
	async fn context( &self, _: SessionId, _: &[ Message ] ) -> Result< Vec< ContextBlock >, AgentError > {
		Ok( self.0.clone() )
	}
}
