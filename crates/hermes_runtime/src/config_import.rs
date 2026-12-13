//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/config_import.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:47:00 Sun

use std::{ collections::BTreeSet, fs::OpenOptions, io::{ Read, Write }, path::Path };
use hermes_core::AgentError;
use serde::Serialize;
use serde_yaml_ng::Value;

#[ derive( Serialize ) ]
pub struct ConfigImportReport {
	pub source: String,
	pub destination: String,
	pub written: bool,
	pub mapped_fields: Vec< String >,
	pub skipped_fields: Vec< String >,
	pub warnings: Vec< String >,
}

struct ConvertedConfig {
	content: String,
	mapped: Vec< String >,
	skipped: Vec< String >,
	warnings: Vec< String >,
}

fn field< 'a >( value: &'a Value, path: &str ) -> Option< &'a Value > {
	let mut current = value;
	for key in path.split( '.' ) {
		current = match current.get( key ) { Some( value ) => value, None => return None };
	}
	Some( current )
}

fn text( value: Option< &Value >, name: &str ) -> Result< Option< String >, AgentError > {
	match value {
		Some( Value::String( value ) ) => Ok( Some( value.clone() ) ),
		None | Some( Value::Null ) => Ok( None ),
		_ => Err( AgentError::InvalidInput( format!( "旧配置字段 {name} 应为字符串" ) ) ),
	}
}

fn collect_paths( value: &Value, prefix: &str, depth: usize, paths: &mut Vec< String > ) -> Result< (), AgentError > {
	if depth > 16 || paths.len() >= 4096 { return Err( AgentError::LimitExceeded( "旧配置嵌套或字段数量过多".into() ) ); }
	match value {
		Value::Mapping( mapping ) if !mapping.is_empty() => {
			for ( key, value ) in mapping {
				let key = match key.as_str() { Some( key ) => key, None => return Err( AgentError::InvalidInput( "旧配置键必须是字符串".into() ) ) };
				let path = if prefix.is_empty() { key.into() } else { format!( "{prefix}.{key}" ) };
				if let Err( error ) = collect_paths( value, &path, depth + 1, paths ) { return Err( error ); }
			}
		},
		_ => paths.push( prefix.into() ),
	}
	Ok( () )
}

fn convert( source: &str ) -> Result< ConvertedConfig, AgentError > {
	let value: Value = match serde_yaml_ng::from_str( source.trim_start_matches( '\u{feff}' ) ) {
		Ok( value ) => value,
		Err( error ) => {
			let location = match error.location() { Some( location ) => format!( "第 {} 行第 {} 列", location.line(), location.column() ), None => "未知位置".into() };
			return Err( AgentError::InvalidInput( format!( "旧 YAML 配置格式无效（{location}）；错误正文未输出，以免包含凭据" ) ) );
		},
	};
	if !value.is_mapping() { return Err( AgentError::InvalidInput( "旧配置根节点必须是映射".into() ) ); }
	for section in [ "agent", "compression" ] {
		if !matches!( field( &value, section ), None | Some( Value::Null | Value::Mapping( _ ) ) ) { return Err( AgentError::InvalidInput( format!( "旧配置 {section} 应为映射" ) ) ); }
	}
	let mut mapped = BTreeSet::new();
	let mut output = toml::map::Map::new();
	let mut warnings = vec![ "仅迁移已支持设置；凭据值及 .env 不复制，终端权限保持关闭，未映射字段仍需对照原配置。".into() ];
	let provider = match text( field( &value, "model.provider" ), "model.provider" ) { Ok( Some( value ) ) => value, Ok( None ) => "auto".into(), Err( error ) => return Err( error ) };
	let preset = crate::provider::provider_preset( &provider );
	if provider != "auto" && preset.is_none() {
		return Err( AgentError::InvalidInput( "旧配置服务涉及尚未迁移的认证或路由，拒绝静默改用其他服务".into() ) );
	}
	let mut protocol = None;
	for path in [ "api_mode", "model.api_mode" ] {
		if let Some( mode ) = match text( field( &value, path ), path ) { Ok( mode ) => mode, Err( error ) => return Err( error ) } {
			let mode = mode.trim().to_ascii_lowercase();
			let selected = match mode.as_str() {
				"" => continue,
				"chat_completions" | "openai" | "openai_chat" | "openai-chat" | "chat-completions" | "chatcompletions" => "chat_completions",
				"anthropic" | "messages" | "anthropic_messages" => "anthropic",
				"responses" | "openai_responses" | "codex_responses" => "responses",
				"gemini" | "gemini_native" => "gemini",
				"bedrock_converse" => "bedrock_converse",
				_ => return Err( AgentError::InvalidInput( format!( "旧配置 {path} 不是支持的协议" ) ) ),
			};
			if let Some( current ) = protocol && current != selected { return Err( AgentError::InvalidInput( "旧配置 api_mode 与 model.api_mode 冲突".into() ) ); }
			protocol = Some( selected ); mapped.insert( path.into() );
		}
	}
	let default_protocol = match preset.map( |preset| preset.protocol ) { Some( crate::ProviderProtocol::Anthropic ) => "anthropic", Some( crate::ProviderProtocol::Responses ) => "responses", Some( crate::ProviderProtocol::Gemini ) => "gemini", Some( crate::ProviderProtocol::BedrockConverse ) => "bedrock_converse", _ => "chat_completions" };
	let protocol = match protocol { Some( protocol ) => protocol, None => default_protocol };
	if ( provider == "anthropic" && protocol != "anthropic" ) || ( matches!( provider.as_str(), "openai" | "deepseek" ) && protocol == "anthropic" ) { return Err( AgentError::InvalidInput( "旧配置服务与 API 协议冲突".into() ) ); }
	let mut provider_options = toml::map::Map::new();
	if let Some( preset ) = preset { provider_options.insert( "name".into(), toml::Value::String( preset.name.into() ) ); }
	provider_options.insert( "protocol".into(), toml::Value::String( protocol.into() ) );
	for ( old, new ) in [ ( "model.max_tokens", "max_output_tokens" ), ( "model.max_output_tokens", "max_output_tokens" ), ( "model.reasoning_effort", "reasoning_effort" ), ( "model.thinking_budget_tokens", "thinking_budget_tokens" ), ( "model.prompt_cache_key", "prompt_cache_key" ) ] { if let Some( value ) = field( &value, old ) { let converted = match value { Value::String( value ) => toml::Value::String( value.clone() ), Value::Number( value ) => match value.as_i64() { Some( value ) => toml::Value::Integer( value ), None => return Err( AgentError::InvalidInput( format!( "{old} 数值无效" ) ) ) }, _ => return Err( AgentError::InvalidInput( format!( "{old} 类型无效" ) ) ) }; provider_options.insert( new.into(), converted ); mapped.insert( old.into() ); } }
	output.insert( "provider".into(), toml::Value::Table( provider_options ) );
	let model_path = match field( &value, "model" ) {
		Some( Value::String( _ ) ) => "model",
		Some( Value::Mapping( _ ) ) if field( &value, "model.default" ).is_some() => "model.default",
		Some( Value::Mapping( _ ) ) => "model.model",
		None | Some( Value::Null ) => "model",
		_ => return Err( AgentError::InvalidInput( "旧 model 应为字符串或映射".into() ) ),
	};
	if let Some( name ) = match text( field( &value, model_path ), model_path ) { Ok( value ) => value, Err( error ) => return Err( error ) } {
		if name.trim().is_empty() { return Err( AgentError::InvalidInput( "旧配置模型名称为空，无法确定迁移后的模型".into() ) ); }
		output.insert( "model".into(), toml::Value::String( name ) ); mapped.insert( model_path.into() );
	}
	let base_path = if field( &value, "model.base_url" ).is_some() { "model.base_url" } else { "base_url" };
	let base = match text( field( &value, base_path ), base_path ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let base = match base {
		Some( base ) if !base.trim().is_empty() => { mapped.insert( base_path.into() ); Some( base ) },
		Some( _ ) => return Err( AgentError::InvalidInput( "旧配置模型地址为空，请提供明确地址或删除空地址字段以采用已知服务默认值".into() ) ),
		None => match provider.as_str() {
			"openai" => Some( "https://api.openai.com/v1".into() ),
			"anthropic" => Some( "https://api.anthropic.com/v1".into() ),
			"deepseek" => Some( "https://api.deepseek.com".into() ),
			"openrouter" => Some( "https://openrouter.ai/api/v1".into() ),
			"lmstudio" => Some( "http://127.0.0.1:1234/v1".into() ),
			_ => preset.filter( |preset| !preset.base_url.is_empty() ).map( |preset| preset.base_url.into() ),
		},
	};
	if base.is_some() && !output.contains_key( "model" ) { return Err( AgentError::InvalidInput( "旧配置只有服务地址而没有明确模型名称，拒绝套用 Rust 默认模型".into() ) ); }
	if let Some( base ) = base {
		let url = match reqwest::Url::parse( &base ) { Ok( url ) => url, Err( _ ) => return Err( AgentError::InvalidInput( "旧模型地址不是有效 URL".into() ) ) };
		if !matches!( url.scheme(), "http" | "https" ) || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
			return Err( AgentError::InvalidInput( "旧模型地址必须是不包含凭据、查询参数或片段的 HTTP(S) 地址".into() ) );
		}
		output.insert( "base_url".into(), toml::Value::String( base ) );
	} else if output.contains_key( "model" ) {
		return Err( AgentError::InvalidInput( "无法从旧配置确定模型服务地址；请先在旧配置副本中补充 model.base_url".into() ) );
	}
	if field( &value, "model.provider" ).is_some() { mapped.insert( "model.provider".into() ); }
	let key_env = match preset { Some( preset ) if !preset.key_env.is_empty() => preset.key_env, _ if protocol == "anthropic" => "ANTHROPIC_API_KEY", _ => "OPENAI_API_KEY" };
	output.insert( "api_key_env".into(), toml::Value::String( key_env.into() ) );
	output.insert( "allow_shell".into(), toml::Value::Boolean( false ) );
	if let Some( limit ) = field( &value, "agent.max_turns" ) {
		match limit.as_u64() {
			Some( count ) if ( 1..=4096 ).contains( &count ) => { output.insert( "max_tool_rounds".into(), toml::Value::Integer( count as i64 ) ); mapped.insert( "agent.max_turns".into() ); },
			_ => warnings.push( "agent.max_turns 未映射：Rust 保留默认 64 轮保护；原无限或其他边界不等价。".into() ),
		}
	}
	if let Some( prompt ) = match text( field( &value, "agent.system_prompt" ), "agent.system_prompt" ) { Ok( value ) => value, Err( error ) => return Err( error ) } {
		output.insert( "system_prompt".into(), toml::Value::String( prompt ) ); mapped.insert( "agent.system_prompt".into() );
	}
	let mut compression = toml::map::Map::new();
	if let Some( setting ) = field( &value, "compression.enabled" ) {
		match setting.as_bool() { Some( enabled ) => { compression.insert( "enabled".into(), toml::Value::Boolean( enabled ) ); mapped.insert( "compression.enabled".into() ); }, None => return Err( AgentError::InvalidInput( "compression.enabled 应为布尔值".into() ) ) }
	}
	if let Some( setting ) = field( &value, "compression.checkpoint_required" ) {
		match setting.as_bool() {
			Some( true ) => return Err( AgentError::InvalidInput( "原配置要求记忆插件的预压缩检查点，当前 Rust 历史摘要检查点不能替代该合同，拒绝静默降低此要求".into() ) ),
			Some( false ) => { mapped.insert( "compression.checkpoint_required".into() ); },
			None => return Err( AgentError::InvalidInput( "compression.checkpoint_required 应为布尔值，不能忽略含糊的检查点要求".into() ) ),
		}
	}
	if !compression.is_empty() { output.insert( "compression".into(), toml::Value::Table( compression ) ); }
	if field( &value, "compression" ).is_some() { warnings.push( "压缩开关已按支持范围转换；阈值、保留规则采用 Rust 配置，token 计数为估算，原比例规则不等价。".into() ); }
	let mut paths = Vec::new();
	if let Err( error ) = collect_paths( &value, "", 0, &mut paths ) { return Err( error ); }
	let skipped = paths.into_iter().filter( |path| !mapped.contains( path ) ).collect();
	let converted = match toml::to_string( &output ) { Ok( converted ) => converted, Err( _ ) => return Err( AgentError::InvalidInput( "生成 Rust 配置失败".into() ) ) };
	Ok( ConvertedConfig { content: converted, mapped: mapped.into_iter().collect(), skipped, warnings } )
}

pub fn import_legacy_config( source: &Path, destination: &Path, write: bool ) -> Result< ConfigImportReport, AgentError > {
	let file = match std::fs::File::open( source ) { Ok( file ) => file, Err( error ) => return Err( AgentError::Io( format!( "打开旧配置：{error}" ) ) ) };
	let metadata = match file.metadata() { Ok( metadata ) => metadata, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	if !metadata.is_file() || metadata.len() > 1024 * 1024 { return Err( AgentError::LimitExceeded( "旧配置必须为不超过 1 MiB 的普通文件".into() ) ); }
	let mut source_text = String::new();
	if let Err( error ) = file.take( 1024 * 1024 + 1 ).read_to_string( &mut source_text ) { return Err( AgentError::Io( format!( "读取旧配置：{error}" ) ) ); }
	if source_text.len() > 1024 * 1024 { return Err( AgentError::LimitExceeded( "旧配置超过 1 MiB".into() ) ); }
	let ConvertedConfig { content: converted, mapped: mapped_fields, skipped: skipped_fields, warnings } = match convert( &source_text ) { Ok( converted ) => converted, Err( error ) => return Err( error ) };
	if write {
		let mut output = match OpenOptions::new().write( true ).create_new( true ).open( destination ) {
			Ok( file ) => file,
			Err( error ) if error.kind() == std::io::ErrorKind::AlreadyExists => return Err( AgentError::InvalidInput( "目标配置已存在；请选择新的 --output 路径，不覆盖已有配置".into() ) ),
			Err( error ) => return Err( AgentError::Io( format!( "创建新配置：{error}" ) ) ),
		};
		let result = match output.write_all( converted.as_bytes() ) { Ok( () ) => output.sync_all(), Err( error ) => Err( error ) };
		if let Err( error ) = result {
			drop( output );
			if let Err( cleanup ) = std::fs::remove_file( destination ) { return Err( AgentError::Io( format!( "写入配置失败：{error}；清理未完成文件失败：{cleanup}" ) ) ); }
			return Err( AgentError::Io( format!( "写入配置失败：{error}" ) ) );
		}
	}
	Ok( ConfigImportReport { source: source.to_string_lossy().into_owned(), destination: destination.to_string_lossy().into_owned(), written: write, mapped_fields, skipped_fields, warnings } )
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn maps_supported_settings_without_secret_values() {
		let source = "model:\n  default: deepseek-chat\n  provider: deepseek\n  api_key: secret-not-for-output\nagent:\n  max_turns: 12\n  system_prompt: 中文提示\ncompression:\n  enabled: false\ntools: [web, python]\n";
		let ConvertedConfig { content: converted, mapped, skipped, .. } = match convert( source ) { Ok( converted ) => converted, Err( error ) => panic!( "{error}" ) };
		assert!( !converted.contains( "secret-not-for-output" ) );
		assert!( converted.contains( "DEEPSEEK_API_KEY" ) && converted.contains( "max_tool_rounds = 12" ) && converted.contains( "enabled = false" ) );
		assert!( mapped.contains( &"model.default".into() ) && skipped.contains( &"model.api_key".into() ) );
		assert!( toml::from_str::< toml::Value >( &converted ).is_ok() );
	}
	#[ test ]
	fn rejects_protocol_confusion_and_missing_checkpoint_contract() {
		assert!( convert( "model:\n  provider: anthropic\n  default: test\n" ).is_ok() );
		assert!( convert( "model: test\n" ).is_err() );
		assert!( convert( "compression:\n  checkpoint_required: true\n" ).is_err() );
		assert!( convert( "model:\n  base_url: https://user:password@example.com\n" ).is_err() );
		assert!( convert( "model:\n  default: test\n  provider: openai\n  api_mode: responses\n" ).is_ok() );
		assert!( convert( "model:\n  default: test\n  provider: custom\n  base_url: https://api.example.com/v1\n  api_mode: messages\n" ).is_ok() );
		assert!( convert( "api_mode: messages\nmodel:\n  default: test\n  provider: custom\n  base_url: https://api.example.com/v1\n  api_mode: responses\n" ).is_err() );
		assert!( convert( "model:\n  default: test\n  provider: deepseek\ncompression:\n  checkpoint_required: \"true\"\n" ).is_err() );
		assert!( convert( "model:\n  default: test\n  provider: deepseek\ncompression: false\n" ).is_err() );
		assert!( convert( "model:\n  provider: openai\n" ).is_err() );
		assert!( convert( "model:\n  default: \"\"\n  provider: openai\n" ).is_err() );
		assert!( convert( "model:\n  default: test\n  provider: openai\n  base_url: \"\"\n" ).is_err() );
		assert!( convert( "model:\n  default: test\n  provider: openai\n  api_mode: openai-chat\n" ).is_ok() );
	}
	#[ test ]
	fn dry_run_does_not_write_and_existing_destination_is_preserved() {
		let root = std::env::temp_dir().join( format!( "hermes-config-import-{}", uuid::Uuid::new_v4() ) );
		if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
		let source = root.join( "config.yaml" );
		let output = root.join( "rust-config.toml" );
		if let Err( error ) = std::fs::write( &source, "model:\n  default: test\n  base_url: http://127.0.0.1:1/v1\n" ) { panic!( "{error}" ); }
		assert!( import_legacy_config( &source, &output, false ).is_ok() );
		assert!( !output.exists() );
		assert!( import_legacy_config( &source, &output, true ).is_ok() );
		let before = match std::fs::read( &output ) { Ok( bytes ) => bytes, Err( error ) => panic!( "{error}" ) };
		assert!( import_legacy_config( &source, &output, true ).is_err() );
		let after = match std::fs::read( &output ) { Ok( bytes ) => bytes, Err( error ) => panic!( "{error}" ) };
		assert_eq!( before, after );
		let resolved = match std::fs::canonicalize( &root ) { Ok( path ) => path, Err( error ) => panic!( "{error}" ) };
		let parent = match std::fs::canonicalize( std::env::temp_dir() ) { Ok( path ) => path, Err( error ) => panic!( "{error}" ) };
		assert_eq!( resolved.parent(), Some( parent.as_path() ) );
		assert!( matches!( resolved.file_name(), Some( name ) if name.to_string_lossy().starts_with( "hermes-config-import-" ) ) );
		if let Err( error ) = std::fs::remove_dir_all( resolved ) { panic!( "{error}" ); }
	}
}
