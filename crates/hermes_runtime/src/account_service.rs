//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/account_service.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 11:12:00 Mon

use std::{ collections::BTreeMap, path::PathBuf, time::{ SystemTime, UNIX_EPOCH } };
use hermes_core::AgentError;
use serde_json::{ Value, json };
use tokio::sync::Mutex;
use crate::{ DeviceAuthorization, DevicePoll, OAuthClient, OAuthFlow, PkceAuthorization, SettingsService, TokenSet, provider_preset, read_token_file, write_token_file };

enum Pending { Device { provider: String, flow: OAuthFlow, device: DeviceAuthorization, next_poll: u64 }, Pkce { provider: String, flow: OAuthFlow, authorization: PkceAuthorization, expires_at: u64 } }
pub struct AccountService { home: PathBuf, pending: Mutex< BTreeMap< String, Pending > > }

impl AccountService {
	pub fn new( home: PathBuf ) -> Result< Self, AgentError > { if let Err( error ) = std::fs::create_dir_all( home.join( "auth" ) ) { return Err( AgentError::Io( error.to_string() ) ); } Ok( Self { home, pending: Mutex::new( BTreeMap::new() ) } ) }
	pub async fn start( &self, provider: &str, redirect_uri: Option< &str > ) -> Result< Value, AgentError > {
		let provider = match canonical( provider ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let flow = match OAuthFlow::preset( &provider ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let client = match OAuthClient::new( flow.clone() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut pending = self.pending.lock().await; pending.retain( |_, value| match value { Pending::Device { device, .. } => device.expires_at > now(), Pending::Pkce { expires_at, .. } => *expires_at > now() } );
		if pending.len() >= 16 { return Err( error( "正在等待的登录超过 16 项，请先完成或等待过期" ) ); }
		let login_id = uuid::Uuid::new_v4().to_string();
		if let Some( callback ) = redirect_uri {
			let url = match reqwest::Url::parse( callback ) { Ok( value ) => value, Err( _ ) => return Err( error( "登录回调地址无效" ) ) };
			if url.scheme() != "http" || !matches!( url.host_str(), Some( "127.0.0.1" | "localhost" | "[::1]" ) ) || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() { return Err( error( "登录回调仅允许无凭据/查询参数的本机 HTTP 地址" ) ); }
			let authorization = match client.begin_pkce( callback ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let expires_at = now().saturating_add( 600 ); let output = json!( { "login_id": login_id, "provider": provider, "kind": "pkce", "url": authorization.url, "expires_at": expires_at } );
			pending.insert( login_id, Pending::Pkce { provider, flow, authorization, expires_at } ); Ok( output )
		} else {
			let device = match client.start_device().await { Ok( value ) => value, Err( error ) => return Err( error ) }; let next_poll = now().saturating_add( device.interval_seconds );
			let output = json!( { "login_id": login_id, "provider": provider, "kind": "device", "user_code": device.user_code, "verification_uri": device.verification_uri, "verification_uri_complete": device.verification_uri_complete, "expires_at": device.expires_at, "interval_seconds": device.interval_seconds } );
			pending.insert( login_id, Pending::Device { provider, flow, device, next_poll } ); Ok( output )
		}
	}
	pub async fn poll( &self, login_id: &str ) -> Result< Value, AgentError > {
		let mut pending = self.pending.lock().await; let entry = match pending.get_mut( login_id ) { Some( value ) => value, None => return Err( error( "登录会话不存在或已经完成" ) ) };
		let ( provider, token ) = match entry {
			Pending::Device { provider, flow, device, next_poll } => {
				if device.expires_at <= now() { pending.remove( login_id ); return Err( error( "设备登录会话已过期" ) ); }
				if now() < *next_poll { return Ok( json!( { "status": "pending", "retry_after_seconds": next_poll.saturating_sub( now() ) } ) ); }
				let client = match OAuthClient::new( flow.clone() ) { Ok( value ) => value, Err( error ) => return Err( error ) }; *next_poll = now().saturating_add( device.interval_seconds );
				match client.poll_device( device ).await {
					Ok( DevicePoll::Pending ) => return Ok( json!( { "status": "pending", "retry_after_seconds": device.interval_seconds } ) ),
					Ok( DevicePoll::SlowDown ) => { device.interval_seconds = device.interval_seconds.saturating_add( 5 ).min( 60 ); *next_poll = now().saturating_add( device.interval_seconds ); return Ok( json!( { "status": "slow_down", "retry_after_seconds": device.interval_seconds } ) ); },
					Ok( DevicePoll::Complete( token ) ) => ( provider.clone(), token ),
					Err( error ) => return Err( error ),
				}
			},
			Pending::Pkce { expires_at, .. } => return Ok( json!( { "status": "waiting_callback", "expires_at": expires_at } ) ),
		};
		let result = self.finish_login( &provider, &token ); pending.remove( login_id ); result
	}
	pub async fn finish( &self, login_id: &str, code: &str, state: &str ) -> Result< Value, AgentError > {
		let mut pending = self.pending.lock().await;
		let valid = matches!( pending.get( login_id ), Some( Pending::Pkce { authorization, expires_at, .. } ) if authorization.state == state && *expires_at > now() );
		if !valid { return Err( error( "登录回调状态不匹配或已过期" ) ); }
		let ( provider, flow, authorization ) = match pending.remove( login_id ) { Some( Pending::Pkce { provider, flow, authorization, .. } ) => ( provider, flow, authorization ), _ => return Err( error( "登录会话不是 PKCE 流程" ) ) }; drop( pending );
		let client = match OAuthClient::new( flow ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let token = match client.finish_pkce( authorization, code, state ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; self.finish_login( &provider, &token )
	}
	fn finish_login( &self, provider: &str, token: &TokenSet ) -> Result< Value, AgentError > {
		let path = self.home.join( "auth" ).join( format!( "{provider}.json" ) ); if let Err( error ) = write_token_file( &path, token ) { return Err( error ); }
		let auth = if provider == "copilot" { json!( { "type": "copilot", "token_env": "COPILOT_GITHUB_TOKEN", "token_file": path } ) } else { json!( { "type": "oauth", "provider": provider, "token_file": path } ) };
		let preset = match provider_preset( provider ) { Some( value ) => value, None => return Err( error( "登录完成但没有对应模型路由" ) ) };
		let saved = SettingsService::new( self.home.clone() ).apply( json!( { "provider": { "name": provider, "protocol": preset.protocol, "auth": auth }, "base_url": preset.base_url } ) );
		match saved { Ok( _ ) => Ok( json!( { "status": "complete", "provider": provider, "expires_at": token.expires_at, "account_id": token.account_id, "restart_required": true, "model_selection_required": true, "message": "登录已保存。请选择该服务支持的模型，再重启当前 CLI/Web 服务。" } ) ), Err( _ ) => Ok( json!( { "status": "complete", "provider": provider, "configuration_saved": false, "restart_required": true, "message": "登录凭据已保存；现有配置未通过校验或发生冲突，请在设置中选择服务并配置认证文件。" } ) ) }
	}
	pub fn status( &self ) -> Result< Value, AgentError > {
		let mut accounts = Vec::new();
		for provider in [ "openai-codex", "qwen-oauth", "xai", "nous", "copilot", "minimax", "minimax-cn", "openrouter" ] {
			let path = self.home.join( "auth" ).join( format!( "{provider}.json" ) ); if !path.exists() { continue; }
			match read_token_file( &path ) { Ok( token ) => { let expired = matches!( token.expires_at, Some( expires ) if expires <= now() ); accounts.push( json!( { "provider": provider, "saved": true, "expired": expired, "refresh_available": token.refresh_token.is_some(), "expires_at": token.expires_at, "account_id": token.account_id } ) ); }, Err( _ ) => accounts.push( json!( { "provider": provider, "saved": true, "invalid": true } ) ) }
		} Ok( json!( { "accounts": accounts, "secrets_included": false } ) )
	}
	pub fn logout( &self, provider: &str ) -> Result< Value, AgentError > {
		let provider = match canonical( provider ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let path = self.home.join( "auth" ).join( format!( "{provider}.json" ) );
		let mut pending = match self.pending.try_lock() { Ok( value ) => value, Err( _ ) => return Err( error( "登录操作正在进行，请完成当前操作后退出" ) ) }; pending.retain( |_, entry| match entry { Pending::Device { provider: current, .. } | Pending::Pkce { provider: current, .. } => current != &provider } );
		match std::fs::remove_file( path ) { Ok( () ) => {}, Err( error ) if error.kind() == std::io::ErrorKind::NotFound => {}, Err( _ ) => return Err( error( "无法删除本地认证文件" ) ) }
		Ok( json!( { "provider": provider, "logged_out": true, "restart_required": true, "message": "本地登录记录已移除；重启当前服务清除运行中缓存。第三方账号授权可在对应服务中撤销。" } ) )
	}
}

fn canonical( provider: &str ) -> Result< String, AgentError > { let preset = match provider_preset( provider ) { Some( value ) => value, None => return Err( error( "没有该服务预设" ) ) }; if OAuthFlow::preset( preset.name ).is_err() { return Err( error( "该服务没有内置交互登录流程；请配置环境变量或云身份" ) ); } Ok( preset.name.into() ) }
fn error( message: &str ) -> AgentError { AgentError::InvalidInput( message.into() ) }
fn now() -> u64 { match SystemTime::now().duration_since( UNIX_EPOCH ) { Ok( value ) => value.as_secs(), Err( _ ) => 0 } }

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ tokio::test ]
	async fn account_pkce_checks_callback_and_never_exposes_persisted_tokens() {
		let home = std::env::temp_dir().join( format!( "hermes-accounts-{}", uuid::Uuid::new_v4() ) ); let service = match AccountService::new( home.clone() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		assert!( service.start( "codex", Some( "https://untrusted.example/callback" ) ).await.is_err() );
		let pending = match service.start( "codex", Some( "http://127.0.0.1:1455/auth/callback" ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let id = match pending[ "login_id" ].as_str() { Some( value ) => value, None => panic!( "missing id" ) };
		assert!( service.finish( id, "fake-code", "wrong-state" ).await.is_err() ); assert!( matches!( service.poll( id ).await, Ok( value ) if value[ "status" ] == "waiting_callback" ) );
		let token = TokenSet { access_token: "fixture-access-do-not-show".into(), refresh_token: Some( "fixture-refresh-do-not-show".into() ), expires_at: Some( now() + 3600 ), account_id: Some( "fixture-account".into() ), issuer: "https://auth.openai.com/oauth/token".into() };
		let saved = match service.finish_login( "openai-codex", &token ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( saved[ "status" ], "complete" ); assert_ne!( saved[ "configuration_saved" ], false ); assert!( !saved.to_string().contains( "do-not-show" ) );
		let view = match service.status() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !view.to_string().contains( "do-not-show" ) ); assert_eq!( view[ "accounts" ][ 0 ][ "account_id" ], "fixture-account" );
		assert!( service.logout( "../../outside" ).is_err() ); assert!( service.logout( "codex" ).is_ok() ); assert!( service.poll( id ).await.is_err() ); assert!( !home.join( "auth/openai-codex.json" ).exists() ); if let Err( error ) = std::fs::remove_dir_all( home ) { panic!( "{error}" ); }
	}
}
