//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/extended.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:23:30 Mon

pub(crate) mod documents;
pub(crate) mod network;
mod search;

use std::path::PathBuf;
use hermes_core::{ AgentError, ToolCall, ToolOutput, ToolSpec };
use serde::{ Deserialize, Serialize };
use serde_json::json;
use sha2::{ Digest, Sha256 };
use tokio_util::sync::CancellationToken;
use super::{ arguments, files, output, spec };

#[ derive( Clone, Default, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct WebToolsConfig {
	#[ serde( default ) ]
	pub search: Option< SearchConfig >,
	#[ serde( default ) ]
	pub allow_private_search: bool,
	#[ serde( default ) ]
	pub extract: Option< ExtractConfig >,
	#[ serde( default ) ]
	pub allow_private_extract: bool,
}

#[ derive( Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct ExtractConfig { pub provider: ExtractProvider, pub endpoint: String, pub api_key_env: Option< String > }

#[ derive( Debug, Clone, Copy, Deserialize, Serialize ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum ExtractProvider { Tavily, Exa, Firecrawl, Parallel, ParallelBeta, Keenable }

#[ derive( Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct SearchConfig {
	pub provider: SearchProvider,
	pub endpoint: String,
	pub api_key_env: Option< String >,
	#[ serde( default ) ]
	pub model: Option< String >,
}

#[ derive( Debug, Clone, Copy, Deserialize, Serialize ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum SearchProvider { Searxng, #[ serde( alias = "brave-free", alias = "brave_free" ) ] Brave, Tavily, Exa, Firecrawl, Parallel, Perplexity, Keenable, #[ serde( alias = "duckduckgo" ) ] Ddgs, Xai }

pub struct ExtendedTools {
	workspace: PathBuf,
	network: network::NetworkTools,
	edit_lock: tokio::sync::Mutex< () >,
}

impl ExtendedTools {
	pub fn new( workspace: PathBuf, config: WebToolsConfig ) -> Result< Self, AgentError > {
		let network = match network::NetworkTools::new( config ) { Ok( network ) => network, Err( error ) => return Err( error ) };
		Ok( Self { workspace, network, edit_lock: tokio::sync::Mutex::new( () ) } )
	}

	pub fn specifications( &self ) -> Vec< ToolSpec > {
		let mut tools = vec![
			super::patch::specification(),
			spec( "web_extract", "按配置的提取服务批量读取最多5个公开URL；未配置时读取静态HTML/PDF文字层。每页报告来源、提取方式、截断及错误，服务失败不自动切换供应商。", json!( { "urls": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 5 }, "char_limit": { "type": "integer", "minimum": 2000, "maximum": 100000 }, "format": { "type": "string", "enum": [ "markdown", "html" ] } } ), &[ "urls" ] ),
			spec( "edit_file", "在工作区内精确替换 UTF-8 文本。expected_matches 默认 1，数量不符或 expected_sha256 不符时不写入；不使用模糊匹配。", json!( { "path": { "type": "string" }, "old_text": { "type": "string" }, "new_text": { "type": "string" }, "expected_matches": { "type": "integer", "minimum": 1, "maximum": 1000 }, "expected_sha256": { "type": "string" } } ), &[ "path", "old_text", "new_text" ] ),
			spec( "search_files", "原生Rust文件名/glob或逐行内容搜索，默认regex=true；兼容grep/files/find、file_glob、offset、output_mode及modified排序。跳过链接/构建目录/二进制，明确报告搜索范围及截断。", json!( { "path": { "type": [ "string", "null" ] }, "pattern": { "type": "string" }, "target": { "type": "string", "enum": [ "content", "filename", "grep", "files", "find" ] }, "regex": { "type": "boolean" }, "case_sensitive": { "type": "boolean" }, "glob": { "type": "string" }, "file_glob": { "type": "string" }, "output_mode": { "type": "string", "enum": [ "content", "files_with_matches", "count" ] }, "order": { "type": "string", "enum": [ "path", "modified" ] }, "offset": { "type": "integer", "minimum": 0 }, "limit": { "type": "integer", "minimum": 1, "maximum": 200 }, "context": { "type": "integer", "minimum": 0, "maximum": 5 }, "include_hidden": { "type": "boolean" } } ), &[ "pattern" ] ),
			spec( "read_document", "按行分页提取工作区文本、UTF-16、HTML、DOCX/PPTX、ODT/ODS/EPUB、XLSX、IPYNB、SQLite或PDF文字层。只读，不运行宏、脚本或用户SQL；SQLite仅固定查询结构/前10行，PDF无OCR，空文字不能代表图像内容已读。", json!( { "path": { "type": "string" }, "offset": { "type": "integer", "minimum": 1 }, "limit": { "type": "integer", "minimum": 1, "maximum": 2000 } } ), &[ "path" ] ),
			spec( "web_fetch", "获取公开 HTTP(S) 页面的静态文字与来源链接。每跳校验公开地址、固定DNS结果，不访问本机/私网、不执行脚本、不登录。", json!( { "url": { "type": "string" }, "max_chars": { "type": "integer", "minimum": 100, "maximum": 100000 } } ), &[ "url" ] ),
		];
		if self.network.search_available() { tools.push( spec( "web_search", "通过用户已配置的搜索服务查询网页。返回标题、URL、摘要和来源；搜索摘要不是已阅读网页正文。", json!( { "query": { "type": "string" }, "limit": { "type": "integer", "minimum": 1, "maximum": 20 } } ), &[ "query" ] ) ); }
		tools
	}

	pub async fn execute( &self, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		match call.name.as_str() {
			"patch" => {
				let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), guard = self.edit_lock.lock() => guard };
				super::patch::execute( &self.workspace, &call.arguments, cancel ).await
			},
			"web_extract" => {
				#[ derive( Deserialize ) ]
				#[ serde( deny_unknown_fields ) ]
				struct ExtractArgs { urls: Vec< String >, char_limit: Option< usize >, format: Option< String > }
				let args = match arguments::< ExtractArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				if args.urls.is_empty() || args.urls.len() > 5 { return Err( AgentError::Tool( "urls须为1..5项".into() ) ); }
				let limit = match args.char_limit { Some( limit ) if ( 2000..=100000 ).contains( &limit ) => limit, None => 15000, _ => return Err( AgentError::Tool( "char_limit为2000..100000".into() ) ) };
				let format = match args.format.as_deref() { None => "markdown", Some( value @ ( "markdown" | "html" ) ) => value, _ => return Err( AgentError::Tool( "format须为markdown或html".into() ) ) };
				let mut results = Vec::new();
				for url in args.urls { match self.network.extract( &url, limit, format, cancel ).await { Ok( value ) => results.push( value ), Err( AgentError::Cancelled ) => return Err( AgentError::Cancelled ), Err( error ) => results.push( json!( { "url": url, "error": error.to_string() } ) ) } }
				output( &results )
			},
			"edit_file" => {
				let args = match arguments::< EditArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), guard = self.edit_lock.lock() => guard };
				edit( &self.workspace, args, cancel ).await
			},
			"search_files" => {
				let args = match arguments::< search::SearchArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				search::run( &self.workspace, args, cancel ).await
			},
			"read_document" => {
				let args = match arguments::< documents::ReadArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				documents::read( &self.workspace, args, cancel ).await
			},
			"web_fetch" => {
				let args = match arguments::< network::FetchArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				self.network.fetch( args, cancel ).await
			},
			"web_search" => {
				let args = match arguments::< network::SearchArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				self.network.search( args, cancel ).await
			},
			_ => Err( AgentError::Tool( format!( "未知扩展工具：{}", call.name ) ) ),
		}
	}
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct EditArgs { path: String, old_text: String, new_text: String, expected_matches: Option< usize >, expected_sha256: Option< String > }

async fn edit( workspace: &std::path::Path, args: EditArgs, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	let expected = match args.expected_matches { Some( value ) => value, None => 1 };
	if args.old_text.is_empty() || !( 1..=1000 ).contains( &expected ) { return Err( AgentError::Tool( "old_text 不能为空，expected_matches 必须在 1..1000 内".into() ) ); }
	let original = match files::read( workspace, &args.path, cancel ).await { Ok( output ) => output.content, Err( error ) => return Err( error ) };
	let before = format!( "{:x}", Sha256::digest( original.as_bytes() ) );
	if let Some( digest ) = &args.expected_sha256 {
		if digest.len() != 64 || !digest.chars().all( | value | value.is_ascii_hexdigit() ) { return Err( AgentError::Tool( "expected_sha256 必须是64位十六进制摘要".into() ) ); }
		if !before.eq_ignore_ascii_case( digest ) { return Err( AgentError::Tool( "文件内容已变化，摘要不匹配，未写入".into() ) ); }
	}
	let count = original.matches( &args.old_text ).count();
	if count != expected { return Err( AgentError::Tool( format!( "精确匹配 {count} 处，预期 {expected} 处，未写入；请先读取当前内容" ) ) ); }
	let replacement_bytes = match args.new_text.len().checked_mul( count ) { Some( bytes ) => bytes, None => return Err( AgentError::LimitExceeded( "替换后的文件大小溢出".into() ) ) };
	let retained_bytes = original.len() - args.old_text.len() * count;
	let total_bytes = match retained_bytes.checked_add( replacement_bytes ) { Some( bytes ) => bytes, None => return Err( AgentError::LimitExceeded( "替换后的文件大小溢出".into() ) ) };
	if total_bytes as u64 > files::MAX_FILE { return Err( AgentError::LimitExceeded( "替换后的文件超过1 MiB，未分配或写入扩大后的内容".into() ) ); }
	let replaced = original.replace( &args.old_text, &args.new_text );
	if let Err( error ) = files::write_if_unchanged( workspace, &args.path, &replaced, &original, cancel ).await { return Err( error ); }
	output( &json!( { "path": args.path, "replacements": count, "before_sha256": before, "after_sha256": format!( "{:x}", Sha256::digest( replaced.as_bytes() ) ), "bytes": replaced.len() } ) )
}

#[ cfg( test ) ]
mod tests;
