//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:00:00 Sun

mod options;
mod wire;
mod media;
mod chat;
mod anthropic;
mod responses;
mod gemini;
mod bedrock;
mod aws;
mod auth;
mod oauth;
pub(crate) mod routing;
mod pricing;
mod catalog;
#[ cfg( test ) ]
mod tests;
#[ cfg( test ) ]
mod test_key;

use std::time::{ Duration, SystemTime };
use async_trait::async_trait;
use futures_util::StreamExt;
use hermes_core::{ AgentError, AgentEvent, InputAttachment, Message, ModelProvider, ModelResponse, ToolSpec, UsageCapture };
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use crate::RuntimeConfig;
pub use options::{ CacheTtl, EffortFormat, ProviderOptions, ProviderProtocol };
pub use auth::AuthConfig;
pub use oauth::{ OAuthClient, OAuthFlow, TokenSet, DeviceAuthorization, DevicePoll, PkceAuthorization, read_token_file, write_token_file };
pub use routing::{ RoutingConfig, ProviderPreset, provider_preset, PROVIDERS };
pub use pricing::PricingRates;
pub use catalog::{ CatalogConfig, ModelCapabilities, ModelRecord };

const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_EVENT_BYTES: usize = 1024 * 1024;
const MAX_TOOL_ARGUMENT_BYTES: usize = 128 * 1024;

pub struct OpenAiProvider {
	client: reqwest::Client,
	endpoint: String,
	model: String,
	api_key: Option< String >,
	auth_problem: Option< String >,
	timeout: Duration,
	options: ProviderOptions,
	base_url: String,
	cache_dir: std::path::PathBuf,
	auth: auth::AuthRuntime,
	bedrock_anthropic: bool,
}

impl OpenAiProvider {
	pub fn new( config: &RuntimeConfig ) -> Result< Self, AgentError > {
		if let Err( error ) = config.provider.validate() { return Err( error ); }
		let mut builder = reqwest::Client::builder().connect_timeout( Duration::from_secs( 10 ) ).redirect( reqwest::redirect::Policy::none() );
		// 回环模型的流式请求不经过系统代理，避免把本地会话送出机器。
		if let Ok( url ) = reqwest::Url::parse( &config.base_url ) && matches!( url.host_str(), Some( "127.0.0.1" | "[::1]" | "localhost" ) ) { builder = builder.no_proxy(); }
		let client = match builder.build() { Ok( client ) => client, Err( error ) => return Err( AgentError::Provider( error.to_string() ) ) };
		let mut options = config.provider.clone(); let mut base = config.base_url.trim_end_matches( "/" ).to_owned();
		let ( api_key, auth_problem ) = match crate::credentials::resolve( config ) { Ok( value ) => ( value, None ), Err( error ) => ( None, Some( error.to_string() ) ) };
		if matches!( options.auth, AuthConfig::Stored { .. } ) { options.auth = AuthConfig::Legacy; }
		let bedrock_anthropic = options.protocol == ProviderProtocol::BedrockConverse && config.model.contains( "anthropic.claude" );
		if bedrock_anthropic { options.protocol = ProviderProtocol::Anthropic; }
		if options.protocol == ProviderProtocol::BedrockConverse && config.model.starts_with( "openai." ) {
			options.protocol = ProviderProtocol::Responses;
			if base.contains( "bedrock-runtime." ) { let region = match &options.auth { AuthConfig::Aws { region, .. } => region.as_str(), _ => "us-east-1" }; base = format!( "https://bedrock-mantle.{region}.api.aws/v1" ); }
		}
		let suffix = match options.protocol { ProviderProtocol::ChatCompletions => "/chat/completions".into(), ProviderProtocol::Anthropic if bedrock_anthropic => format!( "/model/{}/invoke-with-response-stream", routing::segment( &config.model ) ), ProviderProtocol::Anthropic => "/messages".into(), ProviderProtocol::Responses => "/responses".into(), ProviderProtocol::Gemini => format!( "/models/{}:streamGenerateContent?alt=sse", routing::segment( config.model.trim_start_matches( "models/" ).trim_start_matches( "google/" ) ) ), ProviderProtocol::BedrockConverse => format!( "/model/{}/converse-stream", routing::segment( &config.model ) ) };
		for other in [ "/chat/completions", "/messages", "/responses" ] { if base.ends_with( other ) && other != suffix { return Err( AgentError::InvalidInput( "模型地址的协议路径与 provider.protocol 冲突".into() ) ); } }
		let endpoint = if base.ends_with( &suffix ) { base.clone() } else { format!( "{base}{suffix}" ) };
		Ok( Self { client, endpoint, model: config.model.clone(), api_key, auth_problem, timeout: Duration::from_secs( config.request_timeout_seconds ), options, base_url: base, cache_dir: config.home.join( "provider-cache" ), auth: auth::AuthRuntime::default(), bedrock_anthropic } )
	}

	async fn request( &self, messages: &[ Message ], tools: &[ ToolSpec ], events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken, usage: &UsageCapture ) -> Result< ModelResponse, AgentError > {
		if let Err( error ) = wire::validate_history( messages ) { return Err( error ); }
		if self.options.capabilities.tools == Some( false ) && !tools.is_empty() { return Err( wire::error( "模型能力配置明确不支持工具调用" ) ); }
		if let Some( maximum ) = self.options.capabilities.max_output_tokens && self.options.max_output_tokens > maximum { return Err( wire::error( "max_output_tokens 超过模型能力配置上限" ) ); }
		let body = match self.options.protocol { ProviderProtocol::ChatCompletions => chat::request( self, messages, tools ), ProviderProtocol::Anthropic => anthropic::request( self, messages, tools ), ProviderProtocol::Responses => responses::request( self, messages, tools ), ProviderProtocol::Gemini => gemini::request( self, messages, tools ), ProviderProtocol::BedrockConverse => bedrock::request( self, messages, tools ) };
		let mut body = match body { Ok( body ) => body, Err( error ) => return Err( error ) };
		if let Some( object ) = body.as_object_mut() {
			for ( key, value ) in &self.options.routing.body { object.insert( key.clone(), value.clone() ); }
			if self.bedrock_anthropic { object.remove( "model" ); object.remove( "stream" ); object.insert( "anthropic_version".into(), Value::String( "bedrock-2023-05-31".into() ) ); }
			if matches!( self.options.protocol, ProviderProtocol::ChatCompletions | ProviderProtocol::Responses ) {
				if let Some( value ) = &self.options.routing.service_tier { object.insert( "service_tier".into(), Value::String( value.clone() ) ); }
				if let Some( value ) = &self.options.routing.cache_retention { object.insert( "prompt_cache_retention".into(), Value::String( value.clone() ) ); }
			}
			if self.options.name.as_deref() == Some( "openai-codex" ) { object.remove( "max_output_tokens" ); if !object.contains_key( "instructions" ) { object.insert( "instructions".into(), Value::String( String::new() ) ); } }
		}
		let encoded = match serde_json::to_vec( &body ) { Ok( encoded ) => encoded, Err( error ) => return Err( AgentError::Provider( error.to_string() ) ) };
		if encoded.len() > MAX_RESPONSE_BYTES { return Err( AgentError::LimitExceeded( "模型请求超过 16 MiB；请减少附件、输入或上下文预算".into() ) ); }
		let ( response, identity ) = match self.send( encoded, cancel ).await { Ok( response ) => response, Err( error ) => return Err( error ) };
		let pricing = self.options.pricing.clone().or_else( || self.cached_rates( &identity ) );
		let is_sse = match response.headers().get( reqwest::header::CONTENT_TYPE ) { Some( value ) => match value.to_str() { Ok( value ) => value.starts_with( "text/event-stream" ), Err( _ ) => false }, None => false };
		let is_aws = matches!( response.headers().get( reqwest::header::CONTENT_TYPE ).and_then( |value| value.to_str().ok() ), Some( value ) if value.starts_with( "application/vnd.amazon.eventstream" ) );
		let mut stream = response.bytes_stream();
		let mut total = 0usize;
		let mut bytes = Vec::new();
		let mut decoder = SseDecoder::default();
		let mut aws_decoder = aws::EventDecoder::default();
		let mut completion = Completion::new( self.options.protocol );
		while let Some( chunk ) = stream.next().await {
			let chunk = match chunk { Ok( chunk ) => chunk, Err( _ ) => return Err( AgentError::Provider( "响应流中断；已开始接收的响应不会自动重播".into() ) ) };
			total = total.saturating_add( chunk.len() );
			if total > MAX_RESPONSE_BYTES { return Err( AgentError::LimitExceeded( "模型响应超过 16 MiB".into() ) ); }
			if is_aws {
				let frames = match aws_decoder.push( &chunk ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				for ( kind, value ) in frames {
					let deltas = if self.bedrock_anthropic {
						use base64::Engine;
						if kind != "chunk" { return Err( wire::error( "Bedrock Invoke 返回异常事件" ) ); }
						let data = match value.get( "bytes" ).and_then( Value::as_str ).and_then( |value| base64::engine::general_purpose::STANDARD.decode( value ).ok() ).and_then( |bytes| String::from_utf8( bytes ).ok() ) { Some( value ) => value, None => return Err( wire::error( "Bedrock Invoke chunk bytes 无效" ) ) };
						if let Err( error ) = self.capture_text_usage( &data, usage, pricing.as_ref() ) { return Err( error ); } completion.consume( &data, self )
					} else { if let Err( error ) = self.capture_usage( &value, usage, pricing.as_ref() ) { return Err( error ); } match &mut completion { Completion::Bedrock( state ) => state.consume( &kind, &value ), _ => return Err( wire::error( "AWS EventStream 与所选协议不匹配" ) ) } };
					let deltas = match deltas { Ok( deltas ) => deltas, Err( error ) => return Err( error ) }; for text in deltas { if let Err( error ) = send_text( events, cancel, text ).await { return Err( error ); } }
				} continue;
			}
			if !is_sse { bytes.extend_from_slice( &chunk ); continue; }
			let frames = match decoder.push( &chunk ) { Ok( frames ) => frames, Err( error ) => return Err( error ) };
			for frame in frames {
				if let Err( error ) = self.capture_text_usage( &frame, usage, pricing.as_ref() ) { return Err( error ); }
				let deltas = match completion.consume( &frame, self ) { Ok( deltas ) => deltas, Err( error ) => return Err( error ) };
				for text in deltas { if let Err( error ) = send_text( events, cancel, text ).await { return Err( error ); } }
				if completion.done() { return self.finish_response( completion.finish( self ), usage, pricing.as_ref() ); }
			}
		}
		if is_aws { if !aws_decoder.is_empty() { return Err( wire::error( "AWS EventStream 尾部帧截断" ) ); } return self.finish_response( completion.finish( self ), usage, pricing.as_ref() ); }
		if is_sse {
			if self.options.protocol == ProviderProtocol::Gemini { for frame in match decoder.finish() { Ok( frames ) => frames, Err( error ) => return Err( error ) } { if let Err( error ) = self.capture_text_usage( &frame, usage, pricing.as_ref() ) { return Err( error ); } for text in match completion.consume( &frame, self ) { Ok( value ) => value, Err( error ) => return Err( error ) } { if let Err( error ) = send_text( events, cancel, text ).await { return Err( error ); } } } return self.finish_response( completion.finish( self ), usage, pricing.as_ref() ); }
			return Err( AgentError::Provider( "SSE 流在协议终止事件前结束，未将不完整回复保存为成功".into() ) );
		}
		let value: Value = match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( _ ) => return Err( AgentError::Provider( "非 SSE 响应不是有效 JSON".into() ) ) };
		if let Err( error ) = self.capture_usage( &value, usage, pricing.as_ref() ) { return Err( error ); }
		let result = match self.options.protocol { ProviderProtocol::ChatCompletions => chat::full( &value ), ProviderProtocol::Anthropic => anthropic::full( &value, self ), ProviderProtocol::Responses => responses::full( &value, self ), ProviderProtocol::Gemini => gemini::full( &value, self ), ProviderProtocol::BedrockConverse => bedrock::full( &value, self ) };
		let result = match result { Ok( result ) => result, Err( error ) => return Err( error ) };
		if let Err( error ) = send_text( events, cancel, result.content.clone() ).await { return Err( error ); }
		self.finish_response( Ok( result ), usage, pricing.as_ref() )
	}

	async fn send( &self, encoded: Vec< u8 >, cancel: &CancellationToken ) -> Result< ( reqwest::Response, String ), AgentError > {
		if let Some( problem ) = &self.auth_problem { return Err( AgentError::Provider( problem.clone() ) ); }
		let mut attempt = 0usize;
		loop {
			let mut request = self.client.post( &self.endpoint ).header( reqwest::header::CONTENT_TYPE, "application/json" ).body( encoded.clone() );
			let auth = if matches!( self.options.auth, AuthConfig::Aws { .. } ) {
				let credentials = match self.auth.aws.credentials( &self.options.auth ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
				let headers = match aws::signed_headers( &self.options.auth, "POST", &self.endpoint, &encoded, &credentials ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				auth::AuthHeaders { headers, fingerprint: auth::fingerprint( format!( "{}|{:?}", credentials.access_key, credentials.session_token ).as_bytes() ), pool_key: None }
			} else { match self.auth.resolve( &self.options.auth, &self.client, self.api_key.as_deref(), self.auth_header() ).await { Ok( value ) => value, Err( error ) => return Err( error ) } };
			request = request.headers( auth.headers );
			if self.options.protocol == ProviderProtocol::Anthropic && !self.bedrock_anthropic { request = request.header( "anthropic-version", "2023-06-01" ); }
			for ( name, value ) in &self.options.routing.headers { request = request.header( name, value ); }
			if let Some( account ) = &self.options.routing.account_id { request = request.header( "chatgpt-account-id", account ); }
			if matches!( self.options.auth, AuthConfig::Copilot { .. } ) { request = request.header( "Editor-Version", "vscode/1.104.1" ).header( "Copilot-Integration-Id", "vscode-chat" ).header( "User-Agent", "GitHubCopilotChat/0.26.7" ); }
			let response = request.send().await;
			let retry_after = match response {
				Ok( response ) if response.status().is_success() => return Ok( ( response, auth.fingerprint ) ),
				Ok( response ) => {
					let status = response.status();
					if matches!( status.as_u16(), 400 | 413 | 422 ) {
						let bytes = match oauth::bounded_bytes( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
						if context_rejected( &bytes ) { return Err( AgentError::ContextWindowExceeded ); }
						return Err( AgentError::Provider( format!( "HTTP {status}；请求被拒绝；未输出可能包含凭据的响应正文" ) ) );
					}
					let rotate = auth.pool_key.is_some() && matches!( status.as_u16(), 401 | 403 | 429 );
					if status.as_u16() == 401 && !rotate { return Err( AgentError::Provider( "HTTP 401 Unauthorized：模型服务拒绝了认证；用 /config 查看当前接口，用 /config key 更新密钥或 /config reload 重新读取配置。未自动重试，也未输出响应正文。".into() ) ); }
					let retryable = rotate || matches!( status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504 | 529 );
					if rotate && let Some( key ) = auth.pool_key.as_deref() { self.auth.cool( &self.options.auth, key, response.headers().get( reqwest::header::RETRY_AFTER ).and_then( |value| value.to_str().ok() ).and_then( retry_after_delay ).map( |delay| delay.as_secs() ) ).await; }
					if !retryable || attempt >= self.options.max_retries { return Err( AgentError::Provider( format!( "HTTP {status}；请求失败（已重试 {attempt} 次）；未输出可能包含凭据的响应正文" ) ) ); }
					match response.headers().get( reqwest::header::RETRY_AFTER ) { Some( value ) => match value.to_str() { Ok( value ) => retry_after_delay( value ), Err( _ ) => None }, None => None }
				},
				Err( error ) => { if !error.is_connect() || attempt >= self.options.max_retries { return Err( AgentError::Provider( format!( "模型连接或发送失败（已重试 {attempt} 次）" ) ) ); } None },
			};
			let exponential = self.options.retry_base_ms.saturating_mul( 1u64 << attempt );
			let maximum = Duration::from_millis( self.options.retry_max_delay_ms );
			let delay = match retry_after {
				Some( delay ) if delay > maximum => return Err( AgentError::Provider( "服务要求的 Retry-After 超过配置的等待上限；没有提前重试".into() ) ),
				Some( delay ) => delay,
				None => Duration::from_millis( exponential ).min( maximum ),
			};
			attempt += 1;
			tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), _ = tokio::time::sleep( delay ) => {} }
		}
	}

	fn auth_header( &self ) -> &'static str {
		if self.options.name.as_deref() == Some( "azure-foundry" ) { return "api-key"; }
		match self.options.protocol { ProviderProtocol::Anthropic if !self.bedrock_anthropic => "x-api-key", ProviderProtocol::Gemini => "x-goog-api-key", _ => "authorization" }
	}
	fn finish_response( &self, result: Result< ModelResponse, AgentError >, capture: &UsageCapture, pricing: Option< &PricingRates > ) -> Result< ModelResponse, AgentError > {
		let mut result = match result { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Some( usage ) = &mut result.usage {
			if usage.cost.is_none() && let Some( pricing ) = pricing { usage.cost = Some( pricing.calculate( usage ) ); }
			if let Err( error ) = capture.record( usage ) { return Err( error ); }
		} Ok( result )
	}
	fn capture_text_usage( &self, text: &str, capture: &UsageCapture, pricing: Option< &PricingRates > ) -> Result< (), AgentError > { if text == "[DONE]" { return Ok( () ); } let value = match serde_json::from_str::< Value >( text ) { Ok( value ) => value, Err( _ ) => return Ok( () ) }; self.capture_usage( &value, capture, pricing ) }
	fn capture_usage( &self, value: &Value, capture: &UsageCapture, pricing: Option< &PricingRates > ) -> Result< (), AgentError > {
		let raw = match self.options.protocol { ProviderProtocol::Gemini => value.get( "usageMetadata" ), ProviderProtocol::Anthropic => value.get( "usage" ).or_else( || value.get( "message" ).and_then( |value| value.get( "usage" ) ) ), ProviderProtocol::Responses => value.get( "usage" ).or_else( || value.get( "response" ).and_then( |value| value.get( "usage" ) ) ), _ => value.get( "usage" ) };
		let raw = match raw { Some( value ) if value.is_object() => value, _ => return Ok( () ) };
		let mut current = match wire::usage( raw, self.options.protocol ) { Some( value ) => value, None => return Ok( () ) };
		if self.options.protocol == ProviderProtocol::Anthropic && let Some( previous ) = match capture.snapshot() { Ok( value ) => value, Err( error ) => return Err( error ) } {
			if current.input_tokens.is_none() { current.input_tokens = previous.input_tokens; }
			if current.output_tokens.is_none() { current.output_tokens = previous.output_tokens; }
			if current.cached_input_tokens.is_none() { current.cached_input_tokens = previous.cached_input_tokens; }
			if current.cache_creation_input_tokens.is_none() { current.cache_creation_input_tokens = previous.cache_creation_input_tokens; }
		}
		if current.cost.is_none() && let Some( pricing ) = pricing { current.cost = Some( pricing.calculate( &current ) ); }
		capture.record( &current )
	}
}

fn context_rejected( bytes: &[ u8 ] ) -> bool {
	let value: Value = match serde_json::from_slice( bytes ) { Ok( value ) => value, Err( _ ) => return false };
	let error = match value.get( "error" ) { Some( value ) if value.is_object() => value, _ => &value };
	if [ "code", "type" ].iter().any( |key| matches!( error[ key ].as_str(), Some( "context_length_exceeded" | "context_window_exceeded" | "input_too_long" ) ) ) { return true; }
	let message = match error[ "message" ].as_str() { Some( value ) if value.len() <= 16384 => value.to_ascii_lowercase(), _ => return false };
	message.starts_with( "prompt is too long" ) || message.starts_with( "input is too long" ) || message.starts_with( "this model's maximum context length is" ) || message.starts_with( "the input token count exceeds the maximum number of tokens allowed" )
}

fn retry_after_delay( value: &str ) -> Option< Duration > {
	if let Ok( seconds ) = value.trim().parse::< u64 >() { return Some( Duration::from_secs( seconds ) ); }
	match httpdate::parse_http_date( value ) { Ok( date ) => match date.duration_since( SystemTime::now() ) { Ok( duration ) => Some( duration ), Err( _ ) => Some( Duration::ZERO ) }, Err( _ ) => None }
}

async fn send_text( events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken, text: String ) -> Result< (), AgentError > {
	if text.is_empty() { return Ok( () ); }
	tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Cancelled ), result = events.send( AgentEvent::TextDelta { text } ) => match result { Ok( () ) => Ok( () ), Err( _ ) => Err( AgentError::Cancelled ) } }
}

#[ async_trait ]
impl ModelProvider for OpenAiProvider {
	fn validate_input( &self, attachments: &[ InputAttachment ] ) -> Result< (), AgentError > {
		for attachment in attachments {
			let caps = &self.options.capabilities;
			let ( kind, enabled ) = match attachment {
				InputAttachment::Text { .. } => continue,
				InputAttachment::Image { .. } => ( "图片", caps.image ),
				InputAttachment::Audio { .. } => ( "音频", caps.audio ),
				InputAttachment::Video { .. } => ( "视频", caps.video ),
				InputAttachment::Document { .. } => ( "原生文档", caps.document ),
			};
			if enabled == Some( false ) { return Err( AgentError::InvalidInput( format!( "当前模型不支持{kind}输入，请更换模型或移除对应附件" ) ) ); }
			if let Err( error ) = wire::attachment( attachment, self.options.protocol ) { return Err( error ); }
		}
		Ok( () )
	}

	async fn complete( &self, messages: &[ Message ], tools: &[ ToolSpec ], events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken ) -> Result< ModelResponse, AgentError > {
		self.complete_tracked( messages, tools, events, cancel, &UsageCapture::default() ).await
	}
	async fn complete_tracked( &self, messages: &[ Message ], tools: &[ ToolSpec ], events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken, usage: &UsageCapture ) -> Result< ModelResponse, AgentError > {
		tokio::select! {
			biased;
			_ = cancel.cancelled() => Err( AgentError::Cancelled ),
			result = tokio::time::timeout( self.timeout, self.request( messages, tools, events, cancel, usage ) ) => match result {
				Ok( Ok( mut result ) ) => {
					if let Some( current ) = &mut result.usage {
						if current.cost.is_none() && let Some( pricing ) = &self.options.pricing { current.cost = Some( pricing.calculate( current ) ); }
						if let Err( error ) = usage.record( current ) { return Err( error ); }
					} Ok( result )
				},
				Ok( Err( error ) ) => Err( error ),
				Err( _ ) => Err( AgentError::Provider( format!( "模型请求及重试总计超过 {} 秒", self.timeout.as_secs() ) ) ),
			}
		}
	}
}

enum Completion { Chat( chat::Completion ), Anthropic( anthropic::Completion ), Responses( responses::Completion ), Gemini( gemini::Completion ), Bedrock( bedrock::Completion ) }

impl Completion {
	fn new( protocol: ProviderProtocol ) -> Self { match protocol { ProviderProtocol::ChatCompletions => Self::Chat( chat::Completion::default() ), ProviderProtocol::Anthropic => Self::Anthropic( anthropic::Completion::default() ), ProviderProtocol::Responses => Self::Responses( responses::Completion::default() ), ProviderProtocol::Gemini => Self::Gemini( gemini::Completion::default() ), ProviderProtocol::BedrockConverse => Self::Bedrock( bedrock::Completion::default() ) } }
	fn consume( &mut self, data: &str, provider: &OpenAiProvider ) -> Result< Vec< String >, AgentError > { match self { Self::Chat( state ) => state.consume( data ), Self::Anthropic( state ) => state.consume( data ), Self::Responses( state ) => state.consume( data, provider ), Self::Gemini( state ) => state.consume( data, provider ), Self::Bedrock( _ ) => Err( wire::error( "Bedrock Converse 需要 AWS EventStream" ) ) } }
	fn done( &self ) -> bool { match self { Self::Chat( state ) => state.done, Self::Anthropic( state ) => state.done, Self::Responses( state ) => state.done, Self::Gemini( _ ) | Self::Bedrock( _ ) => false } }
	fn finish( self, provider: &OpenAiProvider ) -> Result< ModelResponse, AgentError > { match self { Self::Chat( state ) => state.finish(), Self::Anthropic( state ) => state.finish( provider ), Self::Responses( state ) => state.finish(), Self::Gemini( state ) => state.finish( provider ), Self::Bedrock( state ) => state.finish( provider ) } }
}

#[ derive( Default ) ]
struct SseDecoder { pending: Vec< u8 >, data: String }

impl SseDecoder {
	fn finish( &mut self ) -> Result< Vec< String >, AgentError > { self.push( b"\n\n" ) }
	fn push( &mut self, chunk: &[ u8 ] ) -> Result< Vec< String >, AgentError > {
		self.pending.extend_from_slice( chunk );
		let mut frames = Vec::new();
		while let Some( newline ) = self.pending.iter().position( |byte| *byte == b'\n' ) {
			if newline > MAX_EVENT_BYTES { return Err( AgentError::LimitExceeded( "SSE 单行过大".into() ) ); }
			let line_bytes: Vec< u8 > = self.pending.drain( ..=newline ).collect();
			let line = match std::str::from_utf8( &line_bytes ) { Ok( line ) => line.trim_end_matches( [ '\r', '\n' ] ), Err( _ ) => return Err( AgentError::Provider( "SSE UTF-8 无效".into() ) ) };
			if line.is_empty() { if !self.data.is_empty() { frames.push( std::mem::take( &mut self.data ) ); } }
			else if let Some( data ) = line.strip_prefix( "data:" ) {
				let data = match data.strip_prefix( " " ) { Some( data ) => data, None => data };
				if !self.data.is_empty() { self.data.push( '\n' ); }
				self.data.push_str( data );
				if self.data.len() > MAX_EVENT_BYTES { return Err( AgentError::LimitExceeded( "SSE 事件过大".into() ) ); }
			}
		}
		if self.pending.len() > MAX_EVENT_BYTES { return Err( AgentError::LimitExceeded( "SSE 单行过大".into() ) ); }
		Ok( frames )
	}
}
