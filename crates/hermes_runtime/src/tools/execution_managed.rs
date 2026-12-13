//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/execution_managed.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:20:00 Mon

use super::*;
use std::{ fs::{ File, OpenOptions }, io::Read };
use futures_util::StreamExt;
use serde::Serialize;
use tokio::sync::Mutex as AsyncMutex;

#[ path = "execution_cloud.rs" ]
mod cloud;
pub use cloud::CloudBackend;

#[ path = "execution_modal.rs" ]
mod modal;
pub use modal::NativeModalConfig;

#[ derive( Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct ManagedModalConfig { pub endpoint: String, pub api_key_env: String, #[ serde( default ) ] pub image: String, pub workdir: String, pub journal_path: PathBuf, #[ serde( default ) ] pub persistent_filesystem: bool, pub cpu: Option< u32 >, pub memory_mib: Option< u32 >, pub cloud: Option< CloudBackend >, pub modal: Option< NativeModalConfig > }

#[ derive( Clone, Serialize, Deserialize ) ]
struct Job { id: String, status: String, persist: bool, notify: bool, notified: bool, #[ serde( default ) ] remote_id: Option< String > }
#[ derive( Clone, Serialize, Deserialize ) ]
struct Sandbox { create_key: String, id: Option< String >, jobs: Vec< Job >, #[ serde( default ) ] snapshot: Option< String >, #[ serde( default ) ] snapshot_sandbox: Option< String >, #[ serde( default ) ] snapshot_key: Option< String >, #[ serde( default ) ] releasing: bool }
#[ derive( Serialize, Deserialize ) ]
struct Journal { version: u32, identity: String, sessions: HashMap< SessionId, Sandbox > }

pub(super) struct ManagedModal { config: ManagedModalConfig, client: reqwest::Client, state: AsyncMutex< Journal >, _lock: File }
fn fail( text: &str ) -> AgentError { AgentError::Tool( text.into() ) }
fn valid_id( id: &str ) -> bool { !id.is_empty() && id.len() <= 128 && id.bytes().all( |byte| byte.is_ascii_alphanumeric() || matches!( byte, b'-' | b'_' ) ) }
fn terminal( status: &str ) -> bool { matches!( status, "completed" | "failed" | "cancelled" | "timeout" | "terminated" ) }
fn regular( path: &Path ) -> Result< (), AgentError > {
	match std::fs::symlink_metadata( path ) {
		Ok( meta ) => {
			if !meta.is_file() || meta.file_type().is_symlink() { return Err( fail( "远程执行登记文件不能是链接或目录" ) ); }
			#[ cfg( windows ) ] { use std::os::windows::fs::MetadataExt; if meta.file_attributes() & 0x400 != 0 { return Err( fail( "远程执行登记文件不能使用重解析点" ) ); } }
			Ok( () )
		},
		Err( error ) if error.kind() == std::io::ErrorKind::NotFound => Ok( () ), Err( _ ) => Err( fail( "远程执行登记文件不可读" ) ),
	}
}

impl ManagedModal {
	pub(super) fn new( config: ManagedModalConfig ) -> Result< Self, AgentError > {
		use sha2::{ Digest, Sha256 };
		if let Some( cloud ) = &config.cloud && let Err( error ) = cloud.validate() { return Err( error ); }
		if let Some( modal ) = &config.modal {
			if config.cloud.is_some() { return Err( fail( "modal与cloud不能同时配置" ) ); }
			if let Err( error ) = modal.validate( &config.endpoint, &config.image ) { return Err( error ); }
		}
		let endpoint = match reqwest::Url::parse( &config.endpoint ) { Ok( value ) => value, Err( _ ) => return Err( fail( "managed_modal.endpoint无效" ) ) };
		if !matches!( endpoint.scheme(), "https" | "http" ) || endpoint.host_str().is_none() || endpoint.query().is_some() || endpoint.fragment().is_some() || !endpoint.username().is_empty() || endpoint.password().is_some() || !config.journal_path.is_absolute() || config.image.is_empty() && !matches!( &config.cloud, Some( CloudBackend::Vercel { .. } ) ) || config.image.len() > 4096 || !config.workdir.starts_with( '/' ) || config.workdir.contains( '\0' ) { return Err( fail( "远程执行须配置HTTP(S)端点、映像（Vercel可使用runtime）、绝对工作目录和本机绝对登记路径" ) ); }
		if config.api_key_env.is_empty() || !config.api_key_env.bytes().all( |byte| byte.is_ascii_alphanumeric() || byte == b'_' ) || matches!( config.cpu, Some( 0 | 257.. ) ) || matches!( config.memory_mib, Some( 0 | 1048577.. ) ) { return Err( fail( "远程执行认证或资源配置无效" ) ); }
		if let Err( error ) = regular( &config.journal_path ) { return Err( error ); }
		let lock_path = config.journal_path.with_extension( "lock" ); if let Err( error ) = regular( &lock_path ) { return Err( error ); }
		let lock = match OpenOptions::new().create( true ).truncate( false ).read( true ).write( true ).open( &lock_path ) { Ok( value ) => value, Err( _ ) => return Err( fail( "无法打开远程执行登记锁；父目录须存在" ) ) };
		if fs2::FileExt::try_lock_exclusive( &lock ).is_err() { return Err( AgentError::Busy( "其他进程正在管理这份远程执行登记".into() ) ); }
		let mut identity_text = format!( "{}\n{}\n{}\n{}\n{:?}\n{:?}\n{}", config.endpoint, config.image, config.workdir, config.persistent_filesystem, config.cpu, config.memory_mib, config.api_key_env );
		if let Some( cloud ) = &config.cloud { match serde_json::to_string( cloud ) { Ok( value ) => identity_text.push_str( &value ), Err( _ ) => return Err( fail( "云端执行配置无效" ) ) } }
		if let Some( modal ) = &config.modal { match serde_json::to_string( modal ) { Ok( value ) => identity_text.push_str( &value ), Err( _ ) => return Err( fail( "Modal执行配置无效" ) ) } }
		let identity = format!( "{:x}", Sha256::digest( identity_text ) );
		let state = if config.journal_path.exists() {
			let file = match File::open( &config.journal_path ) { Ok( value ) => value, Err( _ ) => return Err( fail( "读取远程执行登记失败" ) ) }; let mut bytes = Vec::new(); if file.take( 1024 * 1024 + 1 ).read_to_end( &mut bytes ).is_err() || bytes.len() > 1024 * 1024 { return Err( fail( "远程执行登记读取失败或过大" ) ); }
			match serde_json::from_slice::< Journal >( &bytes ) { Ok( value ) if value.version == 1 && value.identity == identity && value.sessions.len() <= 128 && value.sessions.values().all( |sandbox| valid_id( &sandbox.create_key ) && sandbox.id.as_ref().is_none_or( |id| valid_id( id ) ) && sandbox.snapshot.as_ref().is_none_or( |id| id.starts_with( "im-" ) && valid_id( id ) ) && sandbox.snapshot_sandbox.as_ref().is_none_or( |id| valid_id( id ) ) && sandbox.snapshot_key.as_ref().is_none_or( |id| valid_id( id ) ) && sandbox.jobs.len() <= 64 && sandbox.jobs.iter().all( |job| valid_id( &job.id ) && job.remote_id.as_ref().is_none_or( |id| valid_id( id ) ) ) ) => value, _ => return Err( fail( "远程执行登记损坏、配置不匹配或超限；未覆盖旧记录" ) ) }
		} else { Journal { version: 1, identity, sessions: HashMap::new() } };
		let client = match reqwest::Client::builder().redirect( reqwest::redirect::Policy::none() ).connect_timeout( Duration::from_secs( 5 ) ).timeout( Duration::from_secs( 60 ) ).build() { Ok( value ) => value, Err( _ ) => return Err( fail( "无法创建远程执行客户端" ) ) };
		Ok( Self { config, client, state: AsyncMutex::new( state ), _lock: lock } )
	}
	fn save( &self, journal: &Journal ) -> Result< (), AgentError > {
		if let Err( error ) = regular( &self.config.journal_path ) { return Err( error ); }
		let bytes = match serde_json::to_vec( journal ) { Ok( value ) => value, Err( _ ) => return Err( fail( "序列化远程登记失败" ) ) }; if bytes.len() > 1024 * 1024 { return Err( fail( "远程执行登记超过1MiB" ) ); }
		let temporary = self.config.journal_path.with_extension( format!( "{}.tmp", Uuid::new_v4() ) );
		let mut file = match OpenOptions::new().create_new( true ).write( true ).open( &temporary ) { Ok( value ) => value, Err( _ ) => return Err( fail( "无法创建远程执行登记临时文件" ) ) };
		let result = file.write_all( &bytes ).and_then( |()| file.sync_all() ); drop( file );
		let result = match result { Ok( () ) => std::fs::rename( &temporary, &self.config.journal_path ), Err( error ) => Err( error ) };
		if result.is_err() { let _cleanup = std::fs::remove_file( &temporary ); return Err( fail( "远程执行登记保存失败；未开始后续远程动作" ) ); } Ok( () )
	}
	async fn request( &self, method: reqwest::Method, path: &str, body: Option< Value >, key: Option< &str >, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let key_value = match std::env::var( &self.config.api_key_env ) { Ok( value ) if !value.is_empty() => zeroize::Zeroizing::new( value ), _ => return Err( fail( "远程执行密钥环境变量未设置" ) ) };
		let mut header = match reqwest::header::HeaderValue::from_str( &format!( "Bearer {}", key_value.as_str() ) ) { Ok( value ) => value, Err( _ ) => return Err( fail( "远程执行密钥格式无效" ) ) }; header.set_sensitive( true );
		let mut request = self.client.request( method, format!( "{}{path}", self.config.endpoint.trim_end_matches( '/' ) ) ).header( reqwest::header::AUTHORIZATION, header );
		if let Some( body ) = body { request = request.json( &body ); }
		if let Some( key ) = key { request = request.header( "x-idempotency-key", key ); }
		let work = async {
			let response = match request.send().await { Ok( value ) => value, Err( _ ) => return Err( fail( "远程请求中断；执行状态可能未知，未重放命令" ) ) };
			if !response.status().is_success() { return Err( fail( &format!( "远程执行服务返回HTTP {}，未输出可能包含秘密的正文", response.status().as_u16() ) ) ); }
			let mut stream = response.bytes_stream(); let mut bytes = Vec::new(); while let Some( chunk ) = stream.next().await { let chunk = match chunk { Ok( value ) => value, Err( _ ) => return Err( fail( "远程响应中断，未声称完成" ) ) }; if bytes.len().saturating_add( chunk.len() ) > 2 * 1024 * 1024 { return Err( fail( "远程执行响应超过2MiB" ) ); } bytes.extend_from_slice( &chunk ); }
			if bytes.is_empty() { return Ok( Value::Null ); } match serde_json::from_slice( &bytes ) { Ok( value ) => Ok( value ), Err( _ ) => Err( fail( "远程执行响应不是有效JSON" ) ) }
		};
		tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Cancelled ), result = work => result }
	}
	async fn sandbox( &self, owner: SessionId, state: &mut Journal, cancel: &CancellationToken ) -> Result< String, AgentError > {
		if let Some( sandbox ) = state.sessions.get( &owner ) && sandbox.releasing { return Err( fail( "远程沙箱释放尚未确认，须先完成释放核对" ) ); }
		if let Some( sandbox ) = state.sessions.get( &owner ) && let Some( id ) = &sandbox.id { return Ok( id.clone() ); }
		if !state.sessions.contains_key( &owner ) { if state.sessions.len() >= 128 { return Err( fail( "远程沙箱登记最多128个；请先关闭旧会话" ) ); } state.sessions.insert( owner, Sandbox { create_key: Uuid::new_v4().to_string(), id: None, jobs: Vec::new(), snapshot: None, snapshot_sandbox: None, snapshot_key: None, releasing: false } ); if let Err( error ) = self.save( state ) { return Err( error ); } }
		let key = match state.sessions.get( &owner ) { Some( value ) => value.create_key.clone(), None => return Err( fail( "远程创建登记缺失" ) ) };
		let body = json!( { "image": self.config.image, "cwd": self.config.workdir, "cpu": match self.config.cpu { Some( value ) => value, None => 1 }, "memoryMiB": match self.config.memory_mib { Some( value ) => value, None => 5120 }, "timeoutMs": 3600000, "idleTimeoutMs": 300000, "persistentFilesystem": self.config.persistent_filesystem, "logicalKey": owner.to_string() } );
		let response = if self.config.modal.is_some() { let Some( sandbox ) = state.sessions.get( &owner ) else { return Err( fail( "Modal登记缺失" ) ); }; self.modal_create( sandbox, cancel ).await } else if self.config.cloud.is_some() { self.cloud_create( &key, cancel ).await } else { self.request( reqwest::Method::POST, "/v1/sandboxes", Some( body ), Some( &key ), cancel ).await };
		let response = match response { Ok( value ) => value, Err( error ) => return Err( error ) };
		let id = match response[ "id" ].as_str() { Some( value ) if valid_id( value ) => value.to_owned(), _ => return Err( fail( "远程创建未返回有效沙箱ID" ) ) };
		if let Some( sandbox ) = state.sessions.get_mut( &owner ) { sandbox.id = Some( id.clone() ); }
		if let Err( error ) = self.save( state ) { return Err( error ); } Ok( id )
	}
	pub(super) async fn terminal( &self, owner: SessionId, args: TerminalArgs, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let timeout = match args.timeout { Some( value ) => value, None => 180 };
		if args.command.trim().is_empty() || args.command.len() > 128 * 1024 || !( 1..=3600 ).contains( &timeout ) { return Err( fail( "远程命令须非空且不超过128KiB，timeout为1..3600秒" ) ); }
		if args.pty || args.heartbeat != 0 || args.watch_patterns.is_some() || matches!( args.notify, Some( Value::Array( _ ) ) ) { return Err( fail( "managed_modal服务不提供PTY、输入流或按输出模式通知" ) ); }
		let cwd = match &args.workdir { Some( value ) if value.starts_with( '/' ) && !value.contains( '\0' ) => value, Some( _ ) => return Err( fail( "远程workdir须为绝对POSIX路径" ) ), None => &self.config.workdir };
		let mut state = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), state = self.state.lock() => state };
		let sandbox_id = match self.sandbox( owner, &mut state, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let sandbox = match state.sessions.get_mut( &owner ) { Some( value ) => value, None => return Err( fail( "沙箱登记缺失" ) ) };
		if sandbox.jobs.iter().any( |job| job.status == "starting" || job.status == "unknown" ) { return Err( fail( "上次远程命令状态未知，请用process_manage poll/kill核对，未重放或启动新命令" ) ); }
		if sandbox.jobs.iter().filter( |job| !terminal( &job.status ) ).count() >= 8 { return Err( fail( "当前会话最多8个远程命令" ) ); }
		if sandbox.jobs.len() >= 64 { if let Some( index ) = sandbox.jobs.iter().position( |job| terminal( &job.status ) ) { sandbox.jobs.remove( index ); } else { return Err( fail( "远程命令历史已满" ) ); } }
		let id = Uuid::new_v4().to_string(); sandbox.jobs.push( Job { id: id.clone(), status: "starting".into(), persist: args.persist_on_release, notify: args.notify_on_complete || args.notify == Some( json!( true ) ), notified: false, remote_id: None } ); if let Err( error ) = self.save( &state ) { return Err( error ); }
		let path = format!( "/v1/sandboxes/{sandbox_id}/execs" ); let body = json!( { "execId": id, "command": args.command, "cwd": cwd, "timeoutMs": timeout * 1000 } );
		let response = if self.config.modal.is_some() { let Some( sandbox ) = state.sessions.get( &owner ) else { return Err( fail( "Modal登记缺失" ) ); }; self.modal_exec( sandbox, &id, &args.command, cwd, timeout, cancel ).await } else if self.config.cloud.is_some() { self.cloud_exec( &sandbox_id, &id, &args.command, cwd, timeout, cancel ).await } else { self.request( reqwest::Method::POST, &path, Some( body ), None, cancel ).await };
		let response = match response { Ok( value ) => value, Err( error ) => { self.mark( &mut state, owner, &id, "unknown" ); if let Err( failure ) = self.save( &state ) { return Err( failure ); } drop( state ); if matches!( error, AgentError::Cancelled ) && let Err( failure ) = self.cancel( owner, &id ).await { return Err( failure ); } return Err( error ); } };
		if response[ "execId" ] != id { self.mark( &mut state, owner, &id, "unknown" ); if let Err( error ) = self.save( &state ) { return Err( error ); } return Err( fail( "远程执行响应ID不匹配，命令状态保留未知" ) ); }
		let first = match self.apply_response( &mut state, owner, &id, &response ) { Ok( value ) => value, Err( error ) => return Err( error ) }; drop( state );
		if args.background || first[ "finished" ] == true { return result( first ); }
		self.wait( owner, &id, Duration::from_secs( timeout + 10 ), true, cancel ).await
	}
	fn mark( &self, state: &mut Journal, owner: SessionId, id: &str, status: &str ) { if let Some( sandbox ) = state.sessions.get_mut( &owner ) && let Some( job ) = sandbox.jobs.iter_mut().find( |job| job.id == id ) { job.status = status.into(); } }
	fn apply_response( &self, state: &mut Journal, owner: SessionId, id: &str, response: &Value ) -> Result< Value, AgentError > {
		let status = match response[ "status" ].as_str() { Some( value @ ( "queued" | "running" | "completed" | "failed" | "cancelled" | "timeout" ) ) => value, _ => return Err( fail( "远程执行状态无效" ) ) }; let finished = terminal( status );
		let code = response[ "returncode" ].as_i64(); if finished && status != "cancelled" && code.is_none() { return Err( fail( "远程执行已结束但缺少返回码，未推测成功" ) ); }
		if let Some( remote ) = response[ "remote_id" ].as_str() {
			if !valid_id( remote ) { return Err( fail( "远端命令ID无效" ) ); }
			if let Some( sandbox ) = state.sessions.get_mut( &owner ) && let Some( job ) = sandbox.jobs.iter_mut().find( |job| job.id == id ) { job.remote_id = Some( remote.into() ); }
		}
		self.mark( state, owner, id, status ); if let Err( error ) = self.save( state ) { return Err( error ); }
		let text = match response[ "output" ].as_str() { Some( value ) => value, None => "" }; let count = text.chars().count();
		Ok( json!( { "session_id": id, "status": status, "finished": finished, "exit_code": code, "output": text.chars().take( 256 * 1024 ).collect::< String >(), "truncated": count > 256 * 1024 || response[ "truncated" ] == true, "backend": if self.config.modal.is_some() { "modal" } else { match &self.config.cloud { Some( cloud ) => cloud.label(), None => "managed_modal" } } } ) )
	}
	async fn poll( &self, owner: SessionId, id: &str, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if self.config.modal.is_some() {
			let mut state = self.state.lock().await; let Some( sandbox ) = state.sessions.get( &owner ) else { return Err( fail( "当前会话没有该远程进程" ) ); }; let Some( job ) = sandbox.jobs.iter().find( |job| job.id == id ) else { return Err( fail( "当前会话没有该远程进程" ) ); };
			let value = match self.modal_poll( sandbox, job, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return self.apply_response( &mut state, owner, id, &value );
		}
		let mut state = self.state.lock().await; let sandbox = match state.sessions.get( &owner ) { Some( value ) if value.jobs.iter().any( |job| job.id == id ) => value, _ => return Err( fail( "当前会话没有该远程进程" ) ) }; let Some( sandbox_id ) = &sandbox.id else { return Err( fail( "远程沙箱创建状态未知" ) ); };
		let response = if self.config.cloud.is_some() { let job = match sandbox.jobs.iter().find( |job| job.id == id ) { Some( value ) => value, None => return Err( fail( "远程进程缺失" ) ) }; self.cloud_poll( sandbox_id, job, cancel ).await } else { self.request( reqwest::Method::GET, &format!( "/v1/sandboxes/{sandbox_id}/execs/{id}" ), None, None, cancel ).await };
		let response = match response { Ok( value ) => value, Err( error ) => return Err( error ) };
		if response.get( "execId" ).is_some_and( |value| value != id ) { return Err( fail( "远程轮询响应ID不匹配" ) ); } self.apply_response( &mut state, owner, id, &response )
	}
	async fn wait( &self, owner: SessionId, id: &str, timeout: Duration, cancel_remote: bool, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let started = Instant::now();
		loop {
			if cancel.is_cancelled() { if cancel_remote && let Err( error ) = self.cancel( owner, id ).await { return Err( error ); } return Err( AgentError::Cancelled ); }
			let value = match self.poll( owner, id, cancel ).await { Ok( value ) => value, Err( AgentError::Cancelled ) => { if cancel_remote && let Err( error ) = self.cancel( owner, id ).await { return Err( error ); } return Err( AgentError::Cancelled ); }, Err( error ) => return Err( error ) };
			if value[ "finished" ] == true { return result( value ); }
			if started.elapsed() >= timeout { if cancel_remote { if let Err( error ) = self.cancel( owner, id ).await { return Err( error ); } return Err( fail( "远程命令超过等待时限，已确认取消" ) ); } return result( value ); }
			tokio::select! { biased; _ = cancel.cancelled() => {}, _ = tokio::time::sleep( Duration::from_millis( 250 ) ) => {} }
		}
	}
	async fn cancel( &self, owner: SessionId, id: &str ) -> Result< (), AgentError > {
		if self.config.modal.is_some() {
			let mut state = self.state.lock().await; let Some( job ) = state.sessions.get( &owner ).and_then( |sandbox| sandbox.jobs.iter().find( |job| job.id == id ) ) else { return Err( fail( "当前会话没有该远程进程" ) ); }; if terminal( &job.status ) { return Ok( () ); }
			return self.modal_shutdown( &mut state, owner ).await;
		}
		let work = async {
			if self.config.cloud.is_some() {
				let mut state = self.state.lock().await; let sandbox = match state.sessions.get( &owner ) { Some( value ) => value, None => return Err( fail( "当前会话没有该远程进程" ) ) }; let Some( sandbox_id ) = &sandbox.id else { return Err( fail( "远程沙箱创建状态未知" ) ); }; let job = match sandbox.jobs.iter().find( |job| job.id == id ) { Some( value ) => value, None => return Err( fail( "当前会话没有该远程进程" ) ) };
				if terminal( &job.status ) { return Ok( () ); }
				match self.cloud_cancel( sandbox_id, job ).await { Ok( true ) => { if let Err( error ) = self.apply_response( &mut state, owner, id, &json!( { "status": "cancelled" } ) ) { return Err( error ); } return Ok( () ); }, Ok( false ) => {}, Err( error ) => return Err( error ) } drop( state );
			} else {
			let state = self.state.lock().await; let sandbox = match state.sessions.get( &owner ) { Some( value ) if value.jobs.iter().any( |job| job.id == id ) => value, _ => return Err( fail( "当前会话没有该远程进程" ) ) }; let Some( sandbox_id ) = &sandbox.id else { return Err( fail( "远程创建状态未知" ) ); }; let path = format!( "/v1/sandboxes/{sandbox_id}/execs/{id}/cancel" ); drop( state );
			if let Err( error ) = self.request( reqwest::Method::POST, &path, None, None, &CancellationToken::new() ).await { return Err( error ); }
			}
			loop { let value = match self.poll( owner, id, &CancellationToken::new() ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; if value[ "finished" ] == true { return Ok( () ); } tokio::time::sleep( Duration::from_millis( 100 ) ).await; }
		};
		match tokio::time::timeout( Duration::from_secs( 10 ), work ).await { Ok( result ) => result, Err( _ ) => Err( fail( "取消远程进程后未在10秒内确认终止；登记保留，请继续核对" ) ) }
	}
	pub(super) async fn manage( &self, owner: SessionId, args: ProcessArgs, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if args.action == "list" { let state = self.state.lock().await; return output( &match state.sessions.get( &owner ) { Some( value ) => json!( value.jobs ), None => json!( [] ) } ); }
		let id = match args.session_id { Some( value ) if valid_id( &value ) => value, _ => return Err( fail( "远程进程操作需要完整session_id" ) ) };
		if ( self.config.cloud.is_some() || self.config.modal.is_some() ) && matches!( args.action.as_str(), "write" | "submit" | "close" ) {
			let state = self.state.lock().await; let sandbox = match state.sessions.get( &owner ) { Some( value ) => value, None => return Err( fail( "当前会话没有该远程进程" ) ) }; let Some( sandbox_id ) = &sandbox.id else { return Err( fail( "远程沙箱创建状态未知" ) ); }; let job = match sandbox.jobs.iter().find( |job| job.id == id ) { Some( value ) => value, None => return Err( fail( "当前会话没有该远程进程" ) ) };
			let data = match &args.data { Some( value ) => value, None => "" }; let response = if self.config.modal.is_some() { self.modal_input( sandbox, job, &args.action, data, cancel ).await } else { self.cloud_input( sandbox_id, job, &args.action, data, cancel ).await };
			return match response { Ok( value ) => result( value ), Err( error ) => Err( error ) };
		}
		match args.action.as_str() {
			"poll" | "log" => match self.poll( owner, &id, cancel ).await { Ok( value ) => result( value ), Err( error ) => Err( error ) },
			"wait" => self.wait( owner, &id, Duration::from_secs( match args.timeout { Some( value ) if ( 1..=60 ).contains( &value ) => value, None => 30, _ => return Err( fail( "wait timeout为1..60秒" ) ) } ), false, cancel ).await,
			"kill" => match self.cancel( owner, &id ).await { Ok( () ) => output( &json!( { "session_id": id, "terminated": true, "scope": if self.config.modal.is_some() { "session_sandbox" } else { "process" } } ) ), Err( error ) => Err( error ) },
			_ => Err( fail( "managed_modal只支持list/poll/log/wait/kill，服务不支持交互输入与PTY" ) ),
		}
	}
	pub(super) async fn notifications( &self, owner: SessionId ) -> Result< Vec< Value >, AgentError > {
		let pending: Vec< _ > = { let state = self.state.lock().await; match state.sessions.get( &owner ) { Some( sandbox ) => sandbox.jobs.iter().filter( |job| job.notify && !job.notified && !terminal( &job.status ) ).map( |job| job.id.clone() ).collect(), None => Vec::new() } };
		for id in pending { if let Err( error ) = self.poll( owner, &id, &CancellationToken::new() ).await { return Err( error ); } }
		let mut state = self.state.lock().await; let mut notices = Vec::new();
		if let Some( sandbox ) = state.sessions.get_mut( &owner ) { for job in &mut sandbox.jobs { if job.notify && !job.notified && terminal( &job.status ) { notices.push( json!( { "kind": "process_finished", "session_id": job.id, "status": job.status } ) ); job.notified = true; } } }
		if let Err( error ) = self.save( &state ) { return Err( error ); } Ok( notices )
	}
	pub(super) async fn release( &self, selected: Option< SessionId > ) -> Result< (), AgentError > {
		let mut state = self.state.lock().await; let owners: Vec< _ > = state.sessions.keys().copied().filter( |value| selected.is_none_or( |owner| owner == *value ) ).collect(); let mut errors = Vec::new();
		for owner in owners {
			let Some( sandbox ) = state.sessions.get( &owner ).cloned() else { continue; };
			if self.config.modal.is_some() {
				if selected.is_some() && sandbox.jobs.iter().any( |job| job.persist && !terminal( &job.status ) ) { continue; }
				match self.modal_shutdown( &mut state, owner ).await {
					Ok( () ) => {
						if self.config.persistent_filesystem { if let Some( saved ) = state.sessions.get_mut( &owner ) { saved.jobs.clear(); } } else { state.sessions.remove( &owner ); }
						if let Err( error ) = self.save( &state ) { return Err( error ); }
					},
					Err( error ) => errors.push( error.to_string() ),
				} continue;
			}
			if selected.is_some() && sandbox.jobs.iter().any( |job| job.persist && !terminal( &job.status ) ) {
				drop( state );
				for job in sandbox.jobs.iter().filter( |job| !job.persist && !terminal( &job.status ) ) { if let Err( error ) = self.cancel( owner, &job.id ).await { errors.push( error.to_string() ); } }
				state = self.state.lock().await; continue;
			}
			let response = if self.config.cloud.is_some() { self.cloud_release( &sandbox ).await } else {
				let sandbox_id = match &sandbox.id { Some( value ) => value.clone(), None => { errors.push( "存在创建结果未知的沙箱，保留创建键以便恢复".into() ); continue; } };
				self.request( reqwest::Method::POST, &format!( "/v1/sandboxes/{sandbox_id}/terminate" ), Some( json!( { "snapshotBeforeTerminate": self.config.persistent_filesystem } ) ), None, &CancellationToken::new() ).await
			}; match response {
				Ok( value ) if value[ "terminated" ] == true || matches!( value[ "status" ].as_str(), Some( "terminated" | "stopped" | "deleted" ) ) => {
					if value[ "retained" ] == true { if let Some( sandbox ) = state.sessions.get_mut( &owner ) { sandbox.id = None; sandbox.jobs.clear(); } } else { state.sessions.remove( &owner ); }
					if let Err( error ) = self.save( &state ) { return Err( error ); }
				},
				Ok( _ ) => errors.push( "终止请求已送达但远端未返回终止确认，保留登记以便核对".into() ), Err( error ) => errors.push( error.to_string() ),
			}
		}
		if errors.is_empty() { Ok( () ) } else { Err( fail( &errors.join( "; " ) ) ) }
	}
}

fn result( value: Value ) -> Result< ToolOutput, AgentError > { let is_error = value[ "finished" ] == true && ( value[ "status" ] != "completed" || value[ "exit_code" ] != 0 ); Ok( ToolOutput { content: value.to_string(), is_error } ) }

#[ cfg( test ) ]
#[ path = "execution_managed_tests.rs" ]
mod tests;

#[ cfg( test ) ]
#[ path = "execution_cloud_tests.rs" ]
mod cloud_tests;
