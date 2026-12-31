//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/minimal.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15
//! 最小装配只依赖一个对话接口和会话存储。这里不扫描任何扩展目录。

use std::{ path::PathBuf, sync::Arc, time::Duration };
use aetherisle_core::{ AgentError, Engine, EngineModel, EngineOptions, ModelProvider };
use aetherisle_store::SqliteStore;
use serde_json::{ Value, json };
use crate::{ AuthConfig, LaunchOptions, OpenAiProvider, RuntimeConfig };

fn invalid( message: &str ) -> AgentError { AgentError::InvalidInput( message.into() ) }

// 只说明本次装配的能力，名称和表达方式留给档案决定。
pub const TEXT_PROMPT: &str = "仅在本轮提供了工具时按需调用。请依据实际收到的内容回答，不虚构操作或结果。";

// 本地模式只接受回环地址；把 localhost 固定到回环 IP，避免经代理或 DNS 发出本地会话。
fn local_address( base: &str ) -> Result< String, AgentError > {
	let mut url = match reqwest::Url::parse( base ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "本地接口地址无效" ) ) };
	if !matches!( url.scheme(), "http" | "https" ) || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
		return Err( invalid( "本地地址只能包含 HTTP(S) 协议、回环地址、端口和路径" ) );
	}
	match url.host_str() {
		Some( "localhost" ) => if url.set_host( Some( "127.0.0.1" ) ).is_err() { return Err( invalid( "无法解析 localhost" ) ); },
		Some( "127.0.0.1" | "[::1]" ) => {},
		_ => return Err( invalid( "--local 仅支持 127.0.0.1、localhost 或 [::1]；其他地址请显式使用 --minimal" ) ),
	}
	Ok( url.as_str().trim_end_matches( '/' ).to_owned() )
}

// 手动选择可以看到所有可用模型。自动选择仍要求只有一个有效候选。
pub async fn list_local_models( base: &str ) -> Result< Vec< String >, AgentError > {
	let base = match local_address( base ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let client = match reqwest::Client::builder().no_proxy().redirect( reqwest::redirect::Policy::none() ).timeout( Duration::from_secs( 5 ) ).build() {
		Ok( value ) => value, Err( error ) => return Err( AgentError::Provider( error.to_string() ) ),
	};
	let mut response = match client.get( format!( "{base}/models" ) ).send().await {
		Ok( response ) if response.status().is_success() => response,
		_ => return Err( invalid( "无法读取本机模型列表，请检查服务和 --base-url，或用 --model 指定模型" ) ),
	};
	let mut bytes = Vec::new();
	loop {
		match response.chunk().await {
			Ok( Some( data ) ) if bytes.len() + data.len() <= 1024 * 1024 => bytes.extend_from_slice( &data ),
			Ok( None ) => break,
			_ => return Err( invalid( "本机模型列表读取失败或超过 1 MiB" ) ),
		}
	}
	let body = match serde_json::from_slice::< Value >( &bytes ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "模型列表不是 JSON，请使用 --model" ) ) };
	let Some( entries ) = body[ "data" ].as_array() else { return Err( invalid( "模型列表缺少 data 数组" ) ); };
	let mut models = std::collections::BTreeSet::new();
	for entry in entries {
		if let Some( id ) = entry[ "id" ].as_str() && !id.trim().is_empty() && id.len() <= 2048 && !id.chars().any( char::is_control ) {
			models.insert( id.to_owned() );
		}
	}
	Ok( models.into_iter().collect() )
}

pub async fn discover_local_model( base: &str ) -> Result< String, AgentError > {
	let models = match list_local_models( base ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	if let [ model ] = models.as_slice() { return Ok( model.clone() ); }
	Err( invalid( "没有唯一可用的本机模型，请使用 --model 明确选择" ) )
}

pub async fn minimal_config( home: PathBuf, workspace: Option< PathBuf >, local: bool, base: Option< String >, model: Option< String > ) -> Result< RuntimeConfig, AgentError > {
	let base = match ( local, base ) {
		( true, Some( url ) ) => match local_address( &url ) { Ok( value ) => value, Err( error ) => return Err( error ) },
		( true, None ) => "http://127.0.0.1:8080/v1".into(),
		( false, Some( url ) ) => url,
		( false, None ) => return Err( invalid( "--minimal 需指定 --base-url 和 --model" ) ),
	};
	let model = match model {
		Some( value ) => value,
		None if local => match discover_local_model( &base ).await { Ok( value ) => value, Err( error ) => return Err( error ) },
		None => return Err( invalid( "--minimal 需指定 --model" ) ),
	};
	let mut config = match text_config( home, workspace, model, base, None ) {
		Ok( value ) => value, Err( error ) => return Err( error ),
	};
	// 本机模式不取任何云端密钥。新环境变量优先，旧配置仍能直接使用。
	if !local && let Some( key ) = std::env::var_os( "AETHERISLE_API_KEY" ).or_else( || std::env::var_os( "AIWS_API_KEY" ) ) {
		let Ok( value ) = key.into_string() else { return Err( invalid( "API 密钥环境变量编码无效" ) ); };
		if let Err( error ) = config.use_api_key( value ) { return Err( error ); }
	}
	Ok( config )
}

// 个人版只使用显式指定的服务。云端预设仅从该服务自己的环境变量取密钥。
fn text_config( home: PathBuf, workspace: Option< PathBuf >, model: String, base: String, provider: Option< String > ) -> Result< RuntimeConfig, AgentError > {
	let launch = LaunchOptions { provider, ignore_user_config: true, ignore_rules: true, ..LaunchOptions::default() };
	let mut config = match RuntimeConfig::load_for_run( Some( home ), workspace, Some( model ), Some( base ), launch ) {
		Ok( value ) => value, Err( error ) => return Err( error ),
	};
	if config.launch.provider.is_none() {
		config.api_key = None;
		config.provider.auth = AuthConfig::None;
	}
	config.system_prompt = TEXT_PROMPT.into();
	config.compression = None;
	config.provider.catalog.cache = false;
	Ok( config )
}

pub fn personal_providers() -> impl Iterator< Item = &'static crate::ProviderPreset > {
	crate::PROVIDERS.iter().filter( |preset| preset.base_url.starts_with( "https://" ) && !preset.key_env.is_empty()
		&& !matches!( preset.name, "copilot" | "qwen-oauth" | "bedrock" ) )
}

pub fn preset_config( home: PathBuf, workspace: Option< PathBuf >, name: &str, model: String ) -> Result< RuntimeConfig, AgentError > {
	personal_connection( home, workspace, Some( name ), String::new(), model, None )
}

// ND-Astralan · 预设只能连接内置地址。自定义地址绝不继承其他服务的环境变量密钥。
pub fn personal_connection( home: PathBuf, workspace: Option< PathBuf >, preset: Option< &str >, base: String, model: String, key: Option< &str > ) -> Result< RuntimeConfig, AgentError > {
	let mut config = if let Some( name ) = preset {
		let Some( preset ) = personal_providers().find( |p| p.name == name ) else { return Err( invalid( "此服务不支持个人版密钥连接" ) ); };
		let config = match text_config( home, workspace, model, preset.base_url.into(), Some( preset.name.into() ) ) {
			Ok( value ) => value, Err( error ) => return Err( error ),
		};
		if key.is_none() && config.api_key.is_none() { return Err( invalid( &format!( "请填写 API Key 或设置 {}", preset.key_env ) ) ); }
		config
	} else {
		match text_config( home, workspace, model, base, None ) {
			Ok( config ) => config, Err( error ) => return Err( error ),
		}
	};
	if let Some( secret ) = key && let Err( error ) = config.use_api_key( secret.to_owned() ) { return Err( error ); }
	Ok( config )
}

// 仍走原有的档案路径、恢复标记和工作区校验。显式覆盖环境里的远程默认值，
// 初始化后清空两个字段，离线状态永远不会构造 HTTP 客户端或持久化占位值。
pub fn offline_config( home: PathBuf, workspace: Option< PathBuf > ) -> Result< RuntimeConfig, AgentError > {
	let mut config = match text_config( home, workspace, "offline".into(), "http://127.0.0.1".into(), None ) {
		Ok( value ) => value, Err( error ) => return Err( error ),
	};
	config.model.clear();
	config.base_url.clear();
	Ok( config )
}

struct Offline;

#[ async_trait::async_trait ]
impl ModelProvider for Offline {
	fn validate_input( &self, _: &[ aetherisle_core::InputAttachment ] ) -> Result< (), AgentError > {
		Err( invalid( "发送前请先选择模型" ) )
	}
	async fn complete( &self, _: &[ aetherisle_core::Message ], _: &[ aetherisle_core::ToolSpec ], _: &tokio::sync::mpsc::Sender< aetherisle_core::AgentEvent >, _: &tokio_util::sync::CancellationToken ) -> Result< aetherisle_core::ModelResponse, AgentError > {
		Err( invalid( "发送前请先选择模型" ) )
	}
}

pub async fn build_minimal_engine( config: &RuntimeConfig ) -> Result< ( Arc< Engine >, Arc< SqliteStore > ), AgentError > {
	build_text_engine( config, None, None ).await
}

pub async fn build_personal_engine( config: &RuntimeConfig, plugin_root: &std::path::Path ) -> Result< ( Arc< Engine >, Arc< SqliteStore > ), AgentError > {
	build_text_engine( config, Some( plugin_root ), None ).await
}

pub async fn build_with_session_tools( config: &RuntimeConfig, root: &std::path::Path, tools: Arc< crate::SessionTools > ) -> Result< ( Arc< Engine >, Arc< SqliteStore > ), AgentError > {
	build_text_engine( config, Some( root ), Some( tools ) ).await
}

pub fn text_model( config: &RuntimeConfig, plugin_root: Option< &std::path::Path > ) -> Result< EngineModel, AgentError > {
	assemble_model( config, plugin_root, None )
}

pub fn personal_model( config: &RuntimeConfig, root: &std::path::Path, store: Arc< SqliteStore > ) -> Result< EngineModel, AgentError > {
	assemble_model( config, Some( root ), Some( store ) )
}

fn assemble_model( config: &RuntimeConfig, plugin_root: Option< &std::path::Path >, store: Option< Arc< SqliteStore > > ) -> Result< EngineModel, AgentError > {
	let provider: Arc< dyn ModelProvider > = if config.model.is_empty() {
		Arc::new( Offline )
	} else {
		match OpenAiProvider::new( config ) { Ok( value ) => Arc::new( value ), Err( error ) => return Err( error ) }
	};
	let options = EngineOptions { system_prompt: if plugin_root.is_some() { String::new() } else { config.system_prompt.clone() }, max_tool_rounds: if plugin_root.is_some() { 8 } else { 1 } };
	let mut model = EngineModel::new( provider.clone(), options ).with_info( json!( { "model": config.model, "base_url": config.base_url, "minimal": true, "personal": plugin_root.is_some() } ) );
	if let ( Some( settings ), Some( store ) ) = ( &config.compression, store ) {
		let compressor = match crate::ModelContextCompressor::for_session( config, provider, store.clone(), None ) {
			Ok( value ) => value, Err( error ) => return Err( error ),
		};
		model = match model.with_compression( compressor, store, settings.clone() ) {
			Ok( value ) => value, Err( error ) => return Err( error ),
		};
	}
	Ok( if let Some( root ) = plugin_root { model.with_context( Arc::new( crate::extensions::Hints::compose( root, &config.home, &config.system_prompt, &config.prompt_plan ).0 ) ) } else { model } )
}

async fn build_text_engine( config: &RuntimeConfig, plugin_root: Option< &std::path::Path >, tools: Option< Arc< crate::SessionTools > > ) -> Result< ( Arc< Engine >, Arc< SqliteStore > ), AgentError > {
	let store = match super::open_session_store( config ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	let model = match assemble_model( config, plugin_root, Some( store.clone() ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let engine = Engine::text_model( model, store.clone() );
	let engine = match tools { Some( tools ) => engine.with_tools( tools ), None => engine };
	Ok( ( Arc::new( engine ), store ) )
}
