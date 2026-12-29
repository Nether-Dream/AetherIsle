//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/model_settings.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:35:11 Mon

use super::*;
use hermes_core::EngineModel;
use serde_json::{ Value, json };

pub struct ModelSettings {
	pub(crate) store: Arc< SqliteStore >,
	pub(crate) tools: Arc< dyn ToolExecutor >,
	pub(crate) interactions: Arc< InteractionHub >,
	pub(crate) memory: Arc< AetherIsleMemory >,
	pub(crate) feedback: Arc< AetherIsleFeedback >,
	pub(crate) skills: Arc< SkillLibrary >,
	pub(crate) lifecycle: Arc< lifecycle::RuntimeLifecycle >,
	pub(crate) update: tokio::sync::Mutex< RuntimeConfig >,
}

pub(crate) fn info( config: &RuntimeConfig ) -> Value { json!( { "model": config.model, "base_url": config.base_url, "protocol": config.provider.protocol, "provider": config.provider.name, "max_tool_rounds": config.max_tool_rounds, "authentication": credentials::status( config ) } ) }

impl ModelSettings {
	pub fn interactions( &self ) -> &InteractionHub { &self.interactions }
	pub async fn current( &self ) -> RuntimeConfig { self.update.lock().await.clone() }
	pub async fn show( &self, engine: &Engine ) -> Result< Value, AgentError > {
		let config = self.update.lock().await;
		let active = match engine.runtime_info() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let saved = match SettingsService::new( config.home.clone() ).read() { Ok( value ) => value, Err( error ) => return Err( error ) };
		Ok( json!( { "active": active, "saved": saved[ "settings" ], "profile": config.profile_name, "config_path": config.home.join( "rust-config.toml" ), "secrets_included": false, "commands": "/config setup · /config key · /config key clear · /config set model|base_url|api_key_env|request_timeout_seconds|max_tool_rounds 值 · /config reload · /models refresh", "reload_scope": "模型、接口、认证、生成参数、系统提示与压缩设置；工具、工作区、外部CLI桥接需重启。" } ) )
	}
	pub async fn models( &self, refresh: bool ) -> Result< Vec< ModelRecord >, AgentError > {
		let config = self.current().await;
		let provider = match OpenAiProvider::new( &config ) { Ok( value ) => value, Err( error ) => return Err( error ) }; provider.list_models( refresh ).await
	}
	pub async fn change_model( &self, engine: &Engine, model: &str ) -> Result< Value, AgentError > {
		if model.trim().is_empty() || model.len() > 1024 || model.chars().any( char::is_control ) { return Err( AgentError::InvalidInput( "模型名称须非空、不含控制字符且不超过1024字节".into() ) ); }
		let config = self.current().await;
		if config.bridge.is_some() { return SettingsService::new( config.home ).apply( json!( { "model": model, "bridge": { "model": model } } ) ); }
		self.apply( engine, json!( { "model": model } ), None ).await
	}
	pub async fn reload( &self, engine: &Engine ) -> Result< Value, AgentError > { Box::pin( self.update_settings( engine, json!( {} ), None, false ) ).await }
	pub async fn apply( &self, engine: &Engine, patch: Value, secret: Option< String > ) -> Result< Value, AgentError > {
		let secret = secret.map( zeroize::Zeroizing::new ); Box::pin( self.update_settings( engine, patch, secret.as_deref().map( String::as_str ), true ) ).await
	}
	async fn update_settings( &self, engine: &Engine, mut patch: Value, secret: Option< &str >, save: bool ) -> Result< Value, AgentError > {
		let mut current = self.update.lock().await;
		if current.bridge.is_some() { return Err( AgentError::InvalidInput( "外部 CLI 桥接的连接设置需保存后重启".into() ) ); }
		let Some( object ) = patch.as_object_mut() else { return Err( AgentError::InvalidInput( "配置补丁必须为对象".into() ) ); };
		if object.keys().any( |key| !matches!( key.as_str(), "model" | "base_url" | "provider" | "api_key_env" | "request_timeout_seconds" | "max_tool_rounds" | "system_prompt" | "compression" ) ) { return Err( AgentError::InvalidInput( "此命令只刷新模型连接和生成设置；工具与工作区设置需重启".into() ) ); }
		if save {
			if !object.contains_key( "model" ) { object.insert( "model".into(), json!( current.model ) ); }
			if !object.contains_key( "base_url" ) { object.insert( "base_url".into(), json!( current.base_url ) ); }
		}
		let staged_id = secret.map( |_| uuid::Uuid::new_v4().to_string() );
		if let Some( id ) = &staged_id {
			if !object.contains_key( "provider" ) { object.insert( "provider".into(), json!( current.provider ) ); }
			let Some( provider ) = object.get_mut( "provider" ).and_then( Value::as_object_mut ) else { return Err( AgentError::InvalidInput( "provider 必须为配置对象".into() ) ); };
			provider.insert( "auth".into(), json!( { "type": "stored", "id": id } ) );
		}
		let prepared = match SettingsService::new( current.home.clone() ).prepare( patch ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let config = match current.with_model_settings( &prepared.source ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let ( Some( id ), Some( secret ) ) = ( &staged_id, secret ) && let Err( error ) = credentials::save( &config, id, secret ) { return Err( error ); }
		let mut pending = staged_id.as_ref().map( |id| credentials::PendingCredential::new( &config, id ) );
		let installed = self.install( engine, &config, prepared, save ).await;
		if let Err( error ) = installed { return Err( error ); }
		if let Some( pending ) = &mut pending { pending.commit(); }
		let mut cleanup = None;
		if save && let AuthConfig::Stored { id } = &current.provider.auth && !matches!( &config.provider.auth, AuthConfig::Stored { id: next } if next == id ) && let Err( error ) = credentials::remove( &current, id ) { cleanup = Some( error.to_string() ); }
		*current = config;
		if let Err( error ) = engine.reap_models().await { cleanup = Some( error.to_string() ); }
		Ok( json!( { "saved": save, "reloaded": true, "restart_required": false, "model": current.model, "base_url": current.base_url, "authentication": credentials::status( &current ), "cleanup_warning": cleanup, "message": "模型连接已刷新，后续回合立即生效；正在执行的回合继续使用原配置。此操作未调用模型服务。工具、工作区和外部CLI桥接设置仍需重启。" } ) )
	}
	async fn install( &self, engine: &Engine, config: &RuntimeConfig, prepared: settings::PreparedSettings, save: bool ) -> Result< (), AgentError > {
		if matches!( config.provider.auth, AuthConfig::Stored { .. } ) && let Err( error ) = credentials::resolve( config ) { return Err( error ); }
		if let Err( error ) = engine.reap_models().await { return Err( error ); }
		let provider = match model_runtime::build_provider( config, self.tools.clone(), self.store.clone(), self.interactions.clone() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let context = match context::AetherIsleContext::new( self.store.clone(), config, &self.tools.specifications() ) { Ok( value ) => Arc::new( value.with_memory( self.memory.clone() ).with_feedback( self.feedback.clone() ).with_skills( self.skills.clone() ) ), Err( error ) => return Err( error ) };
		let mut runtime = EngineModel::new( provider.clone(), EngineOptions { system_prompt: config.system_prompt.clone(), max_tool_rounds: config.max_tool_rounds } ).with_context( context ).with_info( info( config ) );
		if let Some( options ) = &config.compression { runtime = match runtime.with_compression( match ModelContextCompressor::configured( config, provider, self.store.clone(), self.lifecycle.clone() ) { Ok( value ) => value, Err( error ) => return Err( error ) }, self.store.clone(), options.clone() ) { Ok( value ) => value, Err( error ) => return Err( error ) }; }
		engine.replace_model( runtime, || prepared.commit( save ) )
	}
}

#[ cfg( all( test, windows ) ) ]
#[ path = "model_settings_tests.rs" ]
mod tests;
