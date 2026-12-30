//! ::  Project Path  ->  HermesAgent :: crates/hermes_core/src/lib.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:50:00 Sun

#![ forbid( unsafe_code ) ]

mod engine;
mod compression;
mod injection;
mod lifecycle;
mod tool_media;
pub use tool_media::{ ToolMedia, ToolPart };

use async_trait::async_trait;
use serde::{ Deserialize, Serialize };
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub use engine::{ Engine, EngineModel, EngineOptions };
pub use compression::{ CompressionCheckpoint, CompressionOptions, CompressionStore, ContextCompressor, compression_digest, estimate_request, summary_projection, validate_compression_checkpoint };
pub use injection::{ ContextBlock, ContextRow, render_blocks };
pub use lifecycle::{ SessionEndReason, SessionLifecycle };

#[ derive( Debug, thiserror::Error ) ]
pub enum AgentError {
	#[ error( "输入无效：{0}" ) ]
	InvalidInput( String ),
	#[ error( "未找到：{0}" ) ]
	NotFound( String ),
	#[ error( "正在使用：{0}" ) ]
	Busy( String ),
	#[ error( "存储错误：{0}" ) ]
	Storage( String ),
	#[ error( "模型服务错误：{0}" ) ]
	Provider( String ),
	#[ error( "模型拒绝了超出上下文窗口的请求；没有执行本次请求中的工具" ) ]
	ContextWindowExceeded,
	#[ error( "工具错误：{0}" ) ]
	Tool( String ),
	#[ error( "操作已取消" ) ]
	Cancelled,
	#[ error( "达到限制：{0}" ) ]
	LimitExceeded( String ),
	#[ error( "输入输出错误：{0}" ) ]
	Io( String ),
}

#[ derive( Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize ) ]
#[ serde( transparent ) ]
pub struct SessionId( pub Uuid );

impl SessionId {
	pub fn new() -> Self { Self( Uuid::new_v4() ) }
}

impl Default for SessionId {
	fn default() -> Self { Self::new() }
}

impl std::fmt::Display for SessionId {
	fn fmt( &self, f: &mut std::fmt::Formatter< '_ > ) -> std::fmt::Result { write!( f, "{}", self.0 ) }
}

impl std::str::FromStr for SessionId {
	type Err = AgentError;
	fn from_str( value: &str ) -> Result< Self, Self::Err > {
		match Uuid::parse_str( value ) {
			Ok( id ) => Ok( Self( id ) ),
			Err( error ) => Err( AgentError::InvalidInput( format!( "会话 ID：{error}" ) ) ),
		}
	}
}

#[ derive( Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize ) ]
#[ serde( transparent ) ]
pub struct TurnId( pub Uuid );

impl TurnId {
	pub fn new() -> Self { Self( Uuid::new_v4() ) }
}

impl Default for TurnId {
	fn default() -> Self { Self::new() }
}

impl std::fmt::Display for TurnId {
	fn fmt( &self, f: &mut std::fmt::Formatter< '_ > ) -> std::fmt::Result { write!( f, "{}", self.0 ) }
}

#[ derive( Debug, Clone, Serialize, Deserialize, PartialEq ) ]
pub struct ToolCall {
	pub id: String,
	pub name: String,
	pub arguments: Value,
}

#[ derive( Debug, Clone, Serialize, Deserialize, PartialEq ) ]
#[ serde( tag = "type", rename_all = "snake_case" ) ]
pub enum InputAttachment {
	// ND-Astralan · data 保存原文件，text 是读取工具生成的正文。只在构造模型请求时展开正文。
	Text { name: String, data: String, #[ serde( default ) ] text: String },
	Image { mime_type: String, data: String },
	Audio { format: String, data: String },
	Video { mime_type: String, name: String, data: String },
	Document { mime_type: String, name: String, data: String },
}

impl InputAttachment {
	pub fn data( &self ) -> &str {
		match self {
			Self::Text { data, .. } | Self::Image { data, .. } | Self::Audio { data, .. } |
			Self::Video { data, .. } | Self::Document { data, .. } => data,
		}
	}

	// 上传、排队和写入历史共用同一个上限。原文件和解压后的文字分别计量。
	pub fn check_size( attachments: &[ Self ] ) -> Result< (), AgentError > {
		let mut encoded = 0usize;
		let mut extracted = 0usize;
		for file in attachments {
			encoded = encoded.saturating_add( file.data().len() );
			if let Self::Text { text, .. } = file { extracted = extracted.saturating_add( text.len() ); }
		}
		if attachments.len() > 8 || encoded > 3 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "最多 8 个附件，编码后合计不超过 3 MiB（原文件约 2.25 MiB）".into() ) ); }
		if extracted > 2 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "附件提取文字合计超过 2 MiB，请分次发送".into() ) ); }
		Ok( () )
	}
}

#[ derive( Debug, Clone, Serialize, Deserialize, PartialEq ) ]
#[ serde( tag = "type", rename_all = "snake_case" ) ]
pub enum ReasoningBlock {
	Plain { text: String },
	Anthropic { issuer: String, model: String, text: String, signature: String },
	AnthropicRedacted { issuer: String, model: String, data: String },
	Responses { issuer: String, model: String, id: Option< String >, encrypted_content: Option< String >, summary: Vec< String > },
	Native { issuer: String, model: String, protocol: String, blocks: Vec< Value > },
}

#[ derive( Debug, Clone, Serialize, Deserialize, PartialEq ) ]
#[ serde( tag = "role", rename_all = "snake_case" ) ]
pub enum Message {
	System { content: String },
	User { content: String },
	UserRich { content: String, attachments: Vec< InputAttachment > },
	Assistant { content: String, tool_calls: Vec< ToolCall > },
	AssistantRich { content: String, tool_calls: Vec< ToolCall >, reasoning: Vec< ReasoningBlock > },
	Tool { tool_call_id: String, name: String, content: String, is_error: bool },
}

impl Message {
	pub fn text( &self ) -> &str {
		match self { Self::System { content } | Self::User { content } | Self::UserRich { content, .. } | Self::Assistant { content, .. } | Self::AssistantRich { content, .. } | Self::Tool { content, .. } => content }
	}

	pub fn is_user( &self ) -> bool { matches!( self, Self::User { .. } | Self::UserRich { .. } ) }
	pub fn tool_calls( &self ) -> &[ ToolCall ] {
		match self { Self::Assistant { tool_calls, .. } | Self::AssistantRich { tool_calls, .. } => tool_calls, _ => &[] }
	}
}

#[ derive( Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq ) ]
pub struct ModelUsage {
	pub input_tokens: Option< u64 >,
	pub output_tokens: Option< u64 >,
	pub cached_input_tokens: Option< u64 >,
	pub cache_creation_input_tokens: Option< u64 >,
	pub reasoning_tokens: Option< u64 >,
	#[ serde( default ) ]
	pub cost: Option< ModelCost >,
}

#[ derive( Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum CostStatus { Known, Partial, Unknown }

#[ derive( Debug, Clone, Serialize, Deserialize, PartialEq, Eq ) ]
pub struct ModelCost {
	pub amount_usd: Option< String >,
	pub status: CostStatus,
	pub source: String,
	pub pricing_version: Option< String >,
	pub notes: Vec< String >,
}

#[ derive( Clone, Default ) ]
pub struct UsageCapture( std::sync::Arc< std::sync::Mutex< Option< ModelUsage > > > );

impl UsageCapture {
	pub fn record( &self, usage: &ModelUsage ) -> Result< (), AgentError > {
		match self.0.lock() { Ok( mut current ) => { *current = Some( usage.clone() ); Ok( () ) }, Err( _ ) => Err( AgentError::Storage( "请求用量记录锁损坏".into() ) ) }
	}
	pub fn snapshot( &self ) -> Result< Option< ModelUsage >, AgentError > {
		match self.0.lock() { Ok( current ) => Ok( current.clone() ), Err( _ ) => Err( AgentError::Storage( "请求用量记录锁损坏".into() ) ) }
	}
}

#[ derive( Debug, Clone, Serialize, Deserialize ) ]
pub struct ToolSpec {
	pub name: String,
	pub description: String,
	pub parameters: Value,
}

#[ derive( Debug, Clone, Serialize, Deserialize ) ]
pub struct ToolOutput {
	pub content: String,
	pub is_error: bool,
}

#[ derive( Debug, Clone, Serialize, Deserialize ) ]
pub struct ModelResponse {
	pub content: String,
	pub tool_calls: Vec< ToolCall >,
	#[ serde( default ) ]
	pub usage: Option< ModelUsage >,
	#[ serde( default ) ]
	pub reasoning: Vec< ReasoningBlock >,
}

#[ derive( Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum TurnStatus { Running, Completed, Cancelled, Failed, Interrupted }

#[ derive( Debug, Clone, Serialize, Deserialize ) ]
pub struct Session {
	pub id: SessionId,
	pub title: String,
	pub workspace: String,
	pub created_at: i64,
	pub updated_at: i64,
}

#[ derive( Debug, Clone, Serialize, Deserialize ) ]
#[ serde( tag = "type", rename_all = "snake_case" ) ]
pub enum AgentEvent {
	Started { session_id: SessionId, turn_id: TurnId },
	TextDelta { text: String },
	Usage { usage: ModelUsage },
	InputApplied { message: Message },
	ToolStarted { call: ToolCall },
	ToolFinished { call_id: String, name: String, output: ToolOutput },
	Completed { session_id: SessionId, turn_id: TurnId, text: String },
	Cancelled { session_id: SessionId, turn_id: TurnId },
	Failed { session_id: SessionId, turn_id: TurnId, message: String },
}

#[ derive( Debug, Clone, Serialize, Deserialize ) ]
pub struct TurnOutcome {
	pub session_id: SessionId,
	pub turn_id: TurnId,
	pub text: String,
}

#[ async_trait ]
pub trait ModelProvider: Send + Sync {
	async fn release_session( &self, _session: SessionId ) -> Result< (), AgentError > { Ok( () ) }
	async fn shutdown( &self ) -> Result< (), AgentError > { Ok( () ) }
	fn validate_input( &self, _attachments: &[ InputAttachment ] ) -> Result< (), AgentError > { Ok( () ) }
	async fn complete( &self, messages: &[ Message ], tools: &[ ToolSpec ], events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken ) -> Result< ModelResponse, AgentError >;
	async fn complete_tracked( &self, messages: &[ Message ], tools: &[ ToolSpec ], events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken, usage: &UsageCapture ) -> Result< ModelResponse, AgentError > {
		let response = match self.complete( messages, tools, events, cancel ).await { Ok( response ) => response, Err( error ) => return Err( error ) };
		if let Some( value ) = &response.usage && let Err( error ) = usage.record( value ) { return Err( error ); }
		Ok( response )
	}
	#[ allow( clippy::too_many_arguments ) ]
	async fn complete_for_session( &self, _session: SessionId, _turn: Option< TurnId >, messages: &[ Message ], tools: &[ ToolSpec ], events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken, usage: &UsageCapture ) -> Result< ModelResponse, AgentError > { self.complete_tracked( messages, tools, events, cancel, usage ).await }
}

#[ async_trait ]
pub trait ToolExecutor: Send + Sync {
	fn specifications( &self ) -> Vec< ToolSpec >;
	// 可选的会话过滤。已有执行器继续使用原工具清单。
	fn specifications_for( &self, _session: SessionId ) -> Vec< ToolSpec > { self.specifications() }
	async fn execute( &self, session: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError >;
	async fn shutdown( &self ) -> Result< (), AgentError > { Ok( () ) }
	async fn release_session( &self, _session: SessionId ) -> Result< (), AgentError > { Ok( () ) }
	async fn notifications( &self, _session: SessionId ) -> Result< Vec< Value >, AgentError > { Ok( Vec::new() ) }
}

#[ async_trait ]
pub trait SessionStore: Send + Sync {
	async fn queued_input( &self, _session: SessionId, _id: &str ) -> Result< Message, AgentError > { Err( AgentError::NotFound( "此存储不支持输入队列".into() ) ) }
	async fn begin_queued_turn( &self, _session: SessionId, _turn: TurnId, _id: &str, _expected: &Message ) -> Result< Vec< Message >, AgentError > { Err( AgentError::NotFound( "此存储不支持输入队列".into() ) ) }
	async fn take_steering( &self, _session: SessionId, _turn: TurnId ) -> Result< Vec< Message >, AgentError > { Ok( Vec::new() ) }
	async fn create_session( &self, workspace: &str, title: &str ) -> Result< Session, AgentError >;
	async fn list_sessions( &self ) -> Result< Vec< Session >, AgentError >;
	async fn load_messages( &self, session: SessionId ) -> Result< Vec< Message >, AgentError >;
	async fn begin_turn( &self, session: SessionId, turn: TurnId, input: &str ) -> Result< Vec< Message >, AgentError >;
	async fn begin_rich_turn( &self, session: SessionId, turn: TurnId, input: &str, attachments: &[ InputAttachment ] ) -> Result< Vec< Message >, AgentError > {
		if !attachments.is_empty() { return Err( AgentError::InvalidInput( "当前会话存储不支持附件".into() ) ); }
		self.begin_turn( session, turn, input ).await
	}
	// 旧存储继续使用原来的写入入口。支持草稿的存储必须在同一事务里核对版本并接收消息。
	async fn begin_input( &self, session: SessionId, turn: TurnId, input: &str, attachments: &[ InputAttachment ], draft: Option< Uuid > ) -> Result< Vec< Message >, AgentError > {
		if draft.is_some() { return Err( AgentError::InvalidInput( "当前会话存储不支持草稿".into() ) ); }
		self.begin_rich_turn( session, turn, input, attachments ).await
	}
	async fn record_usage( &self, _session: SessionId, _turn: TurnId, _usage: &ModelUsage ) -> Result< (), AgentError > { Ok( () ) }
	async fn append_messages( &self, session: SessionId, turn: TurnId, messages: &[ Message ] ) -> Result< (), AgentError >;
	async fn finish_turn( &self, session: SessionId, turn: TurnId, status: TurnStatus ) -> Result< (), AgentError >;
	async fn recover_interrupted( &self ) -> Result< usize, AgentError >;
}

#[ async_trait ]
pub trait ContextProvider: Send + Sync {
	async fn context( &self, session: SessionId, messages: &[ Message ] ) -> Result< Vec< ContextBlock >, AgentError >;
	async fn prepare_context( &self, session: SessionId, messages: &[ Message ] ) -> Result< PreparedContext, AgentError > {
		match self.context( session, messages ).await {
			Ok( blocks ) => Ok( PreparedContext { blocks, observer: None } ),
			Err( error ) => Err( error ),
		}
	}
}

// ND-Astralan：观察器只随本次组装结果传递，预览、并行会话、压缩重试互不共享。
pub struct PreparedContext {
	pub blocks: Vec< ContextBlock >,
	pub observer: Option< Box< dyn RequestObserver > >,
}

#[ derive( Clone, Copy, Serialize ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum AdapterOutcome { Returned, ContextExceeded, Failed, Cancelled }

#[ async_trait ]
pub trait RequestObserver: Send + Sync {
	async fn observe( &self, turn: TurnId, request: &[ Message ], estimated_tokens: Option< usize >, retry: bool, outcome: AdapterOutcome ) -> Result< (), AgentError >;
}
