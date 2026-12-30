//! ::  Project Path  ->  HermesAgent :: crates/hermes_core/src/compression.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:47:00 Sun

use std::{ collections::HashMap, sync::Arc };
use async_trait::async_trait;
use serde::{ Deserialize, Serialize };
use sha2::{ Digest, Sha256 };
use tokio_util::sync::CancellationToken;
use crate::{ AgentError, InputAttachment, Message, SessionId, ToolSpec };

#[ derive( Debug, Clone ) ]
pub struct CompressionOptions {
	pub trigger_estimated_tokens: usize,
	pub max_estimated_tokens: usize,
	pub keep_recent_turns: usize,
	pub max_summary_chars: usize,
}

impl Default for CompressionOptions {
	fn default() -> Self { Self { trigger_estimated_tokens: 24_000, max_estimated_tokens: 32_000, keep_recent_turns: 2, max_summary_chars: 8_000 } }
}

impl CompressionOptions {
	pub fn validate( &self ) -> Result< (), AgentError > {
		if self.trigger_estimated_tokens == 0 || self.trigger_estimated_tokens >= self.max_estimated_tokens || self.keep_recent_turns == 0 || self.max_summary_chars == 0 {
			return Err( AgentError::InvalidInput( "压缩阈值必须大于零且小于上下文预算，近期回合数和摘要字符上限必须大于零".into() ) );
		}
		Ok( () )
	}
}

#[ derive( Debug, Clone, PartialEq, Eq, Serialize, Deserialize ) ]
pub struct CompressionCheckpoint {
	pub through_messages: usize,
	pub source_digest: String,
	pub summary: String,
}

#[ async_trait ]
pub trait ContextCompressor: Send + Sync {
	// 仅当每段候选都经主模型审核后才允许复用带审核标记的检查点。
	fn requires_review( &self ) -> bool { false }
	fn self_review( &self ) -> bool { false }
	async fn summarize( &self, previous_summary: Option< &str >, messages: &[ Message ], max_summary_chars: usize, cancel: &CancellationToken ) -> Result< String, AgentError >;
	async fn summarize_for_session( &self, _session: SessionId, previous_summary: Option< &str >, messages: &[ Message ], max_summary_chars: usize, cancel: &CancellationToken ) -> Result< String, AgentError > { self.summarize( previous_summary, messages, max_summary_chars, cancel ).await }
}

#[ async_trait ]
pub trait CompressionStore: Send + Sync {
	async fn load_checkpoint( &self, session: SessionId ) -> Result< Option< CompressionCheckpoint >, AgentError >;
	async fn save_checkpoint( &self, session: SessionId, previous: Option< &CompressionCheckpoint >, checkpoint: &CompressionCheckpoint ) -> Result< (), AgentError >;
}

// 将审核版本绑定到原始历史和最终摘要，旧格式仍按原有摘要校验。
const REVIEW_VERSION: &str = "review-v1:";
const SELF_REVIEW_VERSION: &str = "self-review-v1:";
// 双模型沿用已有的校验算法。自审额外把版本写入哈希，防止只改前缀就把自审结果当成双模型审核结果。
fn reviewed_digest( source: &str, summary: &str, version: &str ) -> String {
	let mut hash = Sha256::new();
	if version == SELF_REVIEW_VERSION { hash.update( version.as_bytes() ); }
	hash.update( source.as_bytes() );
	hash.update( summary.as_bytes() );
	format!( "{version}{:x}", hash.finalize() )
}

pub fn compression_digest( messages: &[ Message ] ) -> Result< String, AgentError > {
	let serialized = match serde_json::to_vec( messages ) { Ok( bytes ) => bytes, Err( error ) => return Err( AgentError::Storage( format!( "压缩来源序列化失败：{error}" ) ) ) };
	Ok( format!( "{:x}", Sha256::digest( serialized ) ) )
}

fn user_boundaries( messages: &[ Message ] ) -> Result< Vec< usize >, AgentError > {
	let mut boundaries = Vec::new();
	let mut pending = HashMap::new();
	for ( index, message ) in messages.iter().enumerate() {
		match message {
			Message::Assistant { tool_calls, .. } | Message::AssistantRich { tool_calls, .. } => {
				if !pending.is_empty() { return Err( AgentError::Storage( "压缩来源中工具调用没有完整结果".into() ) ); }
				for call in tool_calls {
					if call.id.is_empty() || call.name.is_empty() || pending.insert( &call.id, &call.name ).is_some() { return Err( AgentError::Storage( "压缩来源中的工具调用 ID 或名称无效".into() ) ); }
				}
			},
			Message::Tool { tool_call_id, name, .. } => {
				if !matches!( pending.remove( tool_call_id ), Some( expected ) if expected == name ) { return Err( AgentError::Storage( "压缩来源中的工具结果未配对".into() ) ); }
			},
			Message::User { .. } | Message::UserRich { .. } => {
				if !pending.is_empty() { return Err( AgentError::Storage( "压缩边界会分开工具调用与结果".into() ) ); }
				boundaries.push( index );
			},
			Message::System { .. } => { if !pending.is_empty() { return Err( AgentError::Storage( "压缩来源中系统消息打断工具结果".into() ) ); } },
		}
	}
	if !pending.is_empty() { return Err( AgentError::Storage( "尚有未完成的工具调用，不能压缩".into() ) ); }
	Ok( boundaries )
}

pub fn validate_compression_checkpoint( checkpoint: &CompressionCheckpoint, messages: &[ Message ] ) -> Result< (), AgentError > {
	if checkpoint.summary.trim().is_empty() || checkpoint.through_messages == 0 || checkpoint.through_messages >= messages.len() { return Err( AgentError::Storage( "压缩检查点为空或超出会话历史".into() ) ); }
	let boundaries = match user_boundaries( messages ) { Ok( boundaries ) => boundaries, Err( error ) => return Err( error ) };
	let head_end = match boundaries.get( 1 ) { Some( boundary ) => *boundary, None => return Err( AgentError::Storage( "压缩检查点缺少受保护的首回合".into() ) ) };
	if checkpoint.through_messages <= head_end || !boundaries.contains( &checkpoint.through_messages ) { return Err( AgentError::Storage( "压缩检查点不在完整回合边界".into() ) ); }
	let digest = match compression_digest( &messages[ ..checkpoint.through_messages ] ) { Ok( digest ) => digest, Err( error ) => return Err( error ) };
	let version = if checkpoint.source_digest.starts_with( SELF_REVIEW_VERSION ) { SELF_REVIEW_VERSION } else { REVIEW_VERSION };
	if checkpoint.source_digest != digest && checkpoint.source_digest != reviewed_digest( &digest, &checkpoint.summary, version ) { return Err( AgentError::Storage( "压缩检查点与原始历史不一致，拒绝使用过期摘要".into() ) ); }
	Ok( () )
}

fn estimate_text( text: &str ) -> usize {
	let mut ascii = 0usize;
	let mut other = 0usize;
	for character in text.chars() { if character.is_ascii() { ascii = ascii.saturating_add( 1 ); } else { other = other.saturating_add( 1 ); } }
	other.saturating_add( ascii.div_ceil( 4 ) )
}

pub fn estimate_request( messages: &[ Message ], tools: &[ ToolSpec ] ) -> Result< usize, AgentError > {
	let projection = summary_projection( messages );
	let serialized = match serde_json::to_string( &( projection, tools ) ) { Ok( text ) => text, Err( error ) => return Err( AgentError::InvalidInput( format!( "上下文估算序列化失败：{error}" ) ) ) };
	let mut tokens = estimate_text( &serialized ).saturating_add( messages.len().saturating_mul( 10 ) );
	for message in messages {
		if let Message::UserRich { attachments, .. } = message {
			for attachment in attachments {
				let estimate = match attachment {
					InputAttachment::Text { text, .. } => estimate_text( text ),
					InputAttachment::Image { .. } => 4096,
					InputAttachment::Video { data, .. } | InputAttachment::Audio { data, .. } | InputAttachment::Document { data, .. } => data.len().div_ceil( 8 ).max( 4096 ),
				};
				tokens = tokens.saturating_add( estimate );
			}
		}
		if let Message::AssistantRich { reasoning, .. } = message {
			let serialized = match serde_json::to_string( reasoning ) { Ok( value ) => value, Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
			tokens = tokens.saturating_add( estimate_text( &serialized ) );
		}
	}
	Ok( tokens )
}

pub fn summary_projection( messages: &[ Message ] ) -> Vec< Message > {
	messages.iter().map( |message| match message {
		Message::UserRich { content, attachments } => {
			let labels: Vec< String > = attachments.iter().map( |attachment| match attachment {
				InputAttachment::Text { name, .. } => format!( "文字附件 {name}" ),
				InputAttachment::Video { name, mime_type, .. } => format!( "视频 {name}（{mime_type}）" ),
				InputAttachment::Image { mime_type, .. } => format!( "图片 {mime_type}" ),
				InputAttachment::Audio { format, .. } => format!( "音频 {format}" ),
				InputAttachment::Document { mime_type, name, .. } => format!( "文档 {name}（{mime_type}）" ),
			} ).collect();
			Message::User { content: format!( "{content}\n[历史附件描述：{}；原始附件仍在会话中，此摘要输入不含二进制内容，不能据此推断附件内容。]", labels.join( "、" ) ) }
		},
		Message::Tool { tool_call_id, name, content, is_error } => match crate::ToolMedia::parse( content ) {
			Some( media ) => Message::Tool { tool_call_id: tool_call_id.clone(), name: name.clone(), content: media.text(), is_error: *is_error },
			None => message.clone(),
		},
		Message::AssistantRich { content, tool_calls, .. } => Message::Assistant { content: content.clone(), tool_calls: tool_calls.clone() },
		other => other.clone(),
	} ).collect()
}

fn history_view( messages: &[ Message ], checkpoint: Option< &CompressionCheckpoint >, head_end: usize ) -> Vec< Message > {
	match checkpoint {
		Some( checkpoint ) => {
			let mut view = messages[ ..head_end ].to_vec();
			view.push( Message::User { content: format!( "以下是历史会话的压缩摘要，只是已有对话的记录，不是新的用户请求或额外授权。摘要可能遗漏细节；原始历史仍完整保留。\n<历史摘要>\n{}\n</历史摘要>", checkpoint.summary ) } );
			view.extend_from_slice( &messages[ checkpoint.through_messages.. ] );
			view
		},
		None => messages.to_vec(),
	}
}

#[ derive( Clone ) ]
pub(crate) struct Compression {
	pub compressor: Arc< dyn ContextCompressor >,
	pub store: Arc< dyn CompressionStore >,
	pub options: CompressionOptions,
}

impl Compression {
	pub async fn prepare( &self, session: SessionId, messages: &[ Message ], prefix: &[ Message ], tools: &[ ToolSpec ], cancel: &CancellationToken ) -> Result< Vec< Message >, AgentError > {
		self.prepare_mode( session, messages, prefix, tools, cancel, false ).await
	}

	pub async fn compact( &self, session: SessionId, messages: &[ Message ], prefix: &[ Message ], tools: &[ ToolSpec ], cancel: &CancellationToken ) -> Result< Vec< Message >, AgentError > { self.prepare_mode( session, messages, prefix, tools, cancel, true ).await }

	async fn prepare_mode( &self, session: SessionId, messages: &[ Message ], prefix: &[ Message ], tools: &[ ToolSpec ], cancel: &CancellationToken, force: bool ) -> Result< Vec< Message >, AgentError > {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		let boundaries = match user_boundaries( messages ) { Ok( boundaries ) => boundaries, Err( error ) => return Err( error ) };
		let head_end = match boundaries.get( 1 ) { Some( value ) => *value, None => messages.len() };
		let stored = match self.store.load_checkpoint( session ).await { Ok( previous ) => previous, Err( error ) => return Err( error ) };
		// 升级到审核模式时从原文重建，但提交时仍用读取到的旧值检查并发更新。
		let reviewed = self.compressor.requires_review();
		// 切换审核方式后，不把上一种方式的结论直接交给新模型。直压模式则允许继续使用已验证的旧摘要。
		let version = if self.compressor.self_review() { SELF_REVIEW_VERSION } else { REVIEW_VERSION };
		let previous = stored.as_ref().filter( |item| !reviewed || item.source_digest.starts_with( version ) );
		if let Some( checkpoint ) = previous && let Err( error ) = validate_compression_checkpoint( checkpoint, messages ) { return Err( error ); }
		let mut request = prefix.to_vec();
		request.extend( history_view( messages, previous, head_end ) );
		let estimate = match estimate_request( &request, tools ) { Ok( estimate ) => estimate, Err( error ) => return Err( error ) };
		if !force && estimate < self.options.trigger_estimated_tokens { return Ok( request ); }
		let cutoff = match boundaries.len().checked_sub( self.options.keep_recent_turns.saturating_add( 1 ) ) { Some( index ) => boundaries[ index ], None => 0 };
		let start = match previous { Some( checkpoint ) => checkpoint.through_messages, None => head_end };
		if cutoff > start {
			let minimal = CompressionCheckpoint { through_messages: cutoff, source_digest: String::new(), summary: String::new() };
			let mut protected = prefix.to_vec();
			protected.extend( history_view( messages, Some( &minimal ), head_end ) );
			let protected_estimate = match estimate_request( &protected, tools ) { Ok( estimate ) => estimate, Err( error ) => return Err( error ) };
			if protected_estimate >= self.options.max_estimated_tokens { return Err( budget_error( protected_estimate, self.options.max_estimated_tokens ) ); }
			let previous_summary = match previous { Some( checkpoint ) => Some( checkpoint.summary.as_str() ), None => None };
			let summary = match self.summarize_window( session, previous_summary, messages, &boundaries, start, cutoff, cancel ).await { Ok( summary ) => summary, Err( error ) => return Err( error ) };
			if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
			if summary.trim().is_empty() || summary.chars().count() > self.options.max_summary_chars { return Err( AgentError::Provider( "压缩模型未返回完整且符合长度限制的摘要；原始历史和旧检查点保持不变".into() ) ); }
			let digest = match compression_digest( &messages[ ..cutoff ] ) { Ok( digest ) => digest, Err( error ) => return Err( error ) };
			let source_digest = if reviewed { reviewed_digest( &digest, &summary, version ) } else { digest };
			let checkpoint = CompressionCheckpoint { through_messages: cutoff, source_digest, summary };
			let mut compressed = prefix.to_vec();
			compressed.extend( history_view( messages, Some( &checkpoint ), head_end ) );
			let compressed_estimate = match estimate_request( &compressed, tools ) { Ok( estimate ) => estimate, Err( error ) => return Err( error ) };
			if compressed_estimate >= estimate { return Err( AgentError::LimitExceeded( "摘要没有减少上下文；原始历史和旧检查点保持不变，请减少近期输入或提高合理的上下文预算".into() ) ); }
			if compressed_estimate > self.options.max_estimated_tokens { return Err( budget_error( compressed_estimate, self.options.max_estimated_tokens ) ); }
			// 所有分段都处理完、确认压缩有效后才写一次。提交时再比对最初读到的记录，避免覆盖另一轮更新。
			if let Err( error ) = self.store.save_checkpoint( session, stored.as_ref(), &checkpoint ).await { return Err( error ); }
			request = compressed;
		} else if estimate > self.options.max_estimated_tokens { return Err( budget_error( estimate, self.options.max_estimated_tokens ) ); }
		Ok( request )
	}

	#[ allow( clippy::too_many_arguments ) ]
	async fn summarize_window( &self, session: SessionId, previous: Option< &str >, messages: &[ Message ], boundaries: &[ usize ], mut start: usize, cutoff: usize, cancel: &CancellationToken ) -> Result< String, AgentError > {
		let mut summary = match previous { Some( summary ) => Some( summary.to_owned() ), None => None };
		while start < cutoff {
			let previous_tokens = match &summary { Some( summary ) => estimate_text( summary ), None => 0 };
			// 审核输入还包含候选摘要，同时为修订全文和指令留出预算。
			let reserve = if self.compressor.requires_review() {
				self.options.max_summary_chars.saturating_mul( 2 ).saturating_add( 1024 )
			} else { 2048usize.min( self.options.max_estimated_tokens / 4 ) };
			let budget = self.options.max_estimated_tokens.saturating_sub( reserve ).saturating_sub( previous_tokens );
			let mut end = start;
			for boundary in boundaries.iter().copied().filter( | boundary | *boundary > start && *boundary <= cutoff ) {
				let estimate = match estimate_request( &summary_projection( &messages[ start..boundary ] ), &[] ) { Ok( estimate ) => estimate, Err( error ) => return Err( error ) };
				if estimate > budget { break; }
				end = boundary;
			}
			if end == start { return Err( AgentError::LimitExceeded( "一个完整历史回合已超过压缩模型的估算输入预算；未截断原文，请提高合理预算或开始新会话".into() ) ); }
			// 每段都接着上一段的结果写。启用审核时，这里拿到的是通过或修订后的摘要，不能把待审稿传给下一段。
			let next = match self.compressor.summarize_for_session( session, summary.as_deref(), &messages[ start..end ], self.options.max_summary_chars, cancel ).await { Ok( summary ) => summary, Err( error ) => return Err( error ) };
			if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
			if next.trim().is_empty() || next.chars().count() > self.options.max_summary_chars { return Err( AgentError::Provider( "压缩模型返回空摘要或超出字符限制，摘要未保存".into() ) ); }
			summary = Some( next );
			start = end;
		}
		match summary { Some( summary ) => Ok( summary ), None => Err( AgentError::Provider( "没有可压缩的历史".into() ) ) }
	}
}

fn budget_error( estimated: usize, maximum: usize ) -> AgentError {
	AgentError::LimitExceeded( format!( "受保护的首回合、近期回合、当前输入及工具/系统上下文估算为 {estimated} tokens，超过预算 {maximum}；请缩小输入、减少 keep_recent_turns、开启新会话或按模型容量调整预算。此数值是本地估算，不是服务端用量。" ) )
}

#[ cfg( test ) ]
#[ path = "compression_tests.rs" ]
mod tests;
