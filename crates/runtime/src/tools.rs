//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/tools.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:04:00 Sun

pub(crate) mod files;
pub(crate) mod process;
pub(crate) mod extended;
mod patch;
mod checkpoints;
pub use checkpoints::FileCheckpoints;
mod fuzzy;
mod execution;
mod browser;
mod computer;
mod media;
mod media_protocols;

pub use execution::{ ExecutionConfig, ExecutionEnvironment, ManagedModalConfig, NativeModalConfig, CloudBackend };
pub use browser::BrowserConfig;
pub use computer::ComputerConfig;
pub use media::{ MediaConfig, MediaServiceConfig, MediaProtocol };

use std::path::PathBuf;
use std::sync::Arc;
use async_trait::async_trait;
use aetherisle_core::{ AgentError, SessionId, ToolCall, ToolExecutor, ToolOutput, ToolSpec };
use aetherisle_store::{ FeedbackStatus, SqliteStore, ToolObservationRecord, ToolObservationStatus };
use serde::{ Deserialize, Serialize, de::DeserializeOwned };
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;
use crate::{ AetherIsleFeedback, AetherIsleMemory, LocalModels, SkillLibrary };

#[ derive( Clone, Default, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct ToolsConfig {
	#[ serde( default ) ]
	pub execution: ExecutionConfig,
	pub browser: Option< BrowserConfig >,
	#[ serde( default ) ]
	pub vault: crate::VaultConfig,
	pub computer: Option< ComputerConfig >,
	#[ serde( default ) ]
	pub media: MediaConfig,
}

pub struct BuiltinTools {
	workspace: PathBuf,
	store: Arc< SqliteStore >,
	allow_shell: bool,
	memory: Option< Arc< AetherIsleMemory > >,
	feedback: Option< Arc< AetherIsleFeedback > >,
	local_models: Option< Arc< LocalModels > >,
	extended: Option< extended::ExtendedTools >,
	skills: Option< Arc< SkillLibrary > >,
	execution: execution::ExecutionTools,
	browser: Option< browser::BrowserTools >,
	computer: Option< computer::ComputerTools >,
	media: Option< media::MediaTools >,
	read_versions: tokio::sync::Mutex< std::collections::HashMap< ( SessionId, String ), String > >,
	checkpoints: Option< FileCheckpoints >,
	mcp: Option< Arc< crate::McpTools > >,
	hermes_plugins: Option< Arc< crate::hermes_native_plugins::HermesNativePlugins > >,
}

impl BuiltinTools {
	pub async fn register_browser_secret( &self, session: SessionId, value: &str ) -> Result< (), AgentError > { match &self.browser { Some( browser ) => browser.register_secret( session, value ).await, None => Err( AgentError::Tool( "浏览器未配置".into() ) ) } }
	pub fn new( workspace: PathBuf, store: Arc< SqliteStore >, allow_shell: bool ) -> Self { let execution = execution::ExecutionTools::new( workspace.clone(), ExecutionConfig::default() ); Self { workspace, store, allow_shell, memory: None, feedback: None, local_models: None, extended: None, skills: None, execution, browser: None, computer: None, media: None, read_versions: tokio::sync::Mutex::new( std::collections::HashMap::new() ), checkpoints: None, mcp: None, hermes_plugins: None } }
	pub fn with_checkpoints( mut self, checkpoints: FileCheckpoints ) -> Self { self.checkpoints = Some( checkpoints ); self }
	pub fn with_mcp( mut self, mcp: Arc< crate::McpTools > ) -> Self { self.mcp = Some( mcp ); self }
	pub fn with_hermes_plugins( mut self, plugins: Arc< crate::hermes_native_plugins::HermesNativePlugins > ) -> Self { self.hermes_plugins = Some( plugins ); self }

	pub fn with_config( mut self, config: ToolsConfig ) -> Result< Self, AgentError > {
		self.execution = match execution::ExecutionTools::configured( self.workspace.clone(), config.execution ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Some( config ) = config.browser { self.browser = Some( match browser::BrowserTools::new( self.workspace.clone(), config ) { Ok( browser ) => browser, Err( error ) => return Err( error ) } ); }
		if let Some( config ) = config.computer { self.computer = Some( computer::ComputerTools::new( self.workspace.clone(), config ) ); }
		self.media = Some( match media::MediaTools::new( self.workspace.clone(), config.media ) { Ok( media ) => media, Err( error ) => return Err( error ) } );
		Ok( self )
	}

	pub async fn current_browser_origin( &self, session: SessionId, cancel: &CancellationToken ) -> Result< String, AgentError > { match &self.browser { Some( browser ) => browser.current_origin( session, cancel ).await, None => Err( AgentError::Tool( "未配置浏览器CDP".into() ) ) } }
	pub async fn evaluate_browser_secret( &self, session: SessionId, expected_origin: &str, expression: &str, cancel: &CancellationToken ) -> Result< Value, AgentError > { match &self.browser { Some( browser ) => browser.evaluate_secret( session, expected_origin, expression, cancel ).await, None => Err( AgentError::Tool( "未配置浏览器CDP".into() ) ) } }

	pub fn with_memory( mut self, memory: Arc< AetherIsleMemory > ) -> Self { self.memory = Some( memory ); self }
	pub fn with_feedback( mut self, feedback: Arc< AetherIsleFeedback > ) -> Self { self.feedback = Some( feedback ); self }
	pub fn with_local_models( mut self, models: Arc< LocalModels > ) -> Self { self.local_models = Some( models ); self }
	pub fn with_extended( mut self, tools: extended::ExtendedTools ) -> Self { self.extended = Some( tools ); self }
	pub fn with_skills( mut self, skills: Arc< SkillLibrary > ) -> Self { self.skills = Some( skills ); self }
	pub(crate) async fn finish_tool( &self, session: SessionId, call: &ToolCall, started: std::time::Instant, result: Result< ToolOutput, AgentError > ) -> Result< ToolOutput, AgentError > {
		let result = match result { Err( AgentError::Tool( message ) ) | Err( AgentError::InvalidInput( message ) ) | Err( AgentError::NotFound( message ) ) => Ok( ToolOutput { content: message, is_error: true } ), result => result };
		if self.feedback.is_some() && !matches!( result, Err( AgentError::Storage( _ ) ) ) {
			let status = match &result { Ok( output ) if !output.is_error => ToolObservationStatus::Ok, Err( AgentError::Cancelled ) => ToolObservationStatus::Cancelled, _ => ToolObservationStatus::Error };
			let duration_ms = match u64::try_from( started.elapsed().as_millis() ) { Ok( milliseconds ) => milliseconds, Err( _ ) => u64::MAX };
			let result_chars = match &result { Ok( output ) => output.content.chars().count(), Err( _ ) => 0 };
			let observation = ToolObservationRecord { session_id: session, call_id: call.id.clone(), tool: call.name.clone(), status, duration_ms, result_chars };
			if let Err( error ) = self.store.observe_tool( observation, false ).await { return Err( error ); }
		}
		result
	}

	async fn dispatch( &self, session: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		if let Some( mcp ) = &self.mcp && mcp.specifications().iter().any( |spec| spec.name == call.name ) { return mcp.execute( call, cancel ).await; }
		if let Some( plugins ) = &self.hermes_plugins && plugins.supports( &call.name ) { return plugins.execute( session, call, cancel ).await; }
		if matches!( call.name.as_str(), "terminal" | "process_manage" | "execute_code" ) {
			if !self.allow_shell { return Err( AgentError::Tool( "命令执行尚未启用；启动时使用--allow-shell或配置allow_shell".into() ) ); }
			return self.execution.execute( session, call, cancel ).await;
		}
		if call.name.starts_with( "browser_" ) && let Some( browser ) = &self.browser { return browser.execute( session, call, cancel ).await; }
		if call.name == "computer_use" && let Some( computer ) = &self.computer { return computer.execute( session, &call.arguments, cancel ).await; }
		if let Some( media ) = &self.media && media.specifications().iter().any( |tool| tool.name == call.name ) { return media.execute( call, cancel ).await; }
		if call.name == "memory_aiws_manage" { return AetherIsleMemory::execute_fact( &self.store, call, cancel ).await; }
		if matches!( call.name.as_str(), "skills_list" | "skill_view" ) && let Some( skills ) = &self.skills { return skills.execute( call, cancel ).await; }
		if let Some( extended ) = &self.extended && extended.specifications().iter().any( |tool| tool.name == call.name ) { return extended.execute( call, cancel ).await; }
		if call.name.starts_with( "feedback_aiws_" ) && let Some( feedback ) = &self.feedback { return feedback.execute( call, cancel ).await; }
		if call.name.starts_with( "model_aiws_" ) && let Some( models ) = &self.local_models { return models.execute( session, call, cancel ).await; }
		match call.name.as_str() {
			"memory_aiws_search" | "memory_aiws_read" | "memory_aiws_lifecycle" => {
				match &self.memory { Some( memory ) => memory.execute( session, call, cancel ).await, None => Err( AgentError::Tool( "未配置 Markdown 记忆目录".into() ) ) }
			},
			"read_file" => {
				let args: extended::documents::ReadArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let name = args.path.clone();
				let offset = match args.offset { Some( offset ) => offset, None => 1 };
				let before = if offset == 1 { match files::read( &self.workspace, &name, cancel ).await { Ok( original ) => Some( original.content ), Err( _ ) => None } } else { None };
				let result = match extended::documents::read( &self.workspace, args, cancel ).await { Ok( result ) => result, Err( error ) => return Err( error ) };
				if let Some( before ) = before && let Ok( value ) = serde_json::from_str::< Value >( &result.content ) && value[ "truncated" ] == false && let Ok( original ) = files::read( &self.workspace, &name, cancel ).await && before == original.content {
					let path = match files::existing( &self.workspace, &name ).await { Ok( path ) => path.to_string_lossy().into_owned(), Err( error ) => return Err( error ) };
					let mut versions = self.read_versions.lock().await;
					if versions.len() >= 128 && let Some( key ) = versions.keys().next().cloned() { versions.remove( &key ); }
					versions.insert( ( session, path ), original.content );
				}
				Ok( result )
			}
			"write_file" => {
				let args: WriteArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let target = match files::ensure_parent( &self.workspace, &args.path ).await { Ok( target ) => target, Err( error ) => return Err( error ) };
				let key = ( session, target.to_string_lossy().into_owned() );
				match tokio::fs::try_exists( &target ).await {
					Ok( true ) => {
						let original = match self.read_versions.lock().await.get( &key ).cloned() { Some( original ) => original, None => return Err( AgentError::Tool( "覆盖已有文件前必须在当前会话完整read_file；请读取、合并再写入".into() ) ) };
						if let Err( error ) = files::write_if_unchanged( &self.workspace, &args.path, &args.content, &original, cancel ).await { return Err( error ); }
					},
					Ok( false ) => if let Err( error ) = files::create_file( &self.workspace, &args.path, &args.content, cancel ).await { return Err( error ); },
					Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
				}
				let verified = match files::read( &self.workspace, &args.path, &CancellationToken::new() ).await { Ok( value ) if value.content == args.content => true, Ok( _ ) => false, Err( _ ) => false };
				if !verified { return Err( AgentError::Tool( "写入后复读不一致，文件可能被其他进程修改，请重新读取".into() ) ); }
				let mut versions = self.read_versions.lock().await;
				if versions.len() >= 128 && !versions.contains_key( &key ) && let Some( key ) = versions.keys().next().cloned() { versions.remove( &key ); }
				versions.insert( key, args.content.clone() );
				output( &json!( { "path": args.path, "bytes": args.content.len(), "verified": true } ) )
			}
			"list_directory" => {
				let args: PathArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				files::list( &self.workspace, &args.path, cancel ).await
			}
			"memory_aiws_facts" => {
				let args: aetherisle_store::FactQuery = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				match self.store.fact_search_ranked( args ).await { Ok( facts ) => output( &facts ), Err( error ) => Err( error ) }
			}
			"memory_aiws_store" => {
				let args: aetherisle_store::FactRecord = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				match self.store.fact_put_record( args ).await { Ok( fact ) => output( &fact ), Err( error ) => Err( error ) }
			}
			"feedback_aiws_note" => {
				let args: NoteArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let kind = match args.kind { Some( kind ) => kind, None => "未归类".into() };
				let side = match args.side { Some( side ) => side, None => "unknown".into() };
				if !matches!( side.as_str(), "space" | "model" | "unknown" ) || kind.trim().is_empty() || args.text.trim().is_empty() { return Err( AgentError::Tool( "反馈的 side、kind 或 text 无效".into() ) ); }
				let detail = json!( { "side": side, "kind": kind, "what": args.text, "evidence": args.evidence } ).to_string();
				let id = json!( [ side, kind ] ).to_string();
				match self.store.feedback_record( &id, &detail ).await { Ok( feedback ) => output( &feedback ), Err( error ) => Err( error ) }
			}
			"feedback_aiws_list" => {
				if let Err( error ) = arguments::< EmptyArgs >( &call.arguments ) { return Err( error ); }
				match self.store.feedback_list().await { Ok( feedback ) => output( &feedback ), Err( error ) => Err( error ) }
			}
			"feedback_aiws_close" => {
				let args: CloseArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let status = match args.status.as_deref() {
					Some( "fixed" ) | None => FeedbackStatus::Fixed,
					Some( "verified" ) => FeedbackStatus::Verified,
					Some( _ ) => return Err( AgentError::Tool( "反馈只能显式标记 fixed 或 verified".into() ) ),
				};
				match self.store.feedback_set_status( &args.entry_id, status ).await {
					Ok( feedback ) => output( &feedback ),
					Err( error ) => Err( error )
				}
			}
			_ => Err( AgentError::Tool( format!( "未知工具：{}", call.name ) ) ),
		}
	}
}

#[ async_trait ]
impl ToolExecutor for BuiltinTools {
	fn specifications( &self ) -> Vec< ToolSpec > {
		let mut tools = vec![
			spec( "read_file", "按行号分页读取工作区文件，支持UTF-8/UTF-16、现代Office、PDF文字层、IPYNB、SQLite与HTML。offset从1开始，limit最多2000；完整读取UTF-8后才允许整文件覆盖。", json!( { "path": { "type": "string" }, "offset": { "type": "integer", "minimum": 1 }, "limit": { "type": "integer", "minimum": 1, "maximum": 2000 } } ), &[ "path" ] ),
			spec( "write_file", "创建父目录并原子写入工作区UTF-8文件，最大1 MiB。已有文件须当前会话完整read_file且内容未变，否则拒绝覆盖。", json!( { "path": { "type": "string" }, "content": { "type": "string" } } ), &[ "path", "content" ] ),
			spec( "list_directory", "列出工作区内目录，最多 500 项。", json!( { "path": { "type": "string" } } ), &[ "path" ] ),
			spec( "memory_aiws_facts", "事实库 FTS/中文词项检索并按信任度排序。hybrid 额外使用 HRR 结构重排，不是语义模型；可按分类、信任阈值和衰减时间筛选。", json!( { "query": { "type": "string" }, "limit": { "type": "integer", "minimum": 1, "maximum": 100 }, "category": { "type": "string" }, "min_trust": { "type": "number", "minimum": 0, "maximum": 1 }, "mode": { "type": "string", "enum": [ "lexical", "hybrid" ] }, "half_life_days": { "type": "integer", "minimum": 1 } } ), &[ "query" ] ),
			spec( "memory_aiws_store", "保存用户明确要求记住的事实；同 ID 更新同一条，不能把推测当事实。可保存分类、标签、实体和 0..1 信任分数。", json!( { "id": { "type": "string" }, "content": { "type": "string" }, "category": { "type": "string" }, "tags": { "type": "string" }, "trust_score": { "type": "number", "minimum": 0, "maximum": 1 }, "entities": { "type": "array", "items": { "type": "string" }, "maxItems": 64 } } ), &[ "id", "content" ] ),
			spec( "feedback_aiws_note", "记录反馈。相同 side 和 kind 聚合，复发重新打开；未确定原因使用 unknown。", json!( { "text": { "type": "string" }, "kind": { "type": "string" }, "side": { "type": "string", "enum": [ "space", "model", "unknown" ] }, "evidence": { "type": "string" } } ), &[ "text" ] ),
			spec( "feedback_aiws_list", "列出 Rust 反馈账及状态、复发次数。", json!( {} ), &[] ),
			spec( "feedback_aiws_close", "显式关闭反馈；fixed 表示已修改，verified 只在验证后使用。", json!( { "entry_id": { "type": "string" }, "status": { "type": "string", "enum": [ "fixed", "verified" ] } } ), &[ "entry_id" ] ),
		];
		if self.allow_shell { tools.extend( execution::ExecutionTools::specifications() ); }
		if self.browser.is_some() { tools.extend( browser::BrowserTools::specifications() ); }
		if self.computer.is_some() { tools.push( computer::ComputerTools::specification() ); }
		if let Some( media ) = &self.media { tools.extend( media.specifications() ); }
		tools.extend( AetherIsleMemory::fact_specifications() );
		if self.memory.is_some() { tools.extend( AetherIsleMemory::specifications() ); }
		if self.feedback.is_some() {
			tools.retain( |tool| !tool.name.starts_with( "feedback_aiws_" ) );
			tools.extend( AetherIsleFeedback::specifications() );
		}
		if self.local_models.is_some() { tools.extend( LocalModels::specifications() ); }
		if let Some( extended ) = &self.extended { tools.extend( extended.specifications() ); }
		if self.skills.is_some() { tools.extend( SkillLibrary::specifications() ); }
		if let Some( mcp ) = &self.mcp { tools.extend( mcp.specifications() ); }
		if let Some( plugins ) = &self.hermes_plugins { tools.extend( plugins.specifications().iter().cloned() ); }
		tools
	}

	async fn execute( &self, session: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let started = std::time::Instant::now();
		let mut effective_call = call.clone();
		let blocked = match &self.hermes_plugins { Some( plugins ) => match plugins.pre_tool_call( &mut effective_call, session, cancel ).await { Ok( message ) => message, Err( error ) => return Err( error ) }, None => None };
		let was_blocked = blocked.is_some();
		let ( pending, mut result ) = match blocked {
			Some( message ) => ( None, Err( AgentError::Tool( message ) ) ),
			None => {
				match &self.checkpoints {
					Some( checkpoints ) => match checkpoints.capture( session, &effective_call ).await { Ok( pending ) => ( pending, self.dispatch( session, &effective_call, cancel ).await ), Err( error ) => ( None, Err( error ) ) },
					None => ( None, self.dispatch( session, &effective_call, cancel ).await ),
				}
			}
		};
		if let ( Some( checkpoints ), Some( pending ) ) = ( &self.checkpoints, pending ) && let Err( error ) = checkpoints.finish( pending, matches!( &result, Ok( output ) if !output.is_error ) ).await { result = Err( error ); }
		if let Some( plugins ) = &self.hermes_plugins { plugins.post_tool_call( &effective_call, session, &result, started, was_blocked ).await; }
		self.finish_tool( session, &effective_call, started, result ).await
	}

	async fn shutdown( &self ) -> Result< (), AgentError > {
		let mut errors = Vec::new();
		if let Err( error ) = self.execution.shutdown().await { errors.push( error.to_string() ); }
		if let Some( browser ) = &self.browser && let Err( error ) = browser.shutdown().await { errors.push( error.to_string() ); }
		if let Some( computer ) = &self.computer && let Err( error ) = computer.shutdown().await { errors.push( error.to_string() ); }
		if let Some( media ) = &self.media && let Err( error ) = media.shutdown().await { errors.push( error.to_string() ); }
		if let Some( models ) = &self.local_models && let Err( error ) = models.shutdown().await { errors.push( error.to_string() ); }
		if let Some( plugins ) = &self.hermes_plugins && let Err( error ) = plugins.shutdown().await { errors.push( error.to_string() ); }
		if errors.is_empty() { Ok( () ) } else { Err( AgentError::Tool( errors.join( "; " ) ) ) }
	}

	async fn release_session( &self, session: SessionId ) -> Result< (), AgentError > {
		let mut errors = Vec::new();
		if let Err( error ) = self.execution.release( session ).await { errors.push( error.to_string() ); }
		if let Some( browser ) = &self.browser && let Err( error ) = browser.release( session ).await { errors.push( error.to_string() ); }
		if let Some( computer ) = &self.computer && let Err( error ) = computer.release( session ).await { errors.push( error.to_string() ); }
		self.read_versions.lock().await.retain( |( owner, _ ), _| *owner != session );
		if errors.is_empty() { Ok( () ) } else { Err( AgentError::Tool( errors.join( "; " ) ) ) }
	}

	async fn notifications( &self, session: SessionId ) -> Result< Vec< Value >, AgentError > { self.execution.take_notifications( session ).await }
}

fn spec( name: &str, description: &str, properties: Value, required: &[ &str ] ) -> ToolSpec {
	ToolSpec { name: name.into(), description: description.into(), parameters: json!( { "type": "object", "properties": properties, "required": required, "additionalProperties": false } ) }
}

fn arguments< T: DeserializeOwned >( value: &Value ) -> Result< T, AgentError > {
	match serde_json::from_value( value.clone() ) {
		Ok( value ) => Ok( value ),
		Err( error ) => Err( AgentError::Tool( format!( "工具参数无效：{error}" ) ) ),
	}
}

fn output< T: Serialize >( value: &T ) -> Result< ToolOutput, AgentError > {
	match serde_json::to_string( value ) {
		Ok( content ) => Ok( ToolOutput { content, is_error: false } ),
		Err( error ) => Err( AgentError::Tool( error.to_string() ) ),
	}
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct PathArgs { path: String }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct WriteArgs { path: String, content: String }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct NoteArgs { text: String, kind: Option< String >, side: Option< String >, evidence: Option< String > }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct CloseArgs { entry_id: String, status: Option< String > }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct EmptyArgs {}

#[ cfg( test ) ]
mod tests;
