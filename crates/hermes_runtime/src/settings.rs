//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/settings.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 11:05:00 Mon

use std::{ fs::OpenOptions, io::{ Read, Write }, path::PathBuf };
use hermes_core::AgentError;
use serde_json::{ Value, json };
use crate::{ ModelRecord, OpenAiProvider, RuntimeConfig };

pub struct SettingsService { home: PathBuf }
pub(crate) struct PreparedSettings { _lock: std::fs::File, home: PathBuf, path: PathBuf, before: String, pub(crate) source: String }
impl SettingsService {
	pub fn new( home: PathBuf ) -> Self { Self { home } }
	pub fn presets() -> Value { match serde_json::to_value( crate::PROVIDERS ) { Ok( value ) => value, Err( _ ) => json!( [] ) } }
	pub fn read( &self ) -> Result< Value, AgentError > {
		let text = match read( &self.home.join( "rust-config.toml" ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let document: toml::Value = match toml::from_str( &text ) { Ok( value ) => value, Err( _ ) => return Err( error( "现有配置不是有效 TOML；未显示正文" ) ) };
		let mut value = match serde_json::to_value( document ) { Ok( value ) => value, Err( _ ) => return Err( error( "无法转换配置" ) ) };
		redact( &mut value ); Ok( json!( { "settings": value, "restart_required": false, "secrets_included": false } ) )
	}
	pub fn apply( &self, patch: Value ) -> Result< Value, AgentError > {
		let prepared = match self.prepare( patch ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Err( error ) = prepared.commit( true ) { return Err( error ); }
		Ok( json!( { "saved": true, "restart_required": true, "message": "配置已保存；当前 CLI 可用 /config reload 刷新模型连接，工具等配置需重启。" } ) )
	}
	pub(crate) fn prepare( &self, patch: Value ) -> Result< PreparedSettings, AgentError > {
		let object = match patch.as_object() { Some( value ) if value.len() <= 32 => value, _ => return Err( error( "设置补丁须为不超过 32 个顶层字段的对象" ) ) };
		for key in object.keys() { if !matches!( key.as_str(), "model" | "base_url" | "api_key_env" | "provider" | "allow_shell" | "max_tool_rounds" | "request_timeout_seconds" | "system_prompt" | "compression" | "local_models" | "web_tools" | "skills" | "tools" | "bridge" | "moa" ) { return Err( error( "设置补丁包含不可修改的顶层字段" ) ); } }
		if patch.to_string().len() > 512 * 1024 || contains_secret( &patch ) { return Err( error( "设置补丁过大或含明文凭据字段；凭据请使用登录或环境变量" ) ); }
		if let Err( cause ) = std::fs::create_dir_all( &self.home ) { return Err( AgentError::Io( cause.to_string() ) ); }
		let lock = match OpenOptions::new().create( true ).truncate( false ).read( true ).write( true ).open( self.home.join( ".settings.lock" ) ) { Ok( value ) => value, Err( _ ) => return Err( error( "无法创建设置锁" ) ) };
		if fs2::FileExt::try_lock_exclusive( &lock ).is_err() { return Err( error( "另一项设置修改正在进行，请稍后重试" ) ); }
		let path = self.home.join( "rust-config.toml" ); let before = match read( &path ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let mut document = match parse( &before ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Err( error ) = merge( document.as_item_mut(), &patch, 0 ) { return Err( error ); }
		let after = document.to_string();
		if let Err( error ) = crate::config::validate_file_text( &after ) { return Err( error ); }
		Ok( PreparedSettings { _lock: lock, home: self.home.clone(), path, before, source: after } )
	}
	pub async fn models( &self, refresh: bool ) -> Result< Vec< ModelRecord >, AgentError > {
		let config = match RuntimeConfig::load( Some( self.home.clone() ), None, None, None ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let provider = match OpenAiProvider::new( &config ) { Ok( value ) => value, Err( error ) => return Err( error ) }; provider.list_models( refresh ).await
	}
}

impl PreparedSettings {
	pub(crate) fn commit( self, save: bool ) -> Result< (), AgentError > {
		match read( &self.path ) { Ok( current ) if current == self.before => {}, _ => return Err( error( "配置在修改过程中发生变化；未覆盖外部修改" ) ) }
		if !save { return Ok( () ); }
		let temporary = self.home.join( format!( ".settings-{}.tmp", uuid::Uuid::new_v4() ) );
		let mut file = match OpenOptions::new().create_new( true ).write( true ).open( &temporary ) { Ok( value ) => value, Err( _ ) => return Err( error( "无法创建配置临时文件" ) ) };
		let written = file.write_all( self.source.as_bytes() ).and_then( |()| file.sync_all() ); drop( file );
		if written.is_err() { let _ = std::fs::remove_file( &temporary ); return Err( error( "写入配置临时文件失败" ) ); }
		match read( &self.path ) { Ok( current ) if current == self.before => {}, _ => { let _ = std::fs::remove_file( &temporary ); return Err( error( "配置在修改过程中发生变化；未覆盖外部修改" ) ); } }
		if std::fs::rename( &temporary, &self.path ).is_err() { let _ = std::fs::remove_file( &temporary ); return Err( error( "原子替换配置失败；旧配置保留" ) ); }
		Ok( () )
	}
}

fn error( value: &str ) -> AgentError { AgentError::InvalidInput( value.into() ) }
fn read( path: &std::path::Path ) -> Result< String, AgentError > {
	let file = match std::fs::File::open( path ) { Ok( value ) => value, Err( error ) if error.kind() == std::io::ErrorKind::NotFound => return Ok( String::new() ), Err( _ ) => return Err( error( "无法读取配置文件" ) ) }; let mut text = String::new();
	if file.take( 1024 * 1024 + 1 ).read_to_string( &mut text ).is_err() || text.len() > 1024 * 1024 { return Err( error( "配置文件不是 UTF-8 或超过 1 MiB" ) ); } Ok( text )
}
fn parse( text: &str ) -> Result< toml_edit::DocumentMut, AgentError > { match text.trim_start_matches( '\u{feff}' ).parse::< toml_edit::DocumentMut >() { Ok( value ) => Ok( value ), Err( _ ) => Err( error( "现有配置不是有效 TOML；未显示正文" ) ) } }
fn item( value: &Value ) -> Result< toml_edit::Item, AgentError > {
	let value = match toml::Value::try_from( json!( { "value": value } ) ) { Ok( value ) => value, Err( _ ) => return Err( error( "配置值不能转换为 TOML" ) ) };
	let source = match toml::to_string( &value ) { Ok( value ) => value, Err( _ ) => return Err( error( "配置值不能转换为 TOML" ) ) }; let mut document = match parse( &source ) { Ok( value ) => value, Err( error ) => return Err( error ) }; match document.as_table_mut().remove( "value" ) { Some( item ) => Ok( item ), None => Err( error( "配置值缺失" ) ) }
}
fn merge( document: &mut toml_edit::Item, patch: &Value, depth: usize ) -> Result< (), AgentError > {
	if depth > 16 { return Err( error( "配置嵌套超过 16 层" ) ); }
	if let Some( object ) = patch.as_object() {
		if object.contains_key( "type" ) { *document = match item( patch ) { Ok( value ) => value, Err( error ) => return Err( error ) }; return Ok( () ); }
		if !document.is_table_like() { *document = toml_edit::Item::Table( toml_edit::Table::new() ); } let target = match document.as_table_like_mut() { Some( value ) => value, None => return Err( error( "配置映射无效" ) ) };
		for ( key, value ) in object {
			if value.is_null() { target.remove( key ); continue; }
			if !target.contains_key( key ) { target.insert( key, toml_edit::value( "" ) ); }
			let entry = match target.get_mut( key ) { Some( value ) => value, None => return Err( error( "配置字段无法插入" ) ) };
			if let Err( error ) = merge( entry, value, depth + 1 ) { return Err( error ); }
		}
	} else { let decoration = document.as_value().map( |value| value.decor().clone() ); *document = match item( patch ) { Ok( value ) => value, Err( error ) => return Err( error ) }; if let ( Some( value ), Some( decoration ) ) = ( document.as_value_mut(), decoration ) { *value.decor_mut() = decoration; } } Ok( () )
}
fn secret_key( key: &str ) -> bool { matches!( key.to_ascii_lowercase().as_str(), "api_key" | "access_token" | "refresh_token" | "client_secret" | "private_key" | "authorization" | "x-api-key" | "api-key" | "cookie" | "password" | "secret" | "token" ) }
pub(crate) fn contains_secret( value: &Value ) -> bool { match value { Value::Object( fields ) => fields.iter().any( |( name, value )| secret_key( name ) || contains_secret( value ) ), Value::Array( values ) => values.iter().any( contains_secret ), _ => false } }
fn redact( value: &mut Value ) { match value { Value::Object( fields ) => for ( name, value ) in fields { if secret_key( name ) { *value = json!( "[redacted]" ); } else { redact( value ); } }, Value::Array( values ) => for value in values { redact( value ); }, _ => {} } }

#[ cfg( test ) ]
mod tests {
	use super::*;
	fn directory() -> PathBuf { let path = std::env::temp_dir().join( format!( "hermes-settings-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &path ) { panic!( "{error}" ); } path }
	#[ test ]
	fn settings_patch_preserves_comments_order_and_unrelated_tables() {
		let home = directory(); let path = home.join( "rust-config.toml" ); let before = "# Keep the original heading\nmodel = 'fixture' # model comment\nbase_url = 'http://127.0.0.1:1/v1'\n\n[provider]\nprotocol = 'chat_completions'\n# keep this output setting\nmax_output_tokens = 1234\n\n[compression]\nenabled = false\n";
		if let Err( error ) = std::fs::write( &path, before ) { panic!( "{error}" ); } let service = SettingsService::new( home.clone() );
		if let Err( error ) = service.apply( json!( { "model": "replacement", "provider": { "max_retries": 1 } } ) ) { panic!( "{error}" ); }
		let after = match std::fs::read_to_string( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( after.starts_with( "# Keep the original heading\nmodel = \"replacement\" # model comment\nbase_url = 'http://127.0.0.1:1/v1'" ) ); assert!( after.contains( "# keep this output setting\nmax_output_tokens = 1234" ) ); assert!( after.contains( "[compression]\nenabled = false" ) );
		let current = after.clone(); assert!( service.apply( json!( { "provider": { "max_retries": 100 } } ) ).is_err() ); assert!( service.apply( json!( { "provider": { "api_key": "secret-fixture" } } ) ).is_err() ); assert!( matches!( std::fs::read_to_string( &path ), Ok( value ) if value == current ) ); if let Err( error ) = std::fs::remove_dir_all( home ) { panic!( "{error}" ); }
	}
	#[ test ]
	fn auth_variant_replacement_clears_stale_fields_and_secrets_are_not_returned() {
		let home = directory(); let path = home.join( "rust-config.toml" ); if let Err( error ) = std::fs::write( &path, "model='fixture'\n[provider.auth]\ntype='api_key'\nenv='OLD_ENV'\nheader='x-api-key'\n" ) { panic!( "{error}" ); }
		let service = SettingsService::new( home.clone() ); if let Err( error ) = service.apply( json!( { "provider": { "auth": { "type": "oauth", "provider": "openai-codex", "token_file": "fake.json" } } } ) ) { panic!( "{error}" ); }
		let after = match std::fs::read_to_string( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !after.contains( "OLD_ENV" ) ); assert!( !after.contains( "x-api-key" ) );
		if let Err( error ) = std::fs::write( &path, "api_key='secret-fixture'\n" ) { panic!( "{error}" ); } let view = match service.read() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !view.to_string().contains( "secret-fixture" ) ); if let Err( error ) = std::fs::remove_dir_all( home ) { panic!( "{error}" ); }
	}
}
