//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/prompt_plan.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-31
//! 只保存提示来源、顺序和用户自写段落。插件原文每次都从已安装且通过校验的清单读取。
use super::{ Hints, enabled, mcp };
use aetherisle_core::{ AgentError, ContextBlock, ContextRow, render_blocks };
use serde::{ Deserialize, Serialize };
use std::{ collections::{ BTreeMap, HashSet }, path::Path };

#[ derive( Clone, PartialEq, Serialize, Deserialize ) ]
#[ serde( tag = "kind", rename_all = "lowercase", deny_unknown_fields ) ]
pub enum PromptItem {
	Core { enabled: bool },
	Names { enabled: bool },
	Plugin { name: String, enabled: bool },
	Custom { name: String, text: String, enabled: bool },
}

#[ derive( Default, Clone, PartialEq ) ]
pub struct PromptPlan {
	pub order: Vec< PromptItem >,
	pub names: String,
}

#[ derive( Serialize ) ]
pub struct PromptPreview {
	pub rows: Vec< PromptRow >,
	pub text: String,
}

#[ derive( Serialize ) ]
pub struct PromptRow {
	pub item: PromptItem,
	pub content: String,
	pub state: &'static str,
}

fn invalid( message: &str ) -> AgentError { AgentError::InvalidInput( message.into() ) }

impl PromptPlan {
	pub fn validate( &self ) -> Result< (), AgentError > {
		let mut core = false;
		let mut names = false;
		let mut plugins = HashSet::new();
		let mut total = 0;
		if self.order.len() > 512 { return Err( invalid( "提示词列表最多 512 段" ) ); }
		for item in &self.order {
			match item {
				PromptItem::Core { .. } if !core => core = true,
				PromptItem::Names { .. } if !names => names = true,
				PromptItem::Plugin { name, .. } if !name.trim().is_empty() && name.len() <= 255
					&& !name.chars().any( char::is_control ) && plugins.insert( name ) => (),
				PromptItem::Custom { name, text, .. } => {
					if name.trim().is_empty() || name.encode_utf16().count() > 64 || name.chars().any( char::is_control ) {
						return Err( invalid( "自定义提示需要 1 至 64 字的单行名称" ) );
					}
					total += text.encode_utf16().count();
					if text.trim().is_empty() || total > 32768 || text.contains( '\0' ) {
						return Err( invalid( "每段提示需要正文，自定义提示合计最多 32768 个 UTF-16 单元，不可包含空字符" ) );
					}
				}
				_ => return Err( invalid( "重复或无效的提示来源" ) ),
			}
		}
		Ok( () )
	}
}

fn installed( home: &Path, profile: &Path ) -> BTreeMap< String, ( String, bool ) > {
	let root = home.join( "plugins" );
	let mut hints = BTreeMap::new();
	if matches!( std::fs::symlink_metadata( &root ), Ok( meta ) if meta.is_dir() && !mcp::is_link_or_reparse( &meta ) )
		&& let Ok( entries ) = std::fs::read_dir( root ) {
		for entry in entries {
			let Ok( entry ) = entry else { continue; };
			let path = entry.path();
			let Ok( manifest ) = mcp::installed_manifest( &path ) else { continue; };
			let active = enabled( profile, &path, &manifest );
			if let Some( text ) = manifest.context_hint { hints.insert( manifest.name, ( text, active ) ); }
		}
	}
	hints
}

impl Hints {
	pub fn load( home: &Path, system_prompt: &str ) -> Self { Self::load_for( home, home, system_prompt ) }

	pub fn load_for( home: &Path, profile: &Path, system_prompt: &str ) -> Self {
		Self::compose( home, profile, system_prompt, &PromptPlan::default() ).0
	}

	// 预览与实际引擎共用来源、启停判定、排序和预算。预览不执行插件，也不访问模型。
	pub fn compose( home: &Path, profile: &Path, core: &str, plan: &PromptPlan ) -> ( Self, PromptPreview ) {
		let mut hints = installed( home, profile );
		let mut order = plan.order.clone();
		if !order.iter().any( |slot| matches!( slot, PromptItem::Core { .. } ) ) {
			order.insert( 0, PromptItem::Core { enabled: true } );
		}
		if !plan.names.is_empty() && !order.iter().any( |slot| matches!( slot, PromptItem::Names { .. } ) ) {
			let pos = order.iter().position( |i| matches!( i, PromptItem::Core { .. } ) );
			if let Some( index ) = pos { order.insert( index + 1, PromptItem::Names { enabled: true } ); }
		}
		// 新插件按名称补到末尾。失效或暂时卸载的来源保留位置，不复用过期原文。
		let known: HashSet< _ > = order.iter().filter_map( |slot| match slot {
			PromptItem::Plugin { name, .. } => Some( name.clone() ), _ => None,
		} ).collect();
		for name in hints.keys() {
			if !known.contains( name ) { order.push( PromptItem::Plugin { name: name.clone(), enabled: true } ); }
		}
		let mut rows = Vec::new();
		let mut blocks = Vec::new();
		let mut remaining = 4096;
		for ( index, item ) in order.into_iter().enumerate() {
			let ( on, content, label, unavailable ) = match &item {
				PromptItem::Core { enabled } => ( *enabled, core.to_owned(), None, None ),
				PromptItem::Names { enabled } => ( *enabled, plan.names.clone(), None, plan.names.is_empty().then_some( "private" ) ),
				PromptItem::Custom { enabled, text, .. } => ( *enabled, text.clone(), None, None ),
				PromptItem::Plugin { name, enabled } => match hints.remove( name ) {
					Some( ( text, active ) ) => ( *enabled, text, Some( format!( "扩展提示 · {name}（参考信息，无执行权限）" ) ), ( !active ).then_some( "inactive" ) ),
					None => ( false, String::new(), None, Some( "missing" ) ),
				},
			};
			let state = if let Some( reason ) = unavailable { reason }
			else if !on { "off" }
			else if content.trim().is_empty() { "empty" }
			else {
				let block = match label {
					Some( label ) => ContextBlock::new( label, vec![ ContextRow::text( &content ) ] ),
					None => ContextBlock::anonymous( vec![ ContextRow::text( &content ) ] ),
				}.with_order( index as i32 );
				// 仍按完整插件段计费，移动位置可改变预算耗尽前哪些插件生效。
				let size = if matches!( item, PromptItem::Plugin { .. } ) { block.render().len() + 2 } else { 0 };
				if size > remaining { "budget" } else {
					remaining -= size;
					blocks.push( block );
					"active"
				}
			};
			rows.push( PromptRow { item, content, state } );
		}
		let text = render_blocks( &blocks );
		( Self( blocks ), PromptPreview { rows, text } )
	}
}
