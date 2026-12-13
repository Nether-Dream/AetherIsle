//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/vault.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:55:00 Mon

use std::{ collections::HashMap, path::PathBuf, sync::Arc, time::{ Duration, Instant, SystemTime, UNIX_EPOCH } };
use hermes_core::{ AgentError, SessionId, ToolCall, ToolOutput, ToolSpec };
use serde_json::{ Value, json };
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;
use crate::{ BuiltinTools, InteractionHub, vault_storage::{ Entry, EntryKind, Storage } };

type Key = Zeroizing< [ u8; 32 ] >;
pub struct VaultService { storage: Storage, hub: Arc< InteractionHub >, browser: Arc< BuiltinTools >, keys: Mutex< HashMap< SessionId, ( Key, Instant ) > >, external: crate::vault_external::ExternalVault, enabled: bool }
fn fail( message: &str ) -> AgentError { AgentError::Tool( message.into() ) }

#[ path = "vault_forms.rs" ]
mod forms;

impl VaultService {
	pub fn new( home: PathBuf, hub: Arc< InteractionHub >, browser: Arc< BuiltinTools >, enabled: bool ) -> Self { Self { storage: Storage::new( &home ), hub, browser, keys: Mutex::new( HashMap::new() ), external: crate::vault_external::ExternalVault::new( crate::VaultConfig::default() ), enabled } }
	pub fn with_external( mut self, config: crate::VaultConfig ) -> Self { self.external = crate::vault_external::ExternalVault::new( config ); self }
	pub fn specifications() -> Vec< ToolSpec > {
		let parameters = |properties: Value, required: &[ &str ]| json!( { "type": "object", "properties": properties, "required": required, "additionalProperties": false } );
		vec![
			ToolSpec { name: "browser_vault_list".into(), description: "列出本机加密凭据库中与当前浏览器页面精确来源匹配的登录句柄及用户名；不返回密码。锁定时先调用unlock。".into(), parameters: parameters( json!( {} ), &[] ) },
			ToolSpec { name: "browser_vault_unlock".into(), description: "通过操作者的专用密码输入界面解锁本机、1Password或Bitwarden凭据库。外部库须配置官方CLI路径并事先登录；主密码不进入模型上下文。action=lock立即锁定本会话。".into(), parameters: parameters( json!( { "backend": { "type": "string", "enum": [ "local", "onepassword", "bitwarden" ] }, "action": { "type": "string", "enum": [ "unlock", "lock" ] } } ), &[] ) },
			ToolSpec { name: "browser_vault_fill".into(), description: "根据句柄在来源一致的当前页面填写密码，不提交表单。密码仅在内部流转，工具结果不包含密码。".into(), parameters: parameters( json!( { "handle": { "type": "string" } } ), &[ "handle" ] ) },
			ToolSpec { name: "browser_vault_save_login".into(), description: "请用户通过专用界面保存当前网站的登录信息并填写密码。不能在参数或聊天中提供密码；拒绝后停止重复请求。".into(), parameters: parameters( json!( { "label": { "type": "string" } } ), &[] ) },
			ToolSpec { name: "browser_vault_enter_code".into(), description: "向当前页面填写一次性验证码。已有TOTP种子时在Rust内生成，否则请用户从专用输入框提供；不返回验证码，也不提交表单。".into(), parameters: parameters( json!( { "handle": { "type": "string" } } ), &[] ) },
			ToolSpec { name: "browser_vault_save_item".into(), description: "让操作者在专用表单保存与当前网页来源绑定的支付卡或地址。参数只接受类型和标签，不接受卡号等秘密，不执行支付。".into(), parameters: parameters( json!( { "kind": { "type": "string", "enum": [ "payment", "address" ] }, "label": { "type": "string" } } ), &[ "kind" ] ) },
			ToolSpec { name: "browser_vault_set_authenticator".into(), description: "让操作者在专用密码框设置或移除本机登录条目的TOTP种子；种子不能通过工具参数提供。支持base32或otpauth URL。".into(), parameters: parameters( json!( { "handle": { "type": "string" } } ), &[ "handle" ] ) },
		]
	}
	pub async fn release( &self, session: SessionId ) { self.keys.lock().await.remove( &session ); self.external.release( session ).await; }
	pub async fn shutdown( &self ) { self.keys.lock().await.clear(); self.external.shutdown().await; }
	async fn key( &self, session: SessionId ) -> Option< Key > {
		let mut keys = self.keys.lock().await; keys.retain( |_, ( _, since )| since.elapsed() < Duration::from_secs( 900 ) );
		match keys.get_mut( &session ) { Some( ( key, since ) ) => { *since = Instant::now(); Some( Zeroizing::new( **key ) ) }, None => None }
	}
	async fn secret( &self, session: SessionId, title: &str, details: Value, cancel: &CancellationToken ) -> Result< Zeroizing< String >, AgentError > {
		match self.hub.request( session, "secret", title, details, cancel ).await { Ok( Value::String( text ) ) if !text.is_empty() && text.len() <= 8192 => Ok( Zeroizing::new( text ) ), Ok( Value::Null ) => Err( AgentError::Cancelled ), Ok( _ ) => Err( fail( "未收到有效秘密输入，未继续" ) ), Err( error ) => Err( error ) }
	}
	async fn unlock( &self, session: SessionId, cancel: &CancellationToken ) -> Result< Key, AgentError > {
		if let Some( key ) = self.key( session ).await { return Ok( key ); }
		let create = !self.storage.exists();
		if create {
			let approval = self.hub.request( session, "approval", "创建本机加密凭据库", json!( { "说明": "新主密码至少10字节；遗失后无法恢复。登录密码以主密码派生密钥加密保存。" } ), cancel ).await;
			match approval { Ok( Value::Bool( true ) ) => {}, Ok( _ ) => return Err( AgentError::Cancelled ), Err( error ) => return Err( error ) }
		}
		let password = match self.secret( session, if create { "设置凭据库主密码" } else { "输入凭据库主密码" }, json!( {} ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if create { let confirmation = match self.secret( session, "再次输入主密码", json!( {} ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; if *confirmation != *password { return Err( fail( "两次主密码不一致，没有创建凭据库" ) ); } }
		let storage = self.storage.clone();
		let key = match tokio::task::spawn_blocking( move || storage.unlock( password, create ) ).await { Ok( Ok( value ) ) => value, Ok( Err( error ) ) => return Err( error ), Err( _ ) => return Err( fail( "凭据解锁任务失败" ) ) };
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		self.keys.lock().await.insert( session, ( Zeroizing::new( *key ), Instant::now() ) ); Ok( key )
	}
	async fn entries( &self, key: Key ) -> Result< Vec< Entry >, AgentError > { let storage = self.storage.clone(); match tokio::task::spawn_blocking( move || storage.entries( &key ) ).await { Ok( result ) => result, Err( _ ) => Err( fail( "读取凭据任务失败" ) ) } }
	async fn entry( &self, session: SessionId, handle: &str, origin: &str, cancel: &CancellationToken ) -> Result< Entry, AgentError > {
		let key = match self.unlock( session, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let entries = match self.entries( key ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		match entries.into_iter().find( |entry| entry.id == handle && entry.origin == origin ) { Some( entry ) => Ok( entry ), None => Err( fail( "没有该句柄，或其来源与当前页面不一致" ) ) }
	}
	async fn fill( &self, session: SessionId, origin: &str, value: &str, code: bool, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if let Err( error ) = self.browser.register_browser_secret( session, value ).await { return Err( error ); }
		let payload = Zeroizing::new( json!( { "value": value, "code": code } ).to_string() );
		let payload = payload.as_str();
		let expression = Zeroizing::new( format!( "(() => {{ const a={payload}; const visible=e=>{{const r=e.getBoundingClientRect();return r.width>0&&r.height>0&&!e.disabled&&!e.readOnly;}}; let fields=[...document.querySelectorAll('input')].filter(visible).filter(e=>a.code?(e.autocomplete==='one-time-code'||/otp|2fa|verification|code/i.test(e.name+' '+e.id)):e.type==='password'); if(fields.length!==1) return {{success:false,filled:false,count:0}}; const e=fields[0]; e.setAttribute('data-hermes-secret','true'); e.style.webkitTextSecurity='disc'; const p=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value'); if(!p||!p.set) return {{success:false,filled:false,count:0}}; p.set.call(e,a.value); e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}})); return {{success:true,filled:true,count:1}}; }})()" ) );
		let result = match self.browser.evaluate_browser_secret( session, origin, &expression, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if result[ "filled" ] != true { return Err( fail( "未找到唯一可填写字段；请操作者完成该页面步骤" ) ); } Ok( result )
	}
	pub async fn execute( &self, session: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if !self.enabled { return Err( fail( "浏览器凭据工具未启用" ) ); }
		let allowed: &[ &str ] = match call.name.as_str() { "browser_vault_list" => &[], "browser_vault_unlock" => &[ "backend", "action" ], "browser_vault_fill" | "browser_vault_set_authenticator" => &[ "handle" ], "browser_vault_save_login" => &[ "label" ], "browser_vault_enter_code" => &[ "handle" ], "browser_vault_save_item" => &[ "kind", "label" ], _ => return Err( fail( "未知凭据操作" ) ) };
		let Some( arguments ) = call.arguments.as_object() else { return Err( fail( "凭据参数须为对象" ) ); };
		if arguments.keys().any( |key| !allowed.contains( &key.as_str() ) ) || arguments.values().any( |value| !matches!( value, Value::String( text ) if text.len() <= 512 ) ) { return Err( fail( "凭据工具只接受明确的非秘密元数据参数" ) ); }
		let value = if call.name == "browser_vault_unlock" {
			let backend = match arguments.get( "backend" ).and_then( Value::as_str ) { Some( value ) => value, None => "local" };
			if !matches!( backend, "local" | "onepassword" | "bitwarden" ) { return Err( fail( "未知凭据库" ) ); }
			if backend != "local" && arguments.get( "action" ).is_none_or( |value| value == "unlock" ) {
				let secret = if self.external.requires_password( backend ) { match self.secret( session, &format!( "输入{backend}主密码（不进入聊天记录）" ), json!( { "backend": backend } ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) } } else {
					match self.hub.request( session, "approval", "启用已配置的1Password服务账号", json!( { "backend": backend } ), cancel ).await { Ok( Value::Bool( true ) ) => Zeroizing::new( String::new() ), Ok( _ ) => return Err( AgentError::Cancelled ), Err( error ) => return Err( error ) }
				};
				if let Err( error ) = self.external.unlock( session, backend, secret, cancel ).await { return Err( error ); }
				return Ok( ToolOutput { content: json!( { "unlocked": true, "backend": backend, "idle_timeout_seconds": 900 } ).to_string(), is_error: false } );
			}
			match arguments.get( "action" ).and_then( Value::as_str ) { Some( "lock" ) => { self.release( session ).await; json!( { "locked": true } ) }, None | Some( "unlock" ) => { if let Err( error ) = self.unlock( session, cancel ).await { return Err( error ); } json!( { "unlocked": true, "idle_timeout_seconds": 900 } ) }, _ => return Err( fail( "未知凭据库操作" ) ) }
		} else {
			let origin = match self.browser.current_browser_origin( session, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			match call.name.as_str() {
				"browser_vault_list" => { let mut listed = match self.key( session ).await {
					Some( key ) => { let entries = match self.entries( key ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let items: Vec< _ > = entries.iter().filter( |entry| entry.origin == origin ).map( |entry| json!( { "handle": entry.id, "kind": entry.kind, "label": entry.label, "identifier": entry.identifier, "origin": entry.origin, "backend": "local" } ) ).collect(); json!( { "items": items, "locked": [], "origin": origin } ) },
					None => json!( { "items": [], "locked": [ { "backend": "local", "exists": self.storage.exists() } ], "origin": origin } ),
				}; let external = match self.external.list( session, &origin, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; for field in [ "items", "locked" ] { if let ( Some( destination ), Some( source ) ) = ( listed[ field ].as_array_mut(), external[ field ].as_array() ) { destination.extend_from_slice( source ); } } listed },
				"browser_vault_save_login" => match self.save_login_inner( session, arguments.get( "label" ).and_then( Value::as_str ), &origin, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) },
				"browser_vault_save_item" => match self.save_item( session, &origin, &call.arguments, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) },
				"browser_vault_set_authenticator" => {
					let Some( handle ) = arguments.get( "handle" ).and_then( Value::as_str ) else { return Err( fail( "缺少凭据句柄" ) ); }; let mut entry = match self.entry( session, handle, &origin, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
					if entry.kind != EntryKind::Login { return Err( fail( "只有本机登录条目可以设置TOTP" ) ); }
					let seed = match self.hub.request( session, "secret", "输入认证器种子或otpauth地址；留空移除现有种子", json!( { "origin": origin, "label": entry.label } ), cancel ).await { Ok( Value::String( value ) ) if value.len() <= 8192 => Zeroizing::new( value ), Ok( _ ) => return Err( AgentError::Cancelled ), Err( error ) => return Err( error ) };
					if !seed.is_empty() && let Err( error ) = totp( &seed, 0 ) { return Err( error ); } entry.totp = if seed.is_empty() { None } else { Some( seed.to_string() ) };
					let key = match self.unlock( session, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let storage = self.storage.clone(); match tokio::task::spawn_blocking( move || storage.replace( &key, entry ) ).await { Ok( Ok( () ) ) => json!( { "updated": true, "handle": handle } ), Ok( Err( error ) ) => return Err( error ), Err( _ ) => return Err( fail( "保存认证器失败" ) ) }
				},
				"browser_vault_fill" => { let Some( handle ) = arguments.get( "handle" ).and_then( Value::as_str ) else { return Err( fail( "缺少凭据句柄" ) ); }; let password = if handle.starts_with( "op:" ) || handle.starts_with( "bw:" ) { match self.external.resolve( session, handle, &origin, false, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) } } else { let entry = match self.entry( session, handle, &origin, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return match self.fill_item( session, &origin, &entry, cancel ).await { Ok( value ) => Ok( ToolOutput { content: value.to_string(), is_error: false } ), Err( error ) => Err( error ) }; }; match self.fill( session, &origin, &password, false, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) } },
				"browser_vault_enter_code" => {
					if let Some( handle ) = arguments.get( "handle" ).and_then( Value::as_str ) && ( handle.starts_with( "op:" ) || handle.starts_with( "bw:" ) ) {
						let code = match self.external.resolve( session, handle, &origin, true, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
						let value = match self.fill( session, &origin, &code, true, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; return Ok( ToolOutput { content: value.to_string(), is_error: false } );
					}
					let seed = if let Some( handle ) = arguments.get( "handle" ).and_then( Value::as_str ) { let entry = match self.entry( session, handle, &origin, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; entry.totp.clone().map( Zeroizing::new ) } else { None };
					let code = match seed { Some( seed ) => { let now = match SystemTime::now().duration_since( UNIX_EPOCH ) { Ok( value ) => value.as_secs(), Err( _ ) => return Err( fail( "系统时间无效" ) ) }; match totp( &seed, now ) { Ok( value ) => value, Err( error ) => return Err( error ) } }, None => match self.secret( session, "输入当前网站的一次性验证码", json!( { "origin": origin } ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) } };
					match self.fill( session, &origin, &code, true, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }
				},
				_ => return Err( fail( "未知凭据操作" ) ),
			}
		};
		Ok( ToolOutput { content: value.to_string(), is_error: value.get( "error" ).is_some() } )
	}
	async fn save_login_inner( &self, session: SessionId, label: Option< &str >, origin: &str, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		match self.hub.request( session, "approval", "为当前网站保存登录", json!( { "origin": origin, "label": label } ), cancel ).await { Ok( Value::Bool( true ) ) => {}, Ok( _ ) => return Err( AgentError::Cancelled ), Err( error ) => return Err( error ) }
		let key = match self.unlock( session, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let identifier = match self.hub.request( session, "clarify", "输入此网站的用户名或邮箱", json!( { "origin": origin } ), cancel ).await { Ok( Value::String( value ) ) if !value.trim().is_empty() && value.len() <= 512 => value, Ok( _ ) => return Err( AgentError::Cancelled ), Err( error ) => return Err( error ) };
		let password = match self.secret( session, "输入此网站的登录密码", json!( { "origin": origin, "identifier": identifier } ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let handle = format!( "vault_{}", uuid::Uuid::new_v4().simple() ); let label = match label { Some( value ) if !value.trim().is_empty() => value, _ => origin };
		let entry = Entry { id: handle.clone(), origin: origin.into(), label: label.into(), identifier: identifier.clone(), password: password.to_string(), totp: None, kind: EntryKind::Login, fields: Default::default() }; let storage = self.storage.clone();
		match tokio::task::spawn_blocking( move || storage.insert( &key, entry ) ).await { Ok( Ok( () ) ) => {}, Ok( Err( error ) ) => return Err( error ), Err( _ ) => return Err( fail( "保存凭据任务失败" ) ) }
		match self.fill( session, origin, &password, false, cancel ).await { Ok( fill ) => Ok( json!( { "saved": true, "handle": handle, "identifier": identifier, "fill": fill } ) ), Err( error ) => Ok( json!( { "saved": true, "handle": handle, "identifier": identifier, "filled": false, "error": error.to_string() } ) ) }
	}
}

fn totp( seed: &str, seconds: u64 ) -> Result< Zeroizing< String >, AgentError > {
	use hmac::{ Hmac, Mac };
	let mut seed = Zeroizing::new( seed.to_owned() ); let mut period = 30u64; let mut digits = 6u32; let mut algorithm = "SHA1".to_owned();
	if seed.starts_with( "otpauth://" ) {
		let url = match reqwest::Url::parse( &seed ) { Ok( value ) if value.host_str() == Some( "totp" ) => value, _ => return Err( fail( "认证器URL须为otpauth://totp" ) ) };
		let mut seen = std::collections::HashSet::new(); let mut secret = None;
		for ( name, value ) in url.query_pairs() {
			if !seen.insert( name.to_string() ) { return Err( fail( "认证器URL包含重复参数" ) ); }
			match name.as_ref() { "secret" => secret = Some( Zeroizing::new( value.into_owned() ) ), "period" => period = match value.parse() { Ok( value ) if ( 1..=300 ).contains( &value ) => value, _ => return Err( fail( "TOTP周期须为1..300秒" ) ) }, "digits" => digits = match value.parse() { Ok( value ) if ( 6..=8 ).contains( &value ) => value, _ => return Err( fail( "TOTP须为6..8位" ) ) }, "algorithm" => algorithm = value.to_ascii_uppercase(), "issuer" => {}, _ => return Err( fail( "认证器URL包含不支持的参数" ) ) }
		}
		seed = match secret { Some( value ) => value, None => return Err( fail( "认证器URL缺少secret" ) ) };
	}
	let normalized = Zeroizing::new( seed.chars().filter( |character| !character.is_whitespace() && *character != '-' ).collect::< String >().to_ascii_uppercase() );
	let key = match data_encoding::BASE32_NOPAD.decode( normalized.trim_end_matches( '=' ).as_bytes() ) { Ok( value ) if !value.is_empty() => Zeroizing::new( value ), _ => return Err( fail( "TOTP种子格式无效" ) ) };
	let counter = ( seconds / period ).to_be_bytes();
	let digest = Zeroizing::new( match algorithm.as_str() {
		"SHA1" => { let mut mac = match < Hmac< sha1::Sha1 > as Mac >::new_from_slice( &key ) { Ok( value ) => value, Err( _ ) => return Err( fail( "TOTP种子无效" ) ) }; mac.update( &counter ); mac.finalize().into_bytes().to_vec() },
		"SHA256" => { let mut mac = match < Hmac< sha2::Sha256 > as Mac >::new_from_slice( &key ) { Ok( value ) => value, Err( _ ) => return Err( fail( "TOTP种子无效" ) ) }; mac.update( &counter ); mac.finalize().into_bytes().to_vec() },
		"SHA512" => { let mut mac = match < Hmac< sha2::Sha512 > as Mac >::new_from_slice( &key ) { Ok( value ) => value, Err( _ ) => return Err( fail( "TOTP种子无效" ) ) }; mac.update( &counter ); mac.finalize().into_bytes().to_vec() },
		_ => return Err( fail( "TOTP算法须为SHA1/SHA256/SHA512" ) ),
	} );
	let offset = match digest.last() { Some( value ) => ( value & 15 ) as usize, None => return Err( fail( "TOTP摘要为空" ) ) };
	let code = u32::from_be_bytes( [ digest[ offset ] & 0x7f, digest[ offset + 1 ], digest[ offset + 2 ], digest[ offset + 3 ] ] ) % 10u32.pow( digits );
	Ok( Zeroizing::new( format!( "{code:0width$}", width = digits as usize ) ) )
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn totp_matches_rfc6238_six_digit_projection() {
		assert!( matches!( totp( "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", 59 ), Ok( value ) if *value == "287082" ) );
		assert!( matches!( totp( "otpauth://totp/fixture?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8&algorithm=SHA1&period=30", 59 ), Ok( value ) if *value == "94287082" ) );
		assert!( totp( "otpauth://totp/fixture?secret=AAA&secret=BBB", 59 ).is_err() );
		for ( algorithm, secret, expected ) in [ ( "SHA256", "12345678901234567890123456789012", "46119246" ), ( "SHA512", "1234567890123456789012345678901234567890123456789012345678901234", "90693936" ) ] {
			let url = format!( "otpauth://totp/fixture?secret={}&digits=8&algorithm={algorithm}", data_encoding::BASE32_NOPAD.encode( secret.as_bytes() ) ); assert!( matches!( totp( &url, 59 ), Ok( value ) if *value == expected ) );
		}
	}
}
