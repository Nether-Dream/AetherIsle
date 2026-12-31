//! ::  Project Path  ->  AetherIsle :: crates/app/src/web/portable.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-20
//! 同一窗口切换整个档案。先准备新引擎，成功后再切换请求入口。
use super::*;
use crate::personal::{ Layout, Personal };
use aetherisle_runtime::PortableProfile;
use tokio::sync::RwLock;
use tower::ServiceExt;

struct Instance {
	chat: Arc< ChatState >,
	router: Router,
	id: Option< Uuid >,
	root: std::path::PathBuf,
}

impl Instance {
	async fn new( chat: Arc< ChatState > ) -> Self {
		let ( id, root ) = match &chat.personal {
			Some( saved ) => { let saved = saved.lock().await; ( saved.agent_id, saved.root.clone() ) },
			None => ( None, std::path::PathBuf::new() ),
		};
		Self { router: chat_routes( chat.clone() ), chat, id, root }
	}

	fn check( &self, headers: &HeaderMap ) -> Result< (), ApiError > {
		let selected = match profile_header( headers, "x-aetherisle-profile", "x-aiws-profile" ) {
			Ok( value ) => value, Err( error ) => return Err( error ),
		};
		if let Some( id ) = self.id && selected != Some( id.to_string().as_str() ) {
			return Err( ApiError( AgentError::Busy( "档案已切换，请先保留草稿并刷新页面".into() ) ) );
		}
		Ok( () )
	}
}

pub(super) struct Portal( RwLock< Instance > );

impl Portal {
	pub(super) async fn new( state: Arc< ChatState > ) -> Arc< Self > { Arc::new( Self( RwLock::new( Instance::new( state ).await ) ) ) }

	pub(super) fn routes( self: &Arc< Self > ) -> Router {
		Router::new().route( "/api/personal/profiles", get( list ).post( change ) )
			.route( "/api/personal/profiles/import", get( previous ).post( import_profile ) )
			.fallback( dispatch ).with_state( self.clone() )
	}

	pub(super) async fn shutdown( &self ) -> Result< (), AgentError > { self.0.read().await.chat.engine.shutdown().await }
}

async fn dispatch( State( host ): State< Arc< Portal > >, request: Request ) -> Response {
	// 读锁涵盖请求派发。流式回复由 active 和 tasks 继续保护。
	let instance = host.0.read().await;
	let path = request.uri().path();
	if path.starts_with( "/api/" ) && path != "/api/status" && let Err( error ) = instance.check( request.headers() ) {
		return error.into_response();
	}
	match instance.router.clone().oneshot( request ).await { Ok( response ) => response, Err( never ) => match never {} }
}

async fn list( State( host ): State< Arc< Portal > >, headers: HeaderMap ) -> Result< Json< serde_json::Value >, ApiError > {
	let current = host.0.read().await;
	if let Err( error ) = current.check( &headers ) { return Err( error ); }
	let mut items = Vec::new();
	if current.id.is_some() {
		let found = match PortableProfile::directories( &current.root ) { Ok( items ) => items, Err( error ) => return Err( ApiError( error ) ) };
		for ( name, id, directory ) in found {
			let enabled = match PortableProfile::enabled( &directory ) { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
			items.push( json!( { "name": name, "id": id, "enabled": enabled } ) );
		}
	}
	Ok( Json( json!( { "profiles": items, "current": current.id } ) ) )
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Change {
	action: String,
	name: String,
	id: Option< Uuid >,
	new_name: Option< String >,
	enabled: Option< bool >,
	#[ serde( default ) ]
	confirmed: bool,
}

#[ derive( Deserialize ) ]
#[ serde( tag = "action", rename_all = "snake_case", deny_unknown_fields ) ]
enum ProfileImport {
	Preview { source: std::path::PathBuf },
	Copy { source: std::path::PathBuf, id: Uuid, name: String, new_name: String, confirmed: bool },
}

// 从本地独立目录导入，不复用会话 JSON 上传接口。响应中不返回配置、密钥或聊天原文。
async fn previous( State( host ): State< Arc< Portal > >, headers: HeaderMap ) -> Result< Json< serde_json::Value >, ApiError > {
	let current = host.0.read().await;
	if let Err( error ) = current.check( &headers ) { return Err( error ); }
	if current.id.is_none() { return Err( ApiError( AgentError::InvalidInput( "当前没有可管理的档案".into() ) ) ); }
	let root = current.root.clone();
	match tokio::task::spawn_blocking( move || PortableProfile::previous_installs( &root ) ).await {
		Ok( locations ) => Ok( Json( json!( { "locations": locations } ) ) ),
		Err( _ ) => Err( ApiError( AgentError::Io( "无法查找相邻的版本目录".into() ) ) ),
	}
}

async fn import_profile( State( host ): State< Arc< Portal > >, headers: HeaderMap, Json( action ): Json< ProfileImport > ) -> Result< Json< serde_json::Value >, ApiError > {
	let current = host.0.read().await;
	if let Err( error ) = current.check( &headers ) { return Err( error ); }
	if current.id.is_none() { return Err( ApiError( AgentError::InvalidInput( "当前没有可管理的档案".into() ) ) ); }
	let root = current.root.clone();
	let job = tokio::task::spawn_blocking( move || match action {
		ProfileImport::Preview { source } => PortableProfile::preview_import( &root, &source ),
		ProfileImport::Copy { source, id, name, new_name, confirmed: true } => {
			PortableProfile::import_profile( &root, &source, id, &name, &new_name, Personal::validate_import )
		},
		_ => Err( AgentError::InvalidInput( "请确认来源档案与导入名称".into() ) ),
	} );
	match job.await {
		Ok( result ) => result.map( Json ).map_err( ApiError ),
		Err( _ ) => Err( ApiError( AgentError::Io( "旧档案导入未完成，请检查档案列表".into() ) ) ),
	}
}

async fn change( State( host ): State< Arc< Portal > >, headers: HeaderMap, Json( request ): Json< Change > ) -> Result< Json< serde_json::Value >, ApiError > {
	let mut current = host.0.write().await;
	if let Err( error ) = current.check( &headers ) { return Err( error ); }
	if current.id.is_none() { return Err( ApiError( AgentError::InvalidInput( "请使用 --portable 启动后管理档案".into() ) ) ); }
	if request.action == "enable" {
		let ( Some( id ), Some( enabled ) ) = ( request.id, request.enabled ) else {
			return Err( ApiError( AgentError::InvalidInput( "请指定档案及启用状态".into() ) ) );
		};
		if !enabled && current.id == Some( id ) { return Err( ApiError( AgentError::Busy( "请先切换到其他档案".into() ) ) ); }
		if let Err( error ) = PortableProfile::set_enabled( &current.root, id, &request.name, enabled ) { return Err( ApiError( error ) ); }
		return Ok( Json( json!( { "id": id, "enabled": enabled } ) ) );
	}
	if request.action == "rename" {
		let ( Some( id ), Some( new ), true ) = ( request.id, request.new_name.as_deref(), request.confirmed ) else {
			return Err( ApiError( AgentError::InvalidInput( "请确认要更改的档案和新名称".into() ) ) );
		};
		if let Err( error ) = PortableProfile::rename_display( &current.root, id, &request.name, new ) { return Err( ApiError( error ) ); }
		return Ok( Json( json!( { "renamed": id, "name": new } ) ) );
	}
	if request.action == "create" {
		return match PortableProfile::create( &current.root, &request.name ) {
			Ok( profile ) => Ok( Json( json!( { "created": profile.agent_id } ) ) ),
			Err( error ) => Err( ApiError( error ) ),
		};
	}
	if request.action != "use" { return Err( ApiError( AgentError::InvalidInput( "未知档案操作".into() ) ) ); }
	if !current.chat.active.lock().await.is_empty() || !current.chat.tasks.is_empty() {
		return Err( ApiError( AgentError::Busy( "请等待当前任务结束再切换档案".into() ) ) );
	}
	let profile = match PortableProfile::named( &current.root, &request.name ) { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	if Some( profile.agent_id ) != request.id || current.id == request.id { return Err( ApiError( AgentError::Busy( "档案已变化，请刷新列表".into() ) ) ); }
	if let Err( error ) = profile.require_enabled() { return Err( ApiError( error ) ); }
	let layout = Layout::new( current.root.clone(), Some( &profile ) );
	let ( config, saved ) = match Personal::open( &layout, true, None, false, false, None, None ).await {
		Ok( pair ) => pair, Err( error ) => return Err( ApiError( error ) ),
	};
	let ( engine, store ) = match aetherisle_runtime::build_with_session_tools( &config, &layout.root, saved.tools.clone() ).await {
		Ok( pair ) => pair, Err( error ) => return Err( ApiError( error ) ),
	};
	if let Err( error ) = saved.save().and_then( |()| profile.activate() ) { return Err( ApiError( error ) ); }
	let next = Arc::new( ChatState {
		desktop: current.chat.desktop, engine, store, model: config.model, workspace: config.workspace.to_string_lossy().into_owned(),
		active: Mutex::new( HashMap::new() ), shutdown: current.chat.shutdown.clone(), tasks: current.chat.tasks.clone(),
		personal: Some( Mutex::new( saved ) ), profile_name: profile.name,
	} );
	let old = std::mem::replace( &mut *current, Instance::new( next ).await );
	if let Err( error ) = old.chat.engine.shutdown().await { eprintln!( "旧档案关闭时出现错误：{error}" ); }
	Ok( Json( json!( { "current": current.id } ) ) )
}
