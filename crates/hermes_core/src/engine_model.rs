//! ::  Project Path  ->  HermesAgent :: crates/hermes_core/src/engine_model.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:31:45 Mon

use super::*;
use std::sync::RwLock;

#[ derive( Clone ) ]
pub struct EngineModel {
	pub(super) provider: Arc< dyn ModelProvider >,
	pub(super) context: Option< Arc< dyn ContextProvider > >,
	pub(super) compression: Option< Compression >,
	pub(super) options: EngineOptions,
	info: serde_json::Value,
}

impl EngineModel {
	pub fn new( provider: Arc< dyn ModelProvider >, options: EngineOptions ) -> Self { Self { provider, options, context: None, compression: None, info: serde_json::Value::Null } }
	pub fn with_context( mut self, context: Arc< dyn ContextProvider > ) -> Self { self.context = Some( context ); self }
	pub fn with_info( mut self, info: serde_json::Value ) -> Self { self.info = info; self }
	pub fn with_compression( mut self, compressor: Arc< dyn ContextCompressor >, store: Arc< dyn CompressionStore >, options: CompressionOptions ) -> Result< Self, AgentError > {
		if let Err( error ) = options.validate() { return Err( error ); } self.compression = Some( Compression { compressor, store, options } ); Ok( self )
	}
	pub(super) fn validate_input( &self, input: &str, attachments: &[ crate::InputAttachment ] ) -> Result< (), AgentError > {
		if input.trim().is_empty() && attachments.is_empty() { return Err( AgentError::InvalidInput( "提问和附件不能同时为空".into() ) ); }
		if input.len() > 1024 * 1024 { return Err( AgentError::LimitExceeded( "输入最多1MiB".into() ) ); }
		if let Err( error ) = crate::InputAttachment::check_size( attachments ) { return Err( error ); }
		let mut has_text = false;
		for file in attachments {
			if let crate::InputAttachment::Text { text, name, .. } = file {
				if text.trim().is_empty() { return Err( AgentError::InvalidInput( format!( "未能从「{name}」提取文字" ) ) ); }
				has_text = true;
			}
		}
		if !has_text { return self.provider.validate_input( attachments ); }
		// 纯文本模型也可以读文档。只把需要模型原生支持的部分交给适配器校验。
		let media: Vec< _ > = attachments.iter().filter( |item| !matches!( item, crate::InputAttachment::Text { .. } ) ).cloned().collect();
		self.provider.validate_input( &media )
	}
}

// 只修改当前请求的副本。附件属于用户提供的参考资料，永远不提升为系统提示或工具调用。
pub(super) fn expand_text_files( messages: &mut [ Message ] ) {
	for message in messages {
		let Message::UserRich { content, attachments } = message else { continue; };
		attachments.retain( |attachment| {
			let crate::InputAttachment::Text { name, text, .. } = attachment else { return true; };
			if !content.is_empty() { content.push_str( "\n\n" ); }
			content.push_str( "[附件资料] " );
			content.push_str( &serde_json::json!( { "name": name, "text": text } ).to_string() );
			false
		} );
		if attachments.is_empty() { *message = Message::User { content: std::mem::take( content ) }; }
	}
}

struct Models { current: Arc< EngineModel >, retired: Vec< Arc< EngineModel > >, closed: bool }
pub(super) struct ModelRegistry { models: RwLock< Models >, cleanup: tokio::sync::Mutex< () > }
fn poisoned() -> AgentError { AgentError::Storage( "模型配置锁损坏".into() ) }

impl ModelRegistry {
	pub(super) fn new( model: EngineModel ) -> Self { Self { models: RwLock::new( Models { current: Arc::new( model ), retired: Vec::new(), closed: false } ), cleanup: tokio::sync::Mutex::new( () ) } }
	pub(super) fn initial_mut( &mut self ) -> &mut EngineModel { let models = match self.models.get_mut() { Ok( value ) => value, Err( error ) => error.into_inner() }; Arc::make_mut( &mut models.current ) }
	pub(super) fn snapshot( &self ) -> Result< Arc< EngineModel >, AgentError > { match self.models.read() { Ok( models ) if !models.closed => Ok( models.current.clone() ), Ok( _ ) => Err( AgentError::Busy( "模型服务已关闭".into() ) ), Err( _ ) => Err( poisoned() ) } }
	pub(super) fn replace( &self, model: EngineModel, commit: impl FnOnce() -> Result< (), AgentError > ) -> Result< (), AgentError > {
		let mut models = match self.models.write() { Ok( value ) => value, Err( _ ) => return Err( poisoned() ) };
		if models.closed { return Err( AgentError::Busy( "模型服务已关闭".into() ) ); }
		if models.retired.len() >= 64 { return Err( AgentError::Busy( "旧模型连接仍在使用或未清理，请等待活动回合结束".into() ) ); }
		if let Err( error ) = commit() { return Err( error ); }
		let previous = std::mem::replace( &mut models.current, Arc::new( model ) ); models.retired.push( previous ); Ok( () )
	}
	pub(super) async fn reap( &self ) -> Result< (), AgentError > {
		let _cleanup = self.cleanup.lock().await;
		let ready = {
			let models = match self.models.read() { Ok( value ) => value, Err( _ ) => return Err( poisoned() ) };
			models.retired.iter().filter( |model| Arc::strong_count( model ) == 1 ).cloned().collect::< Vec< _ > >()
		};
		let mut errors = Vec::new();
		for model in ready {
			match model.provider.shutdown().await {
				Ok( () ) => { let mut models = match self.models.write() { Ok( value ) => value, Err( _ ) => return Err( poisoned() ) }; models.retired.retain( |entry| !Arc::ptr_eq( entry, &model ) ); },
				Err( error ) => errors.push( error.to_string() ),
			}
		}
		if errors.is_empty() { Ok( () ) } else { Err( AgentError::Provider( errors.join( "；" ) ) ) }
	}
	pub(super) async fn release( &self, session: Option< SessionId > ) -> Result< (), AgentError > {
		let _cleanup = self.cleanup.lock().await;
		let all = { let mut models = match self.models.write() { Ok( value ) => value, Err( _ ) => return Err( poisoned() ) }; if session.is_none() { models.closed = true; } let mut all = models.retired.clone(); all.push( models.current.clone() ); all };
		let mut errors = Vec::new();
		for model in all { let result = match session { Some( session ) => model.provider.release_session( session ).await, None => model.provider.shutdown().await }; if let Err( error ) = result { errors.push( error.to_string() ); } }
		if errors.is_empty() { Ok( () ) } else { Err( AgentError::Provider( errors.join( "；" ) ) ) }
	}
}

impl Engine {
	// 只更新后续回合的上下文，沿用原连接。提交失败时继续使用旧值。
	pub fn replace_context( &self, context: Arc< dyn ContextProvider >, commit: impl FnOnce() -> Result< (), AgentError > ) -> Result< (), AgentError > {
		let mut models = match self.models.models.write() { Ok( value ) => value, Err( _ ) => return Err( poisoned() ) };
		if models.closed { return Err( AgentError::Busy( "模型服务已关闭".into() ) ); }
		if let Err( error ) = commit() { return Err( error ); }
		Arc::make_mut( &mut models.current ).context = Some( context );
		Ok( () )
	}
	pub fn runtime_info( &self ) -> Result< serde_json::Value, AgentError > { match self.models.snapshot() { Ok( model ) => Ok( model.info.clone() ), Err( error ) => Err( error ) } }
	pub fn with_runtime_info( mut self, info: serde_json::Value ) -> Self { self.models.initial_mut().info = info; self }
	pub fn replace_model( &self, model: EngineModel, commit: impl FnOnce() -> Result< (), AgentError > ) -> Result< (), AgentError > { self.models.replace( model, commit ) }
	pub async fn reap_models( &self ) -> Result< (), AgentError > { self.models.reap().await }
}
