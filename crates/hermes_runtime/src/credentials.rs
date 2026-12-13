//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/credentials.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-27 02:40:00 Tue

use hermes_core::AgentError;
use serde_json::{ Value, json };
use sha2::{ Digest, Sha256 };
use crate::{ AuthConfig, RuntimeConfig };

pub(crate) struct PendingCredential { config: RuntimeConfig, id: String, committed: bool }
impl PendingCredential {
	pub(crate) fn new( config: &RuntimeConfig, id: &str ) -> Self { Self { config: config.clone(), id: id.into(), committed: false } }
	pub(crate) fn commit( &mut self ) { self.committed = true; }
}
impl Drop for PendingCredential {
	fn drop( &mut self ) { if !self.committed && let Err( error ) = remove( &self.config, &self.id ) { eprintln!( "{error}" ); } }
}

fn problem( message: &str ) -> AgentError { AgentError::Provider( message.into() ) }

#[ cfg( windows ) ]
fn entry( config: &RuntimeConfig, id: &str ) -> Result< keyring::Entry, AgentError > {
	if uuid::Uuid::parse_str( id ).is_err() { return Err( problem( "凭据引用无效" ) ); }
	let home = match std::fs::canonicalize( &config.home ) { Ok( value ) => value.to_string_lossy().to_lowercase(), Err( _ ) => return Err( problem( "凭据所属资料目录不可读" ) ) };
	let address = match reqwest::Url::parse( &config.base_url ) { Ok( value ) => value.to_string(), Err( _ ) => return Err( problem( "凭据所属接口地址无效" ) ) };
	let scope = format!( "{:x}", Sha256::digest( format!( "{home}\n{}\n{:?}", address.trim_end_matches( '/' ), config.provider.protocol ).as_bytes() ) );
	match keyring::Entry::new( "HermesAgent.ModelApiKey", &format!( "{scope}.{id}" ) ) { Ok( value ) => Ok( value ), Err( _ ) => Err( problem( "无法访问 Windows 凭据管理器" ) ) }
}

pub(crate) fn read( config: &RuntimeConfig, id: &str ) -> Result< String, AgentError > {
	#[ cfg( windows ) ] {
		let entry = match entry( config, id ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match entry.get_password() { Ok( value ) => Ok( value ), Err( keyring::Error::NoEntry ) => Err( problem( "此资料目录和接口没有对应的保存密钥；使用 /config key 输入密钥" ) ), Err( _ ) => Err( problem( "无法读取保存的密钥；使用 /config key 重新配置" ) ) }
	}
	#[ cfg( not( windows ) ) ] { let _ = ( config, id ); Err( problem( "当前平台尚未接入系统凭据存储，请使用环境变量认证" ) ) }
}

pub(crate) fn save( config: &RuntimeConfig, id: &str, secret: &str ) -> Result< (), AgentError > {
	if secret.trim().is_empty() || secret.len() > 1200 || !secret.is_ascii() || secret.chars().any( char::is_control ) { return Err( problem( "API 密钥须为非空 ASCII 文本，最多1200字节且不含控制字符；未显示输入内容" ) ); }
	#[ cfg( windows ) ] {
		let entry = match entry( config, id ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match entry.set_password( secret ) { Ok( () ) => Ok( () ), Err( _ ) => Err( problem( "保存到 Windows 凭据管理器失败；原配置保留" ) ) }
	}
	#[ cfg( not( windows ) ) ] { let _ = ( config, id ); Err( problem( "当前平台尚未接入系统凭据存储，请使用环境变量认证" ) ) }
}

pub(crate) fn remove( config: &RuntimeConfig, id: &str ) -> Result< (), AgentError > {
	#[ cfg( windows ) ] {
		let entry = match entry( config, id ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match entry.delete_credential() { Ok( () ) | Err( keyring::Error::NoEntry ) => Ok( () ), Err( _ ) => Err( problem( "无法清理旧凭据；可在 Windows 凭据管理器中管理 HermesAgent.ModelApiKey 条目" ) ) }
	}
	#[ cfg( not( windows ) ) ] { let _ = ( config, id ); Err( problem( "当前平台尚未接入系统凭据存储" ) ) }
}

pub(crate) fn resolve( config: &RuntimeConfig ) -> Result< Option< String >, AgentError > {
	if let AuthConfig::Stored { id } = &config.provider.auth { return match read( config, id ) { Ok( value ) => Ok( Some( value ) ), Err( error ) => Err( error ) }; }
	if matches!( config.provider.auth, AuthConfig::Legacy ) && config.api_key.is_none() {
		let known_remote = crate::PROVIDERS.iter().any( |preset| !preset.key_env.is_empty() && !preset.base_url.is_empty() && crate::provider::routing::same_origin( &config.base_url, preset.base_url ) );
		if known_remote { return Err( problem( "当前模型服务尚未配置 API 密钥；使用 /config setup 完成设置，或 /config key 输入密钥；尚未发送请求" ) ); }
	}
	Ok( config.api_key.clone() )
}

pub(crate) fn status( config: &RuntimeConfig ) -> Value {
	let source = match &config.provider.auth { AuthConfig::Stored { .. } => "Windows 凭据管理器", AuthConfig::Legacy => if config.api_key.is_some() { "环境变量或启动参数" } else { "未提供密钥" }, AuthConfig::None => "无需认证", _ => "provider.auth 配置" };
	let issue = match resolve( config ) { Ok( _ ) => None, Err( error ) => Some( error.to_string() ) };
	json!( { "source": source, "needs_setup": issue.is_some(), "issue": issue, "server_verified": false } )
}
