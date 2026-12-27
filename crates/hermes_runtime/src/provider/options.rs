//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/options.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:08:00 Mon

use hermes_core::AgentError;
use serde::{ Deserialize, Serialize };

#[ derive( Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum ProviderProtocol { #[ default ] ChatCompletions, Anthropic, Responses, Gemini, BedrockConverse }

// ND-Astralan · 档案把界面档位解析成 API 值。只允许切换已有的请求格式。
#[ derive( Debug, Clone, Copy, Default, PartialEq, Eq ) ]
pub enum EffortFormat { #[ default ] Standard, Custom, DeepSeek }

#[ derive( Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize ) ]
pub enum CacheTtl { #[ serde( rename = "5m" ) ] FiveMinutes, #[ serde( rename = "1h" ) ] OneHour }

#[ derive( Debug, Clone, Deserialize, Serialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct ProviderOptions {
	pub name: Option< String >,
	pub auth: super::auth::AuthConfig,
	pub routing: super::routing::RoutingConfig,
	pub capabilities: super::catalog::ModelCapabilities,
	pub pricing: Option< super::pricing::PricingRates >,
	pub catalog: super::catalog::CatalogConfig,
	pub protocol: ProviderProtocol,
	pub max_output_tokens: u64,
	pub chat_max_completion_tokens: bool,
	pub stream_usage: bool,
	pub max_retries: usize,
	pub retry_base_ms: u64,
	pub retry_max_delay_ms: u64,
	pub reasoning_effort: Option< String >,
	#[ serde( skip ) ]
	pub effort_format: EffortFormat,
	pub thinking_budget_tokens: Option< u64 >,
	pub cache_ttl: Option< CacheTtl >,
	pub prompt_cache_key: Option< String >,
}

impl Default for ProviderOptions {
	fn default() -> Self { Self { name: None, auth: super::auth::AuthConfig::default(), routing: super::routing::RoutingConfig::default(), capabilities: super::catalog::ModelCapabilities::default(), pricing: None, catalog: super::catalog::CatalogConfig::default(), protocol: ProviderProtocol::ChatCompletions, max_output_tokens: 8192, chat_max_completion_tokens: false, stream_usage: true, max_retries: 2, retry_base_ms: 250, retry_max_delay_ms: 10_000, reasoning_effort: None, effort_format: EffortFormat::Standard, thinking_budget_tokens: None, cache_ttl: None, prompt_cache_key: None } }
}

impl ProviderOptions {
	// 自定义服务可以使用不同的枚举词。绝不把这些值当成字段名或附加 JSON。
	pub fn valid_effort_value( value: &str ) -> bool {
		( 1..=32 ).contains( &value.len() ) && value.bytes().all( |b| b.is_ascii_alphanumeric() || matches!( b, b'_' | b'-' | b'.' ) )
	}

	pub fn validate( &self ) -> Result< (), AgentError > {
		if let Err( error ) = self.routing.validate() { return Err( error ); }
		if let Err( error ) = self.auth.validate() { return Err( error ); }
		if let Some( pricing ) = &self.pricing && let Err( error ) = pricing.validate() { return Err( error ); }
		if !( 1..=1_000_000 ).contains( &self.max_output_tokens ) || self.max_retries > 5 || self.retry_base_ms > self.retry_max_delay_ms || self.retry_max_delay_ms > 60_000 { return Err( AgentError::InvalidInput( "provider：输出上限须为 1..1000000，重试 0..5，退避起始值不得超过最大值（<=60000 ms）".into() ) ); }
		if let Some( effort ) = &self.reasoning_effort {
			let valid = match self.effort_format {
				EffortFormat::Custom => Self::valid_effort_value( effort ),
				EffortFormat::DeepSeek => self.protocol == ProviderProtocol::ChatCompletions && matches!( effort.as_str(), "none" | "low" | "high" | "max" ),
				EffortFormat::Standard if self.protocol == ProviderProtocol::Anthropic => matches!( effort.as_str(), "low" | "medium" | "high" | "xhigh" | "max" ),
				EffortFormat::Standard => matches!( effort.as_str(), "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" ),
			};
			if !valid { return Err( AgentError::InvalidInput( "所选协议不支持这个推理强度值".into() ) ); }
		}
		if self.protocol != ProviderProtocol::ChatCompletions && self.chat_max_completion_tokens { return Err( AgentError::InvalidInput( "chat_max_completion_tokens 仅用于 Chat Completions 参数兼容".into() ) ); }
		if let Some( budget ) = self.thinking_budget_tokens && ( !matches!( self.protocol, ProviderProtocol::Anthropic | ProviderProtocol::Gemini | ProviderProtocol::BedrockConverse ) || ( self.protocol == ProviderProtocol::Anthropic && budget < 1024 ) || budget >= self.max_output_tokens || self.reasoning_effort.is_some() ) { return Err( AgentError::InvalidInput( "thinking_budget_tokens 仅用于 Anthropic/Gemini/Bedrock；Anthropic 须 >=1024；须小于 max_output_tokens，并与 reasoning_effort 互斥".into() ) ); }
		if self.cache_ttl.is_some() && self.protocol != ProviderProtocol::Anthropic { return Err( AgentError::InvalidInput( "cache_ttl 仅适用于 Anthropic 显式缓存断点".into() ) ); }
		if let Some( key ) = &self.prompt_cache_key && ( self.protocol == ProviderProtocol::Anthropic || key.is_empty() || key.len() > 256 ) { return Err( AgentError::InvalidInput( "prompt_cache_key 仅用于 Chat/Responses，长度为 1..256 字节".into() ) ); }
		Ok( () )
	}
}
