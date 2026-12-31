//! ::  Project Path  ->  AetherIsle :: crates/app/src/personal/services.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-18
//! 连接和模型目录跟随便携档案。手填密钥只在当前进程有效，永远不序列化。
use super::{ invalid, AgentError, PathBuf, RuntimeConfig };
use aetherisle_runtime::ProviderProtocol;
use serde::{ Deserialize, Serialize };

#[ derive( Clone, Default, Serialize, Deserialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct Model {
	pub id: String,
	pub label: String,
	pub effort: Option< String >,
	#[ serde( skip_serializing_if = "Option::is_none" ) ]
	pub reasoning: Option< super::reasoning::Settings >,
	// 未指定时沿用后端能力，工具图只在明确支持图片的模型上启用。
	#[ serde( skip_serializing_if = "Option::is_none" ) ]
	pub image: Option< bool >,
	pub max_output_tokens: Option< u64 >,
	pub compression: Option< Compression >,
}

// 按连接中的具体模型保存输入预算。None 保持旧版行为，不额外请求摘要。
#[ derive( Clone, Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct Compression {
	pub budget: usize,
	pub trigger: usize,
	pub keep: usize,
	pub self_review: bool,
}

#[ derive( Clone, Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct Service {
	pub provider: String,
	pub name: String,
	pub endpoint: String,
	pub protocol: ProviderProtocol,
	pub models: Vec< Model >,
	pub needs_key: bool,
	#[ serde( skip ) ]
	pub key: Option< String >,
}

pub fn valid_id( id: &str ) -> bool {
	!id.trim().is_empty() && id.len() <= 2048 && !id.chars().any( char::is_control )
}

// 不让地址中的用户信息或查询串进入便携设置。局域网的无密钥推理服务仍可使用 HTTP。
pub fn custom_endpoint( raw: &str, keyed: bool ) -> Result< String, AgentError > {
	let Ok( url ) = reqwest::Url::parse( raw.trim() ) else { return Err( invalid( "请填写完整的 API 地址，包含 http 或 https" ) ); };
	if raw.len() > 2048 || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
		return Err( invalid( "API 地址只能包含协议、主机、端口和路径，密钥请单独填写" ) );
	}
	let loopback = matches!( url.host_str(), Some( "127.0.0.1" | "[::1]" | "localhost" ) );
	let lan = matches!( url.host_str().and_then( |host| host.parse::< std::net::Ipv4Addr >().ok() ), Some( ip ) if ip.is_private() );
	if !( url.scheme() == "https" || url.scheme() == "http" && ( loopback || lan && !keyed ) ) {
		return Err( invalid( "请使用 HTTPS。HTTP 仅支持本机或无密钥的局域网 IP" ) );
	}
	Ok( url.as_str().trim_end_matches( '/' ).to_owned() )
}

impl Service {
	pub fn same_source( &self, other: &Self ) -> bool {
		self.provider == other.provider && self.endpoint == other.endpoint && self.protocol == other.protocol
	}

	pub fn config( &self, home: PathBuf, workspace: Option< PathBuf >, model: &Model ) -> Result< RuntimeConfig, AgentError > {
		if !valid_id( &model.id ) || self.protocol == ProviderProtocol::BedrockConverse { return Err( invalid( "请检查模型 ID 和协议" ) ); }
		if self.needs_key && self.key.is_none() && matches!( self.provider.as_str(), "local" | "custom" ) { return Err( invalid( "请重新填写此服务的 API Key，手填密钥仅本次运行有效" ) ); }
		let preset = match self.provider.as_str() {
			"local" => {
				let Ok( url ) = reqwest::Url::parse( &self.endpoint ) else { return Err( invalid( "本机地址无效" ) ); };
				let port = match url.port_or_known_default() { Some( n ) if n != 0 => n, _ => return Err( invalid( "本机端口无效" ) ) };
				if self.endpoint != format!( "http://127.0.0.1:{port}/v1" ) || self.protocol != ProviderProtocol::ChatCompletions {
					return Err( invalid( "本机服务必须为回环地址" ) );
				}
				None
			},
			"custom" => {
				if let Err( error ) = custom_endpoint( &self.endpoint, self.key.is_some() ) { return Err( error ); }
				None
			},
			name if aetherisle_runtime::personal_providers().any( |p| p.name == name && p.base_url == self.endpoint && p.protocol == self.protocol ) => Some( name ),
			_ => return Err( invalid( "预设地址或协议不匹配，请使用自定义接口" ) ),
		};
		let mut config = match aetherisle_runtime::personal_connection( home, workspace, preset, self.endpoint.clone(), model.id.clone(), self.key.as_deref() ) {
			Ok( config ) => config, Err( error ) => return Err( error ),
		};
		config.provider.protocol = self.protocol;
		if let Err( error ) = super::reasoning::apply( &self.provider, model, &mut config.provider ) { return Err( error ); }
		if let Some( policy ) = &model.compression {
			if !( 1024..=4_000_000 ).contains( &policy.budget ) || !( 1..=100 ).contains( &policy.keep ) {
				return Err( invalid( "请检查输入预算（1024 至 4000000）和保留轮数（1 至 100）" ) );
			}
			let options = aetherisle_core::CompressionOptions {
				max_estimated_tokens: policy.budget, trigger_estimated_tokens: policy.trigger,
				keep_recent_turns: policy.keep, max_summary_chars: ( policy.budget / 4 ).min( 8000 ),
			};
			if let Err( error ) = options.validate() { return Err( error ); }
			config.compression = Some( options );
			config.compression_self_review = policy.self_review;
		}
		if let Some( enabled ) = model.image { config.provider.capabilities.image = Some( enabled ); }
		if let Some( limit ) = model.max_output_tokens { config.provider.max_output_tokens = limit; }
		match config.provider.validate() { Ok( () ) => Ok( config ), Err( error ) => Err( error ) }
	}
}
