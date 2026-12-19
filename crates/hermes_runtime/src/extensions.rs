//! ::  Project Path  ->  AiWS :: crates/hermes_runtime/src/extensions.rs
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

pub(crate) fn parse_hint( manifest: &Value ) -> Result< Option< String >, AgentError > {
	let Some( value ) = manifest.pointer( "/extensions/aiws.context" ) else { return Ok( None ); };
	let Ok( Hint { api, hint } ) = serde_json::from_value( value.clone() ) else {
		return Err( AgentError::InvalidInput( "aiws.context 需要 api 和 hint".into() ) );
	};
	if api != 1 { return Err( AgentError::InvalidInput( format!( "aiws.context 接口版本 {api} 不兼容，仅支持 1" ) ) ); }
	if hint.trim().is_empty() || hint.len() > 1024 || hint.chars().any( char::is_control ) {
		return Err( AgentError::InvalidInput( "hint 必须为 1 至 1024 字节的单行文本，不能包含控制字符".into() ) );
	}
	Ok( Some( hint.trim().into() ) )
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

impl Hints {
	// 独立枚举已安装的提示，不初始化 MCP、模型管理器或其他工具。
	pub fn load( home: &Path, system_prompt: &str ) -> Self {
		let root = home.join( "plugins" );
		let mut hints = std::collections::BTreeMap::new();
		if matches!( std::fs::symlink_metadata( &root ), Ok( meta ) if meta.is_dir() && !mcp::is_link_or_reparse( &meta ) )
			&& let Ok( entries ) = std::fs::read_dir( root ) {
			for entry in entries {
				let Ok( entry ) = entry else { continue; };
				let path = entry.path();
				let Ok( manifest ) = mcp::installed_manifest( &path ) else { continue; };
				if let Some( text ) = manifest.context_hint && mcp::plugin_enabled( &path ) {
					hints.insert( manifest.name, text );
				}
			}
		}
		// 部分本地模型的对话模板只读取第一条 system 消息。基础说明与各来源共用一次渲染。
		let mut blocks = vec![ ContextBlock::anonymous( vec![ ContextRow::text( system_prompt ) ] ).with_order( 0 ) ];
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
