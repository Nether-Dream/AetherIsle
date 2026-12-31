//! ::  Project Path  ->  AetherIsle :: crates/app/src/configuration.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:35:00 Mon

use std::{ io::IsTerminal, path::PathBuf, time::Duration };
use clap::Subcommand;
use aetherisle_core::{ AgentError, Engine, SessionId };
use aetherisle_runtime::{ AccountService, ModelSettings, RuntimeConfig, SettingsService };
use serde_json::{ Value, json };
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

#[ derive( Subcommand ) ]
pub enum ConfigAction {
	Show,
	#[ command( about = "交互配置模型服务、地址、模型与密钥；密钥隐藏输入并存入 Windows 凭据管理器" ) ]
	Setup,
	#[ command( about = "交互选择单模型直压、单模型自审或双模型审核" ) ]
	Compression,
	#[ command( about = "隐藏输入并保存 API 密钥；--clear 清除当前保存的密钥引用" ) ]
	Key { #[ arg( long ) ] clear: bool },
	Set { #[ arg( long, help = "JSON 设置补丁路径；- 表示标准输入。密钥请使用 config key 隐藏输入。" ) ] file: PathBuf },
	Providers,
}

#[ derive( Subcommand ) ]
pub enum AccountAction {
	Status,
	Login { provider: String, #[ arg( long, help = "使用浏览器授权并手动粘贴完整回调地址；留空使用设备码登录" ) ] redirect_uri: Option< String > },
	Logout { provider: String },
}

pub async fn config( runtime: &RuntimeConfig, action: &ConfigAction ) -> Result< Value, AgentError > {
	let settings = SettingsService::new( runtime.home.clone() );
	match action {
		ConfigAction::Show => match settings.read() { Ok( mut value ) => { value[ "active" ] = runtime.connection_info(); value[ "config_path" ] = json!( runtime.home.join( "rust-config.toml" ) ); Ok( value ) }, Err( error ) => Err( error ) },
		ConfigAction::Setup | ConfigAction::Compression | ConfigAction::Key { .. } => Err( AgentError::InvalidInput( "交互设置需要终端输入".into() ) ),
		ConfigAction::Providers => Ok( SettingsService::presets() ),
		ConfigAction::Set { file } => {
			let mut bytes = Vec::new();
			let read = if file.as_os_str() == "-" { tokio::io::stdin().take( 512 * 1024 + 1 ).read_to_end( &mut bytes ).await } else {
				let input = match tokio::fs::File::open( file ).await { Ok( file ) => file, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
				input.take( 512 * 1024 + 1 ).read_to_end( &mut bytes ).await
			};
			if let Err( error ) = read { return Err( AgentError::Io( error.to_string() ) ); }
			if bytes.len() > 512 * 1024 { return Err( AgentError::LimitExceeded( "设置补丁最多512KiB".into() ) ); }
			let patch = match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( _ ) => return Err( AgentError::InvalidInput( "设置补丁不是有效JSON".into() ) ) };
			settings.apply( patch )
		},
	}
}

async fn ask( models: &ModelSettings, session: SessionId, title: &str, secret: bool, cancel: &CancellationToken ) -> Result< String, AgentError > {
	let answer = match models.interactions().request( session, if secret { "secret" } else { "interface" }, title, json!( {} ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	match answer { Value::String( value ) if secret || value.trim() != "/cancel" => Ok( value ), _ => Err( AgentError::Cancelled ) }
}

pub async fn slash( argument: &str, engine: &Engine, models: &ModelSettings, session: SessionId, cancel: &CancellationToken ) -> Result< Value, AgentError > {
	match argument {
		"" | "show" => models.show( engine ).await,
		"reload" | "refresh" => models.reload( engine ).await,
		"providers" => Ok( SettingsService::presets() ),
		"key clear" => models.apply( engine, json!( { "provider": { "auth": { "type": "legacy" } } } ), None ).await,
		"key" => {
			let config = models.current().await;
			let secret = match ask( models, session, &format!( "为 {} 输入 API 密钥（Esc 取消）", config.base_url ), true, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			models.apply( engine, json!( {} ), Some( secret ) ).await
		},
		"compression" => {
			let current = models.current().await;
			match Box::pin( compression_choice( models, session, &current, cancel ) ).await {
				Ok( Some( value ) ) => models.apply( engine, json!( { "compression": value } ), None ).await,
				Ok( None ) => Ok( json!( { "saved": false, "compression": compression_label( &current ) } ) ),
				Err( error ) => Err( error ),
			}
		},
		"setup" => Box::pin( setup( engine, models, session, cancel ) ).await,
		_ => {
			let Some( arguments ) = argument.strip_prefix( "set " ) else { return Err( AgentError::InvalidInput( "用法：/config [setup | compression | key [clear] | reload | providers | set 字段 值]".into() ) ); };
			let Some( ( field, value ) ) = arguments.trim().split_once( char::is_whitespace ) else { return Err( AgentError::InvalidInput( "用法：/config set model|base_url|api_key_env|request_timeout_seconds|max_tool_rounds 值".into() ) ); };
			let value = value.trim();
			let value = match field {
				"model" | "base_url" | "api_key_env" => json!( value ),
				"request_timeout_seconds" | "max_tool_rounds" => match value.parse::< u64 >() { Ok( value ) => json!( value ), Err( _ ) => return Err( AgentError::InvalidInput( "此配置项需要正整数".into() ) ) },
				_ => return Err( AgentError::InvalidInput( "不支持此字段；服务预设请用 /config setup，密钥请用 /config key 隐藏输入".into() ) ),
			};
			let mut patch = json!( {} ); patch[ field ] = value;
			if field == "api_key_env" { patch[ "provider" ] = json!( { "auth": { "type": "legacy" } } ); }
			models.apply( engine, patch, None ).await
		},
	}
}

fn compression_label( current: &RuntimeConfig ) -> &'static str {
	if current.compression.is_none() { "关闭" }
	else if current.compression_review.is_some() { "双模型审核" }
	else if current.compression_self_review { "单模型自审" }
	else { "单模型直压" }
}

// ND-Astralan：向导和独立入口共享选择逻辑；收集完成前不落盘，回车保留所有旧设置。
async fn compression_choice( models: &ModelSettings, session: SessionId, current: &RuntimeConfig, cancel: &CancellationToken ) -> Result< Option< Value >, AgentError > {
	let title = format!( "上下文压缩：1 单模型直压（省用量） / 2 单模型自审（同一模型再核对一次） / 3 双模型审核（另发历史给摘要服务） / 0 关闭。回车保留{}，/cancel 取消", compression_label( current ) );
	let answer = match ask( models, session, &title, false, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	match answer.trim() {
		"" => Ok( None ),
		// 合并设置时，省略字段表示保留，写入 null 表示移除。离开双模型模式要移除旧端点，保留原有压缩阈值。
		"0" | "1" | "2" => Ok( Some( json!( { "enabled": answer.trim() != "0", "self_review": answer.trim() == "2", "review": null } ) ) ),
		"3" => {
			let model = match ask( models, session, "独立摘要模型名称（主模型负责审核）", false, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let base = match ask( models, session, "摘要服务基地址（OpenAI 兼容，接收历史和工具结果，请确认可信）", false, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let key = match ask( models, session, "摘要服务密钥的环境变量名（无需认证直接回车，切勿输入密钥）", false, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			// 这里只保存环境变量名。更换摘要服务时留空会清除旧引用，避免新服务沿用之前的认证。
			let key = match key.trim() { "" => None, name => Some( name ) };
			Ok( Some( json!( { "enabled": true, "self_review": false, "review": { "model": model.trim(), "base_url": base.trim(), "api_key_env": key } } ) ) )
		},
		_ => Err( AgentError::InvalidInput( "请选择 0、1、2 或 3，未保存修改".into() ) ),
	}
}

async fn setup( engine: &Engine, models: &ModelSettings, session: SessionId, cancel: &CancellationToken ) -> Result< Value, AgentError > {
	let current = models.current().await;
	let current_name = match current.provider.name.as_deref() { Some( value ) => value, None if current.base_url.starts_with( "https://api.deepseek.com" ) => "deepseek", None => "custom" };
	let name = match ask( models, session, &format!( "模型服务（deepseek / openai / anthropic / gemini / custom）；回车使用 {current_name}，/cancel 取消" ), false, cancel ).await { Ok( value ) if value.trim().is_empty() => current_name.to_owned(), Ok( value ) => value.trim().to_lowercase(), Err( error ) => return Err( error ) };
	let preset = match aetherisle_runtime::provider_preset( &name ) { Some( value ) => value, None => return Err( AgentError::InvalidInput( "未知模型服务；使用 /config providers 查看预设".into() ) ) };
	if preset.key_env.is_empty() && preset.name != "custom" { return Err( AgentError::InvalidInput( "此服务需要专用认证；请使用 account login 或配置 provider.auth".into() ) ); }
	let same = name == current_name;
	let default_base = if same || preset.base_url.is_empty() { current.base_url.as_str() } else { preset.base_url };
	let base = match ask( models, session, &format!( "接口基地址（回车使用 {default_base}）" ), false, cancel ).await { Ok( value ) if value.trim().is_empty() => default_base.to_owned(), Ok( value ) => value.trim().to_owned(), Err( error ) => return Err( error ) };
	let default_model = if same { current.model.as_str() } else if preset.name == "deepseek" { "deepseek-chat" } else { "" };
	let model = match ask( models, session, &format!( "模型名称（当前默认：{default_model}；不可为空）" ), false, cancel ).await { Ok( value ) if value.trim().is_empty() => default_model.to_owned(), Ok( value ) => value.trim().to_owned(), Err( error ) => return Err( error ) };
	if model.is_empty() { return Err( AgentError::InvalidInput( "模型名称不能为空；配置未保存".into() ) ); }
	let mut provider = if same { current.provider.clone() } else { aetherisle_runtime::ProviderOptions::default() };
	provider.name = Some( preset.name.into() ); if !same || preset.name != "custom" { provider.protocol = preset.protocol; }
	let mut patch = json!( { "model": model, "base_url": base, "provider": provider } );
	if !same { patch[ "api_key_env" ] = Value::Null; }
	match Box::pin( compression_choice( models, session, &current, cancel ) ).await {
		Ok( Some( value ) ) => patch[ "compression" ] = value,
		Ok( None ) => {},
		Err( error ) => return Err( error ),
	}
	let secret = match ask( models, session, &format!( "为 {base} 输入 API 密钥；回车保留认证，输入 - 使用无认证，Esc 取消全部修改" ), true, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	let secret = if secret == "-" { patch[ "provider" ][ "auth" ] = json!( { "type": "none" } ); None } else if secret.is_empty() { None } else { Some( secret ) };
	models.apply( engine, patch, secret ).await
}

pub async fn account( config: &RuntimeConfig, action: &AccountAction ) -> Result< Value, AgentError > {
	let service = match AccountService::new( config.home.clone() ) { Ok( service ) => service, Err( error ) => return Err( error ) };
	match action {
		AccountAction::Status => service.status(),
		AccountAction::Logout { provider } => service.logout( provider ),
		AccountAction::Login { provider, redirect_uri } => {
			if redirect_uri.is_some() && !std::io::stdin().is_terminal() { return Err( AgentError::InvalidInput( "浏览器授权需要交互终端输入回调地址".into() ) ); }
			let login = match service.start( provider, redirect_uri.as_deref() ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let Some( id ) = login[ "login_id" ].as_str() else { return Err( AgentError::Provider( "登录没有返回会话标识".into() ) ); };
			if login[ "kind" ] == "pkce" {
				let Some( url ) = login[ "url" ].as_str() else { return Err( AgentError::Provider( "登录没有返回授权地址".into() ) ); };
				eprintln!( "在浏览器中打开：\n{url}\n授权完成后，粘贴地址栏中的完整回调地址（不会回显）：" );
				let cancel = tokio_util::sync::CancellationToken::new();
				let callback = match tokio::time::timeout( Duration::from_secs( 600 ), crate::interaction::read_secret( &cancel ) ).await { Ok( Ok( value ) ) => value, Ok( Err( error ) ) => return Err( error ), Err( _ ) => return Err( AgentError::Cancelled ) };
				let expected = match redirect_uri { Some( value ) => value, None => return Err( AgentError::InvalidInput( "缺少回调地址".into() ) ) };
				let ( code, state ) = match parse_callback( &callback, expected ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				service.finish( id, &code, &state ).await
			} else {
				let url = login[ "verification_uri_complete" ].as_str().or_else( || login[ "verification_uri" ].as_str() );
				let Some( url ) = url else { return Err( AgentError::Provider( "登录没有返回验证地址".into() ) ); };
				eprintln!( "在浏览器中打开：\n{url}\n设备代码：{}\n等待授权；Ctrl+C取消。", login[ "user_code" ] );
				let mut interval = match login[ "interval_seconds" ].as_u64() { Some( value ) => value.clamp( 1, 60 ), None => 5 };
				loop {
					tokio::select! { _ = tokio::time::sleep( Duration::from_secs( interval ) ) => {}, signal = tokio::signal::ctrl_c() => { if let Err( error ) = signal { return Err( AgentError::Io( error.to_string() ) ); } return Err( AgentError::Cancelled ); } }
					let result = match service.poll( id ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
					if result[ "status" ] == "complete" { return Ok( result ); }
					interval = match result[ "retry_after_seconds" ].as_u64() { Some( value ) => value.clamp( 1, 60 ), None => 5 };
				}
			}
		},
	}
}

fn parse_callback( callback: &str, expected: &str ) -> Result< ( String, String ), AgentError > {
	let callback = match reqwest::Url::parse( callback.trim() ) { Ok( value ) => value, Err( _ ) => return Err( AgentError::InvalidInput( "回调地址无效，未输出其内容".into() ) ) };
	let expected = match reqwest::Url::parse( expected ) { Ok( value ) => value, Err( _ ) => return Err( AgentError::InvalidInput( "起始回调地址无效".into() ) ) };
	if callback.origin() != expected.origin() || callback.path() != expected.path() || !callback.username().is_empty() || callback.password().is_some() || callback.fragment().is_some() { return Err( AgentError::InvalidInput( "回调地址与起始地址不一致".into() ) ); }
	let mut code = None; let mut state = None;
	for ( key, value ) in callback.query_pairs() { match key.as_ref() { "code" if code.is_none() => code = Some( value.into_owned() ), "state" if state.is_none() => state = Some( value.into_owned() ), "code" | "state" | "error" => return Err( AgentError::InvalidInput( "授权失败或回调参数重复".into() ) ), _ => {} } }
	match ( code, state ) { ( Some( code ), Some( state ) ) if !code.is_empty() && !state.is_empty() => Ok( ( code, state ) ), _ => Err( AgentError::InvalidInput( "回调地址缺少code/state".into() ) ) }
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn callback_rejects_host_path_and_duplicate_parameter_confusion() {
		let expected = "http://localhost:1455/auth/callback";
		assert!( matches!( parse_callback( "http://localhost:1455/auth/callback?code=a%2Bb&state=s", expected ), Ok( ( code, state ) ) if code == "a+b" && state == "s" ) );
		for address in [ "http://attacker.test/auth/callback?code=secret&state=s", "http://localhost:1455/other?code=secret&state=s", "http://localhost:1455/auth/callback?code=secret&code=other&state=s" ] { let error = match parse_callback( address, expected ) { Ok( _ ) => panic!( "invalid callback accepted" ), Err( error ) => error }; assert!( !error.to_string().contains( "secret" ) ); }
	}
}
