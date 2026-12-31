//! ::  Project Path  ->  AetherIsle :: crates/app/src/cli.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:50:00 Sun

use std::{ io::{ IsTerminal, Write }, path::PathBuf, sync::Arc, time::{ Instant, SystemTime, UNIX_EPOCH } };

use clap::{ Args, Parser, Subcommand, ValueEnum };
use aetherisle_core::{ AgentError, AgentEvent, Engine, InputAttachment, ModelUsage, Session, SessionId, SessionStore, TurnOutcome };
use aetherisle_runtime::{ RuntimeConfig, build_engine_with_services, import_legacy_config };
use aetherisle_store::SqliteStore;
use serde_json::{ Value, json };
use tokio::{ io::{ AsyncBufReadExt, AsyncReadExt, BufReader }, sync::mpsc };
use tokio_util::sync::CancellationToken;

#[ derive( Parser ) ]
#[ command( name = "AetherIsle", version, about = "AetherIsle：命令行与本地 WebUI" ) ]
struct Cli {
	#[ arg( long, global = true, help = "个人模式，交互时记住连接与会话，支持本地提示插件。首次搭配 --local 或 --minimal" ) ]
	personal: bool,
	#[ arg( long, global = true, help = "配置、会话和插件默认保存在程序目录，支持多档案。可用 --home 指定数据根目录" ) ]
	portable: bool,
	#[ arg( long, global = true, conflicts_with = "local", help = "仅连接指定对话 API 和 SQLite，不加载插件、工具、记忆或档案设置。认证用 AETHERISLE_API_KEY" ) ]
	minimal: bool,
	#[ arg( long, global = true, help = "本机最小对话，默认 http://127.0.0.1:8080/v1，单个模型可自动识别" ) ]
	local: bool,
	#[ arg( long, global = true ) ]
	home: Option< PathBuf >,
	#[ arg( long, global = true, help = "独立配置名称；省略使用上次选定的配置" ) ]
	profile: Option< String >,
	#[ arg( long, alias = "in", global = true ) ]
	workspace: Option< PathBuf >,
	#[ arg( short = 'm', long, global = true ) ]
	model: Option< String >,
	#[ arg( long, global = true ) ]
	base_url: Option< String >,
	#[ arg( short = 'r', long, global = true, conflicts_with = "continue_session" ) ]
	resume: Option< String >,
	#[ arg( short = 'c', long = "continue", global = true, num_args = 0..=1, default_missing_value = "latest" ) ]
	continue_session: Option< String >,
	#[ arg( short = 'z', long = "oneshot", value_name = "PROMPT", num_args = 0..=1, default_missing_value = "" ) ]
	oneshot: Option< String >,
	#[ arg( short = 'q', long = "query", conflicts_with = "root_query_file" ) ]
	root_query: Option< String >,
	#[ arg( long = "query-file" ) ]
	root_query_file: Option< PathBuf >,
	#[ arg( long = "image", alias = "attach" ) ]
	root_attach: Vec< PathBuf >,
	#[ arg( short = 'Q', long = "quiet" ) ]
	root_quiet: bool,
	#[ arg( long = "format", alias = "output-format", value_enum ) ]
	root_format: Option< OutputFormat >,
	#[ arg( long ) ]
	list_tools: bool,
	#[ arg( long ) ]
	list_toolsets: bool,
	#[ arg( long ) ]
	tui: bool,
	#[ arg( long, global = true ) ]
	provider: Option< String >,
	#[ arg( long, global = true ) ]
	reasoning: Option< String >,
	#[ arg( long, global = true ) ]
	api_key: Option< String >,
	#[ arg( long, global = true, value_delimiter = ',' ) ]
	toolsets: Option< Vec< String > >,
	#[ arg( short = 's', long, global = true, value_delimiter = ',', conflicts_with = "ignore_rules" ) ]
	skills: Vec< String >,
	#[ arg( long, global = true ) ]
	ignore_rules: bool,
	#[ arg( long, global = true, help = "记录最近 256 次事实检索和请求诊断，不记录正文" ) ]
	trace_memory: bool,
	#[ arg( long, global = true, help = "自动检索事实 JSON 的 UTF-8 字节预算，0 关闭自动事实检索" ) ]
	fact_budget_bytes: Option< usize >,
	#[ arg( long, global = true ) ]
	ignore_user_config: bool,
	#[ arg( short = 'w', long = "worktree", global = true ) ]
	isolated_worktree: bool,
	#[ arg( long, global = true ) ]
	max_turns: Option< usize >,
	#[ arg( long, global = true, help = "允许模型执行工作目录中的终端命令" ) ]
	allow_shell: bool,
	#[ command( subcommand ) ]
	command: Option< Command >,
}

#[ derive( Subcommand ) ]
enum Command {
	#[ command( about = "显示当前二进制文件的编译能力，不加载档案或连接模型" ) ]
	BuildInfo,
	Backup { #[ command( subcommand ) ] action: crate::backups::BackupAction },
	Worktree { #[ command( subcommand ) ] action: Option< crate::git_workspace::Action > },
	Snapshot { #[ command( subcommand ) ] action: crate::snapshots::SnapshotAction },
	Profile { #[ command( subcommand ) ] action: crate::profiles::ProfileAction },
	#[ command( about = "高级模式：列出、运行或按事件触发本地可信脚本" ) ]
	Scripts {
		#[ arg( long, global = true, help = "仅本次允许访问脚本框架；脚本具有当前用户的系统权限" ) ]
		advanced: bool,
		#[ command( subcommand ) ] action: ScriptAction,
	},
	Plugins { #[ command( subcommand ) ] action: crate::plugins::PluginAction },
	Mcp { #[ command( subcommand ) ] action: crate::plugins::McpAction },
	Chat( ChatArgs ),
	Tui,
	#[ command( about = "使用Rust将本地NeuCodec模型转换为推理权重；不下载或执行Python" ) ]
	ConvertNeucodec { #[ arg( long ) ] source: PathBuf, #[ arg( long ) ] output: PathBuf },
	Config { #[ command( subcommand ) ] action: crate::configuration::ConfigAction },
	Account { #[ command( subcommand ) ] action: crate::configuration::AccountAction },
	Models { #[ arg( long ) ] refresh: bool },
	Tools,
	Toolsets,
	Context,
	#[ command( about = "查看当前档案的事实记忆诊断，最新的在前" ) ]
	MemoryTrace,
	Sessions,
	Session { #[ command( subcommand ) ] action: crate::administration::SessionAction },
	Resources { #[ command( subcommand ) ] action: ResourceAction },
	#[ command( name = "import-legacy", alias = "import-aiws", about = "只读导入旧版插件数据，原始资料保存在归档中" ) ]
	ImportLegacy { #[ arg( long ) ] source_home: PathBuf, #[ arg( long ) ] dry_run: bool },
	#[ command( name = "legacy-archive", alias = "aiws-archive", about = "查看只读导入的旧版插件数据" ) ]
	LegacyArchive { #[ arg( long ) ] source: Option< String >, #[ arg( long ) ] area: Option< String >, #[ arg( long, default_value_t = 0 ) ] offset: usize, #[ arg( long, default_value_t = 20 ) ] limit: usize },
	#[ command( about = "启动本机 WebUI，使用 --open 自动打开浏览器" ) ]
	Web( WebArgs ),
	#[ command( about = "只读导入 Python state.db 到独立 Rust 数据库" ) ]
	ImportHistory( ImportHistoryArgs ),
	#[ command( about = "预览或转换旧 config.yaml，不复制凭据或覆盖目标" ) ]
	ImportConfig( ImportConfigArgs ),
	#[ command( about = "查看导入会话的原始归档元数据" ) ]
	HistoryArchive { #[ arg( long ) ] session: String },
}

#[ derive( Subcommand ) ]
enum ResourceAction {
	Status,
	Reconcile { #[ arg( long ) ] name: String, #[ arg( long ) ] reason: String, #[ arg( long, required = true, help = "明确确认该旧资源已停止；系统还会检查端口和租约" ) ] confirmed_stopped: bool },
}

#[ derive( Args ) ]
struct ImportHistoryArgs {
	#[ arg( long ) ]
	source: PathBuf,
	#[ arg( long ) ]
	dry_run: bool,
}

#[ derive( Args ) ]
struct ImportConfigArgs {
	#[ arg( long ) ]
	source: PathBuf,
	#[ arg( long ) ]
	output: PathBuf,
	#[ arg( long, help = "写入新配置；省略时只返回迁移报告" ) ]
	write: bool,
}

#[ derive( Args, Default ) ]
struct ChatArgs {
	#[ arg( long, help = "个人模式，接入已启用的 MCP 服务器，仅本次会话有效。可重复指定" ) ]
	mcp_server: Vec< String >,
	#[ arg( long, alias = "image", value_name = "PATH", help = "附加文件，可多次指定。文档可提取文字，图片、音频和视频需要模型支持" ) ]
	attach: Vec< PathBuf >,
	#[ arg( short = 'q', long, conflicts_with = "query_file" ) ]
	query: Option< String >,
	#[ arg( long, value_name = "PATH" ) ]
	query_file: Option< PathBuf >,
	#[ arg( long ) ]
	oneshot: bool,
	#[ arg( short = 'Q', long ) ]
	quiet: bool,
	#[ arg( long, value_enum, default_value = "text" ) ]
	format: OutputFormat,
}

#[ derive( Args ) ]
pub(crate) struct WebArgs {
	// 桌面窗口从管道读取实际端口，关闭时由管道通知服务器收尾。
	#[ arg( long, hide = true, conflicts_with = "open" ) ]
	pub desktop_stdio: bool,
	#[ arg( long, help = "启动成功后用默认浏览器打开" ) ]
	pub open: bool,
	#[ arg( long, default_value = "127.0.0.1" ) ]
	pub host: String,
	#[ arg( long, default_value_t = 8080 ) ]
	pub port: u16,
}

#[ derive( Clone, Copy, Default, PartialEq, Eq, ValueEnum ) ]
enum OutputFormat { #[ default ] Text, StreamJson }

impl Cli {
	fn normalize( mut self ) -> Result< Self, AgentError > {
		let query = self.root_query.is_some() || self.root_query_file.is_some() || !self.root_attach.is_empty() || self.root_quiet || self.root_format.is_some() || self.oneshot.is_some();
		let modes = usize::from( query ) + usize::from( self.list_tools ) + usize::from( self.list_toolsets ) + usize::from( self.tui );
		if modes > 1 || modes > 0 && self.command.is_some() { return Err( AgentError::InvalidInput( "根对话参数、--tui、--list-tools、--list-toolsets 和子命令不能混用".into() ) ); }
		if query {
			let oneshot = self.oneshot.is_some(); let mut text = self.root_query.take();
			if let Some( value ) = self.oneshot.take() && !value.is_empty() { if text.is_some() || self.root_query_file.is_some() { return Err( AgentError::InvalidInput( "-z 的正文不能与 --query/--query-file 同时使用".into() ) ); } text = Some( value ); }
			self.command = Some( Command::Chat( ChatArgs { mcp_server: Vec::new(), query: text, query_file: self.root_query_file.take(), attach: std::mem::take( &mut self.root_attach ), oneshot, quiet: self.root_quiet, format: match self.root_format { Some( value ) => value, None => OutputFormat::Text } } ) );
		} else if self.list_tools { self.command = Some( Command::Tools ); } else if self.list_toolsets { self.command = Some( Command::Toolsets ); } else if self.tui { self.command = Some( Command::Tui ); }
		if self.isolated_worktree && !matches!( self.command, None | Some( Command::Chat( _ ) | Command::Tui ) ) { return Err( AgentError::InvalidInput( "--worktree 仅用于启动 CLI/TUI；管理工作树使用 worktree 子命令".into() ) ); }
		if self.skills.len() > 32 || self.skills.iter().any( |name| name.is_empty() || name.len() > 512 ) { return Err( AgentError::InvalidInput( "skills 最多32项，名称须为1..512字节".into() ) ); } Ok( self )
	}
}

pub async fn run() -> Result< u8, AgentError > {
	let mut cli = match Cli::parse().normalize() { Ok( value ) => value, Err( error ) => return Err( error ) };
	// 在档案选择和扩展扫描前分流，保证最小模式没有启动完整服务的副作用。
	if !matches!( cli.command, Some( Command::BuildInfo ) ) {
		let exe = match std::env::current_exe() { Ok( path ) => path, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
		// 便携版不继承其他智能体的数据目录，目录不可用时直接报错。
		if cli.portable || exe.with_extension( "portable" ).is_file() {
			cli.personal = true;
			cli.portable = true;
			if cli.home.is_none() {
				let Some( parent ) = exe.parent() else { return Err( AgentError::InvalidInput( "无法定位程序所在目录".into() ) ); };
				cli.home = Some( parent.to_path_buf() );
			}
		} else if !cli.minimal && !cli.local && exe.with_extension( "personal" ).is_file() {
			cli.personal = true;
		}
	}
	if cli.personal || cli.minimal || cli.local { return minimal_chat( cli ).await; }
	match &cli.command {
		Some( Command::BuildInfo ) => return print_report( &json!( { "version": env!( "CARGO_PKG_VERSION" ), "native_speech": aetherisle_runtime::NATIVE_SPEECH } ) ),
		Some( Command::Backup { action: crate::backups::BackupAction::Inspect { source } } ) => { let report = match aetherisle_runtime::inspect_profile_backup( source ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		Some( Command::Backup { action: crate::backups::BackupAction::Restore { source, output } } ) => { let report = match aetherisle_runtime::restore_profile_backup( source, output ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		Some( Command::Snapshot { action: crate::snapshots::SnapshotAction::Inspect { source } } ) => { let report = match SqliteStore::inspect_snapshot( source ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		Some( Command::Snapshot { action: crate::snapshots::SnapshotAction::Restore { source, output } } ) => { let report = match SqliteStore::restore_snapshot( source, output ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		_ => {},
	}
	#[ cfg( not( feature = "native-speech" ) ) ]
	if let Some( Command::ConvertNeucodec { .. } ) = &cli.command { return Err( AgentError::InvalidInput( "NeuCodec 转换需要启用 native-speech 的完整版".into() ) ); }
	#[ cfg( feature = "native-speech" ) ]
	if let Some( Command::ConvertNeucodec { source, output } ) = &cli.command { if let Err( error ) = aetherisle_runtime::convert_neucodec( source, output ) { return Err( error ); } return print_report( &json!( { "output": output, "converted": true, "runtime": "rust" } ) ); }
	if let Some( Command::ImportConfig( arguments ) ) = &cli.command {
		let report = match import_legacy_config( &arguments.source, &arguments.output, arguments.write ) { Ok( report ) => report, Err( error ) => return Err( error ) };
		return print_report( &report );
	}
	let root = match RuntimeConfig::home_path( cli.home ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let profiles = match aetherisle_runtime::ProfileService::open( root ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if let Some( Command::Profile { action } ) = &cli.command { let result = match crate::profiles::run( &profiles, action ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &result ); }
	let requested = match cli.profile { Some( value ) => Some( value ), None => match std::env::var( "HERMES_PROFILE" ) { Ok( value ) if !value.is_empty() => Some( value ), _ => None } };
	let selection = match profiles.select( requested.as_deref() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if let Some( Command::Scripts { advanced, action } ) = &cli.command {
		let scripts = match aetherisle_runtime::scripts::Scripts::open( selection.home, *advanced ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let report = match action {
			ScriptAction::List => scripts.list(),
			ScriptAction::Run { name, data } => scripts.run( name, data ).await,
			ScriptAction::Trigger { event, data } => scripts.trigger( event, data ).await,
		};
		return match report { Ok( value ) => print_report( &value ), Err( error ) => Err( error ) };
	}
	if let Some( Command::Plugins { action } ) = &cli.command { let result = match crate::plugins::run( &selection.home, action ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &result ); }
	if let Some( Command::Mcp { action } ) = &cli.command { let result = match crate::plugins::run_mcp( &selection.home, action ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &result ); }
	let launch = aetherisle_runtime::LaunchOptions { trace_memory: cli.trace_memory, fact_budget_bytes: cli.fact_budget_bytes, provider: cli.provider, ignore_user_config: cli.ignore_user_config, ignore_rules: cli.ignore_rules, skills: cli.skills, toolsets: cli.toolsets };
	let mut config = match RuntimeConfig::load_for_run( Some( selection.home.clone() ), cli.workspace.or_else( || selection.workspace.clone() ), cli.model, cli.base_url, launch ) {
		Ok( config ) => config,
		Err( error ) => return Err( error ),
	};
	config.profile_root = selection.root.clone(); config.profile_name = selection.name.clone();
	if let Some( Command::Backup { action: crate::backups::BackupAction::Create { output, include_credentials } } ) = &cli.command { let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let report = match aetherisle_runtime::create_profile_backup( &config.home, &store, output, *include_credentials ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); }
	if let Some( count ) = cli.max_turns {
		if !( 1..=4096 ).contains( &count ) { return Err( AgentError::InvalidInput( "--max-turns 必须在 1..4096 内".into() ) ); }
		config.max_tool_rounds = count;
	}
	if cli.allow_shell { config.allow_shell = true; }
	if let Some( reasoning ) = cli.reasoning { config.provider.reasoning_effort = Some( reasoning ); if let Err( error ) = config.provider.validate() { return Err( error ); } }
	if let Some( key ) = cli.api_key && let Err( error ) = config.use_api_key( key ) { return Err( error ); }
	if cli.isolated_worktree {
		let report = match crate::git_workspace::run( &config.home, &config.workspace, &crate::git_workspace::Action::New { name: None } ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let path = match report[ "created" ].as_str() { Some( value ) => PathBuf::from( value ), None => return Err( AgentError::Io( "工作树创建结果缺少目录".into() ) ) }; config.workspace = match std::fs::canonicalize( path ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) }; eprintln!( "当前独立工作树：{}；退出后保留文件。", config.workspace.display() );
	}
	match &cli.command {
		Some( Command::Snapshot { action: crate::snapshots::SnapshotAction::Create { output } } ) => { let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let report = match store.create_snapshot( output ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		Some( Command::Worktree { action } ) => { let report = match crate::git_workspace::run( &config.home, &config.workspace, match action { Some( action ) => action, None => &crate::git_workspace::Action::List } ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		Some( Command::Config { action } ) if !matches!( action, crate::configuration::ConfigAction::Setup | crate::configuration::ConfigAction::Compression | crate::configuration::ConfigAction::Key { .. } ) => { let value = match crate::configuration::config( &config, action ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &value ); },
		Some( Command::Account { action } ) => { let value = match crate::configuration::account( &config, action ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &value ); },
		Some( Command::Models { refresh } ) => { let value = match aetherisle_runtime::SettingsService::new( config.home.clone() ).models( *refresh ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &value ); },
		Some( Command::MemoryTrace ) => {
			let path = config.home.join( "rust-state-v1.db" );
			if !path.exists() { return print_report( &json!( [] ) ); }
			let store = match SqliteStore::open( path ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			return match store.memory_traces().await { Ok( items ) => print_report( &items ), Err( error ) => Err( error ) };
		},
		Some( Command::Context ) => { let value = match aetherisle_runtime::context_sources( &config.home, &config.workspace ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &value ); },
		Some( Command::ImportLegacy { source_home, dry_run } ) => {
			let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( store ) => store, Err( error ) => return Err( error ) };
			let report = match store.import_aiws( source_home, *dry_run ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
			return print_report( &report );
		},
		Some( Command::LegacyArchive { source, area, offset, limit } ) => {
			let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( store ) => store, Err( error ) => return Err( error ) };
			let report = match store.aiws_import_archive( source.clone(), area.clone(), *offset, *limit ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
			return print_report( &report );
		},
		Some( Command::Resources { action } ) => {
			let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( store ) => Arc::new( store ), Err( error ) => return Err( error ) };
			let models = match aetherisle_runtime::LocalModels::new( store, config.local_models.clone(), config.workspace.clone() ).await { Ok( models ) => models, Err( error ) => return Err( error ) };
			let report = match action { ResourceAction::Status => models.status().await, ResourceAction::Reconcile { name, reason, confirmed_stopped } => models.reconcile_stopped( name, reason, *confirmed_stopped ).await };
			let report = match report { Ok( report ) => report, Err( error ) => return Err( error ) };
			return print_report( &report );
		},
		Some( Command::Session { action } ) => {
			let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( store ) => store, Err( error ) => return Err( error ) };
			if let Err( error ) = store.recover_interrupted().await { return Err( error ); }
			let report = match crate::administration::run( &store, action ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
			return print_report( &report );
		},
		Some( Command::ImportHistory( arguments ) ) => {
			let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( store ) => store, Err( error ) => return Err( error ) };
			let report = match store.import_legacy( &arguments.source, &config.workspace.to_string_lossy(), arguments.dry_run ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
			return print_report( &report );
		},
		Some( Command::HistoryArchive { session } ) => {
			let session = match session.parse::< SessionId >() { Ok( session ) => session, Err( error ) => return Err( error ) };
			let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( store ) => store, Err( error ) => return Err( error ) };
			let archive = match store.legacy_archive( session ).await { Ok( archive ) => archive, Err( error ) => return Err( error ) };
			return print_report( &archive );
		},
		_ => {},
	}
	let ( engine, store, services ) = match build_engine_with_services( &config ).await {
		Ok( runtime ) => runtime,
		Err( error ) => return Err( error ),
	};
	let resume = match cli.resume {
		Some( value ) => Some( value ),
		None => cli.continue_session,
	};
	let cleanup = engine.clone();
	let result = match cli.command {
		Some( Command::Config { action } ) => {
			if !std::io::stdin().is_terminal() { Err( AgentError::InvalidInput( "交互配置需要终端；自动化请用 config set --file 并引用密钥环境变量".into() ) ) } else {
				let argument = match action { crate::configuration::ConfigAction::Setup => "setup", crate::configuration::ConfigAction::Compression => "compression", crate::configuration::ConfigAction::Key { clear: true } => "key clear", crate::configuration::ConfigAction::Key { clear: false } => "key", _ => "show" };
				let _attached = services.interactions.attach(); let session = SessionId::new(); let cancel = CancellationToken::new(); let mut input = BufReader::new( tokio::io::stdin() );
				match crate::interaction::drive( Box::pin( crate::configuration::slash( argument, &engine, &services.models, session, &cancel ) ), &services.interactions, session, &mut input, &cancel ).await { Ok( value ) => print_report( &value ), Err( error ) => Err( error ) }
			}
		},
		Some( Command::BuildInfo | Command::Account { .. } | Command::Models { .. } | Command::MemoryTrace | Command::Context | Command::ConvertNeucodec { .. } | Command::Profile { .. } | Command::Scripts { .. } | Command::Plugins { .. } | Command::Mcp { .. } | Command::Snapshot { .. } | Command::Backup { .. } | Command::Worktree { .. } ) => Err( AgentError::InvalidInput( "设置命令路由异常".into() ) ),
		Some( Command::Tools ) => print_report( &engine.tool_specifications() ),
		Some( Command::Toolsets ) => print_report( &aetherisle_runtime::toolsets( &engine.tool_specifications() ) ),
		Some( Command::ImportHistory( _ ) | Command::ImportConfig( _ ) | Command::HistoryArchive { .. } | Command::Session { .. } | Command::Resources { .. } | Command::ImportLegacy { .. } | Command::LegacyArchive { .. } ) => Err( AgentError::InvalidInput( "管理命令路由异常".into() ) ),
		Some( Command::Sessions ) => { print_sessions( &store ).await },
		Some( Command::Web( arguments ) ) => {
			match crate::web::serve( engine, store, crate::web::Mode::Full( services.clone() ), &config, &arguments ).await {
				Ok( () ) => Ok( 0 ),
				Err( error ) => Err( error ),
			}
		},
		Some( Command::Chat( arguments ) ) => chat( engine, store, Some( services.clone() ), &config, resume, arguments, None ).await,
		Some( Command::Tui ) => {
			match select_session( &store, &config.workspace.to_string_lossy(), resume, None ).await { Ok( session ) => crate::tui::run( engine, store, services.clone(), &config, session ).await, Err( error ) => Err( error ) }
		},
		None => {
			let oneshot = cli.oneshot.is_some();
			chat( engine, store, Some( services.clone() ), &config, resume, ChatArgs { query: cli.oneshot, oneshot, ..ChatArgs::default() }, None ).await
		},
	};
	match cleanup.shutdown().await {
		Ok( () ) => result,
		Err( cleanup_error ) => match result {
			Ok( _ ) => Err( cleanup_error ),
			Err( error ) => Err( AgentError::Io( format!( "{error}；资源收尾失败：{cleanup_error}" ) ) ),
		},
	}
}

fn print_report( value: &impl serde::Serialize ) -> Result< u8, AgentError > {
	let encoded = match serde_json::to_string_pretty( value ) { Ok( encoded ) => encoded, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	let mut output = std::io::stdout().lock();
	if let Err( error ) = writeln!( output, "{encoded}" ) { return Err( AgentError::Io( error.to_string() ) ); }
	Ok( 0 )
}

async fn print_sessions( store: &SqliteStore ) -> Result< u8, AgentError > {
	let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
	for session in sessions { println!( "{}\t{}\t{}", session.id, session.title, session.workspace ); }
	Ok( 0 )
}

async fn read_query( arguments: &mut ChatArgs ) -> Result< Option< String >, AgentError > {
	if let Some( path ) = arguments.query_file.take() {
		let contents = if path.as_os_str() == "-" {
			let mut contents = String::new();
			match tokio::io::stdin().read_to_string( &mut contents ).await {
				Ok( _ ) => contents,
				Err( error ) => return Err( AgentError::Io( format!( "读取标准输入：{error}" ) ) ),
			}
		} else {
			match tokio::fs::read_to_string( &path ).await {
				Ok( contents ) => contents,
				Err( error ) => return Err( AgentError::Io( format!( "读取 {}：{error}", path.display() ) ) ),
			}
		};
		if contents.trim().is_empty() { return Err( AgentError::InvalidInput( "输入文件为空".into() ) ); }
		return Ok( Some( contents ) );
	}
	Ok( arguments.query.take() )
}

async fn select_session( store: &SqliteStore, workspace: &str, selection: Option< String >, first_query: Option< &str > ) -> Result< Session, AgentError > {
	if let Some( selection ) = selection {
		let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
		if selection == "latest" {
			if let Some( session ) = sessions.iter().filter( | session | session.workspace == workspace ).max_by_key( | session | session.updated_at ) { return Ok( session.clone() ); }
			if let Some( session ) = sessions.into_iter().max_by_key( | session | session.updated_at ) { return Ok( session ); }
			return Err( AgentError::NotFound( "没有可恢复的会话".into() ) );
		}
		if let Some( session ) = sessions.into_iter().find( | session | session.id.to_string() == selection || session.title == selection ) { return Ok( session ); }
		return Err( AgentError::NotFound( format!( "会话 {selection}" ) ) );
	}
	let title = match first_query {
		Some( input ) => input.trim().chars().take( 40 ).collect::< String >(),
		None => "新会话".into(),
	};
	store.create_session( workspace, &title ).await
}

async fn minimal_chat( cli: Cli ) -> Result< u8, AgentError > {
	if cli.profile.is_some() || cli.provider.is_some() || cli.api_key.is_some() || cli.allow_shell || cli.isolated_worktree
		|| cli.toolsets.is_some() || !cli.skills.is_empty() || cli.reasoning.is_some() || cli.max_turns.is_some() || cli.trace_memory || cli.fact_budget_bytes.is_some() {
		return Err( AgentError::InvalidInput( "文本模式使用 --home、--model、--base-url 和会话参数，不加载完整模式的配置".into() ) );
	}
	let directory = if cli.personal { "personal" } else if cli.local { "local" } else { "minimal" };
	let home = match cli.home {
		Some( path ) => path,
		None => match std::env::var_os( if cfg!( windows ) { "USERPROFILE" } else { "HOME" } ) {
			Some( root ) if !root.is_empty() => {
				// 旧版按模式分目录。只在新位置尚未使用时沿用旧目录，不搬动、不合并已有资料。
				let root = PathBuf::from( root );
				let current = root.join( ".aetherisle" ).join( directory );
				let legacy = root.join( ".aiws" ).join( directory );
				match current.try_exists() {
					Ok( true ) => current,
					Ok( false ) => match legacy.try_exists() {
						Ok( true ) => legacy,
						Ok( false ) => current,
						Err( error ) => return Err( AgentError::Io( error.to_string() ) ),
					},
					Err( error ) => return Err( AgentError::Io( error.to_string() ) ),
				}
			},
			_ => return Err( AgentError::InvalidInput( "请指定 --home".into() ) ),
		},
	};
	// 读取会话只依赖档案和数据库，首次使用也无需连模型。
	if ( cli.local || cli.personal ) && matches!( &cli.command, Some( Command::Sessions ) ) {
		let portable = if cli.portable {
			match aetherisle_runtime::PortableProfile::open( &home ) { Ok( value ) => Some( value ), Err( error ) => return Err( error ) }
		} else { None };
		let layout = crate::personal::Layout::new( home, portable.as_ref() );
		let db = layout.profile.join( "rust-state-v1.db" );
		let selection = cli.resume.or( cli.continue_session );
		match db.try_exists() {
			Err( error ) => return Err( AgentError::Io( error.to_string() ) ),
			Ok( false ) if selection.is_some() => return Err( AgentError::NotFound( "没有可恢复的会话".into() ) ),
			Ok( false ) => return print_report( &json!( { "sessions": [] } ) ),
			Ok( true ) => {},
		}
		let store = match SqliteStore::open( db ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Some( id ) = selection {
			// select_session 只在没有传入选择时创建新会话。
			let selected = match select_session( &store, "", Some( id ), None ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let messages = match store.load_messages( selected.id ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			return print_report( &json!( { "session_id": selected.id, "messages": messages } ) );
		}
		let sessions = match store.list_sessions().await { Ok( value ) => value, Err( error ) => return Err( error ) };
		return print_report( &json!( { "sessions": sessions } ) );
	}
	if cli.local && !cli.personal && matches!( cli.command, Some( Command::Models { .. } ) ) {
		let config = match aetherisle_runtime::minimal_config( home, cli.workspace, true, cli.base_url, None ).await {
			Ok( value ) => value, Err( error ) => return Err( error ),
		};
		return print_report( &json!( { "model": config.model, "base_url": config.base_url } ) );
	}
	// 安装第一个插件只依赖本地文件，即便还没有配置模型也能管理。
	if cli.portable && let Some( Command::Profile { action } ) = &cli.command {
		let result = match action {
			crate::profiles::ProfileAction::List => aetherisle_runtime::PortableProfile::open( &home ),
			crate::profiles::ProfileAction::Create { name, clone: None, directory: None } => aetherisle_runtime::PortableProfile::create( &home, name ),
			crate::profiles::ProfileAction::Use { name } => aetherisle_runtime::PortableProfile::named( &home, name ),
			crate::profiles::ProfileAction::Rename { name, new_name } => aetherisle_runtime::PortableProfile::rename( &home, name, new_name ),
			_ => return Err( AgentError::InvalidInput( "档案命令支持 profile list、create 名称、use 名称、rename 原名 新名".into() ) ),
		};
		let profile = match result { Ok( value ) => value, Err( error ) => return Err( error ) };
		let info = json!( { "name": profile.name, "agent_id": profile.agent_id, "directory": profile.home } );
		return match action {
			crate::profiles::ProfileAction::List => match aetherisle_runtime::PortableProfile::directories( &home ) {
				Ok( entries ) => {
					let mut rows = Vec::new();
					for ( name, id, directory ) in entries {
						let enabled = match aetherisle_runtime::PortableProfile::enabled( &directory ) { Ok( flag ) => flag, Err( error ) => return Err( error ) };
						rows.push( json!( { "name": name, "agent_id": id, "directory": directory, "enabled": enabled } ) );
					}
					print_report( &json!( { "current": profile.name, "profiles": rows } ) )
				},
				Err( error ) => Err( error ),
			},
			crate::profiles::ProfileAction::Use { .. } => match profile.activate() { Ok( () ) => print_report( &info ), Err( error ) => Err( error ) },
			_ => print_report( &info ),
		};
	}
	// 只在无参数双击或直接启动时显示入口。脚本、管道和显式子命令保持原来的行为。
	let command = if cli.portable && std::env::args_os().len() == 1 && std::io::stdin().is_terminal() {
		loop {
			eprintln!( "\n  ✦  AetherIsle   ·   个人智能体\n\n  1   CLI     终端对话（回车）\n  2   WebUI   在浏览器中打开\n  Q   退出\n" );
			match crate::personal::ask( "选择入口 > " ) {
				Ok( answer ) => match answer.to_ascii_lowercase().as_str() {
					"" | "1" | "cli" => break None,
					"2" | "web" => break Some( Command::Web( WebArgs { host: "127.0.0.1".into(), port: 0, open: true, desktop_stdio: false } ) ),
					"q" => return Ok( 0 ),
					_ => continue,
				},
				Err( error ) => return Err( error ),
			}
		}
	} else { cli.command };
	let ( arguments, web ) = match command {
		Some( Command::Plugins { action } ) if cli.personal => {
			let profile = if cli.portable && !matches!( action, crate::plugins::PluginAction::Install { .. } ) {
				match aetherisle_runtime::PortableProfile::open( &home ) { Ok( profile ) => Some( profile ), Err( error ) => return Err( error ) }
			} else { None };
			let directory = match &profile { Some( profile ) => &profile.home, None => &home };
			let result = match crate::plugins::run_personal( &home, directory, &action ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			return print_report( &result );
		},
		Some( Command::Mcp { action } ) if cli.personal => {
			let profile = if cli.portable {
				match aetherisle_runtime::PortableProfile::open( &home ) { Ok( profile ) => Some( profile ), Err( error ) => return Err( error ) }
			} else { None };
			let directory = match &profile { Some( profile ) => &profile.home, None => &home };
			return match crate::plugins::run_mcp( directory, &action ) { Ok( result ) => print_report( &result ), Err( error ) => Err( error ) };
		},
		None => ( ChatArgs::default(), None ),
		Some( Command::Chat( args ) ) if cli.personal || args.attach.is_empty() => ( args, None ),
		Some( Command::Web( args ) ) if cli.personal => {
			if cli.resume.is_some() || cli.continue_session.is_some() { return Err( AgentError::InvalidInput( "请在 WebUI 内选择会话".into() ) ); }
			( ChatArgs::default(), Some( args ) )
		},
		_ => return Err( AgentError::InvalidInput( "文本模式支持 chat，个人模式还可使用 web、sessions、plugins 和 mcp".into() ) ),
	};
	// 便携档案锁覆盖整个会话，插件管理不要求预先创建任何档案。
	let portable = if cli.portable {
		match aetherisle_runtime::PortableProfile::open( &home ) { Ok( value ) => Some( value ), Err( error ) => return Err( error ) }
	} else { None };
	let layout = crate::personal::Layout::new( home, portable.as_ref() );
	let requested_model = cli.model.clone();
	let explicit_endpoint = cli.base_url.is_some();
	let local_mode = if cli.local || cli.minimal { Some( cli.local ) } else { None };
	let ( config, personal ) = if cli.personal {
		match crate::personal::Personal::open( &layout, web.is_some(), cli.workspace, cli.local, cli.minimal, cli.base_url, cli.model ).await {
			Ok( ( config, saved ) ) => ( config, Some( saved ) ), Err( error ) => return Err( error ),
		}
	} else {
		match aetherisle_runtime::minimal_config( layout.profile, cli.workspace, cli.local, cli.base_url, cli.model ).await {
			Ok( config ) => ( config, None ), Err( error ) => return Err( error ),
		}
	};
	let built = if let Some( saved ) = &personal { aetherisle_runtime::build_with_session_tools( &config, &layout.root, saved.tools.clone() ).await } else { aetherisle_runtime::build_minimal_engine( &config ).await };
	let ( engine, store ) = match built { Ok( value ) => value, Err( error ) => return Err( error ) };
	let result = match ( web, personal ) {
		( Some( args ), Some( settings ) ) => return crate::web::serve( engine, store, crate::web::Mode::Personal( settings ), &config, &args ).await.map( |()| 0 ),
		( _, settings ) => chat( engine.clone(), store, None, &config, match cli.resume { Some( id ) => Some( id ), None => cli.continue_session }, arguments, settings.map( |settings| PersonalChat {
			settings, requested_model, explicit_endpoint, local_mode,
		} ) ).await,
	};
	if let Err( error ) = engine.shutdown().await { return Err( error ); }
	result
}

struct PersonalChat {
	settings: crate::personal::Personal,
	requested_model: Option< String >,
	explicit_endpoint: bool,
	local_mode: Option< bool >,
}

impl PersonalChat {
	// ND-Astralan · 每次切换都从启动引擎派生。只有确认无绑定才能使用默认连接。
	async fn select( &self, base: &Arc< Engine >, store: &Arc< SqliteStore >, workspace: &str, id: Option< SessionId > ) -> Result< Arc< Engine >, AgentError > {
		let selection = if let Some( id ) = id {
			match store.session_model( id ).await { Ok( value ) => value, Err( error ) => return Err( error ) }
		} else { None };
		let Some( binding ) = selection else {
			if let Some( problem ) = &self.settings.problem { return Err( AgentError::InvalidInput( format!( "档案默认连接不可用：{problem}" ) ) ); }
			return Ok( base.clone() );
		};
		if matches!( &self.requested_model, Some( name ) if name != &binding.model )
			|| self.explicit_endpoint && self.settings.endpoint().trim_end_matches( '/' ) != binding.endpoint.trim_end_matches( '/' )
			|| matches!( self.local_mode, Some( local ) if local != ( binding.provider == "local" ) ) {
			return Err( AgentError::InvalidInput( "命令行连接参数与会话绑定冲突，请去掉覆盖参数后续聊".into() ) );
		}
		self.settings.engine_for_selection( base, store, workspace, Some( &binding ) )
	}
}

fn show_connection( engine: &Engine, id: SessionId ) -> Result< (), AgentError > {
	let info = match engine.runtime_info() { Ok( info ) => info, Err( error ) => return Err( error ) };
	let ( Some( model ), Some( endpoint ) ) = ( info[ "model" ].as_str(), info[ "base_url" ].as_str() ) else {
		return Err( AgentError::InvalidInput( "无法确认会话模型和地址".into() ) );
	};
	eprintln!( "AetherIsle 个人模式 · {model} · {endpoint}\n会话 {id}" );
	Ok( () )
}

async fn chat( base: Arc< Engine >, store: Arc< SqliteStore >, services: Option< Arc< aetherisle_runtime::RuntimeServices > >, config: &RuntimeConfig, mut resume: Option< String >, mut arguments: ChatArgs, mut personal: Option< PersonalChat > ) -> Result< u8, AgentError > {
	let interactions = match &services { Some( services ) => services.interactions.clone(), None => Arc::new( aetherisle_runtime::InteractionHub::default() ) };
	let mut attachments = Vec::new();
	if personal.is_none() {
		attachments = match crate::attachments::load( &arguments.attach, &base ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	}
	let mut query = match read_query( &mut arguments ).await { Ok( query ) => query, Err( error ) => return Err( error ) };
	if query.is_none() && !arguments.attach.is_empty() { query = Some( String::new() ); }
	let terminal = std::io::stdin().is_terminal();
	if !terminal && query.is_none() {
		let mut text = String::new();
		if let Err( error ) = tokio::io::stdin().read_to_string( &mut text ).await { return Err( AgentError::Io( error.to_string() ) ); }
		if !text.trim().is_empty() { query = Some( text ); }
	}
	if query.is_none() && ( arguments.oneshot || arguments.format == OutputFormat::StreamJson || !terminal ) {
		return Err( AgentError::InvalidInput( "请通过 -q、--query-file 或标准输入提供问题".into() ) );
	}
	let interactive = terminal && !arguments.oneshot && !arguments.quiet && arguments.format == OutputFormat::Text;
	let _attached = if interactive { Some( interactions.attach() ) } else { None };
	let mut input = BufReader::new( tokio::io::stdin() );
	let workspace = config.workspace.to_string_lossy().into_owned();
	if interactive && resume.is_none() && let Some( chat ) = &personal && let Some( id ) = chat.settings.session {
		resume = Some( id.to_string() );
	}
	let mut engine = base.clone();
	let mut blocked = false;
	let mut session = if let Some( chat ) = &personal {
		let existing = if resume.is_some() {
			match select_session( &store, &workspace, resume, None ).await { Ok( value ) => Some( value ), Err( error ) => return Err( error ) }
		} else { None };
		match chat.select( &base, &store, &workspace, existing.as_ref().map( |session| session.id ) ).await {
			Ok( selected ) => engine = selected,
			Err( error ) if interactive && query.is_none() && existing.is_some() && arguments.mcp_server.is_empty() => {
				eprintln!( "{error}，已暂停发送。可用 /sessions、/resume ID、/new 或 /exit" );
				blocked = true;
			},
			Err( error ) => return Err( error ),
		}
		// 新会话先校验附件，避免无效输入留下空记录。
		if !arguments.attach.is_empty() {
			attachments = match crate::attachments::load( &arguments.attach, &engine ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Some( text ) = &query && let Err( error ) = engine.validate_input( text, &attachments ) { return Err( error ); }
		}
		match existing {
			Some( session ) => session,
			None => match select_session( &store, &workspace, None, query.as_deref() ).await { Ok( value ) => value, Err( error ) => return Err( error ) },
		}
	} else {
		match select_session( &store, &workspace, resume, query.as_deref() ).await { Ok( value ) => value, Err( error ) => return Err( error ) }
	};
	for name in &arguments.mcp_server {
		let Some( chat ) = &personal else { return Err( AgentError::InvalidInput( "--mcp-server 仅供个人模式使用".into() ) ); };
		if let Err( error ) = chat.settings.tools.connect( session.id, &chat.settings.profile, name ).await { return Err( error ); }
	}
	if interactive {
		if let Some( chat ) = &mut personal {
			if !blocked {
				if let Err( error ) = show_connection( &engine, session.id ) { return Err( error ); }
				if let Err( error ) = chat.settings.remember( session.id ) { return Err( error ); }
				eprintln!( "档案 {} · 数据目录 {}\n/history 查看记录  /new 新会话  /sessions 列表  /resume ID 续聊  /exit 退出", config.profile_name, config.home.display() );
			}
		} else if services.is_none() {
			eprintln!( "AetherIsle 最小模式 · {} · 会话 {}\n/new 新会话  /sessions 会话列表  /resume ID 续聊  /exit 退出", config.model, session.id );
		} else { eprintln!( "AetherIsle · {}\n会话 {}\n/exit 退出  /new 新会话  /sessions 会话列表  /config 设置；Ctrl+C 停止当前回答", config.model, session.id ); }
		if let Some( services ) = &services && config.connection_info()[ "authentication" ][ "needs_setup" ] == true {
			eprintln!( "尚未找到可用的本地认证配置，进入设置向导。取消后也可输入 /config setup 重新打开。" );
			let cancel = CancellationToken::new();
			match crate::interaction::drive( Box::pin( crate::configuration::slash( "setup", &engine, &services.models, session.id, &cancel ) ), &interactions, session.id, &mut input, &cancel ).await { Ok( value ) => { if let Err( error ) = print_report( &value ) { eprintln!( "{error}" ); } }, Err( error ) => { eprintln!( "{error}" ); query = None; } }
		}
	}
	if let Some( query ) = query {
		let code = match run_query( &engine, &interactions, &mut input, session.id, &query, &attachments, None, &config.model, arguments.format, interactive ).await { Ok( code ) => code, Err( error ) => return Err( error ) };
		if !interactive { return Ok( code ); }
	}
	loop {
		eprint!( "\n你 > " );
		if let Err( error ) = std::io::stderr().flush() { return Err( AgentError::Io( error.to_string() ) ); }
		let mut line = String::new();
		let read = tokio::select! {
			line = input.read_line( &mut line ) => line,
			signal = tokio::signal::ctrl_c() => {
				if let Err( error ) = signal { eprintln!( "停止信号监听失败：{error}" ); }
				break;
			},
		};
		match read { Ok( 0 ) => break, Ok( _ ) => {}, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) }
		if line.trim().is_empty() { continue; }
		if blocked && !( line.starts_with( '/' ) && matches!( line.split_whitespace().next(), Some( "/new" | "/resume" | "/sessions" | "/exit" | "/quit" ) ) ) {
			eprintln!( "发送已暂停，请用 /new 或 /resume ID 切换会话" );
			continue;
		}
		if services.is_some() && let Some( initial ) = crate::composer::initial( &line ) {
			match crate::composer::edit( &config.home, &config.workspace, initial ).await { Ok( Some( text ) ) => { if let Err( error ) = run_query( &engine, &interactions, &mut input, session.id, &text, &[], None, &config.model, arguments.format, true ).await { eprintln!( "{error}" ); } }, Ok( None ) => {}, Err( error ) => eprintln!( "{error}" ) } continue;
		}
		if matches!( line.trim(), "/clear" | "/redraw" ) {
			if let Err( error ) = crossterm::execute!( std::io::stdout(), crossterm::terminal::Clear( crossterm::terminal::ClearType::All ), crossterm::cursor::MoveTo( 0, 0 ) ) { eprintln!( "{error}" ); }
			if line.trim() == "/redraw" { continue; }
		}
		if line.starts_with( '/' ) {
			let cancel = CancellationToken::new();
			let id = session.id;
			let result = {
				crate::interaction::drive( Box::pin( crate::commands::run( &line, &engine, &store, match &services { Some( value ) => Some( value.models.as_ref() ), None => None }, config, &mut session, &cancel ) ), &interactions, id, &mut input, &cancel ).await
			};
			if let Some( chat ) = &mut personal && session.id != id {
				match chat.select( &base, &store, &workspace, Some( session.id ) ).await {
					Ok( selected ) => { engine = selected; blocked = false; },
					Err( error ) => {
						engine = base.clone();
						blocked = true;
						eprintln!( "会话 {}：{error}，已暂停发送。可用 /sessions、/resume ID、/new 或 /exit", session.id );
						continue;
					},
				}
				if let Err( error ) = show_connection( &engine, session.id ) { return Err( error ); }
				if let Err( error ) = chat.settings.remember( session.id ) { return Err( error ); }
			}
			match result {
				Ok( crate::commands::Outcome::Exit ) => break,
				Ok( crate::commands::Outcome::Display( value ) ) => { if let Err( error ) = print_report( &value ) { eprintln!( "{error}" ); } },
				Ok( crate::commands::Outcome::Retry { text, attachments } ) => { if let Err( error ) = run_query( &engine, &interactions, &mut input, session.id, &text, &attachments, None, &config.model, arguments.format, true ).await { eprintln!( "{error}" ); } },
				Ok( crate::commands::Outcome::Queued( id ) ) => { if let Err( error ) = run_query( &engine, &interactions, &mut input, session.id, "", &[], Some( &id ), &config.model, arguments.format, true ).await { eprintln!( "{error}" ); } },
				Err( error ) => eprintln!( "{error}" ),
			}
		} else if let Err( error ) = run_query( &engine, &interactions, &mut input, session.id, line.trim_end_matches( [ '\r', '\n' ] ), &[], None, &config.model, arguments.format, true ).await { eprintln!( "{error}" ); }
	}
	eprintln!( "session_id: {}", session.id );
	Ok( 0 )
}

fn timestamp_ms() -> u128 {
	match SystemTime::now().duration_since( UNIX_EPOCH ) { Ok( duration ) => duration.as_millis(), Err( _ ) => 0 }
}

fn emit_json( mut value: Value ) -> Result< (), AgentError > {
	if let Value::Object( object ) = &mut value { object.insert( "timestamp".into(), json!( timestamp_ms() ) ); }
	let encoded = match serde_json::to_string( &value ) { Ok( encoded ) => encoded, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	let mut output = std::io::stdout().lock();
	if let Err( error ) = writeln!( output, "{encoded}" ) { return Err( AgentError::Io( error.to_string() ) ); }
	match output.flush() { Ok( () ) => Ok( () ), Err( error ) => Err( AgentError::Io( error.to_string() ) ) }
}

fn display_event( event: AgentEvent, format: OutputFormat, stream_text: bool ) -> Result< (), AgentError > {
	if format == OutputFormat::StreamJson {
		let value = match event {
			AgentEvent::InputApplied { message } => json!( { "type": "input_applied", "message": message } ),
			AgentEvent::TextDelta { text } => json!( { "type": "text", "text": text } ),
			AgentEvent::ToolStarted { call } => json!( { "type": "tool_use", "name": call.name, "tool_call_id": call.id, "input": call.arguments } ),
			AgentEvent::ToolFinished { call_id, name, output } => json!( { "type": "tool_result", "name": name, "tool_call_id": call_id, "output": output.content, "is_error": output.is_error } ),
			AgentEvent::Usage { usage } => json!( { "type": "usage", "usage": usage } ),
			_ => return Ok( () ),
		};
		return emit_json( value );
	}
	if stream_text {
		match event {
			AgentEvent::InputApplied { message } => eprintln!( "\n[已采用追加要求] {}", message.text() ),
			AgentEvent::TextDelta { text } => {
				let mut output = std::io::stdout().lock();
				if let Err( error ) = write!( output, "{text}" ) { return Err( AgentError::Io( error.to_string() ) ); }
				if let Err( error ) = output.flush() { return Err( AgentError::Io( error.to_string() ) ); }
			},
			AgentEvent::ToolStarted { call } => eprintln!( "\n[工具] {}", call.name ),
			AgentEvent::ToolFinished { name, output, .. } if output.is_error => { eprintln!( "[工具失败] {name}: {}", output.content ); },
			_ => {},
		}
	}
	Ok( () )
}

#[ allow( clippy::too_many_arguments ) ]
async fn run_query( engine: &Engine, interactions: &aetherisle_runtime::InteractionHub, input: &mut BufReader< tokio::io::Stdin >, session: SessionId, query: &str, attachments: &[ InputAttachment ], queue_id: Option< &str >, model: &str, format: OutputFormat, stream_text: bool ) -> Result< u8, AgentError > {
	let started = Instant::now();
	let info = match engine.runtime_info() { Ok( value ) => value, Err( error ) => return Err( error ) };
	let model = match info[ "model" ].as_str() { Some( value ) => value, None => model };
	if format == OutputFormat::StreamJson && let Err( error ) = emit_json( json!( { "type": "system", "subtype": "init", "model": model, "session_id": session } ) ) { return Err( error ); }
	let cancel = CancellationToken::new();
	let ( events, mut incoming ) = mpsc::channel( 64 );
	let turn = async { match queue_id { Some( id ) => engine.run_queued_turn( session, id, events, cancel.clone() ).await, None => engine.run_rich_turn( session, query, attachments, events, cancel.clone() ).await } };
	tokio::pin!( turn );
	let mut usage: Option< ModelUsage > = None;
	let mut output_error = None;
	let mut received_end = false;
	let mut interrupt_seen = false;
	let mut interaction_tick = tokio::time::interval( std::time::Duration::from_millis( 200 ) );
	let outcome: Result< TurnOutcome, AgentError > = loop {
		tokio::select! {
			result = &mut turn => break result,
			_ = interaction_tick.tick(), if std::io::stdin().is_terminal() && format == OutputFormat::Text => {
				match interactions.pending( Some( session ) ) {
					Ok( requests ) => for request in requests { match tokio::time::timeout( std::time::Duration::from_secs( request.timeout_seconds ), crate::interaction::answer( interactions, &request, input, &cancel ) ).await { Ok( Ok( () ) ) => {}, Ok( Err( error ) ) => { eprintln!( "{error}" ); cancel.cancel(); }, Err( _ ) => { eprintln!( "等待输入超时，正在停止本回合" ); cancel.cancel(); } } },
					Err( error ) => { eprintln!( "{error}" ); cancel.cancel(); },
				}
			},
			event = incoming.recv(), if !received_end => {
				match event {
					Some( event ) => {
						accumulate_usage( &mut usage, &event );
						if output_error.is_none() && let Err( error ) = display_event( event, format, stream_text ) { output_error = Some( error ); cancel.cancel(); }
					},
					None => received_end = true,
				}
			},
			signal = tokio::signal::ctrl_c(), if !interrupt_seen => {
				interrupt_seen = true;
				cancel.cancel();
				if let Err( error ) = signal { eprintln!( "停止信号监听失败：{error}" ); }
			},
		}
	};
	while let Ok( event ) = incoming.try_recv() {
		accumulate_usage( &mut usage, &event );
		if output_error.is_none() && let Err( error ) = display_event( event, format, stream_text ) { output_error = Some( error ); }
	}
	if let Some( error ) = output_error { return Err( error ); }
	let ( code, text, error ) = match outcome {
		Ok( outcome ) => ( 0, outcome.text, None ),
		Err( AgentError::Cancelled ) => ( 130, String::new(), Some( "操作已取消".to_owned() ) ),
		Err( error ) => ( 1, String::new(), Some( error.to_string() ) ),
	};
	if format == OutputFormat::StreamJson {
		let mut result = json!( { "type": "result", "session_id": session, "exit_code": code, "text": text, "usage_available": usage.is_some(), "tokens": usage, "usage_scope": "本回合返回 usage 的正式回答请求，不含摘要和未回报用量的失败请求", "duration_ms": started.elapsed().as_millis() } );
		if let Some( error ) = error { result[ "error" ] = json!( error ); }
		if let Err( error ) = emit_json( result ) { return Err( error ); }
	} else {
		if stream_text { println!(); } else if !text.is_empty() { println!( "{text}" ); }
		if let Some( error ) = error { eprintln!( "{error}" ); }
	}
	eprintln!( "session_id: {session}" );
	Ok( code )
}

fn accumulate_usage( total: &mut Option< ModelUsage >, event: &AgentEvent ) {
	if let AgentEvent::Usage { usage } = event { *total = Some( match total.as_ref() { Some( previous ) => aetherisle_store::sum_usage( previous, usage ), None => usage.clone() } ); }
}

#[ cfg( test ) ]
mod tests {
	use super::*;

	#[ test ]
	fn root_compatibility_options_preserve_literal_input_and_reject_ambiguous_modes() -> Result< (), String > {
		let cli = match Cli::try_parse_from( [ "AetherIsle", "-q", "中文 $(literal)", "--oneshot", "--format", "stream-json", "--provider", "deepseek", "--reasoning", "high", "--skills", "a,b", "--toolsets", "files,web" ] ) { Ok( value ) => match value.normalize() { Ok( value ) => value, Err( error ) => return Err( error.to_string() ) }, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( cli.provider.as_deref(), Some( "deepseek" ) ); assert_eq!( cli.skills, vec![ "a", "b" ] ); assert!( matches!( cli.command, Some( Command::Chat( ChatArgs { query: Some( text ), oneshot: true, format: OutputFormat::StreamJson, .. } ) ) if text == "中文 $(literal)" ) );
		for args in [ vec![ "AetherIsle", "-q", "x", "chat" ], vec![ "AetherIsle", "--list-tools", "--tui" ], vec![ "AetherIsle", "--worktree", "sessions" ] ] { match Cli::try_parse_from( args ) { Ok( value ) => assert!( value.normalize().is_err() ), Err( error ) => return Err( error.to_string() ) } }
		assert!( Cli::try_parse_from( [ "AetherIsle", "--skills", "a", "--ignore-rules" ] ).is_err() ); Ok( () )
	}

	#[ test ]
	fn parses_query_resume_and_global_overrides_without_rewriting_input() -> Result< (), String > {
		let literal = "中文 'quotes' $(value) \u{60}value\u{60}\nsecond line";
		let parsed = match Cli::try_parse_from( [ "AetherIsle", "--home", "data", "chat", "-q", literal, "--oneshot", "--resume", "latest", "--max-turns", "7", "--format", "stream-json" ] ) {
			Ok( parsed ) => parsed,
			Err( error ) => return Err( error.to_string() ),
		};
		assert_eq!( parsed.resume.as_deref(), Some( "latest" ) );
		assert_eq!( parsed.max_turns, Some( 7 ) );
		match parsed.command {
			Some( Command::Chat( chat ) ) => { assert_eq!( chat.query.as_deref(), Some( literal ) ); assert!( chat.oneshot ); assert!( chat.format == OutputFormat::StreamJson ); },
			_ => return Err( "没有解析为 chat 命令".into() ),
		}
		assert!( Cli::try_parse_from( [ "AetherIsle", "chat", "-q", "x", "--query-file", "query.txt" ] ).is_err() );
		Ok( () )
	}

	#[ test ]
	fn parses_root_oneshot_and_bare_continue() -> Result< (), String > {
		let oneshot = match Cli::try_parse_from( [ "AetherIsle", "-z", "test", "-c" ] ) { Ok( cli ) => cli, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( oneshot.oneshot.as_deref(), Some( "test" ) );
		assert_eq!( oneshot.continue_session.as_deref(), Some( "latest" ) );
		Ok( () )
	}
}


#[ derive( clap::Subcommand ) ]
enum ScriptAction {
	#[ command( about = "查看当前资料目录下的脚本和事件绑定，不执行脚本" ) ]
	List,
	#[ command( about = "按目录名运行一个已启用脚本" ) ]
	Run { name: String, #[ arg( long, default_value = "{}" ) ] data: String },
	#[ command( about = "按目录名顺序触发订阅了此事件的脚本，遇错停止" ) ]
	Trigger { event: String, #[ arg( long, default_value = "{}" ) ] data: String },
}
