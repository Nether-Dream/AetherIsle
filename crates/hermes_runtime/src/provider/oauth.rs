//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/oauth.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:58:00 Mon

use std::{ path::Path, time::{ Duration, SystemTime, UNIX_EPOCH } };
use base64::Engine;
use hermes_core::AgentError;
use serde::{ Deserialize, Serialize };
use serde_json::{ Value, json };
use sha2::{ Digest, Sha256 };
use super::wire;

#[ derive( Debug, Clone, Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct OAuthFlow {
	pub provider: String,
	pub client_id: String,
	pub token_url: String,
	pub device_url: Option< String >,
	pub authorization_url: Option< String >,
	pub scope: String,
	#[ serde( default ) ]
	pub refresh_header: Option< String >,
}

impl OAuthFlow {
	pub fn preset( provider: &str ) -> Result< Self, AgentError > {
		let ( client_id, token_url, device_url, authorization_url, scope, refresh_header ) = match provider {
			"openai-codex" | "codex" => ( "app_EMoamEEZ73f0CkXaXp7hrann", "https://auth.openai.com/oauth/token", None, Some( "https://auth.openai.com/oauth/authorize" ), "openid profile email offline_access", None ),
			"qwen" | "qwen-oauth" => ( "f0304373b74a44d2b584a3fb70ca9e56", "https://chat.qwen.ai/api/v1/oauth2/token", Some( "https://chat.qwen.ai/api/v1/oauth2/device/code" ), None, "openid profile email model.completion", None ),
			"xai" | "xai-oauth" => ( "b1a00492-073a-47ea-816f-4c329264a828", "https://auth.x.ai/oauth2/token", Some( "https://auth.x.ai/oauth2/device/code" ), Some( "https://auth.x.ai/oauth2/authorize" ), "openid profile email offline_access grok-cli:access api:access", None ),
			"nous" => ( "hermes-cli", "https://portal.nousresearch.com/api/oauth/token", Some( "https://portal.nousresearch.com/api/oauth/device/code" ), None, "inference:invoke", Some( "x-nous-refresh-token" ) ),
			"copilot" => ( "Iv1.b507a08c87ecfe98", "https://github.com/login/oauth/access_token", Some( "https://github.com/login/device/code" ), None, "read:user", None ),
			"minimax" | "minimax-oauth" => ( "78257093-7e40-4613-99e0-527b14b39113", "https://api.minimax.io/oauth/token", Some( "https://api.minimax.io/oauth/code" ), None, "group_id profile model.completion", None ),
			"minimax-cn" => ( "78257093-7e40-4613-99e0-527b14b39113", "https://api.minimaxi.com/oauth/token", Some( "https://api.minimaxi.com/oauth/code" ), None, "group_id profile model.completion", None ),
			"openrouter" => ( "", "https://openrouter.ai/api/v1/auth/keys", None, Some( "https://openrouter.ai/auth" ), "", None ),
			_ => return Err( AgentError::InvalidInput( "没有该 OAuth 预设；可显式配置标准 OAuthFlow".into() ) ),
		};
		Ok( Self { provider: provider.into(), client_id: client_id.into(), token_url: token_url.into(), device_url: device_url.map( str::to_owned ), authorization_url: authorization_url.map( str::to_owned ), scope: scope.into(), refresh_header: refresh_header.map( str::to_owned ) } )
	}
	pub fn validate( &self ) -> Result< (), AgentError > { for url in [ Some( &self.token_url ), self.device_url.as_ref(), self.authorization_url.as_ref() ].into_iter().flatten() { if let Err( error ) = secure_url( url ) { return Err( error ); } } Ok( () ) }
}

#[ derive( Clone, Serialize, Deserialize ) ]
pub struct TokenSet {
	pub access_token: String,
	#[ serde( default ) ]
	pub refresh_token: Option< String >,
	#[ serde( default ) ]
	pub expires_at: Option< u64 >,
	#[ serde( default ) ]
	pub account_id: Option< String >,
	pub issuer: String,
}
impl std::fmt::Debug for TokenSet { fn fmt( &self, formatter: &mut std::fmt::Formatter< '_ > ) -> std::fmt::Result { formatter.debug_struct( "TokenSet" ).field( "expires_at", &self.expires_at ).field( "issuer", &self.issuer ).finish_non_exhaustive() } }

pub fn now() -> u64 { match SystemTime::now().duration_since( UNIX_EPOCH ) { Ok( value ) => value.as_secs(), Err( _ ) => 0 } }
pub fn secure_url( value: &str ) -> Result< reqwest::Url, AgentError > {
	let url = match reqwest::Url::parse( value ) { Ok( url ) => url, Err( _ ) => return Err( wire::error( "认证地址无效" ) ) };
	let local = matches!( url.host_str(), Some( "127.0.0.1" | "localhost" | "[::1]" ) );
	if ( url.scheme() != "https" && !( url.scheme() == "http" && local ) ) || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() { return Err( wire::error( "认证地址须为 HTTPS 或本机 HTTP，不能包含凭据或片段" ) ); } Ok( url )
}

pub async fn bounded_json( response: reqwest::Response ) -> Result< Value, AgentError > {
	let bytes = match bounded_bytes( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	match serde_json::from_slice( &bytes ) { Ok( value ) => Ok( value ), Err( _ ) => Err( wire::error( "认证/目录响应不是 JSON；未输出可能包含凭据的正文" ) ) }
}
pub async fn bounded_bytes( response: reqwest::Response ) -> Result< Vec< u8 >, AgentError > {
	use futures_util::StreamExt;
	let mut bytes = Vec::new(); let mut stream = response.bytes_stream();
	while let Some( chunk ) = stream.next().await { let chunk = match chunk { Ok( chunk ) => chunk, Err( _ ) => return Err( wire::error( "认证/目录响应中断" ) ) }; if bytes.len().saturating_add( chunk.len() ) > 4 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "认证/目录响应超过 4 MiB".into() ) ); } bytes.extend_from_slice( &chunk ); }
	Ok( bytes )
}

fn tokens( value: &Value, issuer: &str, previous: Option< &TokenSet > ) -> Result< TokenSet, AgentError > {
	let access = match value.get( "access_token" ).or_else( || value.get( "key" ) ).and_then( Value::as_str ) { Some( value ) if !value.is_empty() => value.to_owned(), _ => return Err( wire::error( "认证回复缺少 access_token" ) ) };
	let expires = value.get( "expires_in" ).or_else( || value.get( "expired_in" ) ).and_then( Value::as_u64 ).map( |seconds| if seconds > now().saturating_mul( 500 ) { seconds / 1000 } else { now().saturating_add( seconds ) } );
	let refresh = match value.get( "refresh_token" ).and_then( Value::as_str ) { Some( value ) if !value.is_empty() => Some( value.into() ), _ => previous.and_then( |token| token.refresh_token.clone() ) };
	// This unverified claim is only an account-routing hint; the service still verifies the bearer token.
	let account_id = value.get( "id_token" ).and_then( Value::as_str ).or( Some( access.as_str() ) ).and_then( |token| token.split( '.' ).nth( 1 ) ).and_then( |payload| match base64::engine::general_purpose::URL_SAFE_NO_PAD.decode( payload ) { Ok( bytes ) => serde_json::from_slice::< Value >( &bytes ).ok(), Err( _ ) => None } ).and_then( |claims| claims[ "https://api.openai.com/auth" ][ "chatgpt_account_id" ].as_str().map( str::to_owned ) ).or_else( || previous.and_then( |token| token.account_id.clone() ) );
	Ok( TokenSet { access_token: access, refresh_token: refresh, expires_at: expires, account_id, issuer: issuer.into() } )
}

#[ derive( Serialize, Deserialize ) ]
pub struct DeviceAuthorization { pub user_code: String, pub verification_uri: String, pub verification_uri_complete: Option< String >, pub expires_at: u64, pub interval_seconds: u64, #[ serde( skip_serializing ) ] pub device_code: String, #[ serde( skip_serializing ) ] pub code_verifier: Option< String > }
impl std::fmt::Debug for DeviceAuthorization { fn fmt( &self, formatter: &mut std::fmt::Formatter< '_ > ) -> std::fmt::Result { formatter.debug_struct( "DeviceAuthorization" ).field( "expires_at", &self.expires_at ).finish_non_exhaustive() } }
pub enum DevicePoll { Pending, SlowDown, Complete( TokenSet ) }
pub struct PkceAuthorization { pub url: String, pub state: String, verifier: String, redirect_uri: String }

pub struct OAuthClient { client: reqwest::Client, flow: OAuthFlow }
impl OAuthClient {
	pub fn new( flow: OAuthFlow ) -> Result< Self, AgentError > { if let Err( error ) = flow.validate() { return Err( error ); } let client = match reqwest::Client::builder().timeout( Duration::from_secs( 30 ) ).redirect( reqwest::redirect::Policy::none() ).build() { Ok( client ) => client, Err( _ ) => return Err( wire::error( "无法创建认证客户端" ) ) }; Ok( Self { client, flow } ) }
	pub fn flow( &self ) -> &OAuthFlow { &self.flow }
	pub async fn refresh( &self, previous: &TokenSet ) -> Result< TokenSet, AgentError > {
		if previous.issuer != self.flow.token_url { return Err( wire::error( "认证记录 issuer 与刷新端点不匹配；拒绝跨服务转发刷新凭据" ) ); }
		let refresh = match &previous.refresh_token { Some( value ) if !value.is_empty() => value, _ => return Err( wire::error( "认证已过期且没有刷新凭据，需要重新登录" ) ) };
		let mut request = self.client.post( &self.flow.token_url ).header( "Accept", "application/json" );
		let mut form = vec![ ( "grant_type", "refresh_token" ), ( "client_id", self.flow.client_id.as_str() ) ];
		if let Some( header ) = &self.flow.refresh_header { request = request.header( header, refresh ); } else { form.push( ( "refresh_token", refresh ) ); }
		let response = match request.form( &form ).send().await { Ok( response ) if response.status().is_success() => response, Ok( response ) => return Err( wire::error( &format!( "刷新认证失败 HTTP {}；未回显凭据", response.status() ) ) ), Err( _ ) => return Err( wire::error( "刷新认证连接失败" ) ) };
		let value = match bounded_json( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; tokens( &value, &self.flow.token_url, Some( previous ) )
	}
	pub async fn start_device( &self ) -> Result< DeviceAuthorization, AgentError > {
		let endpoint = match &self.flow.device_url { Some( value ) => value, None => return Err( wire::error( "该认证路线不支持 device flow" ) ) };
		let verifier = random_text(); let state = random_text(); let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode( Sha256::digest( verifier.as_bytes() ) );
		let mut fields = vec![ ( "client_id", self.flow.client_id.as_str() ), ( "scope", self.flow.scope.as_str() ) ];
		if matches!( self.flow.provider.as_str(), "qwen" | "qwen-oauth" ) || self.flow.provider.starts_with( "minimax" ) { fields.extend( [ ( "code_challenge", challenge.as_str() ), ( "code_challenge_method", "S256" ) ] ); }
		if self.flow.provider.starts_with( "minimax" ) { fields.extend( [ ( "response_type", "code" ), ( "state", state.as_str() ) ] ); }
		let response = match self.client.post( endpoint ).header( "Accept", "application/json" ).form( &fields ).send().await { Ok( response ) if response.status().is_success() => response, _ => return Err( wire::error( "发起设备登录失败" ) ) };
		let value = match bounded_json( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if self.flow.provider.starts_with( "minimax" ) && value.get( "state" ).and_then( Value::as_str ) != Some( state.as_str() ) { return Err( wire::error( "MiniMax 设备登录 state 不匹配" ) ); }
		let user_code = match wire::string( &value, "user_code" ) { Ok( value ) => value.into(), Err( error ) => return Err( error ) };
		let device_code = match value.get( "device_code" ).or_else( || value.get( "user_code" ) ).and_then( Value::as_str ) { Some( value ) => value.into(), None => return Err( wire::error( "设备登录缺少 device_code" ) ) };
		let verification_uri = match value.get( "verification_uri" ).or_else( || value.get( "verification_url" ) ).and_then( Value::as_str ) { Some( value ) => value.into(), None => return Err( wire::error( "设备登录缺少验证地址" ) ) };
		let seconds = match value.get( "expires_in" ).or_else( || value.get( "expired_in" ) ).and_then( Value::as_u64 ) { Some( seconds ) if seconds <= 3600 => seconds, Some( millis ) if self.flow.provider.starts_with( "minimax" ) => ( millis / 1000 ).saturating_sub( now() ).min( 3600 ), _ => return Err( wire::error( "设备登录有效期缺失或过大" ) ) };
		let interval_seconds = match value.get( "interval" ).and_then( Value::as_u64 ) { Some( seconds ) => seconds.clamp( 1, 60 ), None => match value.get( "interval_ms" ).and_then( Value::as_u64 ) { Some( millis ) => millis.div_ceil( 1000 ).clamp( 2, 60 ), None => 5 } };
		Ok( DeviceAuthorization { user_code, device_code, verification_uri, verification_uri_complete: value.get( "verification_uri_complete" ).and_then( Value::as_str ).map( str::to_owned ), expires_at: now().saturating_add( seconds ), interval_seconds, code_verifier: Some( verifier ) } )
	}
	pub async fn poll_device( &self, device: &DeviceAuthorization ) -> Result< DevicePoll, AgentError > {
		if now() >= device.expires_at { return Err( wire::error( "设备登录已过期" ) ); }
		let minimax = self.flow.provider.starts_with( "minimax" );
		let grant = if minimax { "urn:ietf:params:oauth:grant-type:user_code" } else { "urn:ietf:params:oauth:grant-type:device_code" };
		let code_name = if minimax { "user_code" } else { "device_code" };
		let mut fields = vec![ ( "grant_type", grant ), ( "client_id", self.flow.client_id.as_str() ), ( code_name, device.device_code.as_str() ) ];
		if ( matches!( self.flow.provider.as_str(), "qwen" | "qwen-oauth" ) || minimax ) && let Some( verifier ) = &device.code_verifier { fields.push( ( "code_verifier", verifier ) ); }
		let response = match self.client.post( &self.flow.token_url ).header( "Accept", "application/json" ).form( &fields ).send().await { Ok( response ) => response, Err( _ ) => return Err( wire::error( "设备登录轮询连接失败" ) ) };
		let success = response.status().is_success(); let value = match bounded_json( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if minimax { match value.get( "status" ).and_then( Value::as_str ) { Some( "pending" ) => return Ok( DevicePoll::Pending ), Some( "success" ) => {}, _ => return Err( wire::error( "MiniMax 设备登录被拒绝或回复缺少状态" ) ) } }
		match value.get( "error" ).and_then( Value::as_str ) { Some( "authorization_pending" ) => return Ok( DevicePoll::Pending ), Some( "slow_down" ) => return Ok( DevicePoll::SlowDown ), Some( _ ) => return Err( wire::error( "设备登录被拒绝或失效" ) ), None => {} }
		if !success { return Err( wire::error( "设备登录返回非成功状态" ) ); }
		match tokens( &value, &self.flow.token_url, None ) { Ok( token ) => Ok( DevicePoll::Complete( token ) ), Err( error ) => Err( error ) }
	}
	pub fn begin_pkce( &self, redirect_uri: &str ) -> Result< PkceAuthorization, AgentError > {
		if let Err( error ) = secure_url( redirect_uri ) { return Err( error ); }
		let endpoint = match &self.flow.authorization_url { Some( value ) => value, None => return Err( wire::error( "该认证路线不支持授权码流程" ) ) };
		let mut url = match secure_url( endpoint ) { Ok( url ) => url, Err( error ) => return Err( error ) }; let verifier = random_text(); let state = random_text();
		let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode( Sha256::digest( verifier.as_bytes() ) );
		url.query_pairs_mut().extend_pairs( [ ( "response_type", "code" ), ( "client_id", &self.flow.client_id ), ( "redirect_uri", redirect_uri ), ( "scope", &self.flow.scope ), ( "state", &state ), ( "code_challenge", &challenge ), ( "code_challenge_method", "S256" ) ] );
		if self.flow.provider == "openrouter" { url.query_pairs_mut().append_pair( "callback_url", redirect_uri ); }
		Ok( PkceAuthorization { url: url.into(), state, verifier, redirect_uri: redirect_uri.into() } )
	}
	pub async fn finish_pkce( &self, pending: PkceAuthorization, code: &str, state: &str ) -> Result< TokenSet, AgentError > {
		if state != pending.state || code.is_empty() { return Err( wire::error( "OAuth callback state 不匹配或授权码为空" ) ); }
		let request = self.client.post( &self.flow.token_url ).header( "Accept", "application/json" );
		let request = if self.flow.provider == "openrouter" { request.json( &json!( { "code": code, "code_verifier": pending.verifier, "code_challenge_method": "S256" } ) ) } else { request.form( &[ ( "grant_type", "authorization_code" ), ( "client_id", &self.flow.client_id ), ( "code", code ), ( "code_verifier", &pending.verifier ), ( "redirect_uri", &pending.redirect_uri ) ] ) };
		let response = match request.send().await { Ok( response ) if response.status().is_success() => response, _ => return Err( wire::error( "授权码兑换失败" ) ) }; let value = match bounded_json( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; tokens( &value, &self.flow.token_url, None )
	}
}

fn random_text() -> String { format!( "{}{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple() ) }

pub fn read_token_file( path: &Path ) -> Result< TokenSet, AgentError > {
	let bytes = match read_bounded_file( path, 65536 ) { Ok( bytes ) => bytes, Err( _ ) => return Err( wire::error( "无法读取认证文件或文件超过 64 KiB" ) ) };
	match serde_json::from_slice( &bytes ) { Ok( token ) => Ok( token ), Err( _ ) => Err( wire::error( "认证文件格式无效；未显示正文" ) ) }
}

pub fn read_bounded_file( path: &Path, limit: usize ) -> Result< Vec< u8 >, AgentError > {
	use std::io::Read;
	let file = match std::fs::File::open( path ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "无法读取本地认证或目录文件" ) ) }; let mut bytes = Vec::new();
	if file.take( limit as u64 + 1 ).read_to_end( &mut bytes ).is_err() || bytes.len() > limit { return Err( AgentError::LimitExceeded( "本地认证或目录文件超过上限或读取失败".into() ) ); } Ok( bytes )
}

pub fn write_token_file( path: &Path, token: &TokenSet ) -> Result< (), AgentError > {
	use std::io::Write;
	let parent = match path.parent() { Some( path ) if path.is_dir() => path, _ => return Err( wire::error( "认证文件的父目录不存在" ) ) };
	let temporary = parent.join( format!( ".oauth-{}.tmp", uuid::Uuid::new_v4() ) );
	let mut options = std::fs::OpenOptions::new(); options.create_new( true ).write( true );
	#[ cfg( unix ) ] { use std::os::unix::fs::OpenOptionsExt; options.mode( 0o600 ); }
	let mut file = match options.open( &temporary ) { Ok( file ) => file, Err( _ ) => return Err( wire::error( "无法创建认证临时文件" ) ) };
	#[ cfg( windows ) ] {
		use std::os::windows::process::CommandExt;
		let user = match std::env::var( "USERNAME" ) { Ok( value ) if !value.is_empty() => value, _ => { let _ = std::fs::remove_file( &temporary ); return Err( wire::error( "无法确定认证文件用户权限" ) ); } };
		let status = std::process::Command::new( "icacls.exe" ).arg( &temporary ).args( [ "/inheritance:r", "/grant:r", &format!( "{user}:F" ) ] ).creation_flags( 0x08000000 ).output();
		if !matches!( status, Ok( output ) if output.status.success() ) { let _ = std::fs::remove_file( &temporary ); return Err( wire::error( "限制认证文件权限失败；没有写入凭据" ) ); }
	}
	let bytes = match serde_json::to_vec( token ) { Ok( bytes ) => bytes, Err( _ ) => { let _ = std::fs::remove_file( &temporary ); return Err( wire::error( "认证序列化失败" ) ); } };
	let written = file.write_all( &bytes ).and_then( |()| file.sync_all() ); drop( file );
	if written.is_err() { let _ = std::fs::remove_file( &temporary ); return Err( wire::error( "写入认证文件失败" ) ); }
	match std::fs::rename( &temporary, path ) { Ok( () ) => Ok( () ), Err( _ ) => { let _ = std::fs::remove_file( &temporary ); Err( wire::error( "替换认证文件失败；旧认证文件保留" ) ) } }
}
