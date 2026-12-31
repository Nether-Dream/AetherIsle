//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/local_models.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 00:00:00 Mon

use std::{ collections::BTreeMap, net::{ IpAddr, SocketAddr }, path::PathBuf, process::Stdio, sync::Arc, time::{ Duration, Instant } };
use aetherisle_core::{ AgentError, SessionId, ToolCall, ToolOutput, ToolSpec };
use aetherisle_store::{ ResourceKind, ResourceState, SqliteStore };
use serde::{ Deserialize, Serialize, de::DeserializeOwned };
use serde_json::{ Value, json };
use tokio::{ process::{ Child, Command }, sync::Mutex };
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[ path = "local_models_gpu.rs" ]
mod gpu;
#[ path = "local_models_lease.rs" ]
mod lease;
pub use lease::LeaseOptions;

#[ derive( Clone, Debug, Default, Serialize, Deserialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct LocalModelsConfig { pub total_vram_mb: Option< u64 >, pub models: BTreeMap< String, LocalModelSpec > }

#[ derive( Clone, Debug, Serialize, Deserialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct LocalModelSpec {
	pub kind: ResourceKind,
	pub vram_mb: u64,
	pub launcher: Option< CommandSpec >,
	pub stopper: Option< CommandSpec >,
	pub health_url: Option< String >,
	pub startup_timeout_seconds: u64,
}

impl Default for LocalModelSpec {
	fn default() -> Self { Self { kind: ResourceKind::Model, vram_mb: 0, launcher: None, stopper: None, health_url: None, startup_timeout_seconds: 60 } }
}

#[ derive( Clone, Debug, Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct CommandSpec { pub program: String, #[ serde( default ) ] pub args: Vec< String > }

pub struct LocalModels {
	store: Arc< SqliteStore >,
	config: LocalModelsConfig,
	workspace: PathBuf,
	owner: String,
	children: Mutex< BTreeMap< String, Child > >,
	client: reqwest::Client,
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct EmptyArgs {}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct NameArgs { name: String }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct AcquireArgs { name: String, ttl_seconds: Option< u64 >, exclusive: Option< bool >, note: Option< String > }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct LeaseArgs { lease_id: String, ttl_seconds: Option< u64 > }

impl LocalModelsConfig {
	pub fn validate( &self ) -> Result< (), AgentError > {
		if self.models.len() > 128 || matches!( self.total_vram_mb, Some( 0 | 1048577.. ) ) { return Err( AgentError::InvalidInput( "本地资源最多 128 个，total_vram_mb 必须在 1..1048576 内".into() ) ); }
		for ( name, spec ) in &self.models {
			if name.is_empty() || name.len() > 64 || !name.bytes().all( |byte| byte.is_ascii_alphanumeric() || matches!( byte, b'_' | b'.' | b'-' ) ) || spec.vram_mb > 1048576 || !( 1..=600 ).contains( &spec.startup_timeout_seconds ) { return Err( AgentError::InvalidInput( format!( "本地资源 {name} 的名称、显存或启动超时无效" ) ) ); }
			for command in [ &spec.launcher, &spec.stopper ].into_iter().flatten() {
				if command.program.trim().is_empty() || command.program.len() > 4096 || command.args.len() > 128 || command.args.iter().any( |arg| arg.len() > 16384 || arg.contains( '\0' ) ) { return Err( AgentError::InvalidInput( format!( "本地资源 {name} 的命令参数无效" ) ) ); }
			}
			if let Some( url ) = &spec.health_url && let Err( error ) = health_url( url ) { return Err( error ); }
		}
		Ok( () )
	}
}

impl LocalModels {
	pub async fn new( store: Arc< SqliteStore >, config: LocalModelsConfig, workspace: PathBuf ) -> Result< Self, AgentError > {
		if let Err( error ) = config.validate() { return Err( error ); }
		let owner = Uuid::new_v4().to_string();
		if let Err( error ) = store.recover_resources( &owner ).await { return Err( error ); }
		for ( name, spec ) in &config.models { if let Err( error ) = store.register_resource( name, spec.kind, spec.vram_mb ).await { return Err( error ); } }
		let client = match reqwest::Client::builder().redirect( reqwest::redirect::Policy::none() ).no_proxy().connect_timeout( Duration::from_secs( 1 ) ).timeout( Duration::from_secs( 2 ) ).build() { Ok( client ) => client, Err( error ) => return Err( AgentError::Io( format!( "创建本地健康检查客户端：{error}" ) ) ) };
		Ok( Self { store, config, workspace, owner, children: Mutex::new( BTreeMap::new() ), client } )
	}

	pub fn specifications() -> Vec< ToolSpec > {
		vec![
			spec( "model_aiws_status", "查看声明的本地模型/嵌入/视觉/辅助资源、租约与显存估算；实际 GPU 使用量未采样时为 null。", json!( {} ), &[] ),
			spec( "model_aiws_load", "启动已配置的本地资源；仅执行配置 argv，前台子进程仍存活且本地 HTTP 健康检查通过后才标 ready。未配置时如实返回。", json!( { "name": { "type": "string" } } ), &[ "name" ] ),
			spec( "model_aiws_unload", "停止当前宿主拥有的本地资源；有有效租约则拒绝，绝不按重启前的旧 PID 杀进程。", json!( { "name": { "type": "string" } } ), &[ "name" ] ),
			spec( "model_aiws_acquire", "为当前真实会话申请已就绪资源的租约；默认独占，默认 3600 秒，过期后必须重新申请。", json!( { "name": { "type": "string" }, "ttl_seconds": { "type": "integer", "minimum": 1, "maximum": 86400 }, "exclusive": { "type": "boolean" }, "note": { "type": "string" } } ), &[ "name" ] ),
			spec( "model_aiws_renew", "续期属于当前会话且仍有效的租约，不能缩短到期时间，也不能复活过期租约。", json!( { "lease_id": { "type": "string" }, "ttl_seconds": { "type": "integer", "minimum": 1, "maximum": 86400 } } ), &[ "lease_id" ] ),
			spec( "model_aiws_release", "释放属于当前会话的指定租约；释放他人租约不会成功。", json!( { "lease_id": { "type": "string" } } ), &[ "lease_id" ] ),
		]
	}

	pub async fn execute( &self, session: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		let holder = format!( "session:{session}" );
		match call.name.as_str() {
			"model_aiws_status" => { if let Err( error ) = arguments::< EmptyArgs >( &call.arguments ) { return Err( error ); } self.status().await },
			"model_aiws_load" => { let args: NameArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) }; self.load( &args.name, cancel ).await },
			"model_aiws_unload" => { let args: NameArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) }; self.unload( &args.name, cancel ).await },
			"model_aiws_acquire" => {
				let args: AcquireArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				if !self.config.models.contains_key( &args.name ) { return Err( AgentError::NotFound( "未声明的本地资源".into() ) ); }
				if let Err( error ) = self.refresh_exited().await { return Err( error ); }
				let ttl = match args.ttl_seconds { Some( ttl ) => ttl, None => 3600 };
				let exclusive = match args.exclusive { Some( exclusive ) => exclusive, None => true };
				let note = match args.note { Some( note ) => note, None => String::new() };
				match self.store.resource_acquire( &args.name, &holder, exclusive, ttl, &note ).await { Ok( lease ) => output( &lease ), Err( error ) => Err( error ) }
			}
			"model_aiws_renew" => {
				let args: LeaseArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let ttl = match args.ttl_seconds { Some( ttl ) => ttl, None => 3600 };
				match self.store.resource_renew( &args.lease_id, &holder, ttl ).await { Ok( lease ) => output( &lease ), Err( error ) => Err( error ) }
			}
			"model_aiws_release" => {
				let args: LeaseArgs = match arguments( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				if args.ttl_seconds.is_some() { return Err( AgentError::Tool( "release 不接受 ttl_seconds".into() ) ); }
				match self.store.resource_release( &args.lease_id, &holder ).await { Ok( released ) => output( &json!( { "released": released } ) ), Err( error ) => Err( error ) }
			}
			_ => Err( AgentError::Tool( format!( "未知本地资源工具：{}", call.name ) ) ),
		}
	}

	pub async fn status( &self ) -> Result< ToolOutput, AgentError > {
		if let Err( error ) = self.refresh_exited().await { return Err( error ); }
		let snapshot = match self.store.resource_snapshot().await { Ok( snapshot ) => snapshot, Err( error ) => return Err( error ) };
		let used: u64 = snapshot.resources.iter().filter( |resource| matches!( resource.state, ResourceState::Ready | ResourceState::Loading | ResourceState::Unknown ) ).map( |resource| resource.vram_mb ).sum();
		let free = match self.config.total_vram_mb { Some( total ) => Some( total.saturating_sub( used ) ), None => None };
		let sample = gpu::sample().await;
		output( &json!( { "resources": snapshot.resources, "leases": snapshot.leases, "declared": self.config.models.keys().collect::< Vec< _ > >(), "unconfigured": self.config.models.is_empty(), "vram": { "unit": "MiB", "total_configured": self.config.total_vram_mb, "used_by_managed_estimate": used, "managed_free_estimate": free, "gpu_used_actual": sample.used_mb, "gpu_free_actual": sample.free_mb, "sample": sample, "note": "预算只统计登记资源，unknown 仍保留预算；GPU 实测与预算分别报告。" }, "process_policy": "只管理当前宿主启动且仍持有 Child 的前台进程；重启后的旧状态为 unknown，不按旧 PID 操作。" } ) )
	}

	pub async fn reconcile_stopped( &self, name: &str, reason: &str, confirmed_stopped: bool ) -> Result< ToolOutput, AgentError > {
		if !confirmed_stopped || reason.trim().is_empty() || reason.len() > 2048 { return Err( AgentError::InvalidInput( "必须由宿主操作者明确确认进程和后代均已停止，并填写核对依据".into() ) ); }
		let children = self.children.lock().await;
		if children.contains_key( name ) { return Err( AgentError::Busy( "当前宿主仍持有该进程，请先正常卸载".into() ) ); }
		let Some( spec ) = self.config.models.get( name ) else { return Err( AgentError::NotFound( "资源必须有当前配置才能核对健康端口".into() ) ); };
		let Some( url ) = &spec.health_url else { return Err( AgentError::InvalidInput( "缺少健康端口，不能自动核对未知资源".into() ) ); };
		let address = match health_address( url ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let snapshot = match self.store.resource_snapshot().await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let Some( resource ) = snapshot.resources.iter().find( |resource| resource.name == name ) else { return Err( AgentError::NotFound( "本地资源不存在".into() ) ); };
		if resource.state != ResourceState::Unknown { return Err( AgentError::Busy( "仅 unknown 资源可执行人工对账".into() ) ); }
		let probe = tokio::time::timeout( Duration::from_secs( 5 ), tokio::net::TcpStream::connect( address ) ).await;
		if !matches!( probe, Ok( Err( error ) ) if error.kind() == std::io::ErrorKind::ConnectionRefused ) { return Err( AgentError::Busy( "端口仍被监听，或不能明确确认拒绝连接；保留 unknown 与显存预算".into() ) ); }
		if let Err( error ) = self.store.reconcile_resource_stopped( name, &resource.owner, resource.updated_at, reason ).await { return Err( error ); }
		output( &json!( { "name": name, "state": "stopped", "evidence": "操作者确认进程及后代停止；配置健康端口明确拒绝连接；无有效租约。未终止或接管任何旧 PID。", "reason": reason } ) )
	}

	async fn load( &self, name: &str, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let Some( spec ) = self.config.models.get( name ) else { return Err( AgentError::NotFound( format!( "未声明的本地资源：{name}" ) ) ); };
		let ( Some( launcher ), Some( url ) ) = ( &spec.launcher, &spec.health_url ) else {
			let mut result = match output( &json!( { "ok": false, "reason": "not_configured", "name": name, "detail": "需要显式 launcher argv 与 loopback HTTP health_url；未启动进程。" } ) ) { Ok( output ) => output, Err( error ) => return Err( error ) };
			result.is_error = true;
			return Ok( result );
		};
		if let Err( error ) = self.refresh_exited().await { return Err( error ); }
		{
			let children = self.children.lock().await;
			if children.contains_key( name ) { return output( &json!( { "ok": true, "name": name, "reason": "already_owned_ready" } ) ); }
		}
		let address = match health_address( url ) { Ok( address ) => address, Err( error ) => return Err( error ) };
		let preflight = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), response = tokio::time::timeout( Duration::from_secs( 5 ), tokio::net::TcpStream::connect( address ) ) => response };
		if !matches!( preflight, Ok( Err( error ) ) if error.kind() == std::io::ErrorKind::ConnectionRefused ) { return Err( AgentError::Busy( "健康检查端口已被监听，或无法确认端口空闲；拒绝将未知服务当成本次启动结果".into() ) ); }
		if let Err( error ) = self.store.reserve_resource_start( name, &self.owner, self.config.total_vram_mb ).await { return Err( error ); }
		if cancel.is_cancelled() {
			if let Err( error ) = self.store.set_owned_resource_state( name, &self.owner, ResourceState::Stopped, None, "启动前已取消" ).await { return Err( error ); }
			return Err( AgentError::Cancelled );
		}
		let mut command = configured_command( launcher, name, None, &self.workspace );
		let mut child = match command.spawn() {
			Ok( child ) => child,
			Err( error ) => {
				let message = format!( "启动本地资源失败：{error}" );
				if let Err( save ) = self.store.set_owned_resource_state( name, &self.owner, ResourceState::Error, None, &message ).await { return Err( save ); }
				return Err( AgentError::Tool( message ) );
			}
		};
		let pid = child.id();
		let healthy = self.wait_healthy( &mut child, url, spec.startup_timeout_seconds, cancel ).await;
		if let Err( error ) = healthy {
			let still_owned_live = matches!( child.try_wait(), Ok( None ) );
			let cleanup = terminate_owned( &mut child ).await;
			let detail = match &cleanup { Ok( () ) if still_owned_live => error.to_string(), Ok( () ) => format!( "{error}；启动进程已自行退出，未知后代未被接管或终止。" ), Err( cleanup ) => format!( "{error}；{cleanup}" ) };
			let state = if cleanup.is_ok() && still_owned_live { ResourceState::Error } else { ResourceState::Unknown };
			if let Err( save ) = self.store.set_owned_resource_state( name, &self.owner, state, pid, &detail ).await { return Err( save ); }
			if let Err( cleanup ) = cleanup { return Err( cleanup ); }
			return Err( error );
		}
		if let Err( error ) = self.store.set_owned_resource_state( name, &self.owner, ResourceState::Ready, pid, "前台子进程存活，HTTP 健康检查通过" ).await {
			if let Err( cleanup ) = terminate_owned( &mut child ).await { return Err( AgentError::Tool( format!( "{error}；{cleanup}" ) ) ); }
			return Err( error );
		}
		self.children.lock().await.insert( name.into(), child );
		output( &json!( { "ok": true, "name": name, "state": "ready", "pid": pid, "health_checked": true } ) )
	}

	async fn wait_healthy( &self, child: &mut Child, url: &str, timeout: u64, cancel: &CancellationToken ) -> Result< (), AgentError > {
		let deadline = Instant::now() + Duration::from_secs( timeout );
		loop {
			if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
			match child.try_wait() { Ok( None ) => {}, Ok( Some( status ) ) => return Err( AgentError::Tool( format!( "启动进程提前退出：{status}；不接管自行后台化的服务" ) ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }
			let response = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), response = self.client.get( url ).send() => response };
			if let Ok( response ) = response && response.status().is_success() {
				match child.try_wait() { Ok( None ) => return Ok( () ), Ok( Some( _ ) ) => return Err( AgentError::Tool( "健康检查时启动进程已退出".into() ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }
			}
			if Instant::now() >= deadline { return Err( AgentError::Tool( "本地资源未在规定时间内通过健康检查".into() ) ); }
			tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), _ = tokio::time::sleep( Duration::from_millis( 100 ) ) => {} }
		}
	}

	async fn unload( &self, name: &str, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let Some( spec ) = self.config.models.get( name ) else { return Err( AgentError::NotFound( "未声明的本地资源".into() ) ); };
		if let Err( error ) = self.refresh_exited().await { return Err( error ); }
		let mut children = self.children.lock().await;
		if !children.contains_key( name ) { return Err( AgentError::Tool( "当前宿主没有这个资源的进程所有权；不按旧 PID 操作".into() ) ); }
		if let Err( error ) = self.store.reserve_resource_stop( name, &self.owner ).await { return Err( error ); }
		let Some( mut child ) = children.remove( name ) else { return Err( AgentError::Tool( "本地资源进程所有权丢失".into() ) ); };
		drop( children );
		let mut stop_note = String::new();
		if let Some( stopper ) = &spec.stopper && let Err( error ) = run_stopper( stopper, name, child.id(), &self.workspace, cancel ).await { stop_note = format!( "stopper 未正常完成：{error}；已继续终止当前宿主拥有的进程。" ); }
		let pid = child.id();
		let still_owned_live = matches!( child.try_wait(), Ok( None ) );
		let result = terminate_owned( &mut child ).await;
		let state = if result.is_ok() && still_owned_live { ResourceState::Stopped } else { ResourceState::Unknown };
		if !still_owned_live { stop_note.push_str( "前台进程已自行退出，未能确认后代进程状态；保留 unknown 与显存预算。" ); }
		if let Err( error ) = &result { stop_note.push_str( &error.to_string() ); }
		if let Err( error ) = self.store.set_owned_resource_state( name, &self.owner, state, pid, &stop_note ).await { return Err( error ); }
		if let Err( error ) = result { return Err( error ); }
		if state == ResourceState::Unknown { return Err( AgentError::Tool( stop_note ) ); }
		output( &json!( { "ok": true, "name": name, "state": "stopped", "detail": stop_note } ) )
	}

	async fn refresh_exited( &self ) -> Result< (), AgentError > {
		let mut children = self.children.lock().await;
		let mut exited = Vec::new();
		for ( name, child ) in children.iter_mut() {
			match child.try_wait() { Ok( Some( status ) ) => exited.push( ( name.clone(), format!( "资源子进程已退出：{status}；未查询未知后代进程" ) ) ), Ok( None ) => {}, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }
		}
		for ( name, detail ) in exited {
			if let Err( error ) = self.store.set_owned_resource_state( &name, &self.owner, ResourceState::Unknown, None, &detail ).await { return Err( error ); }
			children.remove( &name );
		}
		Ok( () )
	}

	pub async fn shutdown( &self ) -> Result< (), AgentError > {
		let children = { let mut guard = self.children.lock().await; std::mem::take( &mut *guard ) };
		let mut errors = Vec::new();
		for ( name, mut child ) in children {
			let pid = child.id();
			let still_owned_live = matches!( child.try_wait(), Ok( None ) );
			let result = terminate_owned( &mut child ).await;
			let state = if result.is_ok() && still_owned_live { ResourceState::Stopped } else { ResourceState::Unknown };
			let detail = match &result { Ok( () ) if still_owned_live => "宿主退出，已终止所拥有的进程".into(), Ok( () ) => "主进程已自行退出，未知后代状态未确认".into(), Err( error ) => error.to_string() };
			if let Err( error ) = self.store.set_owned_resource_state( &name, &self.owner, state, pid, &detail ).await { errors.push( error.to_string() ); }
			if let Err( error ) = result { errors.push( error.to_string() ); }
		}
		if errors.is_empty() { Ok( () ) } else { Err( AgentError::Tool( errors.join( "；" ) ) ) }
	}
}

fn health_url( value: &str ) -> Result< (), AgentError > {
	let url = match reqwest::Url::parse( value ) { Ok( url ) => url, Err( error ) => return Err( AgentError::InvalidInput( format!( "本地健康检查地址无效：{error}" ) ) ) };
	let loopback = match url.host_str() { Some( host ) => match host.trim_matches( [ '[', ']' ] ).parse::< IpAddr >() { Ok( ip ) => ip.is_loopback(), Err( _ ) => false }, None => false };
	if url.scheme() != "http" || !loopback || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() { return Err( AgentError::InvalidInput( "health_url 必须是无凭据/查询/片段的 loopback IP HTTP 地址".into() ) ); }
	Ok( () )
}

fn health_address( value: &str ) -> Result< SocketAddr, AgentError > {
	if let Err( error ) = health_url( value ) { return Err( error ); }
	let url = match reqwest::Url::parse( value ) { Ok( url ) => url, Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
	let Some( host ) = url.host_str() else { return Err( AgentError::InvalidInput( "健康检查缺少主机".into() ) ); };
	let ip = match host.trim_matches( [ '[', ']' ] ).parse::< IpAddr >() { Ok( ip ) => ip, Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
	let Some( port ) = url.port_or_known_default() else { return Err( AgentError::InvalidInput( "健康检查缺少端口".into() ) ); };
	Ok( SocketAddr::new( ip, port ) )
}

fn configured_command( spec: &CommandSpec, name: &str, pid: Option< u32 >, workspace: &PathBuf ) -> Command {
	let mut command = Command::new( &spec.program );
	for argument in &spec.args {
		let argument = argument.replace( "{name}", name );
		let argument = match pid { Some( pid ) => argument.replace( "{pid}", &pid.to_string() ), None => argument };
		command.arg( argument );
	}
	command.current_dir( workspace ).stdin( Stdio::null() ).stdout( Stdio::null() ).stderr( Stdio::null() ).kill_on_drop( true );
	#[ cfg( windows ) ]
	command.creation_flags( 0x08000000 );
	command
}

async fn run_stopper( spec: &CommandSpec, name: &str, pid: Option< u32 >, workspace: &PathBuf, cancel: &CancellationToken ) -> Result< (), AgentError > {
	let mut command = configured_command( spec, name, pid, workspace );
	let mut child = match command.spawn() { Ok( child ) => child, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	let result = tokio::select! { biased; _ = cancel.cancelled() => None, result = tokio::time::timeout( Duration::from_secs( 10 ), child.wait() ) => Some( result ) };
	match result {
		Some( Ok( Ok( status ) ) ) if status.success() => Ok( () ),
		Some( Ok( Ok( status ) ) ) => Err( AgentError::Tool( format!( "stopper 退出状态 {status}" ) ) ),
		_ => {
			if let Err( error ) = terminate_owned( &mut child ).await { return Err( error ); }
			Err( AgentError::Tool( "stopper 已取消、超时或等待失败，已终止所拥有的命令".into() ) )
		}
	}
}

async fn terminate_owned( child: &mut Child ) -> Result< (), AgentError > {
	match child.try_wait() { Ok( Some( _ ) ) => return Ok( () ), Ok( None ) => {}, Err( error ) => return Err( AgentError::Tool( format!( "检查所拥有的子进程：{error}" ) ) ) }
	#[ cfg( windows ) ]
	{
		let Some( pid ) = child.id() else { return Err( AgentError::Tool( "缺少所拥有的子进程 ID".into() ) ); };
		let mut killer = Command::new( "taskkill.exe" );
		killer.args( [ "/PID", &pid.to_string(), "/T", "/F" ] ).creation_flags( 0x08000000 ).stdout( Stdio::null() ).stderr( Stdio::null() ).kill_on_drop( true );
		let result = tokio::time::timeout( Duration::from_secs( 5 ), killer.status() ).await;
		if !matches!( result, Ok( Ok( status ) ) if status.success() ) {
			if let Err( error ) = child.kill().await { return Err( AgentError::Tool( format!( "终止所拥有的子进程失败：{error}" ) ) ); }
			return Err( AgentError::Tool( "直接子进程已终止，但进程树清理未得到确认".into() ) );
		}
	}
	#[ cfg( not( windows ) ) ]
	if let Err( error ) = child.start_kill() { return Err( AgentError::Tool( error.to_string() ) ); }
	match tokio::time::timeout( Duration::from_secs( 5 ), child.wait() ).await { Ok( Ok( _ ) ) => Ok( () ), Ok( Err( error ) ) => Err( AgentError::Tool( error.to_string() ) ), Err( _ ) => Err( AgentError::Tool( "等待资源进程退出超时".into() ) ) }
}

fn spec( name: &str, description: &str, properties: Value, required: &[ &str ] ) -> ToolSpec { ToolSpec { name: name.into(), description: description.into(), parameters: json!( { "type": "object", "properties": properties, "required": required, "additionalProperties": false } ) } }
fn arguments< T: DeserializeOwned >( value: &Value ) -> Result< T, AgentError > { match serde_json::from_value( value.clone() ) { Ok( args ) => Ok( args ), Err( error ) => Err( AgentError::Tool( format!( "本地资源工具参数无效：{error}" ) ) ) } }
fn output< T: Serialize >( value: &T ) -> Result< ToolOutput, AgentError > { match serde_json::to_string( value ) { Ok( content ) => Ok( ToolOutput { content, is_error: false } ), Err( error ) => Err( AgentError::Tool( error.to_string() ) ) } }

#[ cfg( test ) ]
#[ path = "local_models_tests.rs" ]
mod tests;
