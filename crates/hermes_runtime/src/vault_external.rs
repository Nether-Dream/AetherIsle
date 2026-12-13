//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/vault_external.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:05:00 Mon

use std::{ collections::HashMap, path::PathBuf, process::Stdio, time::{ Duration, Instant } };
use hermes_core::{ AgentError, SessionId };
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio::{ io::{ AsyncRead, AsyncReadExt, AsyncWriteExt }, sync::Mutex };
use tokio_util::sync::CancellationToken;
use zeroize::{ Zeroize, Zeroizing };

#[ derive( Clone, Default, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct VaultConfig { pub onepassword: Option< ExternalVaultConfig >, pub bitwarden: Option< ExternalVaultConfig > }
#[ derive( Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct ExternalVaultConfig { pub binary_path: PathBuf, pub account: Option< String >, pub service_account_token_env: Option< String > }
#[ derive( Clone, Copy, PartialEq, Eq, Hash ) ]
enum Backend { OnePassword, Bitwarden }
impl Backend { fn name( self ) -> &'static str { match self { Self::OnePassword => "onepassword", Self::Bitwarden => "bitwarden" } } fn prefix( self ) -> &'static str { match self { Self::OnePassword => "op:", Self::Bitwarden => "bw:" } } }

type Tokens = HashMap< ( SessionId, Backend ), ( Zeroizing< String >, Instant ) >;
pub(crate) struct ExternalVault { config: VaultConfig, tokens: Mutex< Tokens > }
fn fail( value: &str ) -> AgentError { AgentError::Tool( value.into() ) }

pub(crate) struct SecretJson( pub Value );
impl Drop for SecretJson { fn drop( &mut self ) { fn clear( value: &mut Value ) { match value { Value::String( text ) => text.zeroize(), Value::Array( items ) => for item in items { clear( item ); }, Value::Object( fields ) => for item in fields.values_mut() { clear( item ); }, _ => {} } } clear( &mut self.0 ); } }

impl ExternalVault {
	pub fn new( config: VaultConfig ) -> Self { Self { config, tokens: Mutex::new( HashMap::new() ) } }
	pub async fn release( &self, session: SessionId ) { self.tokens.lock().await.retain( |( owner, _ ), _| *owner != session ); }
	pub async fn shutdown( &self ) { self.tokens.lock().await.clear(); }
	fn config( &self, backend: Backend ) -> Result< &ExternalVaultConfig, AgentError > { match match backend { Backend::OnePassword => self.config.onepassword.as_ref(), Backend::Bitwarden => self.config.bitwarden.as_ref() } { Some( value ) => Ok( value ), None => Err( fail( "该外部凭据库尚未配置binary_path" ) ) } }
	async fn token( &self, session: SessionId, backend: Backend ) -> Option< Zeroizing< String > > {
		let mut tokens = self.tokens.lock().await; tokens.retain( |_, ( _, since )| since.elapsed() < Duration::from_secs( 900 ) );
		match tokens.get_mut( &( session, backend ) ) { Some( ( token, since ) ) => { *since = Instant::now(); Some( token.clone() ) }, None => None }
	}
	pub async fn unlock( &self, session: SessionId, name: &str, password: Zeroizing< String >, cancel: &CancellationToken ) -> Result< (), AgentError > {
		let backend = match name { "onepassword" => Backend::OnePassword, "bitwarden" => Backend::Bitwarden, _ => return Err( fail( "未知外部凭据库" ) ) };
		if backend == Backend::OnePassword && let Ok( config ) = self.config( backend ) && let Some( name ) = &config.service_account_token_env {
			let token = match std::env::var( name ) { Ok( value ) if !value.trim().is_empty() => Zeroizing::new( value ), _ => return Err( fail( "1Password服务账号令牌环境变量未配置" ) ) };
			if let Err( error ) = run( Ok( config ), backend, &[ "whoami", "--format", "json" ], Some( &token ), None, cancel ).await { return Err( error ); }
			self.tokens.lock().await.insert( ( session, backend ), ( token, Instant::now() ) ); return Ok( () );
		}
		let args: &[ &str ] = match backend { Backend::OnePassword => &[ "signin", "--raw" ], Backend::Bitwarden => &[ "unlock", "--raw", "--nointeraction", "--passwordenv", "HERMES_BW_MASTER" ] };
		let result = match run( self.config( backend ), backend, args, None, Some( &password ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let token = Zeroizing::new( result.trim().to_owned() ); if token.is_empty() || token.len() > 16384 || token.chars().any( char::is_control ) { return Err( fail( "凭据库未返回有效解锁令牌" ) ); }
		self.tokens.lock().await.insert( ( session, backend ), ( token, Instant::now() ) ); Ok( () )
	}
	pub fn requires_password( &self, name: &str ) -> bool { name != "onepassword" || self.config.onepassword.as_ref().is_none_or( |config| config.service_account_token_env.is_none() ) }
	async fn invoke( &self, session: SessionId, backend: Backend, args: &[ &str ], cancel: &CancellationToken ) -> Result< Zeroizing< String >, AgentError > {
		let token = match self.token( session, backend ).await { Some( token ) => token, None => return Err( fail( "外部凭据库已锁定，请通过专用输入界面解锁" ) ) };
		run( self.config( backend ), backend, args, Some( &token ), None, cancel ).await
	}
	pub async fn list( &self, session: SessionId, origin: &str, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let mut items = Vec::new(); let mut locked = Vec::new();
		for backend in [ Backend::OnePassword, Backend::Bitwarden ] {
			if self.config( backend ).is_err() { continue; }
			if self.token( session, backend ).await.is_none() { locked.push( json!( { "backend": backend.name() } ) ); continue; }
			let args: &[ &str ] = match backend { Backend::OnePassword => &[ "item", "list", "--categories", "Login", "--format", "json" ], Backend::Bitwarden => &[ "list", "items", "--nointeraction" ] };
			let text = match self.invoke( session, backend, args, cancel ).await { Ok( text ) => text, Err( error ) => return Err( error ) };
			let value = match serde_json::from_str( &text ) { Ok( value ) => SecretJson( value ), Err( _ ) => return Err( fail( "外部凭据库JSON无效，未输出原文" ) ) };
			let Some( entries ) = value.0.as_array() else { return Err( fail( "外部凭据库缺少条目数组" ) ); };
			for entry in entries.iter().take( 10000 ) {
				let ( urls, label, identifier ) = match backend {
					Backend::OnePassword => ( entry[ "urls" ].as_array().map( |values| values.iter().filter_map( |value| value[ "href" ].as_str() ).collect::< Vec< _ > >() ), &entry[ "title" ], &entry[ "additional_information" ] ),
					Backend::Bitwarden if entry[ "type" ] == 1 => ( entry[ "login" ][ "uris" ].as_array().map( |values| values.iter().filter_map( |value| value[ "uri" ].as_str() ).collect::< Vec< _ > >() ), &entry[ "name" ], &entry[ "login" ][ "username" ] ),
					_ => continue,
				};
				let ( Some( urls ), Some( id ) ) = ( urls, entry[ "id" ].as_str() ) else { continue; };
				if id.is_empty() || id.len() > 128 || !id.chars().all( |character| character.is_ascii_alphanumeric() || character == '-' ) { continue; }
				if urls.iter().any( |url| matches!( reqwest::Url::parse( url ), Ok( value ) if matches!( value.scheme(), "http" | "https" ) && value.origin().ascii_serialization() == origin ) ) {
					items.push( json!( { "handle": format!( "{}{id}", backend.prefix() ), "kind": "login", "label": label, "identifier": identifier, "origin": origin, "backend": backend.name() } ) );
				}
			}
		}
		Ok( json!( { "items": items, "locked": locked } ) )
	}
	pub async fn resolve( &self, session: SessionId, handle: &str, origin: &str, otp: bool, cancel: &CancellationToken ) -> Result< Zeroizing< String >, AgentError > {
		let ( backend, id ) = if let Some( id ) = handle.strip_prefix( "op:" ) { ( Backend::OnePassword, id ) } else if let Some( id ) = handle.strip_prefix( "bw:" ) { ( Backend::Bitwarden, id ) } else { return Err( fail( "外部凭据句柄无效" ) ); };
		let listed = match self.list( session, origin, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if !listed[ "items" ].as_array().is_some_and( |items| items.iter().any( |item| item[ "handle" ] == handle ) ) { return Err( fail( "凭据句柄未绑定当前网页来源，未读取秘密" ) ); }
		let args: Vec< &str > = match ( backend, otp ) { ( Backend::OnePassword, false ) => vec![ "item", "get", id, "--fields", "label=password", "--reveal" ], ( Backend::OnePassword, true ) => vec![ "item", "get", id, "--otp" ], ( Backend::Bitwarden, false ) => vec![ "get", "password", id, "--nointeraction" ], ( Backend::Bitwarden, true ) => vec![ "get", "totp", id, "--nointeraction" ] };
		let value = match self.invoke( session, backend, &args, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let value = Zeroizing::new( value.trim_end_matches( [ '\r', '\n' ] ).to_owned() );
		if value.is_empty() || value.len() > 8192 || ( otp && ( !( 6..=10 ).contains( &value.len() ) || !value.bytes().all( |value| value.is_ascii_digit() ) ) ) { return Err( fail( "外部凭据值为空、过长或验证码格式无效" ) ); } Ok( value )
	}
}

async fn read< R: AsyncRead + Unpin >( mut pipe: R ) -> Result< Zeroizing< Vec< u8 > >, AgentError > {
	let mut bytes = Zeroizing::new( Vec::new() ); let mut buffer = Zeroizing::new( [ 0u8; 8192 ] ); let mut truncated = false;
	loop { let count = match pipe.read( &mut *buffer ).await { Ok( 0 ) => break, Ok( count ) => count, Err( _ ) => return Err( fail( "读取凭据程序输出失败" ) ) }; let retained = count.min( ( 4 * 1024 * 1024usize ).saturating_sub( bytes.len() ) ); bytes.extend_from_slice( &buffer[ ..retained ] ); truncated |= retained != count; }
	if truncated { return Err( fail( "凭据程序输出超过4MiB，未返回不完整秘密" ) ); } Ok( bytes )
}

async fn run( config: Result< &ExternalVaultConfig, AgentError >, backend: Backend, args: &[ &str ], token: Option< &str >, secret: Option< &str >, cancel: &CancellationToken ) -> Result< Zeroizing< String >, AgentError > {
	let config = match config { Ok( value ) => value, Err( error ) => return Err( error ) };
	if !config.binary_path.is_absolute() || !config.binary_path.is_file() { return Err( fail( "外部凭据程序必须配置存在的绝对路径" ) ); }
	let mut command = tokio::process::Command::new( &config.binary_path ); command.args( args ).env_clear().env( "NO_COLOR", "1" ).stdin( Stdio::piped() ).stdout( Stdio::piped() ).stderr( Stdio::piped() ).kill_on_drop( true );
	for name in [ "PATH", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "SystemRoot", "TMPDIR", "TMP", "TEMP", "XDG_CONFIG_HOME", "BITWARDENCLI_APPDATA_DIR" ] { if let Some( value ) = std::env::var_os( name ) { command.env( name, value ); } }
	if let Some( token ) = token { let name = match backend { Backend::Bitwarden => "BW_SESSION".into(), Backend::OnePassword if config.service_account_token_env.is_some() => "OP_SERVICE_ACCOUNT_TOKEN".into(), Backend::OnePassword => match &config.account { Some( account ) => format!( "OP_SESSION_{account}" ), None => "OP_SESSION".into() } }; command.env( name, token ); }
	if backend == Backend::OnePassword && let Some( account ) = &config.account { command.env( "OP_ACCOUNT", account ); }
	if backend == Backend::Bitwarden && let Some( secret ) = secret { command.env( "HERMES_BW_MASTER", secret ); }
	#[ cfg( windows ) ] command.creation_flags( 0x08000000 );
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	let mut child = match command.spawn() { Ok( child ) => child, Err( _ ) => return Err( fail( "无法启动凭据程序" ) ) };
	let ( Some( mut input ), Some( stdout ), Some( stderr ) ) = ( child.stdin.take(), child.stdout.take(), child.stderr.take() ) else { return Err( fail( "凭据程序管道不可用" ) ); };
	let operation = async {
		let input = async { if backend == Backend::OnePassword && let Some( secret ) = secret && ( input.write_all( secret.as_bytes() ).await.is_err() || input.write_all( b"\n" ).await.is_err() ) { return Err( fail( "凭据输入写入失败" ) ); } drop( input ); Ok( () ) };
		let ( status, output, errors, input ) = tokio::join!( child.wait(), read( stdout ), read( stderr ), input );
		if let Err( error ) = input { return Err( error ); }
		if let Err( error ) = errors { return Err( error ); }
		if !matches!( status, Ok( status ) if status.success() ) { return Err( fail( "凭据程序操作失败；请检查是否已登录或已解锁。未输出可能包含秘密的错误原文。" ) ); }
		let bytes = match output { Ok( value ) => value, Err( error ) => return Err( error ) };
		match std::str::from_utf8( &bytes ) { Ok( value ) => Ok( Zeroizing::new( value.into() ) ), Err( _ ) => Err( fail( "凭据程序输出不是UTF-8" ) ) }
	};
	let result = tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Cancelled ), result = tokio::time::timeout( Duration::from_secs( 30 ), operation ) => match result { Ok( result ) => result, Err( _ ) => Err( fail( "凭据程序操作超过30秒" ) ) } };
	if result.is_err() && !matches!( child.try_wait(), Ok( Some( _ ) ) ) && child.kill().await.is_err() { return Err( fail( "凭据程序停止失败" ) ); }
	result
}

#[ cfg( all( test, windows ) ) ]
mod tests {
	use super::*;
	#[ tokio::test ]
	async fn secret_transport_and_lock_are_session_scoped_and_errors_do_not_leak() {
		let config = ExternalVaultConfig { binary_path: PathBuf::from( "C:/Windows/System32/WindowsPowerShell/v1.0/powershell.exe" ), account: None, service_account_token_env: None }; let cancel = CancellationToken::new();
		let script = "if ($env:HERMES_BW_MASTER -eq 'fixture-master' -and $env:BW_SESSION -eq 'fixture-token') { [Console]::Out.Write('delivered') } else { exit 7 }";
		let result = run( Ok( &config ), Backend::Bitwarden, &[ "-NoProfile", "-NonInteractive", "-Command", script ], Some( "fixture-token" ), Some( "fixture-master" ), &cancel ).await; assert!( matches!( result, Ok( value ) if *value == "delivered" ) );
		let script = "$line=[Console]::In.ReadLine(); if ($line -eq 'fixture-master') { [Console]::Out.Write('delivered') } else { exit 7 }";
		assert!( matches!( run( Ok( &config ), Backend::OnePassword, &[ "-NoProfile", "-NonInteractive", "-Command", script ], None, Some( "fixture-master" ), &cancel ).await, Ok( value ) if *value == "delivered" ) );
		let script = "[Console]::Error.Write($env:HERMES_BW_MASTER); exit 9";
		assert!( matches!( run( Ok( &config ), Backend::Bitwarden, &[ "-NoProfile", "-NonInteractive", "-Command", script ], None, Some( "fixture-master" ), &cancel ).await, Err( error ) if !error.to_string().contains( "fixture-master" ) ) );
		let vault = ExternalVault::new( VaultConfig { bitwarden: Some( config ), onepassword: None } ); let owner = SessionId::new(); let other = SessionId::new();
		vault.tokens.lock().await.insert( ( owner, Backend::Bitwarden ), ( Zeroizing::new( "fixture-token".into() ), Instant::now() ) );
		assert!( vault.token( owner, Backend::Bitwarden ).await.is_some() ); assert!( vault.token( other, Backend::Bitwarden ).await.is_none() );
		vault.release( owner ).await; assert!( vault.token( owner, Backend::Bitwarden ).await.is_none() );
		cancel.cancel(); assert!( matches!( run( vault.config( Backend::Bitwarden ), Backend::Bitwarden, &[], None, None, &cancel ).await, Err( AgentError::Cancelled ) ) );
	}
}
