//! ::  Project Path  ->  HermesAgent :: crates/app/src/cli.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:50:00 Sun

use std::{ io::{ IsTerminal, Write }, path::PathBuf, sync::Arc, time::{ Instant, SystemTime, UNIX_EPOCH } };

use clap::{ Args, Parser, Subcommand, ValueEnum };
use hermes_core::{ AgentError, AgentEvent, Engine, InputAttachment, ModelUsage, Session, SessionId, SessionStore, TurnOutcome };
use hermes_runtime::{ RuntimeConfig, build_engine_with_services, import_legacy_config };
use hermes_store::SqliteStore;
use serde_json::{ Value, json };
use tokio::{ io::{ AsyncBufReadExt, AsyncReadExt, BufReader }, sync::mpsc };
use tokio_util::sync::CancellationToken;

#[ derive( Parser ) ]
#[ command( name = "hermes", version, about = "HermesAgent Rust：命令行与本地 WebUI" ) ]
struct Cli {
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
	Backup { #[ command( subcommand ) ] action: crate::backups::BackupAction },
	Worktree { #[ command( subcommand ) ] action: Option< crate::git_workspace::Action > },
	Snapshot { #[ command( subcommand ) ] action: crate::snapshots::SnapshotAction },
	Profile { #[ command( subcommand ) ] action: crate::profiles::ProfileAction },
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
	Sessions,
	Session { #[ command( subcommand ) ] action: crate::administration::SessionAction },
	Resources { #[ command( subcommand ) ] action: ResourceAction },
	#[ command( about = "只读导入旧 AiWS 插件数据，原始资料保存在归档中" ) ]
	ImportAiws { #[ arg( long ) ] source_home: PathBuf, #[ arg( long ) ] dry_run: bool },
	AiwsArchive { #[ arg( long ) ] source: Option< String >, #[ arg( long ) ] area: Option< String >, #[ arg( long, default_value_t = 0 ) ] offset: usize, #[ arg( long, default_value_t = 20 ) ] limit: usize },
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
	#[ arg( long, alias = "image", value_name = "PATH", help = "附加图片、音频或 PDF，可多次指定；模型须支持对应格式" ) ]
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
struct WebArgs {
	#[ arg( long, default_value = "127.0.0.1" ) ]
	host: String,
	#[ arg( long, default_value_t = 8080 ) ]
	port: u16,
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
			self.command = Some( Command::Chat( ChatArgs { query: text, query_file: self.root_query_file.take(), attach: std::mem::take( &mut self.root_attach ), oneshot, quiet: self.root_quiet, format: match self.root_format { Some( value ) => value, None => OutputFormat::Text } } ) );
		} else if self.list_tools { self.command = Some( Command::Tools ); } else if self.list_toolsets { self.command = Some( Command::Toolsets ); } else if self.tui { self.command = Some( Command::Tui ); }
		if self.isolated_worktree && !matches!( self.command, None | Some( Command::Chat( _ ) | Command::Tui ) ) { return Err( AgentError::InvalidInput( "--worktree 仅用于启动 CLI/TUI；管理工作树使用 worktree 子命令".into() ) ); }
		if self.skills.len() > 32 || self.skills.iter().any( |name| name.is_empty() || name.len() > 512 ) { return Err( AgentError::InvalidInput( "skills 最多32项，名称须为1..512字节".into() ) ); } Ok( self )
	}
}

pub async fn run() -> Result< u8, AgentError > {
	let cli = match Cli::parse().normalize() { Ok( value ) => value, Err( error ) => return Err( error ) };
	match &cli.command {
		Some( Command::Backup { action: crate::backups::BackupAction::Inspect { source } } ) => { let report = match hermes_runtime::inspect_profile_backup( source ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		Some( Command::Backup { action: crate::backups::BackupAction::Restore { source, output } } ) => { let report = match hermes_runtime::restore_profile_backup( source, output ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		Some( Command::Snapshot { action: crate::snapshots::SnapshotAction::Inspect { source } } ) => { let report = match SqliteStore::inspect_snapshot( source ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		Some( Command::Snapshot { action: crate::snapshots::SnapshotAction::Restore { source, output } } ) => { let report = match SqliteStore::restore_snapshot( source, output ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); },
		_ => {},
	}
	if let Some( Command::ConvertNeucodec { source, output } ) = &cli.command { if let Err( error ) = hermes_runtime::convert_neucodec( source, output ) { return Err( error ); } return print_report( &json!( { "output": output, "converted": true, "runtime": "rust" } ) ); }
	if let Some( Command::ImportConfig( arguments ) ) = &cli.command {
		let report = match import_legacy_config( &arguments.source, &arguments.output, arguments.write ) { Ok( report ) => report, Err( error ) => return Err( error ) };
		return print_report( &report );
	}
	let root = match RuntimeConfig::home_path( cli.home ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let profiles = match hermes_runtime::ProfileService::open( root ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if let Some( Command::Profile { action } ) = &cli.command { let result = match crate::profiles::run( &profiles, action ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &result ); }
	let requested = match cli.profile { Some( value ) => Some( value ), None => match std::env::var( "HERMES_PROFILE" ) { Ok( value ) if !value.is_empty() => Some( value ), _ => None } };
	let selection = match profiles.select( requested.as_deref() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let launch = hermes_runtime::LaunchOptions { provider: cli.provider, ignore_user_config: cli.ignore_user_config, ignore_rules: cli.ignore_rules, skills: cli.skills, toolsets: cli.toolsets };
	let mut config = match RuntimeConfig::load_for_run( Some( selection.home.clone() ), cli.workspace.or_else( || selection.workspace.clone() ), cli.model, cli.base_url, launch ) {
		Ok( config ) => config,
		Err( error ) => return Err( error ),
	};
	config.profile_root = selection.root.clone(); config.profile_name = selection.name.clone();
	if let Some( Command::Backup { action: crate::backups::BackupAction::Create { output, include_credentials } } ) = &cli.command { let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let report = match hermes_runtime::create_profile_backup( &config.home, &store, output, *include_credentials ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &report ); }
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
		Some( Command::Config { action } ) if !matches!( action, crate::configuration::ConfigAction::Setup | crate::configuration::ConfigAction::Key { .. } ) => { let value = match crate::configuration::config( &config, action ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &value ); },
		Some( Command::Account { action } ) => { let value = match crate::configuration::account( &config, action ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &value ); },
		Some( Command::Models { refresh } ) => { let value = match hermes_runtime::SettingsService::new( config.home.clone() ).models( *refresh ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &value ); },
		Some( Command::Context ) => { let value = match hermes_runtime::context_sources( &config.home, &config.workspace ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return print_report( &value ); },
		Some( Command::ImportAiws { source_home, dry_run } ) => {
			let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( store ) => store, Err( error ) => return Err( error ) };
			let report = match store.import_aiws( source_home, *dry_run ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
			return print_report( &report );
		},
		Some( Command::AiwsArchive { source, area, offset, limit } ) => {
			let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( store ) => store, Err( error ) => return Err( error ) };
			let report = match store.aiws_import_archive( source.clone(), area.clone(), *offset, *limit ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
			return print_report( &report );
		},
		Some( Command::Resources { action } ) => {
			let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) { Ok( store ) => Arc::new( store ), Err( error ) => return Err( error ) };
			let models = match hermes_runtime::LocalModels::new( store, config.local_models.clone(), config.workspace.clone() ).await { Ok( models ) => models, Err( error ) => return Err( error ) };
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
				let argument = match action { crate::configuration::ConfigAction::Setup => "setup", crate::configuration::ConfigAction::Key { clear: true } => "key clear", crate::configuration::ConfigAction::Key { clear: false } => "key", _ => "show" };
				let _attached = services.interactions.attach(); let session = SessionId::new(); let cancel = CancellationToken::new(); let mut input = BufReader::new( tokio::io::stdin() );
				match crate::interaction::drive( Box::pin( crate::configuration::slash( argument, &engine, &services.models, session, &cancel ) ), &services.interactions, session, &mut input, &cancel ).await { Ok( value ) => print_report( &value ), Err( error ) => Err( error ) }
			}
		},
		Some( Command::Account { .. } | Command::Models { .. } | Command::Context | Command::ConvertNeucodec { .. } | Command::Profile { .. } | Command::Snapshot { .. } | Command::Backup { .. } | Command::Worktree { .. } ) => Err( AgentError::InvalidInput( "设置命令路由异常".into() ) ),
		Some( Command::Tools ) => print_report( &engine.tool_specifications() ),
		Some( Command::Toolsets ) => print_report( &hermes_runtime::toolsets( &engine.tool_specifications() ) ),
		Some( Command::ImportHistory( _ ) | Command::ImportConfig( _ ) | Command::HistoryArchive { .. } | Command::Session { .. } | Command::Resources { .. } | Command::ImportAiws { .. } | Command::AiwsArchive { .. } ) => Err( AgentError::InvalidInput( "管理命令路由异常".into() ) ),
		Some( Command::Sessions ) => { print_sessions( &store ).await },
		Some( Command::Web( arguments ) ) => {
			match crate::web::serve( engine, store, services.clone(), &config, &arguments.host, arguments.port ).await {
				Ok( () ) => Ok( 0 ),
				Err( error ) => Err( error ),
			}
		},
		Some( Command::Chat( arguments ) ) => chat( engine, store, services.clone(), &config, resume, arguments ).await,
		Some( Command::Tui ) => {
			match select_session( &store, &config.workspace.to_string_lossy(), resume, None ).await { Ok( session ) => crate::tui::run( engine, store, services.clone(), &config, session ).await, Err( error ) => Err( error ) }
		},
		None => {
			let oneshot = cli.oneshot.is_some();
			chat( engine, store, services.clone(), &config, resume, ChatArgs { query: cli.oneshot, oneshot, ..ChatArgs::default() } ).await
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

async fn chat( engine: Arc< Engine >, store: Arc< SqliteStore >, services: Arc< hermes_runtime::RuntimeServices >, config: &RuntimeConfig, resume: Option< String >, mut arguments: ChatArgs ) -> Result< u8, AgentError > {
	let interactions = services.interactions.clone();
	let attachments = match crate::attachments::load( &arguments.attach ).await { Ok( attachments ) => attachments, Err( error ) => return Err( error ) };
	let mut query = match read_query( &mut arguments ).await { Ok( query ) => query, Err( error ) => return Err( error ) };
	if query.is_none() && !attachments.is_empty() { query = Some( String::new() ); }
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
	let mut session = match select_session( &store, &workspace, resume, query.as_deref() ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	if interactive {
		eprintln!( "HermesAgent · {}\n会话 {}\n/exit 退出  /new 新会话  /sessions 会话列表  /config 设置；Ctrl+C 停止当前回答", config.model, session.id );
		if config.connection_info()[ "authentication" ][ "needs_setup" ] == true {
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
		if let Some( initial ) = crate::composer::initial( &line ) {
			match crate::composer::edit( &config.home, &config.workspace, initial ).await { Ok( Some( text ) ) => { if let Err( error ) = run_query( &engine, &interactions, &mut input, session.id, &text, &[], None, &config.model, arguments.format, true ).await { eprintln!( "{error}" ); } }, Ok( None ) => {}, Err( error ) => eprintln!( "{error}" ) } continue;
		}
		if matches!( line.trim(), "/clear" | "/redraw" ) {
			if let Err( error ) = crossterm::execute!( std::io::stdout(), crossterm::terminal::Clear( crossterm::terminal::ClearType::All ), crossterm::cursor::MoveTo( 0, 0 ) ) { eprintln!( "{error}" ); }
			if line.trim() == "/redraw" { continue; }
		}
		if line.starts_with( '/' ) {
			let cancel = CancellationToken::new();
			let result = {
				let id = session.id;
				crate::interaction::drive( Box::pin( crate::commands::run( &line, &engine, &store, &services.models, config, &mut session, &cancel ) ), &interactions, id, &mut input, &cancel ).await
			};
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
async fn run_query( engine: &Engine, interactions: &hermes_runtime::InteractionHub, input: &mut BufReader< tokio::io::Stdin >, session: SessionId, query: &str, attachments: &[ InputAttachment ], queue_id: Option< &str >, model: &str, format: OutputFormat, stream_text: bool ) -> Result< u8, AgentError > {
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
	if let AgentEvent::Usage { usage } = event { *total = Some( match total.as_ref() { Some( previous ) => hermes_store::sum_usage( previous, usage ), None => usage.clone() } ); }
}

#[ cfg( test ) ]
mod tests {
	use super::*;

	#[ test ]
	fn root_compatibility_options_preserve_literal_input_and_reject_ambiguous_modes() -> Result< (), String > {
		let cli = match Cli::try_parse_from( [ "hermes", "-q", "中文 $(literal)", "--oneshot", "--format", "stream-json", "--provider", "deepseek", "--reasoning", "high", "--skills", "a,b", "--toolsets", "files,web" ] ) { Ok( value ) => match value.normalize() { Ok( value ) => value, Err( error ) => return Err( error.to_string() ) }, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( cli.provider.as_deref(), Some( "deepseek" ) ); assert_eq!( cli.skills, vec![ "a", "b" ] ); assert!( matches!( cli.command, Some( Command::Chat( ChatArgs { query: Some( text ), oneshot: true, format: OutputFormat::StreamJson, .. } ) ) if text == "中文 $(literal)" ) );
		for args in [ vec![ "hermes", "-q", "x", "chat" ], vec![ "hermes", "--list-tools", "--tui" ], vec![ "hermes", "--worktree", "sessions" ] ] { match Cli::try_parse_from( args ) { Ok( value ) => assert!( value.normalize().is_err() ), Err( error ) => return Err( error.to_string() ) } }
		assert!( Cli::try_parse_from( [ "hermes", "--skills", "a", "--ignore-rules" ] ).is_err() ); Ok( () )
	}

	#[ test ]
	fn parses_query_resume_and_global_overrides_without_rewriting_input() -> Result< (), String > {
		let literal = "中文 'quotes' $(value) \u{60}value\u{60}\nsecond line";
		let parsed = match Cli::try_parse_from( [ "hermes", "--home", "data", "chat", "-q", literal, "--oneshot", "--resume", "latest", "--max-turns", "7", "--format", "stream-json" ] ) {
			Ok( parsed ) => parsed,
			Err( error ) => return Err( error.to_string() ),
		};
		assert_eq!( parsed.resume.as_deref(), Some( "latest" ) );
		assert_eq!( parsed.max_turns, Some( 7 ) );
		match parsed.command {
			Some( Command::Chat( chat ) ) => { assert_eq!( chat.query.as_deref(), Some( literal ) ); assert!( chat.oneshot ); assert!( chat.format == OutputFormat::StreamJson ); },
			_ => return Err( "没有解析为 chat 命令".into() ),
		}
		assert!( Cli::try_parse_from( [ "hermes", "chat", "-q", "x", "--query-file", "query.txt" ] ).is_err() );
		Ok( () )
	}

	#[ test ]
	fn parses_root_oneshot_and_bare_continue() -> Result< (), String > {
		let oneshot = match Cli::try_parse_from( [ "hermes", "-z", "test", "-c" ] ) { Ok( cli ) => cli, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( oneshot.oneshot.as_deref(), Some( "test" ) );
		assert_eq!( oneshot.continue_session.as_deref(), Some( "latest" ) );
		Ok( () )
	}
}

