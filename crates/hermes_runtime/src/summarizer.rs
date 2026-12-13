//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/summarizer.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:49:00 Sun

use std::sync::Arc;
use async_trait::async_trait;
use hermes_core::{ AgentError, ContextCompressor, Message, ModelProvider, SessionId, SessionLifecycle, UsageCapture };
use hermes_store::SqliteStore;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const SUMMARY_PROMPT: &str = include_str!( concat!( env!( "OUT_DIR" ), "/context-summary.txt" ) );

pub struct ModelContextCompressor {
	provider: Arc< dyn ModelProvider >,
	store: Option< Arc< SqliteStore > >,
	lifecycle: Option< Arc< dyn SessionLifecycle > >,
}

impl ModelContextCompressor {
	pub fn new( provider: Arc< dyn ModelProvider > ) -> Self { Self { provider, store: None, lifecycle: None } }
	pub fn with_audit( mut self, store: Arc< SqliteStore >, lifecycle: Arc< dyn SessionLifecycle > ) -> Self { self.store = Some( store ); self.lifecycle = Some( lifecycle ); self }
}

#[ async_trait ]
impl ContextCompressor for ModelContextCompressor {
	async fn summarize( &self, previous_summary: Option< &str >, messages: &[ Message ], max_summary_chars: usize, cancel: &CancellationToken ) -> Result< String, AgentError > {
		self.summarize_request( None, previous_summary, messages, max_summary_chars, cancel ).await
	}
	async fn summarize_for_session( &self, session: SessionId, previous_summary: Option< &str >, messages: &[ Message ], max_summary_chars: usize, cancel: &CancellationToken ) -> Result< String, AgentError > {
		if let Some( lifecycle ) = &self.lifecycle && let Err( error ) = lifecycle.before_compression( session, messages ).await { return Err( error ); }
		self.summarize_request( Some( session ), previous_summary, messages, max_summary_chars, cancel ).await
	}
}

impl ModelContextCompressor {
	async fn summarize_request( &self, session: Option< SessionId >, previous_summary: Option< &str >, messages: &[ Message ], max_summary_chars: usize, cancel: &CancellationToken ) -> Result< String, AgentError > {
		let history = match serde_json::to_string( &hermes_core::summary_projection( messages ) ) { Ok( history ) => history, Err( error ) => return Err( AgentError::InvalidInput( format!( "摘要来源序列化失败：{error}" ) ) ) };
		let previous = match previous_summary { Some( text ) => text, None => "无已有摘要" };
		let request = vec![ Message::System { content: SUMMARY_PROMPT.trim().into() }, Message::User { content: format!( "输出最多 {max_summary_chars} 个 Unicode 字符的完整摘要。\n<已有摘要>\n{previous}\n</已有摘要>\n<新增历史_JSON>\n{history}\n</新增历史_JSON>" ) } ];
		let ( events, mut incoming ) = mpsc::channel( 16 );
		let usage = UsageCapture::default();
		let completion = async {
			match session { Some( session ) => self.provider.complete_for_session( session, None, &request, &[], &events, cancel, &usage ).await, None => self.provider.complete_tracked( &request, &[], &events, cancel, &usage ).await }
		};
		tokio::pin!( completion );
		let response = loop {
			tokio::select! {
				biased;
				_ = cancel.cancelled() => break Err( AgentError::Cancelled ),
				response = &mut completion => break response,
				_ = incoming.recv() => {},
			}
		};
		let captured = match usage.snapshot() { Ok( captured ) => captured, Err( error ) => return Err( error ) };
		if let ( Some( session ), Some( store ), Some( usage ) ) = ( session, &self.store, captured ) && let Err( error ) = store.record_auxiliary_usage( session, "compression", &usage ).await { return Err( error ); }
		let response = match response { Ok( response ) => response, Err( error ) => return Err( error ) };
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		if !response.tool_calls.is_empty() { return Err( AgentError::Provider( "压缩模型返回了工具调用，摘要未保存".into() ) ); }
		if response.content.trim().is_empty() || response.content.chars().count() > max_summary_chars { return Err( AgentError::Provider( "压缩模型返回空摘要或超出字符限制，摘要未保存".into() ) ); }
		Ok( response.content )
	}
}
