//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/routing.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:51:00 Mon

use std::collections::BTreeMap;
use hermes_core::AgentError;
use serde::{ Deserialize, Serialize };
use serde_json::Value;
use super::ProviderProtocol;

#[ derive( Debug, Clone, Default, Deserialize, Serialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct RoutingConfig {
	pub headers: BTreeMap< String, String >,
	pub body: BTreeMap< String, Value >,
	pub region: Option< String >,
	pub project: Option< String >,
	pub service_tier: Option< String >,
	pub account_id: Option< String >,
	pub cache_retention: Option< String >,
	pub bedrock_cache: bool,
}

impl RoutingConfig {
	pub fn validate( &self ) -> Result< (), AgentError > {
		for ( name, value ) in &self.headers {
			if matches!( name.to_ascii_lowercase().as_str(), "host" | "authorization" | "x-api-key" | "api-key" | "x-goog-api-key" | "content-length" | "transfer-encoding" | "cookie" ) || reqwest::header::HeaderName::from_bytes( name.as_bytes() ).is_err() || reqwest::header::HeaderValue::from_str( value ).is_err() { return Err( AgentError::InvalidInput( "自定义 header 无效或覆盖认证/传输字段；凭据应使用 auth 配置".into() ) ); }
		}
		for name in self.body.keys() { if matches!( name.as_str(), "messages" | "input" | "contents" | "system" | "systemInstruction" | "instructions" | "model" | "stream" | "tools" | "toolConfig" | "store" ) { return Err( AgentError::InvalidInput( "自定义 body 不得覆盖协议、历史或工具字段".into() ) ); } }
		if self.body.len() > 64 || self.headers.len() > 32 || self.body.values().map( |value| value.to_string().len() ).sum::< usize >() > 65536 { return Err( AgentError::LimitExceeded( "provider 路由扩展过大".into() ) ); }
		if let Some( value ) = &self.cache_retention && !matches!( value.as_str(), "in-memory" | "24h" ) { return Err( AgentError::InvalidInput( "cache_retention 须为 in-memory 或 24h".into() ) ); }
		Ok( () )
	}
}

#[ derive( Debug, Clone, Serialize ) ]
pub struct ProviderPreset { pub name: &'static str, pub aliases: &'static [ &'static str ], pub base_url: &'static str, pub protocol: ProviderProtocol, pub key_env: &'static str }

macro_rules! preset { ( $name:literal, $base:literal, $key:literal, $protocol:ident, [ $( $alias:literal ),* ] ) => { ProviderPreset { name: $name, aliases: &[ $( $alias ),* ], base_url: $base, protocol: ProviderProtocol::$protocol, key_env: $key } }; }

// Snapshot routes from the supplied Python provider profiles; this is not a live availability guarantee.
pub static PROVIDERS: &[ ProviderPreset ] = &[
	preset!( "openai-api", "https://api.openai.com/v1", "OPENAI_API_KEY", ChatCompletions, [ "openai" ] ),
	preset!( "anthropic", "https://api.anthropic.com/v1", "ANTHROPIC_API_KEY", Anthropic, [ "claude", "claude-code", "claude-oauth" ] ),
	preset!( "deepseek", "https://api.deepseek.com/v1", "DEEPSEEK_API_KEY", ChatCompletions, [ "deep-seek", "deepseek-chat" ] ),
	preset!( "openrouter", "https://openrouter.ai/api/v1", "OPENROUTER_API_KEY", ChatCompletions, [ "or" ] ),
	preset!( "gemini", "https://generativelanguage.googleapis.com/v1beta", "GEMINI_API_KEY", Gemini, [ "google", "google-gemini", "google-ai-studio" ] ),
	preset!( "vertex", "https://aiplatform.googleapis.com", "", ChatCompletions, [ "google-vertex", "vertex-ai", "gcp-vertex", "vertexai" ] ),
	preset!( "bedrock", "https://bedrock-runtime.us-east-1.amazonaws.com", "AWS_BEARER_TOKEN_BEDROCK", BedrockConverse, [ "aws", "aws-bedrock", "amazon-bedrock", "amazon" ] ),
	preset!( "azure-foundry", "", "AZURE_FOUNDRY_API_KEY", ChatCompletions, [ "azure", "azure-ai-foundry", "azure-ai" ] ),
	preset!( "openai-codex", "https://chatgpt.com/backend-api/codex", "", Responses, [ "codex", "openai_codex" ] ),
	preset!( "copilot", "https://api.githubcopilot.com", "COPILOT_GITHUB_TOKEN", ChatCompletions, [ "github-copilot", "github-models", "github" ] ),
	preset!( "qwen-oauth", "https://portal.qwen.ai/v1", "QWEN_API_KEY", ChatCompletions, [ "qwen", "qwen-portal", "qwen-cli" ] ),
	preset!( "nous", "https://inference-api.nousresearch.com/v1", "NOUS_API_KEY", ChatCompletions, [ "nous-portal", "nousresearch" ] ),
	preset!( "xai", "https://api.x.ai/v1", "XAI_API_KEY", Responses, [ "grok", "x-ai", "x.ai", "xai-oauth" ] ),
	preset!( "alibaba", "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", "DASHSCOPE_API_KEY", ChatCompletions, [ "dashscope", "aliyun", "alibaba-cloud", "qwen-dashscope" ] ),
	preset!( "alibaba-cn", "https://dashscope.aliyuncs.com/compatible-mode/v1", "DASHSCOPE_API_KEY", ChatCompletions, [ "dashscope-cn", "alibaba-cloud-cn" ] ),
	preset!( "alibaba-token-plan", "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1", "DASHSCOPE_API_KEY", ChatCompletions, [ "dashscope-token-plan" ] ),
	preset!( "alibaba-token-plan-cn", "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1", "DASHSCOPE_API_KEY", ChatCompletions, [ "dashscope-token-plan-cn" ] ),
	preset!( "alibaba-coding-plan", "https://coding-intl.dashscope.aliyuncs.com/v1", "DASHSCOPE_API_KEY", ChatCompletions, [ "alibaba-coding", "dashscope-coding" ] ),
	preset!( "alibaba-coding-plan-cn", "https://coding.dashscope.aliyuncs.com/v1", "DASHSCOPE_API_KEY", ChatCompletions, [ "alibaba-coding-cn", "dashscope-coding-cn" ] ),
	preset!( "fireworks", "https://api.fireworks.ai/inference/v1", "FIREWORKS_API_KEY", ChatCompletions, [ "fireworks-ai", "fw" ] ),
	preset!( "novita", "https://api.novita.ai/openai/v1", "NOVITA_API_KEY", ChatCompletions, [ "novita-ai", "novitaai" ] ),
	preset!( "nvidia", "https://integrate.api.nvidia.com/v1", "NVIDIA_API_KEY", ChatCompletions, [ "nvidia-nim", "nim", "nemotron" ] ),
	preset!( "xiaomi", "https://api.xiaomimimo.com/v1", "XIAOMI_API_KEY", ChatCompletions, [ "mimo", "xiaomi-mimo" ] ),
	preset!( "kimi-coding", "https://api.moonshot.ai/v1", "KIMI_API_KEY", ChatCompletions, [ "kimi", "moonshot", "kimi-for-coding" ] ),
	preset!( "kimi-coding-cn", "https://api.moonshot.cn/v1", "KIMI_CN_API_KEY", ChatCompletions, [ "kimi-cn", "moonshot-cn" ] ),
	preset!( "tencent-tokenhub", "https://tokenhub.tencentmaas.com/v1", "TOKENHUB_API_KEY", ChatCompletions, [ "tencent", "tokenhub", "tencent-cloud", "tencentmaas" ] ),
	preset!( "tencent-tokenplan", "https://api.lkeap.cloud.tencent.com/plan/anthropic/v1", "TOKENPLAN_API_KEY", Anthropic, [ "tokenplan", "tencent-lkeap" ] ),
	preset!( "solstice", "https://generativelanguage.googleapis.com/v1alpha", "SOLSTICE_ACCESS_TOKEN", Gemini, [ "solstice-oauth" ] ),
	preset!( "zai", "https://api.z.ai/api/paas/v4", "ZAI_API_KEY", ChatCompletions, [ "glm", "z-ai", "z.ai", "zhipu" ] ),
	preset!( "stepfun", "https://api.stepfun.ai/step_plan/v1", "STEPFUN_API_KEY", ChatCompletions, [ "step", "stepfun-coding-plan" ] ),
	preset!( "minimax", "https://api.minimax.io/anthropic/v1", "MINIMAX_API_KEY", Anthropic, [ "mini-max", "minimax-oauth" ] ),
	preset!( "minimax-cn", "https://api.minimaxi.com/anthropic/v1", "MINIMAX_CN_API_KEY", Anthropic, [ "minimax-china", "minimax_cn" ] ),
	preset!( "ollama-cloud", "https://ollama.com/v1", "OLLAMA_API_KEY", ChatCompletions, [ "ollama_cloud" ] ),
	preset!( "arcee", "https://api.arcee.ai/api/v1", "ARCEEAI_API_KEY", ChatCompletions, [ "arcee-ai", "arceeai" ] ),
	preset!( "gmi", "https://api.gmi-serving.com/v1", "GMI_API_KEY", ChatCompletions, [ "gmi-cloud", "gmicloud" ] ),
	preset!( "kilocode", "https://api.kilo.ai/api/gateway", "KILOCODE_API_KEY", ChatCompletions, [ "kilo", "kilo-code", "kilo-gateway" ] ),
	preset!( "opencode-zen", "https://opencode.ai/zen/v1", "OPENCODE_ZEN_API_KEY", ChatCompletions, [ "opencode", "zen", "opencode_zen" ] ),
	preset!( "opencode-go", "https://opencode.ai/zen/go/v1", "OPENCODE_GO_API_KEY", ChatCompletions, [ "opencode_go", "go" ] ),
	preset!( "ai-gateway", "https://ai-gateway.vercel.sh/v1", "AI_GATEWAY_API_KEY", ChatCompletions, [ "vercel", "vercel-ai-gateway", "ai_gateway", "aigateway" ] ),
	preset!( "huggingface", "https://router.huggingface.co/v1", "HF_TOKEN", ChatCompletions, [ "hf", "hugging-face", "huggingface-hub" ] ),
	preset!( "deepinfra", "https://api.deepinfra.com/v1/openai", "DEEPINFRA_API_KEY", ChatCompletions, [ "deep-infra", "deepinfra-ai" ] ),
	preset!( "nebius-token-factory", "https://api.tokenfactory.nebius.com/v1", "NEBIUS_API_KEY", ChatCompletions, [ "nebius", "nebius-tokenfactory", "token-factory" ] ),
	preset!( "upstage", "https://api.upstage.ai/v1", "UPSTAGE_API_KEY", ChatCompletions, [ "solar" ] ),
	preset!( "actual", "https://api.actual.inc/v1", "ACTUAL_API_KEY", ChatCompletions, [ "actual-computer", "actualcomputer", "aci" ] ),
	preset!( "commandcode", "https://api.commandcode.ai/provider/v1", "COMMANDCODE_API_KEY", ChatCompletions, [ "commandcode-chat" ] ),
	preset!( "commandcode-anthropic", "https://api.commandcode.ai/provider/v1", "COMMANDCODE_API_KEY", Anthropic, [ "commandcode-claude" ] ),
	preset!( "meta-ai", "https://api.meta.ai/v1", "META_API_KEY", Responses, [ "meta", "muse", "muse-spark", "model-api", "msl" ] ),
	preset!( "router", "https://api.router.com/v1", "RAMP_ROUTER_API_KEY", Responses, [ "ramp", "ramp-router", "router.com" ] ),
	preset!( "lmstudio", "http://127.0.0.1:1234/v1", "", ChatCompletions, [ "lm-studio" ] ),
	preset!( "custom", "", "OPENAI_API_KEY", ChatCompletions, [ "ollama", "local", "vllm", "llamacpp", "llama.cpp", "llama-cpp" ] ),
];

pub fn provider_preset( name: &str ) -> Option< &'static ProviderPreset > { let name = name.to_ascii_lowercase(); PROVIDERS.iter().find( |preset| preset.name == name || preset.aliases.contains( &name.as_str() ) ) }

pub fn same_origin( first: &str, second: &str ) -> bool { match ( reqwest::Url::parse( first ), reqwest::Url::parse( second ) ) { ( Ok( first ), Ok( second ) ) => first.origin() == second.origin(), _ => false } }

pub fn segment( value: &str ) -> String {
	let mut out = String::new(); for byte in value.bytes() { if byte.is_ascii_alphanumeric() || matches!( byte, b'-' | b'_' | b'.' | b'~' ) { out.push( char::from( byte ) ); } else { out.push_str( &format!( "%{byte:02X}" ) ); } } out
}
