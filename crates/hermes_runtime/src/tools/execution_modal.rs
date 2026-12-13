//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/execution_modal.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 15:50:00 Mon

use super::*;
use prost::Message;
use tonic::{ Request, metadata::{ MetadataMap, MetadataValue }, transport::{ Channel, ClientTlsConfig, Endpoint } };

#[ path = "execution_modal_wire.rs" ]
mod wire;
use wire as w;

#[ derive( Clone, Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct NativeModalConfig { pub app_name: String, pub environment: String, pub token_id_env: String, pub image_builder_version: String }

impl NativeModalConfig {
	pub(super) fn validate( &self, endpoint: &str, image: &str ) -> Result< (), AgentError > {
		if !valid_id( &self.app_name ) || !valid_id( &self.environment ) || !valid_id( &self.image_builder_version.replace( '.', "-" ) ) || self.token_id_env.is_empty() || !self.token_id_env.bytes().all( |byte| byte.is_ascii_alphanumeric() || byte == b'_' ) || image.is_empty() || image.bytes().any( |byte| byte.is_ascii_whitespace() || byte.is_ascii_control() ) { return Err( fail( "Modal应用、环境、认证变量、映像或构建器版本无效" ) ); }
		match checked_endpoint( endpoint, true ) { Ok( _ ) => Ok( () ), Err( error ) => Err( error ) }
	}
}

fn checked_endpoint( text: &str, local: bool ) -> Result< Endpoint, AgentError > {
	let url = match reqwest::Url::parse( text ) { Ok( value ) => value, Err( _ ) => return Err( fail( "Modal端点无效" ) ) };
	let loopback = match url.host_str() { Some( host ) => match host.trim_start_matches( '[' ).trim_end_matches( ']' ).parse::< std::net::IpAddr >() { Ok( ip ) => ip.is_loopback(), Err( _ ) => false }, None => false };
	if !( url.scheme() == "https" || local && url.scheme() == "http" && loopback ) || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() || url.path() != "/" { return Err( fail( "Modal须使用无凭据和路径的HTTPS端点；HTTP仅允许显式本机测试" ) ); }
	let endpoint = match Endpoint::from_shared( text.trim_end_matches( '/' ).to_owned() ) { Ok( value ) => value.connect_timeout( Duration::from_secs( 5 ) ).timeout( Duration::from_secs( 45 ) ), Err( _ ) => return Err( fail( "Modal gRPC端点无效" ) ) };
	if url.scheme() == "https" { match endpoint.tls_config( ClientTlsConfig::new().with_native_roots() ) { Ok( value ) => Ok( value ), Err( _ ) => Err( fail( "无法配置Modal TLS验证" ) ) } } else { Ok( endpoint ) }
}

fn secret_header( text: &str ) -> Result< MetadataValue< tonic::metadata::Ascii >, AgentError > {
	let mut header = match MetadataValue::try_from( text ) { Ok( value ) if !text.is_empty() => value, _ => return Err( fail( "Modal认证值缺失或格式无效" ) ) }; header.set_sensitive( true ); Ok( header )
}
fn rpc_error( error: tonic::Status ) -> AgentError {
	match error.code() { tonic::Code::NotFound => AgentError::NotFound( "Modal资源或执行记录".into() ), code => fail( &format!( "Modal gRPC返回{code:?}；未回显服务正文，未重放命令" ) ) }
}

struct Rpc { channel: Channel, headers: MetadataMap, service: &'static str }
impl Rpc {
	fn request< T >( &self, value: T ) -> Request< T > { let mut request = Request::new( value ); *request.metadata_mut() = self.headers.clone(); request.set_timeout( Duration::from_secs( 45 ) ); request }
	fn path( &self, method: &str ) -> Result< tonic::codegen::http::uri::PathAndQuery, AgentError > {
		match format!( "/{}/{method}", self.service ).parse() { Ok( value ) => Ok( value ), Err( _ ) => Err( fail( "Modal RPC名称无效" ) ) }
	}
	async fn call< A: Message + Default + Send + Sync + 'static, B: Message + Default + Send + Sync + 'static >( &self, method: &str, value: A, cancel: &CancellationToken ) -> Result< B, AgentError > {
		let path = match self.path( method ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let work = async {
			let mut grpc = tonic::client::Grpc::new( self.channel.clone() ).max_decoding_message_size( 2 * 1024 * 1024 ).max_encoding_message_size( 2 * 1024 * 1024 );
			if grpc.ready().await.is_err() { return Err( fail( "Modal连接不可用；未重放命令" ) ); }
			match grpc.unary( self.request( value ), path, tonic_prost::ProstCodec::< A, B >::default() ).await { Ok( value ) => Ok( value.into_inner() ), Err( error ) => Err( rpc_error( error ) ) }
		};
		tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Cancelled ), result = tokio::time::timeout( Duration::from_secs( 45 ), work ) => match result { Ok( value ) => value, Err( _ ) => Err( fail( "Modal请求超时；结果可能未知，未重放" ) ) } }
	}
	async fn stream< A: Message + Default + Send + Sync + 'static, B: Message + Default + Send + Sync + 'static >( &self, method: &str, value: A, cancel: &CancellationToken ) -> Result< tonic::Streaming< B >, AgentError > {
		let path = match self.path( method ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let work = async {
			let mut grpc = tonic::client::Grpc::new( self.channel.clone() ).max_decoding_message_size( 2 * 1024 * 1024 ).max_encoding_message_size( 2 * 1024 * 1024 );
			if grpc.ready().await.is_err() { return Err( fail( "Modal流连接不可用" ) ); }
			match grpc.server_streaming( self.request( value ), path, tonic_prost::ProstCodec::< A, B >::default() ).await { Ok( value ) => Ok( value.into_inner() ), Err( error ) => Err( rpc_error( error ) ) }
		};
		tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Cancelled ), result = tokio::time::timeout( Duration::from_secs( 45 ), work ) => match result { Ok( value ) => value, Err( _ ) => Err( fail( "Modal建立流超时" ) ) } }
	}
}

impl ManagedModal {
	fn modal_control( &self ) -> Result< Rpc, AgentError > {
		let Some( config ) = &self.config.modal else { return Err( fail( "未配置原生Modal" ) ); };
		let id = match std::env::var( &config.token_id_env ) { Ok( value ) => zeroize::Zeroizing::new( value ), Err( _ ) => return Err( fail( "Modal token ID环境变量未设置" ) ) };
		let secret = match std::env::var( &self.config.api_key_env ) { Ok( value ) => zeroize::Zeroizing::new( value ), Err( _ ) => return Err( fail( "Modal token secret环境变量未设置" ) ) };
		let mut headers = MetadataMap::new();
		for ( name, value ) in [ ( "x-modal-token-id", id.as_str() ), ( "x-modal-token-secret", secret.as_str() ), ( "x-modal-client-version", "1.3.1" ) ] { let header = match secret_header( value ) { Ok( value ) => value, Err( error ) => return Err( error ) }; headers.insert( name, header ); }
		let endpoint = match checked_endpoint( &self.config.endpoint, true ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		Ok( Rpc { channel: endpoint.connect_lazy(), headers, service: "modal.client.ModalClient" } )
	}
	async fn modal_owned( &self, rpc: &Rpc, id: &str, key: &str, cancel: &CancellationToken ) -> Result< (), AgentError > {
		let tags: w::Tags = match rpc.call( "SandboxTagsGet", w::Id { id: id.into() }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if tags.tags.iter().filter( |tag| tag.tag_name == "hermes-owner" ).count() != 1 || !tags.tags.iter().any( |tag| tag.tag_name == "hermes-owner" && tag.tag_value == key ) { return Err( fail( "Modal沙箱归属标签不匹配，未执行、接管或终止" ) ); } Ok( () )
	}
	async fn modal_lookup( &self, rpc: &Rpc, sandbox: &Sandbox, cancel: &CancellationToken ) -> Result< Option< String >, AgentError > {
		let Some( config ) = &self.config.modal else { return Err( fail( "Modal配置缺失" ) ); };
		let id = if let Some( id ) = &sandbox.id { id.clone() } else {
			let value: w::Id = match rpc.call( "SandboxGetFromName", w::NamedSandbox { sandbox_name: format!( "hermes-{}", sandbox.create_key ), app_name: config.app_name.clone(), environment_name: config.environment.clone() }, cancel ).await { Ok( value ) => value, Err( AgentError::NotFound( _ ) ) => return Ok( None ), Err( error ) => return Err( error ) }; value.id
		};
		if !valid_id( &id ) { return Err( fail( "Modal返回无效沙箱ID" ) ); }
		if let Err( error ) = self.modal_owned( rpc, &id, &sandbox.create_key, cancel ).await { return Err( error ); } Ok( Some( id ) )
	}
	async fn modal_image( &self, rpc: &Rpc, app: &str, snapshot: Option< &str >, cancel: &CancellationToken ) -> Result< String, AgentError > {
		let image = match snapshot { Some( value ) => value, None => &self.config.image };
		if image.starts_with( "im-" ) && valid_id( image ) { return Ok( image.into() ); }
		let Some( config ) = &self.config.modal else { return Err( fail( "Modal配置缺失" ) ); };
		let built: w::ImageResult = match rpc.call( "ImageGetOrCreate", w::Build { image: Some( w::Image { dockerfile_commands: vec![ format!( "FROM {image}" ) ] } ), app_id: app.into(), builder_version: config.image_builder_version.clone() }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if !built.image_id.starts_with( "im-" ) || !valid_id( &built.image_id ) { return Err( fail( "Modal构建返回无效映像ID" ) ); }
		if let Some( status ) = built.result && status.status != 0 { return match status.status { 1 => Ok( built.image_id ), _ => Err( fail( "Modal映像构建失败" ) ) }; }
		let deadline = tokio::time::Instant::now() + Duration::from_secs( 180 ); let mut cursor = String::new();
		loop {
			let mut stream = match rpc.stream::< _, w::ImageProgress >( "ImageJoinStreaming", w::JoinImage { image_id: built.image_id.clone(), timeout: 30.0, last_entry_id: cursor.clone() }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			loop {
				let item = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), result = tokio::time::timeout_at( deadline, stream.message() ) => match result { Ok( value ) => value, Err( _ ) => return Err( fail( "Modal映像构建超过180秒；可稍后核对" ) ) } };
				let item = match item { Ok( Some( value ) ) => value, Ok( None ) => break, Err( error ) => return Err( rpc_error( error ) ) };
				if item.entry_id.len() > 4096 { return Err( fail( "Modal构建游标过长" ) ); }
				if !item.entry_id.is_empty() { cursor = item.entry_id; }
				if let Some( status ) = item.result && status.status != 0 { return match status.status { 1 => Ok( built.image_id ), _ => Err( fail( "Modal映像构建失败" ) ) }; }
				if item.eof { return Err( fail( "Modal构建流结束但缺少成功状态" ) ); }
			}
			tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), _ = tokio::time::sleep( Duration::from_millis( 100 ) ) => {} }
			if tokio::time::Instant::now() >= deadline { return Err( fail( "Modal映像构建超过180秒" ) ); }
		}
	}
	pub(super) async fn modal_create( &self, sandbox: &Sandbox, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let rpc = match self.modal_control() { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Some( id ) = match self.modal_lookup( &rpc, sandbox, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) } { return Ok( json!( { "id": id } ) ); }
		let Some( config ) = &self.config.modal else { return Err( fail( "Modal配置缺失" ) ); };
		let app: w::AppResponse = match rpc.call( "AppGetOrCreate", w::AppRequest { app_name: config.app_name.clone(), environment_name: config.environment.clone(), object_creation_type: 1 }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if !valid_id( &app.app_id ) { return Err( fail( "Modal应用ID无效" ) ); }
		let image = match self.modal_image( &rpc, &app.app_id, sandbox.snapshot.as_deref(), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let definition = w::Definition { entrypoint_args: vec![ "/bin/sh".into(), "-c".into(), "sleep 3600".into() ], image_id: image, resources: Some( w::Resources { milli_cpu: match self.config.cpu { Some( value ) => value * 1000, None => 1000 }, memory_mb: match self.config.memory_mib { Some( value ) => value, None => 5120 } } ), timeout_secs: 3600, workdir: None, name: Some( format!( "hermes-{}", sandbox.create_key ) ) };
		let value: w::Id = match rpc.call( "SandboxCreate", w::Create { app_id: app.app_id, definition: Some( definition ), tags: vec![ w::Tag { tag_name: "hermes-owner".into(), tag_value: sandbox.create_key.clone() } ] }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if !valid_id( &value.id ) { return Err( fail( "Modal创建未返回有效沙箱ID" ) ); }
		if let Err( error ) = self.modal_owned( &rpc, &value.id, &sandbox.create_key, cancel ).await { return Err( error ); } Ok( json!( { "id": value.id } ) )
	}
	async fn modal_router( &self, sandbox: &Sandbox, cancel: &CancellationToken ) -> Result< ( String, Rpc ), AgentError > {
		let rpc = match self.modal_control() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let id = match self.modal_lookup( &rpc, sandbox, cancel ).await { Ok( Some( value ) ) => value, Ok( None ) => return Err( fail( "Modal沙箱不存在" ) ), Err( error ) => return Err( error ) };
		let task: w::TaskResponse = match rpc.call( "SandboxGetTaskId", w::TaskRequest { sandbox_id: id, timeout: Some( 30.0 ), wait_until_ready: true }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if task.task_result.is_some_and( |result| result.status != 0 ) { return Err( fail( "Modal沙箱已经结束，请释放登记后重建" ) ); }
		let task = match task.task_id { Some( value ) if valid_id( &value ) => value, _ => return Err( fail( "Modal未返回就绪任务" ) ) };
		let access: w::Access = match rpc.call( "TaskGetCommandRouterAccess", w::Id { id: task.clone() }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let token = zeroize::Zeroizing::new( access.jwt ); let header = match secret_header( &format!( "Bearer {}", token.as_str() ) ) { Ok( value ) if !token.is_empty() => value, _ => return Err( fail( "Modal命令路由认证缺失" ) ) };
		let endpoint = match checked_endpoint( &access.url, self.config.endpoint.starts_with( "http://" ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut headers = MetadataMap::new(); headers.insert( "authorization", header ); Ok( ( task, Rpc { channel: endpoint.connect_lazy(), headers, service: "modal.task_command_router.TaskCommandRouter" } ) )
	}
	pub(super) async fn modal_exec( &self, sandbox: &Sandbox, id: &str, command: &str, cwd: &str, timeout: u64, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let ( task, rpc ) = match self.modal_router( sandbox, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let command = format!( "mkdir -p -- {} && cd -- {} && exec /bin/sh -lc {}", shell_quote( cwd ), shell_quote( cwd ), shell_quote( command ) );
		let request = w::Start { task_id: task, exec_id: id.into(), command_args: vec![ "/bin/sh".into(), "-c".into(), command ], stdout_config: 1, stderr_config: 2, timeout_secs: Some( timeout as u32 ), workdir: None };
		match rpc.call::< _, w::Empty >( "TaskExecStart", request, cancel ).await { Ok( _ ) => Ok( json!( { "execId": id, "remote_id": id, "status": "running" } ) ), Err( error ) => Err( error ) }
	}
	pub(super) async fn modal_poll( &self, sandbox: &Sandbox, job: &Job, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if job.status == "cancelled" { return Ok( json!( { "execId": job.id, "status": "cancelled" } ) ); }
		let ( task, rpc ) = match self.modal_router( sandbox, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let status: w::Exit = match rpc.call( "TaskExecPoll", w::Exec { task_id: task.clone(), exec_id: job.id.clone() }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let code = match status.exit_status { Some( w::ExitStatus::Code( code ) ) => Some( code ), Some( w::ExitStatus::Signal( signal ) ) => Some( -signal ), None => None };
		let mut stream = match rpc.stream::< _, w::Data >( "TaskExecStdioRead", w::Read { task_id: task, exec_id: job.id.clone(), offset: 0, file_descriptor: 0 }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let deadline = tokio::time::Instant::now() + Duration::from_millis( 500 ); let mut bytes = Vec::new(); let mut truncated = false;
		loop {
			let next = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), result = tokio::time::timeout_at( deadline, stream.message() ) => result };
			match next {
				Ok( Ok( Some( chunk ) ) ) => { let remaining = 1024 * 1024 - bytes.len(); if chunk.data.len() > remaining { bytes.extend_from_slice( &chunk.data[ ..remaining ] ); truncated = true; break; } bytes.extend_from_slice( &chunk.data ); },
				Ok( Ok( None ) ) => break, Ok( Err( error ) ) => return Err( rpc_error( error ) ), Err( _ ) => { truncated = true; break; },
			}
		}
		Ok( json!( { "execId": job.id, "remote_id": job.id, "status": match code { Some( 0 ) => "completed", Some( _ ) => "failed", None => "running" }, "returncode": code, "output": String::from_utf8_lossy( &bytes ), "truncated": truncated } ) )
	}
	pub(super) async fn modal_input( &self, sandbox: &Sandbox, job: &Job, action: &str, data: &str, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if sandbox.releasing || terminal( &job.status ) || data.len() > 256 * 1024 { return Err( fail( "Modal输入须不超过256KiB且执行仍在运行、未开始释放" ) ); }
		let ( task, rpc ) = match self.modal_router( sandbox, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let status: w::InputStatus = match rpc.call( "TaskExecStdinStatus", w::Exec { task_id: task.clone(), exec_id: job.id.clone() }, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if status.closed { return Err( fail( "Modal输入已经关闭" ) ); }
		let data = if action == "submit" { format!( "{data}\n" ).into_bytes() } else { data.as_bytes().to_vec() }; let size = data.len();
		let request = w::Input { task_id: task, exec_id: job.id.clone(), offset: status.num_bytes_written, data, eof: action == "close" };
		match rpc.call::< _, w::Empty >( "TaskExecStdinWrite", request, cancel ).await { Ok( _ ) => Ok( json!( { "session_id": job.id, "accepted": true, "bytes": size, "offset": status.num_bytes_written } ) ), Err( error ) => Err( error ) }
	}
	pub(super) async fn modal_shutdown( &self, state: &mut Journal, owner: SessionId ) -> Result< (), AgentError > {
		let Some( mut sandbox ) = state.sessions.get( &owner ).cloned() else { return Ok( () ); };
		let cancel = CancellationToken::new(); let rpc = match self.modal_control() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let id = match self.modal_lookup( &rpc, &sandbox, &cancel ).await { Ok( Some( value ) ) => value, Ok( None ) => { if let Some( saved ) = state.sessions.get_mut( &owner ) { saved.releasing = false; } return self.save( state ); }, Err( error ) => return Err( error ) };
		sandbox.id = Some( id.clone() ); sandbox.releasing = true; state.sessions.insert( owner, sandbox.clone() ); if let Err( error ) = self.save( state ) { return Err( error ); }
		let previous: w::WaitResult = match rpc.call( "SandboxWait", w::Wait { sandbox_id: id.clone(), timeout: 0.0 }, &cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let already_stopped = previous.result.is_some_and( |result| result.status != 0 );
		if already_stopped && self.config.persistent_filesystem && ( sandbox.snapshot.is_none() || sandbox.snapshot_sandbox.as_deref() != Some( id.as_str() ) ) { return Err( fail( "Modal已经终止且没有本次沙箱的已确认快照；保留登记，不声称文件可恢复" ) ); }
		if !already_stopped && self.config.persistent_filesystem && sandbox.snapshot_sandbox.as_deref() != Some( id.as_str() ) {
			let snapshot_key = match &sandbox.snapshot_key { Some( value ) => value.clone(), None => Uuid::new_v4().to_string() };
			if let Some( saved ) = state.sessions.get_mut( &owner ) { saved.snapshot_key = Some( snapshot_key.clone() ); }
			if let Err( error ) = self.save( state ) { return Err( error ); }
			let ( task, router ) = match self.modal_router( &sandbox, &cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let snapshot: w::Id = match router.call( "TaskSnapshotFilesystem", w::Snapshot { task_id: task, snapshot_id: snapshot_key, ttl_seconds: Some( -1 ) }, &cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			if !snapshot.id.starts_with( "im-" ) || !valid_id( &snapshot.id ) { return Err( fail( "Modal快照未返回有效映像ID，未终止沙箱" ) ); }
			if let Some( saved ) = state.sessions.get_mut( &owner ) { saved.snapshot = Some( snapshot.id ); saved.snapshot_sandbox = Some( id.clone() ); }
			if let Err( error ) = self.save( state ) { return Err( error ); }
		}
		if !already_stopped && let Err( error ) = rpc.call::< _, w::WaitResult >( "SandboxTerminate", w::Id { id: id.clone() }, &cancel ).await { return Err( error ); }
		let stopped: w::WaitResult = match rpc.call( "SandboxWait", w::Wait { sandbox_id: id, timeout: 5.0 }, &cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if stopped.result.is_none_or( |result| result.status == 0 ) { return Err( fail( "Modal尚未确认终止；保留沙箱与快照登记" ) ); }
		if let Some( saved ) = state.sessions.get_mut( &owner ) { saved.id = None; saved.releasing = false; saved.snapshot_key = None; for job in &mut saved.jobs { if !terminal( &job.status ) { job.status = "cancelled".into(); } } } self.save( state )
	}
}

fn shell_quote( value: &str ) -> String { format!( "'{}'", value.replace( '\'', "'\\''" ) ) }

#[ cfg( test ) ]
#[ path = "execution_modal_tests.rs" ]
mod tests;
