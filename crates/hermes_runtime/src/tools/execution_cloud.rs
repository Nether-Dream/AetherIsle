//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/execution_cloud.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:48:20 Mon

use super::*;
use reqwest::{ Method, Url };

#[ derive( Clone, Serialize, Deserialize ) ]
#[ serde( tag = "provider", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum CloudBackend {
	Vercel { project_id: String, team_id: String, runtime: String },
	Daytona { toolbox_endpoint: String, organization_id: Option< String >, target: Option< String > },
}

impl CloudBackend {
	pub(super) fn validate( &self ) -> Result< (), AgentError > {
		match self {
			Self::Vercel { project_id, team_id, runtime } if valid_id( project_id ) && valid_id( team_id ) && valid_id( runtime ) => Ok( () ),
			Self::Daytona { toolbox_endpoint, organization_id, target } if organization_id.as_ref().is_none_or( |value| valid_id( value ) ) && target.as_ref().is_none_or( |value| valid_id( value ) ) => match Url::parse( toolbox_endpoint ) { Ok( url ) if matches!( url.scheme(), "http" | "https" ) && url.host_str().is_some() && url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none() => Ok( () ), _ => Err( fail( "Daytona toolbox_endpoint须为显式HTTP(S)端点" ) ) },
			_ => Err( fail( "云端执行项目、团队、运行时或组织配置无效" ) ),
		}
	}
	pub(super) fn label( &self ) -> &'static str { match self { Self::Vercel { .. } => "vercel", Self::Daytona { .. } => "daytona" } }
}

fn remote_id( value: &Value ) -> Result< String, AgentError > { match value.as_str() { Some( value ) if valid_id( value ) => Ok( value.into() ), _ => Err( fail( "云端返回无效资源ID，未继续操作" ) ) } }
fn quote( value: &str ) -> String { format!( "'{}'", value.replace( '\'', "'\\''" ) ) }

impl ManagedModal {
	fn cloud( &self ) -> Result< &CloudBackend, AgentError > { match &self.config.cloud { Some( value ) => Ok( value ), None => Err( fail( "未配置原生云端执行" ) ) } }
	fn cloud_url( &self, path: &str, toolbox: Option< &str > ) -> Result< Url, AgentError > {
		let cloud = match self.cloud() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let base = match ( cloud, toolbox ) { ( CloudBackend::Daytona { toolbox_endpoint, .. }, Some( id ) ) => format!( "{}/{id}", toolbox_endpoint.trim_end_matches( '/' ) ), _ => self.config.endpoint.trim_end_matches( '/' ).into() };
		let mut url = match Url::parse( &format!( "{base}{path}" ) ) { Ok( value ) => value, Err( _ ) => return Err( fail( "云端请求路径无效" ) ) };
		if let CloudBackend::Vercel { project_id, team_id, .. } = cloud { url.query_pairs_mut().append_pair( "teamId", team_id ).append_pair( "projectId", project_id ); } Ok( url )
	}
	async fn cloud_bytes( &self, method: Method, url: Url, body: Option< Value >, missing: bool, live_logs: bool, cancel: &CancellationToken ) -> Result< Option< ( Vec< u8 >, bool ) >, AgentError > {
		let token = match std::env::var( &self.config.api_key_env ) { Ok( value ) if !value.is_empty() => zeroize::Zeroizing::new( value ), _ => return Err( fail( "云端执行密钥环境变量未设置" ) ) };
		let mut authorization = match reqwest::header::HeaderValue::from_str( &format!( "Bearer {}", token.as_str() ) ) { Ok( value ) => value, Err( _ ) => return Err( fail( "云端执行密钥格式无效" ) ) }; authorization.set_sensitive( true );
		let mut request = self.client.request( method, url ).header( reqwest::header::AUTHORIZATION, authorization );
		if let Some( CloudBackend::Daytona { organization_id: Some( organization ), .. } ) = &self.config.cloud { request = request.header( "X-Daytona-Organization-ID", organization ); }
		if let Some( body ) = body { request = request.json( &body ); }
		let work = async {
			let response = match request.send().await { Ok( value ) => value, Err( _ ) => return Err( fail( "云端请求中断；结果可能未知，未重放命令" ) ) };
			if missing && response.status() == reqwest::StatusCode::NOT_FOUND { return Ok( None ); }
			if !response.status().is_success() { return Err( fail( &format!( "云端执行返回HTTP {}，正文未回显", response.status().as_u16() ) ) ); }
			let mut bytes = Vec::new(); let mut stream = response.bytes_stream(); let deadline = tokio::time::Instant::now() + Duration::from_millis( 500 );
			loop {
				let next = if live_logs { match tokio::time::timeout_at( deadline, stream.next() ).await { Ok( value ) => value, Err( _ ) => return Ok( Some( ( bytes, true ) ) ) } } else { stream.next().await };
				let chunk = match next { Some( Ok( value ) ) => value, Some( Err( _ ) ) => return Err( fail( "云端响应中断" ) ), None => break };
				if bytes.len().saturating_add( chunk.len() ) > 2 * 1024 * 1024 { if live_logs { let remaining = 2 * 1024 * 1024 - bytes.len(); bytes.extend_from_slice( &chunk[ ..remaining ] ); return Ok( Some( ( bytes, true ) ) ); } return Err( fail( "云端响应超过2MiB" ) ); } bytes.extend_from_slice( &chunk );
			} Ok( Some( ( bytes, false ) ) )
		}; tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Cancelled ), value = work => value }
	}
	async fn cloud_json( &self, method: Method, path: &str, toolbox: Option< &str >, body: Option< Value >, missing: bool, cancel: &CancellationToken ) -> Result< Option< Value >, AgentError > {
		let url = match self.cloud_url( path, toolbox ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match self.cloud_bytes( method, url, body, missing, false, cancel ).await {
			Ok( Some( ( bytes, _ ) ) ) if bytes.is_empty() => Ok( Some( Value::Null ) ),
			Ok( Some( ( bytes, _ ) ) ) => match serde_json::from_slice( &bytes ) { Ok( value ) => Ok( Some( value ) ), Err( _ ) => Err( fail( "云端响应不是有效JSON" ) ) },
			Ok( None ) => Ok( None ), Err( error ) => Err( error ),
		}
	}
	fn owned( &self, value: &Value, key: &str ) -> Result< (), AgentError > {
		let tags = match self.cloud() { Ok( CloudBackend::Vercel { .. } ) => &value[ "sandbox" ][ "tags" ], Ok( CloudBackend::Daytona { .. } ) => &value[ "labels" ], Err( error ) => return Err( error ) };
		if tags[ "hermes-owner" ] != key { return Err( fail( "同名云端沙箱的归属标签不匹配，未接管或删除" ) ); } Ok( () )
	}
	pub(super) async fn cloud_create( &self, key: &str, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let cloud = match self.cloud() { Ok( value ) => value, Err( error ) => return Err( error ) }; let name = format!( "hermes-{key}" );
		let path = match cloud { CloudBackend::Vercel { .. } => format!( "/v2/sandboxes/{name}" ), CloudBackend::Daytona { .. } => format!( "/sandbox/{name}" ) };
		let existing = match self.cloud_json( Method::GET, &path, None, None, true, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut value = if let Some( value ) = existing {
			if let Err( error ) = self.owned( &value, key ) { return Err( error ); }
			match cloud {
				CloudBackend::Vercel { .. } if value[ "session" ][ "status" ] == "stopped" => match self.cloud_json( Method::GET, &format!( "{path}?resume=true" ), None, None, false, cancel ).await { Ok( Some( value ) ) => value, Ok( None ) => return Err( fail( "恢复沙箱响应缺失" ) ), Err( error ) => return Err( error ) },
				CloudBackend::Daytona { .. } if matches!( value[ "state" ].as_str(), Some( "stopped" | "archived" ) ) => { if let Err( error ) = self.cloud_json( Method::POST, &format!( "{path}/start" ), None, None, false, cancel ).await { return Err( error ); } value },
				_ => value,
			}
		} else {
			let cpu = match self.config.cpu { Some( value ) => value, None => 1 }; let memory = match self.config.memory_mib { Some( value ) => value, None => 2048 };
			let ( create, body ) = match cloud {
				CloudBackend::Vercel { project_id, runtime, .. } => { let mut body = json!( { "name": name, "projectId": project_id, "runtime": runtime, "resources": { "vcpus": cpu, "memoryMiB": memory }, "timeout": 3600000, "persistent": self.config.persistent_filesystem, "tags": { "hermes-owner": key } } ); if !self.config.image.is_empty() { body[ "image" ] = json!( self.config.image ); } ( "/v2/sandboxes", body ) },
				CloudBackend::Daytona { target, .. } => { let mut body = json!( { "name": name, "snapshot": self.config.image, "cpu": cpu, "memory": memory.div_ceil( 1024 ), "public": false, "autoStopInterval": 5, "autoDeleteInterval": if self.config.persistent_filesystem { -1 } else { 0 }, "ttlMinutes": if self.config.persistent_filesystem { 0 } else { 60 }, "labels": { "hermes-owner": key } } ); if let Some( target ) = target { body[ "target" ] = json!( target ); } ( "/sandbox", body ) },
			};
			match self.cloud_json( Method::POST, create, None, Some( body ), false, cancel ).await { Ok( Some( value ) ) => value, Ok( None ) => return Err( fail( "创建沙箱响应缺失" ) ), Err( error ) => return Err( error ) }
		};
		let deadline = Instant::now() + Duration::from_secs( 60 );
		loop {
			if let Err( error ) = self.owned( &value, key ) { return Err( error ); }
			let ready = match cloud { CloudBackend::Vercel { .. } => value[ "session" ][ "status" ] == "running", CloudBackend::Daytona { .. } => value[ "state" ] == "started" };
			if ready { let id = match remote_id( match cloud { CloudBackend::Vercel { .. } => &value[ "session" ][ "id" ], CloudBackend::Daytona { .. } => &value[ "id" ] } ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return Ok( json!( { "id": id } ) ); }
			if Instant::now() >= deadline { return Err( fail( "沙箱未在60秒内就绪，保留创建登记以便继续核对" ) ); }
			tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), _ = tokio::time::sleep( Duration::from_millis( 250 ) ) => {} }
			value = match self.cloud_json( Method::GET, &path, None, None, false, cancel ).await { Ok( Some( value ) ) => value, Ok( None ) => return Err( fail( "沙箱状态响应缺失" ) ), Err( error ) => return Err( error ) };
		}
	}
	pub(super) async fn cloud_exec( &self, sandbox: &str, id: &str, command: &str, cwd: &str, timeout: u64, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let cloud = match self.cloud() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let ( path, toolbox, body ) = match cloud {
			CloudBackend::Vercel { .. } => ( format!( "/v2/sandboxes/sessions/{sandbox}/cmd" ), None, json!( { "command": "/bin/sh", "args": [ "-lc", command ], "cwd": cwd, "wait": false, "logs": false, "timeout": timeout * 1000, "attachStdin": true } ) ),
			CloudBackend::Daytona { .. } => {
				if let Err( error ) = self.cloud_json( Method::POST, "/process/session", Some( sandbox ), Some( json!( { "sessionId": id } ) ), false, cancel ).await { return Err( error ); }
				( format!( "/process/session/{id}/exec" ), Some( sandbox ), json!( { "command": format!( "cd {} && timeout --kill-after=5s {timeout}s /bin/sh -lc {}", quote( cwd ), quote( command ) ), "runAsync": true, "suppressInputEcho": true } ) )
			},
		};
		let value = match self.cloud_json( Method::POST, &path, toolbox, Some( body ), false, cancel ).await { Ok( Some( value ) ) => value, Ok( None ) => return Err( fail( "启动命令响应缺失" ) ), Err( error ) => return Err( error ) };
		let remote = match remote_id( match cloud { CloudBackend::Vercel { .. } => &value[ "command" ][ "id" ], CloudBackend::Daytona { .. } => &value[ "cmdId" ] } ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		Ok( json!( { "execId": id, "remote_id": remote, "status": "running" } ) )
	}
	pub(super) async fn cloud_poll( &self, sandbox: &str, job: &Job, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if job.status == "cancelled" { return Ok( json!( { "execId": job.id, "status": "cancelled" } ) ); }
		let remote = match &job.remote_id { Some( value ) => value, None => return Err( fail( "远端命令ID未知，未重放命令；可终止此会话的沙箱" ) ) }; let cloud = match self.cloud() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let ( path, toolbox ) = match cloud { CloudBackend::Vercel { .. } => ( format!( "/v2/sandboxes/sessions/{sandbox}/cmd/{remote}" ), None ), CloudBackend::Daytona { .. } => ( format!( "/process/session/{}/command/{remote}", job.id ), Some( sandbox ) ) };
		let metadata = match self.cloud_json( Method::GET, &path, toolbox, None, false, cancel ).await { Ok( Some( value ) ) => value, Ok( None ) => return Err( fail( "命令状态响应缺失" ) ), Err( error ) => return Err( error ) };
		let command = match cloud { CloudBackend::Vercel { .. } => &metadata[ "command" ], CloudBackend::Daytona { .. } => &metadata };
		if command[ "id" ] != *remote { return Err( fail( "云端命令ID与登记不符" ) ); } let code = command[ "exitCode" ].as_i64();
		let url = match self.cloud_url( &format!( "{path}/logs" ), toolbox ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let vercel = matches!( cloud, CloudBackend::Vercel { .. } ); let ( bytes, partial ) = match self.cloud_bytes( Method::GET, url, None, false, vercel, cancel ).await { Ok( Some( value ) ) => value, Ok( None ) => return Err( fail( "命令日志缺失" ) ), Err( error ) => return Err( error ) };
		let text = String::from_utf8_lossy( &bytes ); let mut output = String::new();
		if vercel {
			for line in text.split_inclusive( '\n' ) {
				if partial && !line.ends_with( '\n' ) { break; }
				if line.trim().is_empty() { continue; } let entry: Value = match serde_json::from_str( line ) { Ok( value ) => value, Err( _ ) => return Err( fail( "Vercel日志不是有效NDJSON" ) ) };
				if entry[ "stream" ] == "error" { return Err( fail( "Vercel报告日志流错误，未声称日志完整" ) ); }
				if let Some( text ) = entry[ "data" ].as_str() { output.push_str( text ); }
			}
		} else if let Ok( value ) = serde_json::from_str::< Value >( &text ) { if let Some( text ) = value[ "output" ].as_str() { output.push_str( text ); } else { for key in [ "stdout", "stderr" ] { if let Some( text ) = value[ key ].as_str() { output.push_str( text ); } } } } else { output = text.into_owned(); }
		Ok( json!( { "execId": job.id, "status": match code { Some( 0 ) => "completed", Some( _ ) => "failed", None => "running" }, "returncode": code, "output": output, "truncated": partial } ) )
	}
	pub(super) async fn cloud_cancel( &self, sandbox: &str, job: &Job ) -> Result< bool, AgentError > {
		let cancel = CancellationToken::new(); match self.cloud() {
			Ok( CloudBackend::Vercel { .. } ) => { let Some( remote ) = &job.remote_id else { return Err( fail( "Vercel命令ID未知，须关闭所属沙箱才能确认停止" ) ); }; match self.cloud_json( Method::POST, &format!( "/v2/sandboxes/sessions/{sandbox}/cmd/{remote}/kill" ), None, Some( json!( { "signal": 9 } ) ), false, &cancel ).await { Ok( _ ) => Ok( false ), Err( error ) => Err( error ) } },
			Ok( CloudBackend::Daytona { .. } ) => {
				let path = format!( "/process/session/{}", job.id ); if let Err( error ) = self.cloud_json( Method::DELETE, &path, Some( sandbox ), None, true, &cancel ).await { return Err( error ); }
				match self.cloud_json( Method::GET, &path, Some( sandbox ), None, true, &cancel ).await { Ok( None ) => Ok( true ), Ok( _ ) => Err( fail( "Daytona尚未确认执行会话已移除" ) ), Err( error ) => Err( error ) }
			}, Err( error ) => Err( error ),
		}
	}
	pub(super) async fn cloud_input( &self, sandbox: &str, job: &Job, action: &str, data: &str, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if terminal( &job.status ) { return Err( fail( "远程进程已经结束" ) ); }
		let Some( remote ) = &job.remote_id else { return Err( fail( "远程进程ID未知" ) ); }; if data.len() > 256 * 1024 { return Err( fail( "进程输入最多256KiB" ) ); }
		let data = if action == "submit" { format!( "{data}\n" ) } else { data.into() };
		let ( path, toolbox, body ) = match self.cloud() {
			Ok( CloudBackend::Vercel { .. } ) => { use base64::Engine as _; ( format!( "/v2/sandboxes/sessions/{sandbox}/cmd/{remote}/stdin" ), None, json!( { "data": base64::engine::general_purpose::STANDARD.encode( data.as_bytes() ), "close": action == "close" } ) ) },
			Ok( CloudBackend::Daytona { .. } ) if action != "close" => ( format!( "/process/session/{}/command/{remote}/input", job.id ), Some( sandbox ), json!( { "data": data } ) ),
			Ok( _ ) => return Err( fail( "Daytona会话API没有关闭输入操作；可使用kill终止此执行会话" ) ), Err( error ) => return Err( error ),
		}; match self.cloud_json( Method::POST, &path, toolbox, Some( body ), false, cancel ).await { Ok( _ ) => Ok( json!( { "session_id": job.id, "accepted": true, "bytes": data.len() } ) ), Err( error ) => Err( error ) }
	}
	pub(super) async fn cloud_release( &self, sandbox: &Sandbox ) -> Result< Value, AgentError > {
		let cloud = match self.cloud() { Ok( value ) => value, Err( error ) => return Err( error ) }; let cancel = CancellationToken::new(); let name = format!( "hermes-{}", sandbox.create_key );
		let path = match cloud { CloudBackend::Vercel { .. } => format!( "/v2/sandboxes/{name}" ), CloudBackend::Daytona { .. } => format!( "/sandbox/{name}" ) };
		let value = match self.cloud_json( Method::GET, &path, None, None, true, &cancel ).await { Ok( Some( value ) ) => value, Ok( None ) => return Ok( json!( { "terminated": true } ) ), Err( error ) => return Err( error ) };
		if let Err( error ) = self.owned( &value, &sandbox.create_key ) { return Err( error ); }
		let persistent = self.config.persistent_filesystem;
		let ( method, stop_path ) = if persistent { match cloud { CloudBackend::Vercel { .. } => { let id = match remote_id( &value[ "session" ][ "id" ] ) { Ok( value ) => value, Err( error ) => return Err( error ) }; ( Method::POST, format!( "/v2/sandboxes/sessions/{id}/stop" ) ) }, CloudBackend::Daytona { .. } => ( Method::POST, format!( "{path}/stop?force=true" ) ) } } else { ( Method::DELETE, match cloud { CloudBackend::Vercel { .. } => format!( "{path}?deleteOrphanSnapshots=true" ), CloudBackend::Daytona { .. } => path.clone() } ) };
		let stopped = match cloud { CloudBackend::Vercel { .. } => value[ "session" ][ "status" ] == "stopped", CloudBackend::Daytona { .. } => matches!( value[ "state" ].as_str(), Some( "stopped" | "archived" ) ) };
		if ( !persistent || !stopped ) && let Err( error ) = self.cloud_json( method, &stop_path, None, None, true, &cancel ).await { return Err( error ); }
		let deadline = Instant::now() + Duration::from_secs( 15 );
		loop {
			match self.cloud_json( Method::GET, &path, None, None, true, &cancel ).await {
				Ok( None ) => return Ok( json!( { "terminated": true } ) ),
				Ok( Some( value ) ) => { if let Err( error ) = self.owned( &value, &sandbox.create_key ) { return Err( error ); } let stopped = match cloud { CloudBackend::Vercel { .. } => value[ "session" ][ "status" ] == "stopped", CloudBackend::Daytona { .. } => matches!( value[ "state" ].as_str(), Some( "stopped" | "archived" ) ) }; if persistent && stopped { return Ok( json!( { "terminated": true, "retained": true } ) ); } },
				Err( error ) => return Err( error ),
			}
			if Instant::now() >= deadline { return Err( fail( "云端未确认资源停止或删除，保留登记" ) ); } tokio::time::sleep( Duration::from_millis( 250 ) ).await;
		}
	}
}
