//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/prompt_plan.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-31
//! 只保存提示来源、顺序和用户自写段落。插件原文每次都从已安装且通过校验的清单读取。
use super::{ Hints, Scope, enabled, mcp };
use sha2::{ Digest, Sha256 };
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
	#[ serde( skip_serializing_if = "Option::is_none" ) ]
	pub plugin: Option< PluginSource >,
}

#[ derive( Serialize ) ]
pub struct PluginSource {
	pub page: Option< String >,
	pub version: String,
	pub scope: Scope,
	pub bundled: bool,
}

impl PluginSource {
	// 这里只描述这一个上下文提供者。插件另有的工具权限不由提示文字决定。
	fn heading( &self, name: &str ) -> String {
		let origin = if self.bundled { "随包插件" } else { "插件" };
		let scope = match self.scope { Scope::Global => "全局", Scope::Profile => "当前档案" };
		format!( "[{origin} · {name}]（{scope} · 静态提示）" )
	}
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

// 安装目录里的清单摘要只用于标注“与随包版本相同”，不参与授权或启用判断。
fn bundled_versions( home: &Path ) -> BTreeMap< String, String > {
	let config = home.join( "config" );
	let path = config.join( "bundled-plugins.json" );
	if matches!( std::fs::symlink_metadata( config ), Ok( m ) if m.is_dir() && !mcp::is_link_or_reparse( &m ) )
		&& matches!( std::fs::symlink_metadata( &path ), Ok( m ) if m.is_file() && m.len() <= 65536 && !mcp::is_link_or_reparse( &m ) )
		&& let Ok( data ) = std::fs::read( path )
		&& let Ok( entries ) = serde_json::from_slice( &data ) { return entries; }
	BTreeMap::new()
}

fn installed( home: &Path, profile: &Path ) -> BTreeMap< String, ( String, bool, PluginSource ) > {
	let versions = bundled_versions( home );
	let root = home.join( "plugins" );
	let mut hints = BTreeMap::new();
	if matches!( std::fs::symlink_metadata( &root ), Ok( meta ) if meta.is_dir() && !mcp::is_link_or_reparse( &meta ) )
		&& let Ok( entries ) = std::fs::read_dir( root ) {
		for entry in entries {
			let Ok( entry ) = entry else { continue; };
			let path = entry.path();
			let Ok( ( manifest, bytes ) ) = mcp::installed_manifest_bytes( &path ) else { continue; };
			let active = enabled( profile, &path, &manifest );
			if let Some( text ) = manifest.context_hint {
				let bundled = versions.get( &manifest.name ).is_some_and( |hash| hash.eq_ignore_ascii_case( &format!( "{:x}", Sha256::digest( &bytes ) ) ) );
				let source = PluginSource { page: manifest.page, version: manifest.version, scope: manifest.scope, bundled };
				hints.insert( manifest.name, ( text, active, source ) );
			}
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
		// 先补齐默认项和新插件，再按用户顺序编号。宿主序号不会插入提示词列表。
		for ( position, item ) in crate::context::PROMPT_ORDERS.zip( order ) {
			let ( on, content, plugin, unavailable ) = match &item {
				PromptItem::Core { enabled } => ( *enabled, core.to_owned(), None, None ),
				PromptItem::Names { enabled } => ( *enabled, plan.names.clone(), None, plan.names.is_empty().then_some( "private" ) ),
				PromptItem::Custom { enabled, text, .. } => ( *enabled, text.clone(), None, None ),
				PromptItem::Plugin { name, enabled } => match hints.remove( name ) {
					Some( ( text, active, source ) ) => ( *enabled, text, Some( source ), ( !active ).then_some( "inactive" ) ),
					None => ( false, String::new(), None, Some( "missing" ) ),
				},
			};
			let state = if let Some( reason ) = unavailable { reason }
			else if !on { "off" }
			else if content.trim().is_empty() { "empty" }
			else {
				let mut body = Vec::new();
				// 来源标记只用宿主确认的类型与插件 ID，页面标题和用户自定义段名仅在本地预览。
				if let ( PromptItem::Plugin { name, .. }, Some( source ) ) = ( &item, &plugin ) {
					body.push( ContextRow::text( source.heading( name ) ) );
				}
				body.push( ContextRow::text( &content ) );
				let block = ContextBlock::anonymous( body ).with_order( position );
				// 仍按完整插件段计费，移动位置可改变预算耗尽前哪些插件生效。
				let size = if matches!( item, PromptItem::Plugin { .. } ) { block.render().len() + 2 } else { 0 };
				if size > remaining { "budget" } else {
					remaining -= size;
					blocks.push( block );
					"active"
				}
			};
			rows.push( PromptRow { item, content, state, plugin } );
		}
		let text = render_blocks( &blocks );
		( Self( blocks ), PromptPreview { rows, text } )
	}
}
