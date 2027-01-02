//! ::  Project Path  ->  AetherIsle :: crates/app/src/web.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:50:00 Sun

use std::{ collections::HashMap, convert::Infallible, net::{ IpAddr, Ipv4Addr, SocketAddr }, pin::Pin, sync::Arc, task::{ Context, Poll }, time::Duration };

use axum::{
	extract::{ DefaultBodyLimit, Path, Query, Request, State },
	http::{ HeaderMap, HeaderValue, StatusCode, header },
	middleware::{ self, Next },
	response::{ Html, IntoResponse, Response, Sse, sse::{ Event, KeepAlive } },
	routing::{ get, post },
	Json, Router,
};
use futures_util::Stream;
use aetherisle_core::{ AgentError, AgentEvent, Engine, InputAttachment, SessionId, SessionStore };
use aetherisle_runtime::RuntimeConfig;
use aetherisle_store::SqliteStore;
use serde::Deserialize;
use serde_json::json;
use tokio::{ net::TcpListener, sync::{ Mutex, mpsc } };
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::{ sync::CancellationToken, task::TaskTracker };
use uuid::Uuid;

mod icons;
mod personal_models;
mod session_models;
use session_models::RequestModel;
mod portable;
mod integrations;
mod general;
mod task_link;
mod workspaces;
mod drafts;

const INDEX: &str = include_str!( concat!( env!( "OUT_DIR" ), "/index.html" ) );
const CSS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/app.css" ) );
const JAVASCRIPT: &str = include_str!( concat!( env!( "OUT_DIR" ), "/app.js" ) );
const COMPOSER_ACTIONS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/composer-actions.js" ) );
const WORKSPACES_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/workspaces.js" ) );
const TASK_PANELS_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/task-panels.js" ) );
const TASK_PANELS_CSS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/task-panels.css" ) );
const SIDEBAR_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/sidebar.js" ) );
const SIDEBAR_CSS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/sidebar.css" ) );
const SETTINGS_CSS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/settings.css" ) );
const ATTACHMENTS_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/attachments.js" ) );
const DRAFTS_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/drafts.js" ) );
const MODEL_PICKER: &str = include_str!( concat!( env!( "OUT_DIR" ), "/model-picker.js" ) );
const PROFILE_IMPORT_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/profile-import.js" ) );
const MANAGEMENT_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/management.js" ) );
const GENERAL_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/general.js" ) );
const PROFILE_PROMPTS_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/profile-prompts.js" ) );
const PERSONAL_UI: &str = include_str!( concat!( env!( "OUT_DIR" ), "/personal-ui.js" ) );
const WORKBENCH_JS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/workbench.js" ) );
const WORKBENCH_CSS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/workbench.css" ) );
const MARKDOWN: &str = include_str!( concat!( env!( "OUT_DIR" ), "/markdown.js" ) );
const MARKDOWN_IT: &str = include_str!( concat!( env!( "OUT_DIR" ), "/markdown-it.js" ) );
const MARKDOWN_IT_LICENSE: &str = include_str!( concat!( env!( "OUT_DIR" ), "/markdown-it.LICENSE" ) );

struct ActiveTurn {
	identity: Uuid,
	cancel: CancellationToken,
}

// 个人版只构造对话所需的状态，CLI 和网页传入同一套装配完成的引擎。
pub enum Mode {
	Full( Arc< aetherisle_runtime::RuntimeServices > ),
	Personal( crate::personal::Personal ),
}

struct ChatState {
	desktop: bool,
	engine: Arc< Engine >,
	store: Arc< SqliteStore >,
	model: String,
	workspace: String,
	active: Mutex< HashMap< SessionId, ActiveTurn > >,
	shutdown: CancellationToken,
	tasks: TaskTracker,
	personal: Option< Mutex< crate::personal::Personal > >,
	profile_name: String,
}

struct WebState {
	chat: Arc< ChatState >,
	interactions: Arc< aetherisle_runtime::InteractionHub >,
	home: std::path::PathBuf,
	profile_root: std::path::PathBuf,
	accounts: aetherisle_runtime::AccountService,
	models: Option< Arc< aetherisle_runtime::ModelSettings > >,
}

impl std::ops::Deref for WebState {
	type Target = ChatState;
	fn deref( &self ) -> &ChatState { &self.chat }
}

#[ derive( Clone ) ]
struct RequestPolicy { authorities: Vec< String > }

struct ApiError( AgentError );

impl IntoResponse for ApiError {
	fn into_response( self ) -> Response {
		let status = match self.0 {
			AgentError::InvalidInput( _ ) => StatusCode::BAD_REQUEST,
			AgentError::NotFound( _ ) => StatusCode::NOT_FOUND,
			AgentError::Busy( _ ) => StatusCode::CONFLICT,
			AgentError::LimitExceeded( _ ) | AgentError::ContextWindowExceeded => StatusCode::PAYLOAD_TOO_LARGE,
			AgentError::Cancelled => StatusCode::CONFLICT,
			AgentError::Provider( _ ) => StatusCode::BAD_GATEWAY,
			_ => StatusCode::INTERNAL_SERVER_ERROR,
		};
		( status, Json( json!( { "error": self.0.to_string() } ) ) ).into_response()
	}
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct CreateSession {
	title: Option< String >,
	draft: Option< Uuid >,
	#[ serde( default ) ]
	pin: bool,
	revision: Option< Uuid >,
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct TurnRequest { text: String, draft: Option< Uuid >, #[ serde( default ) ] revision: Option< Uuid >, #[ serde( default ) ] attachments: Vec< InputAttachment > }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct RenameRequest { title: String }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct ArchiveRequest { archived: bool }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct ForkRequest { title: String, through: Option< usize > }

// 只打开监听成功后拿到的地址，不向系统命令传递用户输入。
fn open_browser( address: SocketAddr ) {
	let executable = if cfg!( windows ) { "explorer.exe" } else if cfg!( target_os = "macos" ) { "open" } else { "xdg-open" };
	if let Err( error ) = std::process::Command::new( executable ).arg( format!( "http://{address}/" ) ).spawn() {
		eprintln!( "自动打开失败（{error}），请手动打开上面的网址。" );
	}
}

pub async fn serve( engine: Arc< Engine >, store: Arc< SqliteStore >, mode: Mode, config: &RuntimeConfig, args: &crate::cli::WebArgs ) -> Result< (), AgentError > {
	let host = args.host.as_str();
	let port = args.port;
	if args.desktop_stdio && ( !matches!( &mode, Mode::Personal( _ ) ) || host != "127.0.0.1" || port != 0 ) {
		return Err( AgentError::InvalidInput( "桌面入口只使用个人模式的本机动态端口".into() ) );
	}
	let ip: IpAddr = if host == "localhost" {
		IpAddr::V4( Ipv4Addr::LOCALHOST )
	} else {
		match host.parse() { Ok( ip ) => ip, Err( _ ) => return Err( AgentError::InvalidInput( "WebUI 只接受本机回环 IP 或 localhost".into() ) ) }
	};
	if !ip.is_loopback() { return Err( AgentError::InvalidInput( "WebUI 仅允许绑定本机回环地址，例如 127.0.0.1 或 ::1".into() ) ); }
	let listener = match TcpListener::bind( SocketAddr::new( ip, port ) ).await {
		Ok( listener ) => listener,
		Err( error ) => return Err( AgentError::Io( format!( "启动 WebUI：{error}" ) ) ),
	};
	let address = match listener.local_addr() { Ok( address ) => address, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	let shutdown = CancellationToken::new();
	let ( services, personal ) = match mode {
		Mode::Full( value ) => ( Some( value ), None ),
		Mode::Personal( settings ) => {
			if let Err( error ) = settings.save() { return Err( error ); }
			// 仅刷新用户主动开启的连接信息。端口文件异常要报告，仍可离线打开档案。
			if settings.agent_id.is_some() && address.ip() == IpAddr::V4( Ipv4Addr::LOCALHOST )
				&& let Err( error ) = task_link::refresh( &settings.root, address.port() ) {
				eprintln!( "渠道端口未同步：{error}" );
			}
			( None, Some( Mutex::new( settings ) ) )
		},
	};
	let state = Arc::new( ChatState {
		desktop: args.desktop_stdio,
		engine, store, model: config.model.clone(), workspace: config.workspace.to_string_lossy().into_owned(),
		active: Mutex::new( HashMap::new() ), shutdown: shutdown.clone(), tasks: TaskTracker::new(),
		personal, profile_name: config.profile_name.clone(),
	} );
	let policy = RequestPolicy { authorities: vec![ address.to_string().to_lowercase(), format!( "localhost:{}", address.port() ) ] };
	let _attached = services.as_ref().map( |value| value.interactions.attach() );
	let tasks = state.tasks.clone();
	let mut portal = None;
	let application = match services {
		Some( services ) => {
			let accounts = match aetherisle_runtime::AccountService::new( config.home.clone() ) { Ok( accounts ) => accounts, Err( error ) => return Err( error ) };
			let full = Arc::new( WebState {
				chat: state.clone(), interactions: services.interactions.clone(), home: config.home.clone(),
				profile_root: config.profile_root.clone(), accounts, models: Some( services.models.clone() ),
			} );
			routes( full, policy )
		},
		None => {
			let host = portable::Portal::new( state.clone() ).await;
			let router = host.routes();
			portal = Some( host );
			protect( router, policy )
		},
	};
	drop( state );
	if args.desktop_stdio {
		// ND-Astralan · 窗口在正常关闭和意外退出时都会释放管道。服务器仍走原来的取消、保存和解锁流程。
		use std::io::{ Read, Write };
		let owner = shutdown.clone();
		if let Err( error ) = std::thread::Builder::new().name( "desktop-owner".into() ).spawn( move || {
			let _closed = std::io::stdin().read( &mut [ 0u8; 1 ] );
			owner.cancel();
		} ) { return Err( AgentError::Io( error.to_string() ) ); }
		let mut output = std::io::stdout().lock();
		if let Err( error ) = writeln!( output, "{}", address.port() ).and_then( |()| output.flush() ) { return Err( AgentError::Io( error.to_string() ) ); }
	} else {
		let model = if config.model.is_empty() { "未连接，可在页面内选择" } else { &config.model };
		eprintln!( "AetherIsle WebUI：http://{address}\n档案 {} · 模型 {}\n请保留此窗口，按 Ctrl+C 停止服务。", config.profile_name, model );
	}
	if args.open { open_browser( address ); }
	let signal = shutdown.clone();
	let result = axum::serve( listener, application ).with_graceful_shutdown( async move {
		tokio::select! {
			_ = signal.cancelled() => {},
			result = tokio::signal::ctrl_c() => { if let Err( error ) = result { eprintln!( "停止信号监听失败：{error}" ); } },
		}
		signal.cancel();
	} ).await;
	shutdown.cancel();
	tasks.close();
	tasks.wait().await;
	if let Some( host ) = portal && let Err( error ) = host.shutdown().await { return Err( error ); }
	match result { Ok( () ) => Ok( () ), Err( error ) => Err( AgentError::Io( error.to_string() ) ) }
}

fn chat_routes( state: Arc< ChatState > ) -> Router {
	let mut app = Router::new()
		.route( "/profile-import.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], PROFILE_IMPORT_JS ) } ) )
		.route( "/management.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], MANAGEMENT_JS ) } ) )
		.route( "/general.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], GENERAL_JS ) } ) )
		.route( "/profile-prompts.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], PROFILE_PROMPTS_JS ) } ) )
		.route( "/personal-ui.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], PERSONAL_UI ) } ) )
		.route( "/icons.css", get( icons::get_icons ) )
		.route( "/app.css", get( || async { ( [ ( header::CONTENT_TYPE, "text/css; charset=utf-8" ) ], CSS ) } ) )
		.route( "/model-picker.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], MODEL_PICKER ) } ) )
		.route( "/app.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], JAVASCRIPT ) } ) )
		.route( "/composer-actions.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], COMPOSER_ACTIONS ) } ) )
		.route( "/workspaces.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], WORKSPACES_JS ) } ) )
		.route( "/task-panels.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], TASK_PANELS_JS ) } ) )
		.route( "/task-panels.css", get( || async { ( [ ( header::CONTENT_TYPE, "text/css; charset=utf-8" ) ], TASK_PANELS_CSS ) } ) )
		.route( "/sidebar.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], SIDEBAR_JS ) } ) )
		.route( "/sidebar.css", get( || async { ( [ ( header::CONTENT_TYPE, "text/css; charset=utf-8" ) ], SIDEBAR_CSS ) } ) )
		.route( "/settings.css", get( || async { ( [ ( header::CONTENT_TYPE, "text/css; charset=utf-8" ) ], SETTINGS_CSS ) } ) )
		.route( "/attachments.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], ATTACHMENTS_JS ) } ) )
		.route( "/drafts.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], DRAFTS_JS ) } ) )
		.route( "/workbench.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], WORKBENCH_JS ) } ) )
		.route( "/workbench.css", get( || async { ( [ ( header::CONTENT_TYPE, "text/css; charset=utf-8" ) ], WORKBENCH_CSS ) } ) )
		.route( "/markdown.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], MARKDOWN ) } ) )
		.route( "/markdown-it.js", get( || async { ( [ ( header::CONTENT_TYPE, "text/javascript; charset=utf-8" ) ], MARKDOWN_IT ) } ) )
		.route( "/markdown-it.LICENSE", get( || async { ( [ ( header::CONTENT_TYPE, "text/plain; charset=utf-8" ) ], MARKDOWN_IT_LICENSE ) } ) )
		.route( "/api/status", get( status ) )
		.route( "/api/health", get( health ) )
		// 两个入口共享会话能力。需要完整外部服务的接口仍在 routes 中注册。
		.route( "/api/sessions/import", post( import_session ).layer( DefaultBodyLimit::max( 65 * 1024 * 1024 ) ) )
		.route( "/api/sessions/search", post( search_sessions ) )
		.route( "/api/sessions/{id}/notifications", get( notifications ) )
		.route( "/api/sessions/{id}/context", get( inspect_context ) )
		.route( "/api/sessions/{id}/compact", post( compact_context ) )
		.route( "/api/sessions/{id}/undo", post( undo_session ) )
		.route( "/api/sessions/{id}/revisions", get( session_revisions ) )
		.route( "/api/sessions/{id}/queue", get( queue_list ).post( queue_add ) )
		.route( "/api/sessions/{id}/queue/clear", post( queue_clear ) )
		.route( "/api/sessions/{id}/queue/{entry}/edit", post( queue_edit ) )
		.route( "/api/sessions/{id}/queue/{entry}/move", post( queue_move ) )
		.route( "/api/sessions/{id}/queue/{entry}/remove", post( queue_remove ) )
		.route( "/api/sessions/{id}/queue/{entry}/run", post( run_queued ) )
		.route( "/api/sessions", get( list_sessions ).post( create_session ) )
		.route( "/api/sessions/{id}/messages", get( messages ) )
		.route( "/api/sessions/{id}/images/{message}/{attachment}/{tag}", get( session_image ) )
		.route( "/api/sessions/{id}/turns", post( run_turn ) )
		.route( "/api/sessions/{id}/cancel", post( cancel_turn ) )
		.route( "/api/sessions/{id}/rename", post( rename_session ) )
		.route( "/api/sessions/{id}/archive", post( archive_session ) )
		.route( "/api/sessions/{id}/fork", post( fork_session ) )
		.route( "/api/sessions/{id}/usage", get( session_usage ) )
		.route( "/api/sessions/{id}/export", get( export_session ) )
		.route( "/api/sessions/{id}/close", post( close_session ) );
	if state.personal.is_some() {
		app = app.route( "/api/sessions/{id}/select", post( select_session ) )
			.route( "/api/sessions/{id}/model", post( session_models::change ) )
			.route( "/api/sessions/{id}/revisions/{revision}/restore", post( restore_revision ) )
			.route( "/api/personal/tasks", get( work_list ).post( publish_work ) )
			.route( "/api/personal/social/messages", post( receive_social ) )
			.route( "/api/personal/workspaces", post( workspaces::change ) )
			.route( "/api/personal/tasks/{id}/files", post( workspaces::files ) )
			.route( "/api/personal/tasks/receipt", post( work_receipt ) )
			.route( "/api/personal/tasks/connection", get( task_link::inspect ).post( task_link::change ) )
			.route( "/api/personal/tasks/{id}/progress", get( work_progress ).post( report_work ) )
			.route( "/api/personal/integrations", get( integrations::list ).post( integrations::change ) )
			.route( "/api/personal/preferences", post( save_preferences ) )
			.route( "/api/personal/prompt-preview", post( preview_prompt ) )
			.route( "/api/personal/usage", get( profile_usage ) )
			.route( "/api/personal/drafts/{key}", get( drafts::load ).post( drafts::save ) )
			.route( "/api/personal/probe", post( probe_model ) )
			.route( "/api/personal/providers", get( personal_models::providers ) )
			.route( "/api/personal/models", post( personal_models::models ) )
			.route( "/api/personal/connect", post( personal_models::connect ) )
			.route( "/api/personal/general", post( general::change ).layer( DefaultBodyLimit::max( 12 * 1024 * 1024 ) ) )
			.route( "/backgrounds/{id}", get( general::picture ) )
			.route( "/N90-FHD.jpg", get( background ) )
			.route( "/", get( || async { Html( INDEX.replace( "data-mode=\"full\"", "data-mode=\"personal\"" ) ) } ) );
	} else {
		app = app.route( "/", get( || async { Html( INDEX ) } ) );
	}
	app.with_state( state )
}

fn routes( state: Arc< WebState >, policy: RequestPolicy ) -> Router {
	let chat = chat_routes( state.chat.clone() );
	let extra = Router::new()
		.route( "/api/interactions", get( pending_interactions ) )
		.route( "/api/sessions/{id}/interactions/{request}", post( reply_interaction ) )
		.route( "/api/context-sources", get( context_sources ) )
		.route( "/api/tools", get( tool_catalog ) )
		.route( "/api/sessions/{id}/tool", post( operator_tool ) )
		.route( "/api/sessions/{id}/todos", get( todos ) )
		.route( "/api/profiles", get( profile_list ).post( profile_action ) )
		.route( "/api/snapshots", post( snapshot_action ) )
		.route( "/api/backups", post( backup_action ) )
		.route( "/api/worktrees", post( worktree_action ) )
		.route( "/api/sessions/{id}/checkpoints", get( checkpoints_list ).post( checkpoint_restore ) )
		.route( "/api/settings", get( settings_read ).post( settings_save ) )
		.route( "/api/providers", get( provider_presets ) )
		.route( "/api/models", get( models ) )
		.route( "/api/accounts", get( accounts ) )
		.route( "/api/auth/start", post( auth_start ) )
		.route( "/api/auth/poll", post( auth_poll ) )
		.route( "/api/auth/finish", post( auth_finish ) )
		.route( "/api/auth/logout", post( auth_logout ) )
		.with_state( state );
	protect( chat.merge( extra ), policy )
}

fn protect( app: Router, policy: RequestPolicy ) -> Router {
	app.layer( DefaultBodyLimit::max( 4 * 1024 * 1024 ) )
		.layer( middleware::from_fn_with_state( policy, protect_requests ) )
}

fn header_text< 'a >( headers: &'a HeaderMap, name: &str ) -> Option< &'a str > {
	match headers.get( name ) { Some( value ) => match value.to_str() { Ok( text ) => Some( text ), Err( _ ) => None }, None => None }
}

// 保留旧页面使用的请求头。互相冲突的档案、版本号一律拒绝，防止错写到另一份档案。
fn profile_header< 'a >( headers: &'a HeaderMap, current: &str, legacy: &str ) -> Result< Option< &'a str >, ApiError > {
	let mut found = None;
	for name in [ current, legacy ] {
		for value in headers.get_all( name ) {
			let Ok( raw ) = value.to_str() else { return Err( ApiError( AgentError::InvalidInput( "档案请求头无效".into() ) ) ); };
			if found.is_some_and( |previous| previous != raw ) {
				return Err( ApiError( AgentError::InvalidInput( "档案请求头冲突".into() ) ) );
			}
			found = Some( raw );
		}
	}
	Ok( found )
}

fn request_allowed( headers: &HeaderMap, policy: &RequestPolicy ) -> bool {
	let authority = match header_text( headers, "host" ) { Some( authority ) => authority.to_lowercase(), None => return false };
	if !policy.authorities.contains( &authority ) { return false; }
	if let Some( origin ) = header_text( headers, "origin" ) && origin.to_lowercase() != format!( "http://{authority}" ) { return false; }
	if let Some( site ) = header_text( headers, "sec-fetch-site" ) && !matches!( site, "same-origin" | "none" ) { return false; }
	true
}

async fn protect_requests( State( policy ): State< RequestPolicy >, request: Request, next: Next ) -> Response {
	if !request_allowed( request.headers(), &policy ) {
		return ( StatusCode::FORBIDDEN, Json( json!( { "error": "只允许从本机 WebUI 的同一地址访问" } ) ) ).into_response();
	}
	let mut response = next.run( request ).await;
	let headers = response.headers_mut();
	headers.insert( header::CONTENT_SECURITY_POLICY, HeaderValue::from_static( "default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'self'" ) );
	headers.insert( header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static( "nosniff" ) );
	headers.insert( header::REFERRER_POLICY, HeaderValue::from_static( "no-referrer" ) );
	headers.insert( header::CACHE_CONTROL, HeaderValue::from_static( "no-store" ) );
	response
}

// 只检测本地进程是否能响应，不触发模型请求，也不返回档案配置。
async fn health( State( state ): State< Arc< ChatState > > ) -> Json< serde_json::Value > {
	Json( json!( { "running": !state.shutdown.is_cancelled() } ) )
}

async fn status( State( state ): State< Arc< ChatState > > ) -> Json< serde_json::Value > {
	let mut profile = state.profile_name.clone();
	let ( selected, personal, model ) = match &state.personal {
		Some( settings ) => {
			let settings = settings.lock().await;
			if settings.agent_id.is_some() && let Ok( current ) = aetherisle_runtime::PortableProfile::display_name( &settings.profile, &profile ) {
				profile = current;
			}
			let model = if settings.problem.is_some() { String::new() } else { settings.model.clone() };
			let mut details = personal_models::info( &settings, state.desktop );
			match general::General::open( &settings ) {
				Ok( shared ) => details[ "general" ] = json!( shared ),
				Err( error ) => details[ "general_error" ] = json!( error.to_string() ),
			}
			( settings.session, details, model )
		},
		None => {
			let info = match state.engine.runtime_info() { Ok( value ) => value, Err( _ ) => serde_json::Value::Null };
			let model = match info[ "model" ].as_str() { Some( value ) => value.to_owned(), None => state.model.clone() };
			( None, serde_json::Value::Null, model )
		},
	};
	Json( json!( { "profile": profile, "selected": selected, "personal": personal, "model": model, "workspace": state.workspace, "active_sessions": state.active.lock().await.keys().collect::< Vec< _ > >(), "shutting_down": state.shutdown.is_cancelled() } ) )
}

// 预览只接收用户可编辑的草案，不写配置。插件正文、可用性及预算统一由运行时计算。
async fn preview_prompt( State( state ): State< Arc< ChatState > >, Json( next ): Json< crate::personal::Preferences > ) -> Result< Json< aetherisle_runtime::extensions::PromptPreview >, ApiError > {
	let Some( settings ) = &state.personal else { return Err( ApiError( AgentError::NotFound( "个人档案".into() ) ) ); };
	if let Err( error ) = next.validate() { return Err( ApiError( error ) ); }
	let saved = settings.lock().await;
	Ok( Json( next.compose( &saved ).1 ) )
}

async fn save_preferences( State( state ): State< Arc< ChatState > >, headers: HeaderMap, Json( mut next ): Json< crate::personal::Preferences > ) -> Result< Response, ApiError > {
	let Some( settings ) = &state.personal else { return Err( ApiError( AgentError::NotFound( "个人档案".into() ) ) ); };
	if let Err( error ) = next.validate() { return Err( ApiError( error ) ); }
	// 锁顺序和切换模型、发送消息一致。旧页面不能把先前的称呼重新发给新服务。
	let active = state.active.lock().await;
	let mut saved = settings.lock().await;
	if !matches!( client_revision( &headers ), Ok( revision ) if revision == saved.revision ) {
		return Err( ApiError( AgentError::Busy( "其他窗口已更新配置，请刷新后重试".into() ) ) );
	}
	// 老页面只提交显示偏好时，不能把用户的自定义或清空选择改回默认。
	if next.core_prompt.is_none() { next.core_prompt.clone_from( &saved.preferences.core_prompt ); }
	if next.prompt_order.is_none() { next.prompt_order.clone_from( &saved.preferences.prompt_order ); }
	if next.prompt() != saved.preferences.prompt() || next.plan() != saved.preferences.plan() {
		if !active.is_empty() { return Err( ApiError( AgentError::Busy( "请等当前回复完成后再修改提示词或共享称呼".into() ) ) ); }
		let context = next.compose( &saved ).0;
		if let Err( error ) = state.engine.replace_context( Arc::new( context ), || saved.update_preferences( next ) ) { return Err( ApiError( error ) ); }
	} else if let Err( error ) = saved.update_preferences( next ) { return Err( ApiError( error ) ); }
	// 本地称呼和头像也需要并发保护，避免另一个旧窗口把它们写回去。
	saved.revision = Some( Uuid::new_v4() );
	let revision = match saved.revision { Some( id ) => id.to_string(), None => String::new() };
	Ok( ( StatusCode::NO_CONTENT, [ ( "x-aetherisle-revision", revision.clone() ), ( "x-aiws-revision", revision ) ] ).into_response() )
}

// 只检测已绑定的本机地址。浏览器不传入 URL，探测不生成消息或改变当前模型。
async fn probe_model( State( state ): State< Arc< ChatState > > ) -> Result< Json< serde_json::Value >, ApiError > {
	let Some( settings ) = &state.personal else { return Err( ApiError( AgentError::NotFound( "个人档案".into() ) ) ); };
	let saved = settings.lock().await.clone();
	let Some( url ) = saved.local_url() else {
		return Err( ApiError( AgentError::InvalidInput( "仅支持检测本机服务".into() ) ) );
	};
	match aetherisle_runtime::list_local_models( url ).await {
		Ok( models ) => Ok( Json( json!( { "model": saved.model, "matches": models.contains( &saved.model ) } ) ) ),
		Err( error ) => Err( ApiError( error ) ),
	}
}

async fn background( State( state ): State< Arc< ChatState > > ) -> Response {
	let Some( settings ) = &state.personal else { return StatusCode::NOT_FOUND.into_response(); };
	let path = settings.lock().await.background();
	if matches!( tokio::fs::symlink_metadata( &path ).await, Ok( file ) if file.is_file() && file.len() <= 8 * 1024 * 1024 )
		&& let Ok( bytes ) = tokio::fs::read( path ).await && bytes.starts_with( &[ 0xff, 0xd8, 0xff ] ) {
		return ( [ ( header::CONTENT_TYPE, "image/jpeg" ) ], bytes ).into_response();
	}
	StatusCode::NOT_FOUND.into_response()
}

// 只接收插件已鉴权的私聊，当前档案由本机服务核对。来信不会创建任务或触发模型。
async fn receive_social( State( state ): State< Arc< ChatState > >, Json( message ): Json< aetherisle_store::SocialMessage > ) -> Result< Json< serde_json::Value >, ApiError > {
	if state.shutdown.is_cancelled() { return Err( ApiError( AgentError::Busy( "服务正在关闭".into() ) ) ); }
	let Some( personal ) = &state.personal else { return Err( ApiError( AgentError::NotFound( "个人档案".into() ) ) ); };
	let Some( profile ) = personal.lock().await.agent_id else { return Err( ApiError( AgentError::InvalidInput( "社交收件需要独立档案".into() ) ) ); };
	match state.store.receive_social( profile, &state.workspace, message ).await {
		Ok( id ) => Ok( Json( json!( { "id": id } ) ) ), Err( error ) => Err( ApiError( error ) ),
	}
}

// 两个面板与本机渠道适配器通过同一档案投递。只创建任务，不切换用户当前会话。
async fn publish_work( State( state ): State< Arc< ChatState > >, Json( request ): Json< aetherisle_store::WorkRequest > ) -> Result< Json< serde_json::Value >, ApiError > {
	if state.shutdown.is_cancelled() { return Err( ApiError( AgentError::Busy( "服务正在关闭".into() ) ) ); }
	match state.store.publish_work( &state.workspace, request ).await {
		Ok( id ) => Ok( Json( json!( { "id": id } ) ) ), Err( error ) => Err( ApiError( error ) ),
	}
}

async fn work_receipt( State( state ): State< Arc< ChatState > >, Json( request ): Json< aetherisle_store::WorkReceiptRequest > ) -> Result< Json< aetherisle_store::WorkReceipt >, ApiError > {
	let mut receipt = match state.store.work_receipt( request ).await {
		Ok( receipt ) => receipt, Err( error ) => return Err( ApiError( error ) ),
	};
	if state.active.lock().await.contains_key( &receipt.id ) { receipt.status = "running".into(); }
	Ok( Json( receipt ) )
}

async fn work_progress( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Result< Json< Vec< aetherisle_store::WorkProgress > >, ApiError > {
	match state.store.work_progress( id ).await {
		Ok( entries ) => Ok( Json( entries ) ), Err( error ) => Err( ApiError( error ) ),
	}
}

async fn report_work( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, Json( update ): Json< aetherisle_store::WorkUpdate > ) -> Result< Json< serde_json::Value >, ApiError > {
	if state.shutdown.is_cancelled() { return Err( ApiError( AgentError::Busy( "服务正在关闭".into() ) ) ); }
	match state.store.report_work( id, update ).await {
		Ok( revision ) => Ok( Json( json!( { "revision": revision } ) ) ), Err( error ) => Err( ApiError( error ) ),
	}
}

async fn work_list( State( state ): State< Arc< ChatState > > ) -> Result< Json< serde_json::Value >, ApiError > {
	let tasks = match state.store.work_items().await { Ok( rows ) => rows, Err( error ) => return Err( ApiError( error ) ) };
	let active: Vec< _ > = state.active.lock().await.keys().copied().collect();
	let workspaces = match state.store.workspaces().await { Ok( rows ) => rows, Err( error ) => return Err( ApiError( error ) ) };
	let social = match state.store.social_sessions().await { Ok( rows ) => rows, Err( error ) => return Err( ApiError( error ) ) };
	Ok( Json( json!( { "tasks": tasks, "active": active, "workspaces": workspaces, "social": social } ) ) )
}

async fn list_sessions( State( state ): State< Arc< ChatState > > ) -> Result< Json< serde_json::Value >, ApiError > {
	let sessions = match state.store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( ApiError( error ) ) };
	let archived = match state.store.archived_ids().await { Ok( ids ) => ids, Err( error ) => return Err( ApiError( error ) ) };
	let links = match state.store.session_links().await { Ok( links ) => links, Err( error ) => return Err( ApiError( error ) ) };
	let mut list = json!( { "sessions": sessions, "archived": archived, "links": links } );
	// 列表只标记哪些输入框有草稿，正文和附件在选中后单独读取。
	if state.personal.is_some() {
		match state.store.social_sessions().await {
			Ok( rows ) => list[ "social" ] = json!( rows ),
			Err( error ) => return Err( ApiError( error ) ),
		}
		match state.store.work_items().await {
			Ok( rows ) => list[ "tasks" ] = json!( rows ),
			Err( error ) => return Err( ApiError( error ) ),
		}
		match state.store.workspaces().await {
			Ok( rows ) => list[ "workspaces" ] = json!( rows ),
			Err( error ) => return Err( ApiError( error ) ),
		}
		match state.store.draft_keys().await {
			Ok( keys ) => list[ "drafts" ] = json!( keys ),
			Err( error ) => eprintln!( "无法列出草稿：{error}" ),
		}
	}
	Ok( Json( list ) )
}

async fn rename_session( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, Json( request ): Json< RenameRequest > ) -> Result< Json< serde_json::Value >, ApiError > {
	let active = state.active.lock().await;
	if active.contains_key( &id ) { return Err( ApiError( AgentError::Busy( "会话正在运行".into() ) ) ); }
	if let Err( error ) = state.store.rename_session( id, &request.title ).await { return Err( ApiError( error ) ); }
	Ok( Json( json!( { "renamed": id } ) ) )
}

async fn archive_session( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, Json( request ): Json< ArchiveRequest > ) -> Result< Json< serde_json::Value >, ApiError > {
	let active = state.active.lock().await;
	if active.contains_key( &id ) { return Err( ApiError( AgentError::Busy( "会话正在运行".into() ) ) ); }
	if request.archived && let Err( error ) = state.engine.close_session( id, aetherisle_core::SessionEndReason::Archive ).await { return Err( ApiError( error ) ); }
	if let Err( error ) = state.store.archive_session( id, request.archived ).await { return Err( ApiError( error ) ); }
	Ok( Json( json!( { "session": id, "archived": request.archived } ) ) )
}

async fn close_session( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Result< Json< serde_json::Value >, ApiError > {
	let active = state.active.lock().await;
	if active.contains_key( &id ) { return Err( ApiError( AgentError::Busy( "会话正在运行".into() ) ) ); }
	match state.engine.close_session( id, aetherisle_core::SessionEndReason::Close ).await { Ok( () ) => Ok( Json( json!( { "closed": id } ) ) ), Err( error ) => Err( ApiError( error ) ) }
}

async fn notifications( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Result< Json< serde_json::Value >, ApiError > {
	if let Err( error ) = state.store.load_messages( id ).await { return Err( ApiError( error ) ); }
	match state.engine.notifications( id ).await { Ok( notifications ) => Ok( Json( json!( { "notifications": notifications } ) ) ), Err( error ) => Err( ApiError( error ) ) }
}

async fn pending_interactions( State( state ): State< Arc< WebState > > ) -> Result< Json< serde_json::Value >, ApiError > { match state.interactions.pending( None ) { Ok( requests ) => Ok( Json( json!( requests ) ) ), Err( error ) => Err( ApiError( error ) ) } }

async fn reply_interaction( State( state ): State< Arc< WebState > >, Path( ( session, request ) ): Path< ( SessionId, Uuid ) >, Json( answer ): Json< serde_json::Value > ) -> Result< Json< serde_json::Value >, ApiError > { match state.interactions.reply( session, request, answer ) { Ok( () ) => Ok( Json( json!( { "accepted": true } ) ) ), Err( error ) => Err( ApiError( error ) ) } }

async fn context_sources( State( state ): State< Arc< WebState > > ) -> Result< Json< serde_json::Value >, ApiError > { match aetherisle_runtime::context_sources( &state.home, std::path::Path::new( &state.workspace ) ).await { Ok( sources ) => Ok( Json( json!( sources ) ) ), Err( error ) => Err( ApiError( error ) ) } }

async fn tool_catalog( State( state ): State< Arc< WebState > > ) -> Json< serde_json::Value > { Json( json!( state.engine.tool_specifications() ) ) }

async fn inspect_context( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Result< Json< serde_json::Value >, ApiError > {
	let ( engine, version ) = match session_models::inspect( &state, id ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	let mut context = match engine.inspect_context( id ).await { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	if state.personal.is_some() {
		context[ "selection_version" ] = json!( version );
		if let Ok( info ) = engine.runtime_info() { context[ "model_id" ] = info[ "model" ].clone(); }
	}
	Ok( Json( context ) )
}

async fn todos( State( state ): State< Arc< WebState > >, Path( id ): Path< SessionId > ) -> Result< Json< serde_json::Value >, ApiError > { match state.store.session_todos( id, None ).await { Ok( todos ) => Ok( Json( todos ) ), Err( error ) => Err( ApiError( error ) ) } }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct UndoRequest { turns: usize }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct SearchRequest { query: String, limit: Option< usize > }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct ImportRequest { archive: serde_json::Value, title: Option< String > }

async fn undo_session( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, Json( request ): Json< UndoRequest > ) -> Result< Json< serde_json::Value >, ApiError > {
	let active = state.active.lock().await;
	if active.contains_key( &id ) { return Err( ApiError( AgentError::Busy( "会话正在运行，不能撤销".into() ) ) ); }
	let mut value = match state.store.undo_session( id, request.turns ).await { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	// 个人版从版本库恢复副本，不把撤回的正文和附件再传给页面。
	if state.personal.is_some() && let Some( result ) = value.as_object_mut() {
		result.remove( "input" );
		result.remove( "prompt" );
	}
	Ok( Json( value ) )
}
async fn session_revisions( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Result< Json< serde_json::Value >, ApiError > {
	let result = if state.personal.is_some() { state.store.revision_list( id ).await } else { state.store.session_revisions( id ).await };
	match result { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) }
}

async fn restore_revision( State( state ): State< Arc< ChatState > >, Path( ( id, revision ) ): Path< ( SessionId, Uuid ) >, Json( request ): Json< RenameRequest > ) -> Result< Json< serde_json::Value >, ApiError > {
	match state.store.restore_revision_copy( id, revision, &state.workspace, &request.title ).await {
		Ok( session ) => Ok( Json( json!( session ) ) ), Err( error ) => Err( ApiError( error ) ),
	}
}
async fn search_sessions( State( state ): State< Arc< ChatState > >, Json( request ): Json< SearchRequest > ) -> Result< Json< serde_json::Value >, ApiError > { match state.store.search_sessions( &request.query, match request.limit { Some( value ) => value, None => 50 } ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) } }
async fn import_session( State( state ): State< Arc< ChatState > >, Json( request ): Json< ImportRequest > ) -> Result< Json< serde_json::Value >, ApiError > {
	if state.shutdown.is_cancelled() { return Err( ApiError( AgentError::Busy( "服务正在关闭".into() ) ) ); }
	if request.archive[ "format" ] != "hermes-rust-session-v1" { return Err( ApiError( AgentError::InvalidInput( "无法识别会话导出格式".into() ) ) ); }
	let title = match request.title { Some( title ) => title, None => match request.archive[ "session" ][ "title" ].as_str() { Some( title ) => title.to_owned(), None => "导入会话".into() } };
	let messages: Vec< aetherisle_core::Message > = match serde_json::from_value( request.archive[ "messages" ].clone() ) { Ok( value ) => value, Err( _ ) => return Err( ApiError( AgentError::InvalidInput( "会话导出的messages结构无效".into() ) ) ) };
	// 导入的原文不会取得当前档案的系统提示权限。
	if state.personal.is_some() && messages.iter().any( |m| matches!( m, aetherisle_core::Message::System { .. } ) ) {
		return Err( ApiError( AgentError::InvalidInput( "文件包含系统消息，未导入。请选择个人版导出的会话。".into() ) ) );
	}
	match state.store.import_session( &state.workspace, &title, messages ).await { Ok( value ) => Ok( Json( json!( value ) ) ), Err( error ) => Err( ApiError( error ) ) }
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct QueueRequest { text: String, draft: Option< Uuid >, #[ serde( default ) ] attachments: Vec< InputAttachment >, mode: aetherisle_store::QueuedInputMode }
async fn queue_add( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, headers: HeaderMap, Json( mut request ): Json< QueueRequest > ) -> Result< Json< serde_json::Value >, ApiError > {
	if let Some( revision ) = request.draft && let Err( error ) = drafts::resolve( &state, id, revision, &mut request.text, &mut request.attachments ).await { return Err( error ); }
	if state.shutdown.is_cancelled() { return Err( ApiError( AgentError::Busy( "服务正在关闭".into() ) ) ); }
	let revision = match client_revision( &headers ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let model = match RequestModel::load( &state, id, &headers, revision ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	request.attachments = match crate::attachments::prepare( request.attachments, &model.engine, state.shutdown.child_token() ).await { Ok( files ) => files, Err( error ) => return Err( ApiError( error ) ) };
	if let Err( error ) = model.engine.validate_input( &request.text, &request.attachments ) { return Err( ApiError( error ) ); }
	// 追加要求可能被运行中的回合直接读取。保持与切换服务相同的锁顺序和版本检查。
	let _active = state.active.lock().await;
	if let Err( error ) = model.check( &state, id ).await { return Err( error ); }
	let message = if request.attachments.is_empty() { aetherisle_core::Message::User { content: request.text } } else { aetherisle_core::Message::UserRich { content: request.text, attachments: request.attachments } };
	match state.store.queue_input( id, message, request.mode, request.draft ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) }
}
async fn queue_list( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Result< Json< serde_json::Value >, ApiError > { match state.store.queue_list( id ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) } }
async fn queue_remove( State( state ): State< Arc< ChatState > >, Path( ( id, entry ) ): Path< ( SessionId, String ) > ) -> Result< Json< serde_json::Value >, ApiError > { match state.store.queue_remove( id, &entry ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) } }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct QueueEditRequest { text: String, expected_text: String }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct QueueMoveRequest { position: usize }
async fn profile_list( State( state ): State< Arc< WebState > > ) -> Result< Json< serde_json::Value >, ApiError > {
	let root = state.profile_root.clone(); let result = tokio::task::spawn_blocking( move || { let service = match aetherisle_runtime::ProfileService::open( root ) { Ok( value ) => value, Err( error ) => return Err( error ) }; service.list() } ).await;
	match result { Ok( Ok( mut value ) ) => { value[ "current" ] = json!( state.profile_name ); value[ "current_workspace" ] = json!( state.workspace ); Ok( Json( value ) ) }, Ok( Err( error ) ) => Err( ApiError( error ) ), Err( _ ) => Err( ApiError( AgentError::Io( "配置目录读取失败".into() ) ) ) }
}
async fn profile_action( State( state ): State< Arc< WebState > >, Json( request ): Json< crate::profiles::ProfileAction > ) -> Result< Json< serde_json::Value >, ApiError > {
	let root = state.profile_root.clone(); let result = tokio::task::spawn_blocking( move || { let service = match aetherisle_runtime::ProfileService::open( root ) { Ok( value ) => value, Err( error ) => return Err( error ) }; crate::profiles::run( &service, &request ) } ).await;
	match result { Ok( Ok( value ) ) => Ok( Json( value ) ), Ok( Err( error ) ) => Err( ApiError( error ) ), Err( _ ) => Err( ApiError( AgentError::Io( "配置目录操作失败".into() ) ) ) }
}
async fn snapshot_action( State( state ): State< Arc< WebState > >, Json( request ): Json< crate::snapshots::SnapshotAction > ) -> Result< Json< serde_json::Value >, ApiError > {
	match crate::snapshots::run( &state.store, request ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) }
}
async fn backup_action( State( state ): State< Arc< WebState > >, Json( request ): Json< crate::backups::BackupAction > ) -> Result< Json< serde_json::Value >, ApiError > {
	let active = state.active.lock().await; if !active.is_empty() { return Err( ApiError( AgentError::Busy( "请先停止运行回合，再备份或恢复资料".into() ) ) ); }
	match crate::backups::run( &state.home, &state.store, request ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) }
}
async fn worktree_action( State( state ): State< Arc< WebState > >, Json( request ): Json< crate::git_workspace::Action > ) -> Result< Json< serde_json::Value >, ApiError > {
	match crate::git_workspace::run( &state.home, std::path::Path::new( &state.workspace ), &request ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) }
}
#[ derive( Default, Deserialize ) ]
struct CheckpointQuery { #[ serde( default ) ] archived: bool }
async fn checkpoints_list( State( state ): State< Arc< WebState > >, Path( id ): Path< SessionId >, Query( query ): Query< CheckpointQuery > ) -> Result< Json< serde_json::Value >, ApiError > {
	let checkpoints = match aetherisle_runtime::FileCheckpoints::open( &state.home, std::path::Path::new( &state.workspace ) ) { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) }; match checkpoints.list_area( id, query.archived ) { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) }
}
#[ derive( Default, Deserialize ) ]
#[ serde( rename_all = "snake_case" ) ]
enum CheckpointAction { #[ default ] Restore, Archive, Unarchive }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct RestoreCheckpoint { checkpoint: String, #[ serde( default ) ] force: bool, #[ serde( default ) ] action: CheckpointAction }
async fn checkpoint_restore( State( state ): State< Arc< WebState > >, Path( id ): Path< SessionId >, Json( request ): Json< RestoreCheckpoint > ) -> Result< Json< serde_json::Value >, ApiError > {
	let active = state.active.lock().await; if !active.is_empty() { return Err( ApiError( AgentError::Busy( "请先停止所有运行回合，再恢复工作区文件".into() ) ) ); }
	let checkpoints = match aetherisle_runtime::FileCheckpoints::open( &state.home, std::path::Path::new( &state.workspace ) ) { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	let result = match request.action { CheckpointAction::Restore => checkpoints.restore( id, &request.checkpoint, request.force ).await, CheckpointAction::Archive => checkpoints.set_archived( id, &request.checkpoint, true ), CheckpointAction::Unarchive => checkpoints.set_archived( id, &request.checkpoint, false ) }; match result { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) }
}
async fn queue_edit( State( state ): State< Arc< ChatState > >, Path( ( id, entry ) ): Path< ( SessionId, String ) >, headers: HeaderMap, Json( request ): Json< QueueEditRequest > ) -> Result< Json< serde_json::Value >, ApiError > {
	// 离线也可以整理待发正文。存储层核对旧文本和长度，发送时再校验模型的附件能力。
	if let Some( settings ) = &state.personal {
		let _active = state.active.lock().await;
		let revision = match client_revision( &headers ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if settings.lock().await.revision != revision {
			return Err( ApiError( AgentError::Busy( "配置已变化，请刷新后再编辑待发消息".into() ) ) );
		}
		return match state.store.queue_edit( id, &entry, &request.text, &request.expected_text ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) };
	}
	let input = match state.store.queued_input( id, &entry ).await { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	let attachments = match &input { aetherisle_core::Message::UserRich { attachments, .. } => attachments.as_slice(), _ => &[] };
	if let Err( error ) = state.engine.validate_input( &request.text, attachments ) { return Err( ApiError( error ) ); }
	match state.store.queue_edit( id, &entry, &request.text, &request.expected_text ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) }
}
async fn queue_move( State( state ): State< Arc< ChatState > >, Path( ( id, entry ) ): Path< ( SessionId, String ) >, Json( request ): Json< QueueMoveRequest > ) -> Result< Json< serde_json::Value >, ApiError > { match state.store.queue_move( id, &entry, request.position ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) } }
async fn queue_clear( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Result< Json< serde_json::Value >, ApiError > { match state.store.queue_clear( id ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) } }

fn client_revision( headers: &HeaderMap ) -> Result< Option< Uuid >, ApiError > {
	let revision = match profile_header( headers, "x-aetherisle-revision", "x-aiws-revision" ) {
		Ok( value ) => value, Err( error ) => return Err( error ),
	};
	match revision {
		None => Ok( None ),
		Some( raw ) => match Uuid::parse_str( raw ) {
			Ok( value ) => Ok( Some( value ) ),
			Err( _ ) => Err( ApiError( AgentError::InvalidInput( "配置版本无效".into() ) ) ),
		},
	}
}

async fn run_queued( State( state ): State< Arc< ChatState > >, Path( ( id, entry ) ): Path< ( SessionId, String ) >, headers: HeaderMap ) -> Result< Response, ApiError > {
	let revision = match client_revision( &headers ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let input = match state.store.queued_input( id, &entry ).await { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	let ( text, attachments ) = match &input { aetherisle_core::Message::User { content } => ( content.as_str(), &[] as &[ InputAttachment ] ), aetherisle_core::Message::UserRich { content, attachments } => ( content.as_str(), attachments.as_slice() ), _ => return Err( ApiError( AgentError::InvalidInput( "队列消息不是用户输入".into() ) ) ) };
	let model = match RequestModel::load( &state, id, &headers, revision ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	if let Err( error ) = model.engine.validate_input( text, attachments ) { return Err( ApiError( error ) ); }
	spawn_turn( state, id, PendingInput::Queue( entry ), model ).await
}
enum PendingInput { Direct( TurnRequest ), Queue( String ) }

async fn provider_presets() -> Json< serde_json::Value > { Json( aetherisle_runtime::SettingsService::presets() ) }
async fn settings_read( State( state ): State< Arc< WebState > > ) -> Result< Json< serde_json::Value >, ApiError > { match aetherisle_runtime::SettingsService::new( state.home.clone() ).read() { Ok( settings ) => Ok( Json( settings ) ), Err( error ) => Err( ApiError( error ) ) } }
async fn settings_save( State( state ): State< Arc< WebState > >, Json( patch ): Json< serde_json::Value > ) -> Result< Json< serde_json::Value >, ApiError > {
	if patch.as_object().is_some_and( |object| object.len() == 1 ) && let ( Some( models ), Some( model ) ) = ( &state.models, patch[ "model" ].as_str() ) { return match models.change_model( &state.engine, model ).await { Ok( value ) => Ok( Json( value ) ), Err( error ) => Err( ApiError( error ) ) }; }
	match aetherisle_runtime::SettingsService::new( state.home.clone() ).apply( patch ) { Ok( result ) => Ok( Json( result ) ), Err( error ) => Err( ApiError( error ) ) }
}
async fn models( State( state ): State< Arc< WebState > > ) -> Result< Json< serde_json::Value >, ApiError > { match aetherisle_runtime::SettingsService::new( state.home.clone() ).models( false ).await { Ok( models ) => Ok( Json( json!( models ) ) ), Err( error ) => Err( ApiError( error ) ) } }
async fn accounts( State( state ): State< Arc< WebState > > ) -> Result< Json< serde_json::Value >, ApiError > { match state.accounts.status() { Ok( accounts ) => Ok( Json( accounts ) ), Err( error ) => Err( ApiError( error ) ) } }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct AuthStart { provider: String, redirect_uri: Option< String > }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct AuthPoll { login_id: String }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct AuthFinish { login_id: String, code: String, state: String }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct AuthLogout { provider: String }
async fn auth_start( State( state ): State< Arc< WebState > >, Json( request ): Json< AuthStart > ) -> Result< Json< serde_json::Value >, ApiError > { match state.accounts.start( &request.provider, request.redirect_uri.as_deref() ).await { Ok( result ) => Ok( Json( result ) ), Err( error ) => Err( ApiError( error ) ) } }
async fn auth_poll( State( state ): State< Arc< WebState > >, Json( request ): Json< AuthPoll > ) -> Result< Json< serde_json::Value >, ApiError > { match state.accounts.poll( &request.login_id ).await { Ok( result ) => Ok( Json( result ) ), Err( error ) => Err( ApiError( error ) ) } }
async fn auth_finish( State( state ): State< Arc< WebState > >, Json( request ): Json< AuthFinish > ) -> Result< Json< serde_json::Value >, ApiError > { match state.accounts.finish( &request.login_id, &request.code, &request.state ).await { Ok( result ) => Ok( Json( result ) ), Err( error ) => Err( ApiError( error ) ) } }
async fn auth_logout( State( state ): State< Arc< WebState > >, Json( request ): Json< AuthLogout > ) -> Result< Json< serde_json::Value >, ApiError > { match state.accounts.logout( &request.provider ) { Ok( result ) => Ok( Json( result ) ), Err( error ) => Err( ApiError( error ) ) } }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct OperatorRequest { name: String, arguments: serde_json::Value }

async fn operator_tool( State( state ): State< Arc< WebState > >, Path( id ): Path< SessionId >, Json( request ): Json< OperatorRequest > ) -> Result< Json< serde_json::Value >, ApiError > {
	if !state.engine.tool_specifications().iter().any( |tool| tool.name == request.name ) { return Err( ApiError( AgentError::NotFound( "工具未启用".into() ) ) ); }
	manual_operation( state.chat.clone(), id, ManualAction::Tool( aetherisle_core::ToolCall { id: Uuid::new_v4().to_string(), name: request.name, arguments: request.arguments } ) ).await
}

async fn compact_context( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, headers: HeaderMap ) -> Result< Json< serde_json::Value >, ApiError > {
	let revision = match client_revision( &headers ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let model = match RequestModel::load( &state, id, &headers, revision ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	manual_operation( state, id, ManualAction::Compact( model ) ).await
}

struct CancelOnDrop( CancellationToken );
impl Drop for CancelOnDrop { fn drop( &mut self ) { self.0.cancel(); } }

enum ManualAction { Compact( RequestModel ), Tool( aetherisle_core::ToolCall ) }

async fn manual_operation( state: Arc< ChatState >, session: SessionId, action: ManualAction ) -> Result< Json< serde_json::Value >, ApiError > {
	if state.shutdown.is_cancelled() { return Err( ApiError( AgentError::Busy( "服务正在关闭".into() ) ) ); }
	let cancel = state.shutdown.child_token(); let identity = Uuid::new_v4();
	{
		let mut active = state.active.lock().await;
		if let ManualAction::Compact( model ) = &action && let Err( error ) = model.check( &state, session ).await { return Err( error ); }
		if active.contains_key( &session ) { return Err( ApiError( AgentError::Busy( "会话仍在运行".into() ) ) ); }
		active.insert( session, ActiveTurn { identity, cancel: cancel.clone() } );
	}
	let guard = CancelOnDrop( cancel.clone() );
	let ( sender, receiver ) = tokio::sync::oneshot::channel(); let worker = state.clone();
	state.tasks.spawn( async move {
		let result = match action {
			ManualAction::Tool( call ) => match worker.engine.execute_tool( session, &call, &cancel ).await {
				Ok( output ) => Ok( json!( output ) ), Err( error ) => Err( error ),
			},
			ManualAction::Compact( model ) => model.engine.compact( session, &cancel ).await,
		};
		let mut active = worker.active.lock().await;
		if matches!( active.get( &session ), Some( turn ) if turn.identity == identity ) { active.remove( &session ); }
		let _ = sender.send( result );
	} );
	let result = match receiver.await { Ok( Ok( value ) ) => Ok( Json( value ) ), Ok( Err( error ) ) => Err( ApiError( error ) ), Err( _ ) => Err( ApiError( AgentError::Cancelled ) ) };
	drop( guard ); result
}

async fn fork_session( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, Json( request ): Json< ForkRequest > ) -> Result< ( StatusCode, Json< serde_json::Value > ), ApiError > {
	let active = state.active.lock().await;
	if active.contains_key( &id ) { return Err( ApiError( AgentError::Busy( "会话正在运行".into() ) ) ); }
	match state.store.fork_session( id, request.through, &request.title ).await { Ok( session ) => Ok( ( StatusCode::CREATED, Json( json!( session ) ) ) ), Err( error ) => Err( ApiError( error ) ) }
}

// Portal 已按档案 ID 核对当前请求，统计只访问该档案的数据库。
async fn profile_usage( State( state ): State< Arc< ChatState > > ) -> Result< Json< serde_json::Value >, ApiError > {
	match state.store.profile_usage().await { Ok( usage ) => Ok( Json( json!( usage ) ) ), Err( error ) => Err( ApiError( error ) ) }
}

async fn session_usage( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Result< Json< serde_json::Value >, ApiError > {
	match state.store.session_usage( id ).await { Ok( usage ) => Ok( Json( json!( usage ) ) ), Err( error ) => Err( ApiError( error ) ) }
}

#[ derive( Default, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct ExportQuery { #[ serde( default ) ] format: crate::transcript::Format, #[ serde( default ) ] redact: bool }

async fn export_session( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, axum::extract::Query( query ): axum::extract::Query< ExportQuery > ) -> Result< impl IntoResponse, ApiError > {
	let value = match crate::administration::export_value( &state.store, id ).await { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	let bytes = match crate::transcript::render_export( &value, query.format, query.redact ) { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	let headers = [ ( header::CONTENT_DISPOSITION, format!( "attachment; filename=\"AetherIsle-{id}.{}\"", query.format.extension() ) ), ( header::CONTENT_TYPE, query.format.content_type().into() ) ];
	Ok( ( headers, bytes ) )
}

async fn create_session( State( state ): State< Arc< ChatState > >, Json( request ): Json< CreateSession > ) -> Result< ( StatusCode, Json< serde_json::Value > ), ApiError > {
	if state.shutdown.is_cancelled() { return Err( ApiError( AgentError::Busy( "服务正在关闭".into() ) ) ); }
	let title = match request.title {
		Some( title ) if !title.trim().is_empty() => title.trim().chars().take( 120 ).collect::< String >(),
		_ => "新会话".into(),
	};
	if request.draft.is_some() && state.personal.is_none() { return Err( ApiError( AgentError::InvalidInput( "此入口不支持草稿".into() ) ) ); }
	// 本次新会话和草稿、模型引用由一个事务创建。旧客户端未传 pin 时保留原有行为。
	let mut personal = match &state.personal { Some( settings ) => Some( settings.lock().await ), None => None };
	let binding = match &personal {
		Some( saved ) if request.pin => {
			if request.revision != saved.revision {
				return Err( ApiError( AgentError::Busy( "档案默认模型已改变，请刷新后再新建会话".into() ) ) );
			}
			saved.default_selection()
		},
		_ => None,
	};
	let description = personal.as_ref().map( |saved| session_models::describe( saved, &state.workspace, binding.as_ref() ) );
	let session = match state.store.create_session_with_draft_and_model( &state.workspace, &title, request.draft, binding ).await {
		Ok( session ) => session, Err( error ) => return Err( ApiError( error ) ),
	};
	let mut result = json!( session );
	if let Some( saved ) = &mut personal {
		if let Err( error ) = saved.remember( session.id ) { return Err( ApiError( error ) ); }
		if request.pin { result[ "selection" ] = json!( description ); }
	}
	Ok( ( StatusCode::CREATED, Json( result ) ) )
}

// 读取记录没有副作用。显式选中才更新 CLI 下次启动的位置，且先确认会话可读。
async fn select_session( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, Json( _ ): Json< serde_json::Value > ) -> Result< Json< serde_json::Value >, ApiError > {
	let mut result = match messages( State( state.clone() ), Path( id ) ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	if let Some( settings ) = &state.personal {
		let mut settings = settings.lock().await;
		// 选型损坏也要让用户读到原文。非空故障标记会禁用发送，不能偷换成档案默认。
		result.0[ "selection" ] = match state.store.session_model( id ).await {
			Ok( binding ) => session_models::describe( &settings, &state.workspace, binding.as_ref() ),
			Err( AgentError::Storage( _ ) ) => json!( { "problem": "无法读取会话的模型设置，已保留原记录并暂停发送。仍可查看或导出历史。" } ),
			Err( error ) => return Err( ApiError( error ) ),
		};
		if settings.session != Some( id ) && let Err( error ) = settings.remember( id ) { return Err( ApiError( error ) ); }
	}
	Ok( result )
}

async fn messages( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Result< Json< serde_json::Value >, ApiError > {
	match state.store.conversation_preview( id ).await {
		Ok( ( messages, incoming ) ) => {
			let mut rows = display_messages( messages );
			for index in incoming {
				if let Some( row ) = rows.get_mut( index ) { row[ "incoming" ] = json!( true ); }
			}
			Ok( Json( json!( { "messages": rows, "running": state.active.lock().await.contains_key( &id ), "tool_count": state.engine.session_tools( id ).len() } ) ) )
		},
		Err( error ) => Err( ApiError( error ) ),
	}
}

// 撤销或恢复后，同一位置可能已换图。标记只用于发现过期预览，档案检查仍由路由负责。
use aetherisle_store::preview_tag as image_tag;

// 工具的图文块按原顺序交给页面。历史只有预览标记，实时事件只带当前结果。
fn tool_parts( media: aetherisle_core::ToolMedia, live: bool ) -> Vec< serde_json::Value > {
	let mut parts = Vec::new();
	for part in media.parts {
		match part {
			aetherisle_core::ToolPart::Text( text ) => parts.push( json!( { "type": "text", "text": text } ) ),
			aetherisle_core::ToolPart::Image( InputAttachment::Image { mime_type, data } ) => {
				let mut image = json!( { "type": "image", "mime_type": mime_type } );
				if live { image["data"] = json!( data ); } else { image["tag"] = json!( image_tag( &data ) ); }
				parts.push( image );
			},
			_ => (),
		}
	}
	parts
}

fn web_event( event: &AgentEvent ) -> Result< String, serde_json::Error > {
	if let AgentEvent::ToolFinished { call_id, name, output } = event
		&& let Some( media ) = aetherisle_core::ToolMedia::parse( &output.content ) {
		return serde_json::to_string( &json!( { "type": "tool_finished", "call_id": call_id, "name": name,
			"output": { "is_error": output.is_error, "content": media.text(), "parts": tool_parts( media, true ) } } ) );
	}
	serde_json::to_string( event )
}

async fn session_image(
	State( state ): State< Arc< ChatState > >,
	Path( ( id, index, slot, tag ) ): Path< ( SessionId, u32, usize, String ) >,
) -> Result< Json< serde_json::Value >, ApiError > {
	let message = match state.store.message_at( id, index ).await {
		Ok( message ) => message,
		Err( error ) => return Err( ApiError( error ) ),
	};
	let media;
	let attachment = match &message {
		aetherisle_core::Message::UserRich { attachments, .. } => attachments.get( slot ),
		aetherisle_core::Message::Tool { content, .. } => {
			media = aetherisle_core::ToolMedia::parse( content );
			media.as_ref().and_then( |value| value.images().nth( slot ) )
		},
		_ => None,
	};
	if let Some( InputAttachment::Image { mime_type, data } ) = attachment
		&& matches!( mime_type.as_str(), "image/png" | "image/jpeg" | "image/webp" | "image/gif" )
		&& !data.is_empty() && data.len() <= 12 * 1024 * 1024 && !data.starts_with( "sha256:" ) && image_tag( data ) == tag {
		return Ok( Json( json!( { "mime_type": mime_type, "data": data } ) ) );
	}
	Err( ApiError( AgentError::NotFound( "图片不可用或会话内容已变化".into() ) ) )
}

fn display_messages( messages: Vec< aetherisle_core::Message > ) -> Vec< serde_json::Value > {
	messages.into_iter().map( |message| match message {
		aetherisle_core::Message::AssistantRich { content, tool_calls, .. } => json!( { "role": "assistant", "content": content, "tool_calls": tool_calls } ),
		aetherisle_core::Message::UserRich { content, attachments } => {
			let attachments: Vec< _ > = attachments.into_iter().map( |attachment| match attachment {
				InputAttachment::Image { mime_type, data } => json!( { "type": "image", "mime_type": mime_type, "tag": image_tag( &data ) } ),
				InputAttachment::Audio { format, .. } => json!( { "type": "audio", "format": format } ),
				InputAttachment::Text { name, .. } => json!( { "type": "text", "name": name } ),
				InputAttachment::Video { name, mime_type, .. } => json!( { "type": "video", "name": name, "mime_type": mime_type } ),
				InputAttachment::Document { mime_type, name, .. } => json!( { "type": "document", "mime_type": mime_type, "name": name } ),
			} ).collect();
			json!( { "role": "user_rich", "content": content, "attachments": attachments } )
		},
		aetherisle_core::Message::Tool { tool_call_id, name, content, is_error } => {
			let mut item = json!( { "role": "tool", "name": name, "tool_call_id": tool_call_id, "is_error": is_error } );
			if let Some( media ) = aetherisle_core::ToolMedia::parse( &content ) {
				item["content"] = json!( media.text() );
				item["parts"] = json!( tool_parts( media, false ) );
			} else { item["content"] = json!( content ); }
			item
		},
		other => json!( other ),
	} ).collect()
}

async fn run_turn( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, headers: HeaderMap, Json( mut request ): Json< TurnRequest > ) -> Result< impl IntoResponse, ApiError > {
	if let Some( revision ) = request.draft && let Err( error ) = drafts::resolve( &state, id, revision, &mut request.text, &mut request.attachments ).await { return Err( error ); }
	if request.text.trim().is_empty() && request.attachments.is_empty() { return Err( ApiError( AgentError::InvalidInput( "提问和附件不能同时为空".into() ) ) ); }
	let model = match RequestModel::load( &state, id, &headers, request.revision ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	request.attachments = match crate::attachments::prepare( request.attachments, &model.engine, state.shutdown.child_token() ).await { Ok( files ) => files, Err( error ) => return Err( ApiError( error ) ) };
	if let Err( error ) = model.engine.validate_input( &request.text, &request.attachments ) { return Err( ApiError( error ) ); }
	spawn_turn( state, id, PendingInput::Direct( request ), model ).await
}

async fn spawn_turn( state: Arc< ChatState >, id: SessionId, input: PendingInput, model: RequestModel ) -> Result< Response, ApiError > {
	if state.shutdown.is_cancelled() { return Err( ApiError( AgentError::Busy( "服务正在关闭".into() ) ) ); }
	if let Err( error ) = state.store.load_messages( id ).await { return Err( ApiError( error ) ); }
	let cancel = state.shutdown.child_token();
	let identity = Uuid::new_v4();
	{
		let mut active = state.active.lock().await;
		if active.contains_key( &id ) { return Err( ApiError( AgentError::Busy( "此会话正在运行，请先停止或等待完成".into() ) ) ); }
		// 和切换服务使用同一把锁，检查与登记回合之间不能更换投递地址。
		if let Err( error ) = model.check( &state, id ).await { return Err( error ); }
		active.insert( id, ActiveTurn { identity, cancel: cancel.clone() } );
	}
	let ( sender, receiver ) = mpsc::channel( 64 );
	let task_state = state.clone();
	let task_cancel = cancel.clone();
	state.tasks.spawn( async move {
		let result = match input { PendingInput::Direct( request ) => model.engine.run_input( id, &request.text, &request.attachments, request.draft, sender, task_cancel ).await, PendingInput::Queue( entry ) => model.engine.run_queued_turn( id, &entry, sender, task_cancel ).await };
		if let Err( error ) = result && !matches!( error, AgentError::Cancelled ) { eprintln!( "会话 {id}：{error}" ); }
		let mut active = task_state.active.lock().await;
		if matches!( active.get( &id ), Some( turn ) if turn.identity == identity ) { active.remove( &id ); }
	} );
	// 桌面窗口由宿主管理生命周期。页面重建时继续接收引擎事件，结果仍写入同一个会话。
	// 用户按停止或关闭宿主时仍取消原回合。普通浏览器维持断开即取消的行为。
	let stream = if state.desktop {
		let ( output, visible ) = mpsc::channel( 64 );
		let mut receiver = receiver;
		state.tasks.spawn( async move {
			while let Some( event ) = receiver.recv().await {
				if !output.is_closed() { let _sent = output.send( event ).await; }
			}
		} );
		EventStream { incoming: ReceiverStream::new( visible ), cancel: cancel.child_token() }
	} else { EventStream { incoming: ReceiverStream::new( receiver ), cancel } };
	Ok( Sse::new( stream ).keep_alive( KeepAlive::new().interval( Duration::from_secs( 10 ) ).text( "keep-alive" ) ).into_response() )
}

async fn cancel_turn( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId > ) -> Json< serde_json::Value > {
	let active = state.active.lock().await;
	if let Some( turn ) = active.get( &id ) {
		turn.cancel.cancel();
		Json( json!( { "cancel_requested": true } ) )
	} else {
		Json( json!( { "cancel_requested": false } ) )
	}
}

struct EventStream {
	incoming: ReceiverStream< AgentEvent >,
	cancel: CancellationToken,
}

impl Stream for EventStream {
	type Item = Result< Event, Infallible >;

	fn poll_next( mut self: Pin< &mut Self >, context: &mut Context< '_ > ) -> Poll< Option< Self::Item > > {
		match Pin::new( &mut self.incoming ).poll_next( context ) {
			Poll::Ready( Some( event ) ) => {
				let data = match web_event( &event ) {
					Ok( data ) => data,
					Err( _ ) => {
						self.cancel.cancel();
						"{\"type\":\"transport_error\",\"message\":\"无法编码回合事件\"}".into()
					},
				};
				Poll::Ready( Some( Ok( Event::default().data( data ) ) ) )
			},
			Poll::Ready( None ) => Poll::Ready( None ),
			Poll::Pending => Poll::Pending,
		}
	}
}

impl Drop for EventStream {
	fn drop( &mut self ) { self.cancel.cancel(); }
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	use async_trait::async_trait;
	use futures_util::StreamExt;
	use aetherisle_core::{ EngineOptions, Message, ModelProvider, ModelResponse, ToolCall, ToolExecutor, ToolOutput, ToolSpec };

	struct TestModel;
	struct NoTools;

	#[ async_trait ]
	impl ModelProvider for TestModel {
		async fn complete( &self, messages: &[ Message ], _tools: &[ ToolSpec ], events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken ) -> Result< ModelResponse, AgentError > {
			if messages.iter().rev().any( | message | matches!( message, Message::User { content } if content == "hold" ) ) {
				if events.send( AgentEvent::TextDelta { text: "等待取消".into() } ).await.is_err() { return Err( AgentError::Cancelled ); }
				cancel.cancelled().await;
				return Err( AgentError::Cancelled );
			}
			for text in [ "已", " 回复" ] {
				if events.send( AgentEvent::TextDelta { text: text.into() } ).await.is_err() { return Err( AgentError::Cancelled ); }
			}
			Ok( ModelResponse { content: "已 回复".into(), tool_calls: Vec::new(), usage: Some( aetherisle_core::ModelUsage { input_tokens: Some( 10 ), output_tokens: Some( 2 ), ..aetherisle_core::ModelUsage::default() } ), reasoning: Vec::new() } )
		}
	}

	#[ async_trait ]
	impl ToolExecutor for NoTools {
		fn specifications( &self ) -> Vec< ToolSpec > { Vec::new() }
		async fn execute( &self, _session: SessionId, _call: &ToolCall, _cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > { Err( AgentError::Tool( "测试没有工具".into() ) ) }
	}

	async fn wait_idle( state: &WebState, session: SessionId ) -> Result< (), String > {
		match tokio::time::timeout( Duration::from_secs( 3 ), async {
			loop {
				if !state.active.lock().await.contains_key( &session ) { break; }
				tokio::time::sleep( Duration::from_millis( 10 ) ).await;
			}
		} ).await { Ok( () ) => Ok( () ), Err( error ) => Err( error.to_string() ) }
	}

	#[ tokio::test ]
	async fn http_session_stream_cancel_disconnect_and_origin() -> Result< (), String > {
		let folder = std::env::temp_dir().join( format!( "hermes-app-http-{}", Uuid::new_v4() ) );
		if let Err( error ) = std::fs::create_dir_all( &folder ) { return Err( error.to_string() ); }
		let store = match SqliteStore::open( folder.join( "state.db" ) ) { Ok( store ) => Arc::new( store ), Err( error ) => return Err( error.to_string() ) };
		let engine = Arc::new( Engine::new( Arc::new( TestModel ), Arc::new( NoTools ), store.clone(), EngineOptions::default() ) );
		let shutdown = CancellationToken::new();
		let accounts = match aetherisle_runtime::AccountService::new( folder.clone() ) { Ok( accounts ) => accounts, Err( error ) => return Err( error.to_string() ) };
		let chat = Arc::new( ChatState { desktop: false, engine, store, model: "test".into(), workspace: folder.to_string_lossy().into_owned(), active: Mutex::new( HashMap::new() ), shutdown: shutdown.clone(), tasks: TaskTracker::new(), personal: None, profile_name: "default".into() } );
		let state = Arc::new( WebState { chat, interactions: Arc::new( aetherisle_runtime::InteractionHub::default() ), home: folder.clone(), profile_root: folder.clone(), accounts, models: None } );
		let listener = match TcpListener::bind( "127.0.0.1:0" ).await { Ok( listener ) => listener, Err( error ) => return Err( error.to_string() ) };
		let address = match listener.local_addr() { Ok( address ) => address, Err( error ) => return Err( error.to_string() ) };
		let server_cancel = shutdown.clone();
		let app = routes( state.clone(), RequestPolicy { authorities: vec![ address.to_string() ] } );
		let server = tokio::spawn( async move { axum::serve( listener, app ).with_graceful_shutdown( server_cancel.cancelled_owned() ).await } );
		let base = format!( "http://{address}" );
		let client = match reqwest::Client::builder().no_proxy().timeout( Duration::from_secs( 5 ) ).build() { Ok( client ) => client, Err( error ) => return Err( error.to_string() ) };
		let response = match client.get( &base ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( response.status(), StatusCode::OK );
		assert!( response.headers().contains_key( header::CONTENT_SECURITY_POLICY ) );
		let html = match response.text().await { Ok( html ) => html, Err( error ) => return Err( error.to_string() ) };
		assert!( html.contains( "今天，想从哪里开始" ) );
		assert!( html.contains( "src=\"/markdown-it.js\"" ) && html.contains( "src=\"/markdown.js\"" ) );
		for ( path, expected, content_type ) in [ ( "markdown-it.js", MARKDOWN_IT, "text/javascript; charset=utf-8" ), ( "markdown.js", MARKDOWN, "text/javascript; charset=utf-8" ), ( "markdown-it.LICENSE", MARKDOWN_IT_LICENSE, "text/plain; charset=utf-8" ) ] {
			let response = match client.get( format!( "{base}/{path}" ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
			assert_eq!( response.status(), StatusCode::OK );
			assert_eq!( header_text( response.headers(), "content-type" ), Some( content_type ) );
			let source = match response.text().await { Ok( source ) => source, Err( error ) => return Err( error.to_string() ) };
			assert_eq!( source, expected );
		}
		for ( header_name, value ) in [ ( "origin", "https://attacker.example" ), ( "host", "attacker.example" ), ( "sec-fetch-site", "cross-site" ) ] {
			let response = match client.get( format!( "{base}/api/sessions" ) ).header( header_name, value ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
			assert_eq!( response.status(), StatusCode::FORBIDDEN );
		}
		let response = match client.post( format!( "{base}/api/sessions" ) ).json( &json!( { "title": "HTTP 测试" } ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( response.status(), StatusCode::CREATED );
		let session: aetherisle_core::Session = match response.json().await { Ok( session ) => session, Err( error ) => return Err( error.to_string() ) };
		let turns = format!( "{base}/api/sessions/{}/turns", session.id );
		let response = match client.post( &turns ).json( &json!( { "text": "你好" } ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( response.status(), StatusCode::OK );
		let stream = match response.text().await { Ok( text ) => text, Err( error ) => return Err( error.to_string() ) };
		assert!( stream.contains( "\"type\":\"text_delta\"" ) );
		assert_eq!( stream.matches( "\"type\":\"completed\"" ).count(), 1 );
		let messages = match state.store.load_messages( session.id ).await { Ok( messages ) => messages, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( messages.len(), 2 );
		assert!( matches!( &messages[ 1 ], Message::Assistant { content, .. } if content == "已 回复" ) );
		if let Err( error ) = wait_idle( &state, session.id ).await { return Err( error ); }
		let response = match client.get( format!( "{base}/api/sessions/{}/usage", session.id ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		let usage: serde_json::Value = match response.json().await { Ok( usage ) => usage, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( usage[ "requests_with_usage" ], 1 );
		assert_eq!( usage[ "usage" ][ "input_tokens" ], 10 );
		let response = match client.post( format!( "{base}/api/sessions/{}/rename", session.id ) ).json( &json!( { "title": "HTTP 改名" } ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( response.status(), StatusCode::OK );
		let response = match client.post( format!( "{base}/api/sessions/{}/fork", session.id ) ).json( &json!( { "title": "HTTP 分支", "through": 2 } ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( response.status(), StatusCode::CREATED );
		let child: aetherisle_core::Session = match response.json().await { Ok( child ) => child, Err( error ) => return Err( error.to_string() ) };
		let response = match client.post( format!( "{base}/api/sessions/{}/archive", child.id ) ).json( &json!( { "archived": true } ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( response.status(), StatusCode::OK );
		let response = match client.post( format!( "{base}/api/sessions/{}/turns", child.id ) ).json( &json!( { "text": "附件", "attachments": [ { "type": "image", "mime_type": "image/png", "data": "c2VudGluZWw=" } ] } ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		let body = match response.text().await { Ok( body ) => body, Err( error ) => return Err( error.to_string() ) };
		assert!( body.contains( "\"type\":\"completed\"" ) );
		if let Err( error ) = wait_idle( &state, child.id ).await { return Err( error ); }
		let response = match client.get( format!( "{base}/api/sessions/{}/messages", child.id ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		let view = match response.text().await { Ok( view ) => view, Err( error ) => return Err( error.to_string() ) };
		assert!( view.contains( "user_rich" ) && view.contains( "image/png" ) && !view.contains( "c2VudGluZWw=" ) );
		let history: serde_json::Value = match serde_json::from_str( &view ) { Ok( value ) => value, Err( error ) => return Err( error.to_string() ) };
		let Some( rows ) = history["messages"].as_array() else { return Err( "未返回消息".into() ); };
		let Some( index ) = rows.iter().position( |row| row["role"] == "user_rich" ) else { return Err( "未返回图片".into() ); };
		let Some( tag ) = rows[index]["attachments"][0]["tag"].as_str() else { return Err( "缺少预览标记".into() ); };
		let images = format!( "{base}/api/sessions/{}/images/{index}", child.id );
		for suffix in [ "0/expired".to_owned(), format!( "1/{tag}" ) ] {
			let response = match client.get( format!( "{images}/{suffix}" ) ).send().await { Ok( value ) => value, Err( error ) => return Err( error.to_string() ) };
			assert_eq!( response.status(), StatusCode::NOT_FOUND );
		}
		let response = match client.get( format!( "{images}/0/{tag}" ) ).send().await { Ok( value ) => value, Err( error ) => return Err( error.to_string() ) };
		let image: serde_json::Value = match response.json().await { Ok( value ) => value, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( image, json!( { "mime_type": "image/png", "data": "c2VudGluZWw=" } ) );
		let response = match client.get( format!( "{base}/api/sessions/{}/export", child.id ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		assert!( response.headers().contains_key( header::CONTENT_DISPOSITION ) );
		let backup = match response.text().await { Ok( backup ) => backup, Err( error ) => return Err( error.to_string() ) };
		assert!( backup.contains( "hermes-rust-session-v1" ) && backup.contains( "c2VudGluZWw=" ) );
		let response = match client.post( &turns ).json( &json!( { "text": "hold" } ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		let mut stream = response.bytes_stream();
		match stream.next().await { Some( Ok( _ ) ) => {}, _ => return Err( "未收到开始事件".into() ) }
		let response = match client.post( &turns ).json( &json!( { "text": "重复请求" } ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( response.status(), StatusCode::CONFLICT );
		let response = match client.post( format!( "{base}/api/sessions/{}/cancel", session.id ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		assert_eq!( response.status(), StatusCode::OK );
		let mut tail = Vec::new();
		while let Some( chunk ) = stream.next().await {
			match chunk { Ok( bytes ) => tail.extend_from_slice( &bytes ), Err( error ) => return Err( error.to_string() ) }
		}
		assert!( String::from_utf8_lossy( &tail ).contains( "\"type\":\"cancelled\"" ) );
		if let Err( error ) = wait_idle( &state, session.id ).await { return Err( error ); }
		let response = match client.post( &turns ).json( &json!( { "text": "hold" } ) ).send().await { Ok( response ) => response, Err( error ) => return Err( error.to_string() ) };
		let mut stream = response.bytes_stream();
		match stream.next().await { Some( Ok( _ ) ) => {}, _ => return Err( "未收到断线测试开始事件".into() ) }
		drop( stream );
		if let Err( error ) = wait_idle( &state, session.id ).await { return Err( error ); }
		shutdown.cancel();
		state.tasks.close();
		state.tasks.wait().await;
		match server.await { Ok( Ok( () ) ) => {}, Ok( Err( error ) ) => return Err( error.to_string() ), Err( error ) => return Err( error.to_string() ) }
		drop( state );
		if folder.parent() == Some( std::env::temp_dir().as_path() ) && let Err( error ) = std::fs::remove_dir_all( &folder ) { return Err( error.to_string() ); }
		Ok( () )
	}

	// 验证个人版只开放聊天接口，网页切换的位置也能由终端从同一份配置中恢复。
	// ND-Astralan · 本地模拟多模型服务，测试不需要真实权重、外网或用户档案。
	#[ tokio::test ]
	async fn offline_profile_and_model_switch() {
		let folder = std::env::temp_dir().join( format!( "aetherisle-offline-{}", Uuid::new_v4() ) );
		let layout = crate::personal::Layout::new( folder.clone(), None );
		let Ok( ( config, mut saved ) ) = crate::personal::Personal::open( &layout, true, None, false, false, None, None ).await else { panic!( "离线档案" ) };
		assert!( config.model.is_empty() && config.base_url.is_empty() );
		let Ok( ( engine, store ) ) = aetherisle_runtime::build_personal_engine( &config, &folder ).await else { panic!( "离线引擎" ) };
		assert!( matches!( store.list_sessions().await, Ok( list ) if list.is_empty() ) );
		let Ok( first ) = store.create_session( ".", "离线记录" ).await else { panic!( "创建会话" ) };
		saved.preferences.plain = true;
		assert!( saved.remember( first.id ).is_ok() );
		let state = Arc::new( ChatState {
			desktop: false, engine, store, model: String::new(), workspace: ".".into(), profile_name: "测试".into(),
			active: Mutex::new( HashMap::new() ), shutdown: CancellationToken::new(), tasks: TaskTracker::new(), personal: Some( Mutex::new( saved ) ),
		} );
		let turn = || TurnRequest { draft: None, text: "未发送的草稿".into(), attachments: Vec::new(), revision: None };
		assert!( matches!( run_turn( State( state.clone() ), Path( first.id ), HeaderMap::new(), Json( turn() ) ).await, Err( ApiError( AgentError::InvalidInput( _ ) ) ) ) );
		assert!( matches!( state.store.load_messages( first.id ).await, Ok( entries ) if entries.is_empty() ) );
		let Ok( listener ) = TcpListener::bind( "127.0.0.1:0" ).await else { panic!( "监听" ) };
		let Ok( address ) = listener.local_addr() else { panic!( "地址" ) };
		let app = Router::new().route( "/v1/models", get( |headers: HeaderMap| async move {
			assert!( headers.get( "authorization" ).is_none() );
			Json( json!( { "data": [ { "id": "b" }, { "id": "a" }, { "id": "a" }, { "id": "" } ] } ) )
		} ) );
		let server = tokio::spawn( async move { axum::serve( listener, app ).await } );
		let source = json!( { "provider": "local", "port": address.port() } );
		let Ok( request ) = serde_json::from_value( source.clone() ) else { panic!( "模型来源" ) };
		assert!( matches!( personal_models::models( State( state.clone() ), Json( request ) ).await, Ok( Json( data ) ) if data[ "models" ] == json!( [ "a", "b" ] ) ) );
		assert!( aetherisle_runtime::discover_local_model( &format!( "http://{address}/v1" ) ).await.is_err() );
		let selection = |provider: serde_json::Value, model: &str, revision: serde_json::Value, confirm: bool| {
			match serde_json::from_value( json!( { "source": provider, "model": model, "revision": revision, "confirm": confirm } ) ) {
				Ok( value ) => Json( value ), Err( error ) => panic!( "{error}" ),
			}
		};
		let Ok( Json( data ) ) = personal_models::connect( State( state.clone() ), selection( source.clone(), "b", json!( null ), false ) ).await else { panic!( "挂载模型" ) };
		assert!( data[ "revision" ].is_string() && data[ "preferences" ][ "plain" ] == true );
		assert!( matches!( run_turn( State( state.clone() ), Path( first.id ), HeaderMap::new(), Json( turn() ) ).await, Err( ApiError( AgentError::Busy( _ ) ) ) ) );
		let other = json!( { "provider": "local", "port": 1 } );
		assert!( personal_models::connect( State( state.clone() ), selection( other.clone(), "a", data[ "revision" ].clone(), false ) ).await.is_err() );
		assert!( personal_models::connect( State( state.clone() ), selection( source, "a", json!( null ), true ) ).await.is_err() );
		assert!( matches!( state.engine.runtime_info(), Ok( info ) if info[ "model" ] == "b" ) );
		assert!( personal_models::connect( State( state.clone() ), selection( other, "a", data[ "revision" ].clone(), true ) ).await.is_ok() );
		server.abort();
		// 在服务未启动的端口重新打开档案，配置、历史与偏好都应保留。
		assert!( state.engine.shutdown().await.is_ok() );
		drop( state );
		let Ok( ( config, saved ) ) = crate::personal::Personal::open( &layout, true, None, false, false, None, None ).await else { panic!( "重开" ) };
		assert_eq!( config.base_url, "http://127.0.0.1:1/v1" );
		assert!( config.model == "a" && saved.session == Some( first.id ) && saved.preferences.plain );
		let Ok( ( engine, store ) ) = aetherisle_runtime::build_personal_engine( &config, &folder ).await else { panic!( "重新装配" ) };
		assert!( matches!( store.list_sessions().await, Ok( list ) if list.len() == 1 && list[ 0 ].title == "离线记录" ) );
		assert!( matches!( store.load_messages( first.id ).await, Ok( entries ) if entries.is_empty() ) );
		assert!( engine.shutdown().await.is_ok() );
		drop( ( engine, store ) );
		assert!( std::fs::remove_dir_all( folder ).is_ok() );
	}

	#[ tokio::test ]
	async fn personal_web_resume_and_routes() {
		let folder = std::env::temp_dir().join( format!( "aetherisle-web-{}", Uuid::new_v4() ) );
		assert!( std::fs::create_dir( &folder ).is_ok() );
		let layout = crate::personal::Layout {
			identity: Some( ( Uuid::new_v4(), "星澜".into() ) ), ..crate::personal::Layout::new( folder.clone(), None )
		};
		let Ok( ( _, settings ) ) = crate::personal::Personal::open( &layout, true, None, true, false, Some( "http://127.0.0.1:8081/v1".into() ), Some( "fixture".into() ) ).await else { panic!( "配置" ) };
		let Ok( store ) = SqliteStore::open( folder.join( "state.db" ) ) else { panic!( "数据库" ) };
		let store = Arc::new( store );
		let Ok( first ) = store.create_session( ".", "终端会话" ).await else { panic!( "会话" ) };
		let engine = Arc::new( Engine::new( Arc::new( TestModel ), Arc::new( NoTools ), store.clone(), EngineOptions::default() ) );
		let shutdown = CancellationToken::new();
		let state = Arc::new( ChatState {
			desktop: false, engine, store, model: "fixture".into(), workspace: ".".into(), profile_name: "星澜".into(),
			active: Mutex::new( HashMap::new() ), shutdown: shutdown.clone(), tasks: TaskTracker::new(), personal: Some( Mutex::new( settings ) ),
		} );
		let Ok( listener ) = TcpListener::bind( "127.0.0.1:0" ).await else { panic!( "监听" ) };
		let Ok( address ) = listener.local_addr() else { panic!( "地址" ) };
		let app = protect( chat_routes( state ), RequestPolicy { authorities: vec![ address.to_string() ] } );
		let signal = shutdown.clone();
		let server = tokio::spawn( async move { axum::serve( listener, app ).with_graceful_shutdown( signal.cancelled_owned() ).await } );
		let base = format!( "http://{address}" );
		let Ok( client ) = reqwest::Client::builder().no_proxy().timeout( Duration::from_secs( 5 ) ).build() else { panic!( "客户端" ) };
		let Ok( page ) = client.get( &base ).send().await else { panic!( "页面" ) };
		assert!( matches!( page.text().await, Ok( html ) if html.contains( "data-mode=\"personal\"" ) ) );
		let preferences = format!( "{base}/api/personal/preferences" );
		assert!( matches!( client.post( &preferences ).json( &json!( { "plain": true, "ctrl_enter": true, "model": "other" } ) ).send().await, Ok( r ) if !r.status().is_success() ) );
		let Ok( response ) = client.post( &preferences ).json( &json!( { "plain": true, "ctrl_enter": true } ) ).send().await else { panic!( "保存偏好" ); };
		assert_eq!( response.status(), StatusCode::NO_CONTENT );
		let Some( revision ) = response.headers().get( "x-aetherisle-revision" ).cloned() else { panic!( "缺少新配置版本" ); };
		for route in [ "accounts", "tools", "settings", "interactions" ] {
			assert!( matches!( client.get( format!( "{base}/api/{route}" ) ).send().await, Ok( response ) if response.status() == StatusCode::NOT_FOUND ) );
		}
		let url = format!( "{base}/api/sessions" );
		// 不联系外部模型，直接核对便携路由、库中的原文和版本所属会话。
		async fn read_json( request: reqwest::RequestBuilder ) -> serde_json::Value {
			let Ok( response ) = request.send().await else { panic!( "请求失败" ) };
			assert!( response.status().is_success(), "{} {}", response.status(), response.url() );
			match response.json().await { Ok( data ) => data, Err( error ) => panic!( "{error}" ) }
		}
		let archive = json!( { "format": "hermes-rust-session-v1", "session": { "title": "导入副本" },
			"messages": [ { "role": "user", "content": "全文搜寻测试" }, { "role": "assistant", "content": "收到", "tool_calls": [] } ] } );
		let item = read_json( client.post( format!( "{url}/import" ) ).json( &json!( { "archive": archive } ) ) ).await;
		let Some( id ) = item[ "id" ].as_str() else { panic!( "导入失败" ) };
		let results = read_json( client.post( format!( "{url}/search" ) ).json( &json!( { "query": "全文搜寻" } ) ) ).await;
		assert_eq!( results[ 0 ][ "id" ], id );
		let context = read_json( client.get( format!( "{url}/{id}/context" ) ) ).await;
		assert_eq!( context[ "messages" ], 2 );
		let undone = read_json( client.post( format!( "{url}/{id}/undo" ) ).json( &json!( { "turns": 1 } ) ) ).await;
		assert_eq!( undone[ "remaining_messages" ], 0 );
		assert!( undone.get( "input" ).is_none() && undone.get( "prompt" ).is_none() );
		let versions = read_json( client.get( format!( "{url}/{id}/revisions" ) ) ).await;
		assert!( versions[ 0 ][ "message_count" ] == 2 && versions[ 0 ].get( "messages" ).is_none() );
		let Some( rev ) = versions[ 0 ][ "id" ].as_str() else { panic!( "版本丢失" ) };
		let restore = |source: &str| client.post( format!( "{url}/{source}/revisions/{rev}/restore" ) ).json( &json!( { "title": "恢复副本" } ) );
		assert!( matches!( restore( &first.id.to_string() ).send().await, Ok( r ) if r.status() == StatusCode::NOT_FOUND ) );
		let restored = read_json( restore( id ) ).await;
		let Some( copy ) = restored[ "id" ].as_str() else { panic!( "恢复失败" ) };
		assert_ne!( copy, id );
		assert_eq!( read_json( client.get( format!( "{url}/{copy}/messages" ) ) ).await[ "messages" ], archive[ "messages" ] );
		assert_eq!( read_json( client.get( format!( "{url}/{id}/messages" ) ) ).await[ "messages" ], json!( [] ) );
		let queue = format!( "{url}/{id}/queue" );
		let rejected = client.post( &queue ).header( "x-aiws-revision", Uuid::new_v4().to_string() ).json( &json!( { "text": "旧页面", "mode": "steer" } ) ).send().await;
		assert!( matches!( rejected, Ok( response ) if response.status() == StatusCode::CONFLICT ) );
		read_json( client.post( &queue ).header( "x-aetherisle-revision", revision.clone() ).json( &json!( { "text": "先别发送", "mode": "queue" } ) ) ).await;
		let list = read_json( client.get( &queue ) ).await;
		let Some( entry ) = list[ 0 ][ "id" ].as_str() else { panic!( "未加入队列" ) };
		let stale = client.post( format!( "{queue}/{entry}/run" ) ).header( "x-aiws-revision", Uuid::new_v4().to_string() ).json( &json!( {} ) ).send().await;
		assert!( matches!( stale, Ok( response ) if response.status() == StatusCode::CONFLICT ) );
		assert_eq!( read_json( client.get( &queue ) ).await[ 0 ][ "text" ], "先别发送" );
		let edit = client.post( format!( "{queue}/{entry}/edit" ) ).header( "x-aetherisle-revision", revision ).json( &json!( { "text": "校订后仍待发", "expected_text": "先别发送" } ) );
		assert_eq!( read_json( edit ).await[ "updated" ], true );
		assert_eq!( read_json( client.get( &queue ) ).await[ 0 ][ "text" ], "校订后仍待发" );
		assert!( matches!( client.post( &url ).json( &json!( { "title": "网页会话" } ) ).send().await, Ok( response ) if response.status() == StatusCode::CREATED ) );
		let Ok( saved ) = std::fs::read( folder.join( "personal.json" ) ) else { panic!( "交互位置" ) };
		// 来信与链接不会抢走本机正在看的会话，也不能由发件人直接指定某个工作区。
		let mail = format!( "{base}/api/personal/social/messages" );
		let rooms = format!( "{base}/api/personal/workspaces" );
		let mut input = json!( { "channel": "example-chat", "instance": "bot", "sender": "visitor",
			"message_id": "1", "text": "默认工作区", "display_name": "访客" } );
		let session = read_json( client.post( &mail ).json( &input ) ).await;
		let Some( peer ) = session[ "id" ].as_str() else { panic!( "社交会话" ); };
		input[ "workspace_id" ] = json!( "default" );
		assert!( matches!( client.post( &mail ).json( &input ).send().await, Ok( r ) if r.status().is_client_error() ) );
		let inbox = read_json( client.get( &url ) ).await;
		assert_eq!( inbox[ "social" ][ 0 ][ "id" ], peer );
		assert!( inbox[ "social" ][ 0 ][ "link_id" ].is_null() && !inbox.to_string().contains( "visitor" ) );
		let link = read_json( client.post( &rooms ).json( &json!( { "action": "link", "session": peer, "workspace_id": "default" } ) ) ).await;
		let panel = read_json( client.get( format!( "{base}/api/personal/tasks" ) ) ).await;
		assert_eq!( panel[ "social" ][ 0 ][ "link_id" ], link[ "id" ] );
		assert_eq!( panel[ "tasks" ], json!( [] ) );
		read_json( client.post( &rooms ).json( &json!( { "action": "unlink", "session": peer, "link_id": link[ "id" ] } ) ) ).await;
		let history = read_json( client.get( format!( "{url}/{peer}/messages" ) ) ).await;
		assert_eq!( history[ "messages" ][ 0 ][ "incoming" ], true );
		assert_eq!( history[ "messages" ][ 0 ][ "content" ], "默认工作区" );
		assert!( matches!( client.get( format!( "{url}/{}/messages", first.id ) ).send().await, Ok( response ) if response.status().is_success() ) );
		assert!( matches!( client.post( format!( "{url}/{}/select", Uuid::new_v4() ) ).json( &json!( {} ) ).send().await, Ok( response ) if response.status() == StatusCode::NOT_FOUND ) );
		assert!( matches!( std::fs::read( folder.join( "personal.json" ) ), Ok( bytes ) if bytes == saved ) );
		assert!( matches!( client.post( format!( "{url}/{}/select", first.id ) ).json( &json!( {} ) ).send().await, Ok( response ) if response.status().is_success() ) );
		assert!( matches!( crate::personal::Personal::open( &layout, true, None, false, false, None, None ).await, Ok( ( _, settings ) ) if settings.session == Some( first.id ) && settings.preferences.plain && settings.preferences.ctrl_enter ) );
		shutdown.cancel();
		assert!( matches!( server.await, Ok( Ok( () ) ) ) );
		assert!( std::fs::remove_dir_all( folder ).is_ok() );
	}

	fn headers( host: &str, origin: Option< &str >, site: Option< &str > ) -> Result< HeaderMap, Box< dyn std::error::Error > > {
		let mut headers = HeaderMap::new();
		let host = match HeaderValue::from_str( host ) { Ok( value ) => value, Err( error ) => return Err( Box::new( error ) ) };
		headers.insert( header::HOST, host );
		if let Some( value ) = origin {
			let value = match HeaderValue::from_str( value ) { Ok( value ) => value, Err( error ) => return Err( Box::new( error ) ) };
			headers.insert( header::ORIGIN, value );
		}
		if let Some( value ) = site {
			let value = match HeaderValue::from_str( value ) { Ok( value ) => value, Err( error ) => return Err( Box::new( error ) ) };
			headers.insert( "sec-fetch-site", value );
		}
		Ok( headers )
	}

	#[ test ]
	fn rejects_cross_site_and_rebinding_authorities() -> Result< (), Box< dyn std::error::Error > > {
		let policy = RequestPolicy { authorities: vec![ "127.0.0.1:8080".into(), "localhost:8080".into() ] };
		for ( host, origin, site, allowed ) in [
			( "127.0.0.1:8080", Some( "http://127.0.0.1:8080" ), Some( "same-origin" ), true ),
			( "localhost:8080", None, Some( "none" ), true ),
			( "127.0.0.1:8080", Some( "https://attacker.example" ), None, false ),
			( "attacker.example:8080", Some( "http://attacker.example:8080" ), None, false ),
			( "127.0.0.1:8080", Some( "http://127.0.0.1:9999" ), None, false ),
			( "127.0.0.1:8080", None, Some( "cross-site" ), false ),
			( "127.0.0.1:8080", None, Some( "same-site" ), false ),
		] {
			let headers = match headers( host, origin, site ) { Ok( headers ) => headers, Err( error ) => return Err( error ) };
			assert_eq!( request_allowed( &headers, &policy ), allowed, "host={host}" );
		}
		Ok( () )
	}

	#[ tokio::test ]
	async fn disconnected_event_stream_cancels_turn() {
		let cancel = CancellationToken::new();
		let ( _sender, receiver ) = mpsc::channel( 1 );
		drop( EventStream { incoming: ReceiverStream::new( receiver ), cancel: cancel.clone() } );
		assert!( cancel.is_cancelled() );
	}
}

