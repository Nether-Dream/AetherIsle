//! ::  Project Path  ->  AetherIsle :: crates/app/src/export_redaction.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 15:57:00 Mon

use aetherisle_core::AgentError;
use regex::{ Captures, Regex };
use serde_json::Value;
use std::sync::OnceLock;

const MASK: &str = "[redacted]";
struct Filter { credentials: Regex, private_key: Regex, assignment: Regex, authorization: Regex, url: Regex }
static FILTER: OnceLock< Result< Filter, String > > = OnceLock::new();

fn expression( text: &str ) -> Result< Regex, String > { match Regex::new( text ) { Ok( value ) => Ok( value ), Err( error ) => Err( format!( "导出脱敏规则无效：{error}" ) ) } }
impl Filter {
	fn new() -> Result< Self, String > {
		let credentials = match expression( r"\b(?:sk-[A-Za-z0-9_-](?:\.?[A-Za-z0-9_-]){9,}|(?:gh[pousr]_|github_pat_|pplx-|fal_|fc-|bb_live_|sk_live_|sk_test_|rk_live_|hf_|r8_|npm_|pypi-|dop_v1_|doo_v1_|sk_|tvly-|exa_|gsk_|syt_|retaindb_|hsk-|mem0_|brv_|ntn_|glpat-|gloas-|gldt-|glrt-|glrtr-|glcbt-|glptt-|glft-|glimt-|glagent-|glsoat-|glffct-|glwt-|GR1348941)[A-Za-z0-9_.-]{10,}|AIza[A-Za-z0-9_-]{30,}|AKIA[A-Z0-9]{16}|xox[baprs]-[A-Za-z0-9-]{10,}|xapp-\d+-[A-Za-z0-9-]{10,}|SG\.[A-Za-z0-9_.-]{10,}|gAAAA[A-Za-z0-9_=-]{20,}|am_(?:org_)?[A-Za-z0-9]{20,}|(?:xai-|fw-|fw_|fpk_)[A-Za-z0-9_-]{30,}|pk-lf-[A-Za-z0-9-]{8,}|eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+)" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let private_key = match expression( r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let assignment = match expression( r#"([A-Za-z_][A-Za-z0-9_.-]{0,127})(["']?[ \t]*[:=][ \t]*)(\[redacted\]|"[^"\r\n]*"|'[^'\r\n]*'|[^\s,;&}\]]+)"# ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let authorization = match expression( r"(?im)(\b(?:authorization|proxy-authorization)[ \t]*[:=][ \t]*)(?:Bearer|Basic)[ \t]+[^\s,;\r\n]+" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let url = match expression( r#"https?://[^\s<>"']+"# ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		Ok( Self { credentials, private_key, assignment, authorization, url } )
	}
	fn text( &self, text: &str ) -> String {
		let text = self.private_key.replace_all( text, MASK ); let text = self.credentials.replace_all( &text, MASK );
		let text = self.url.replace_all( &text, |captures: &Captures< '_ >| {
			let Some( original ) = captures.get( 0 ) else { return String::new(); };
			let mut url = match reqwest::Url::parse( original.as_str() ) { Ok( value ) => value, Err( _ ) => return original.as_str().into() }; let mut changed = false;
			if !url.username().is_empty() || url.password().is_some() { let _ = url.set_username( "redacted" ); let _ = url.set_password( None ); changed = true; }
			let pairs: Vec< ( String, String ) > = url.query_pairs().map( |( key, value )| { if sensitive( &key ) || matches!( key.to_ascii_lowercase().as_str(), "code" | "sig" | "signature" | "x-amz-signature" | "x-goog-signature" | "session" | "jwt" ) { changed = true; ( key.into_owned(), MASK.into() ) } else { ( key.into_owned(), value.into_owned() ) } } ).collect();
			if changed { if url.query().is_some() { url.query_pairs_mut().clear().extend_pairs( pairs ); } url.into() } else { original.as_str().into() }
		} );
		let text = self.authorization.replace_all( &text, "${1}[redacted]" );
		self.assignment.replace_all( &text, |captures: &Captures< '_ >| {
			let ( Some( all ), Some( name ), Some( separator ), Some( value ) ) = ( captures.get( 0 ), captures.get( 1 ), captures.get( 2 ), captures.get( 3 ) ) else { return String::new(); };
			if !sensitive( name.as_str() ) { return all.as_str().into(); }
			let masked = if value.as_str().starts_with( '"' ) { "\"[redacted]\"" } else if value.as_str().starts_with( '\'' ) { "'[redacted]'" } else { MASK };
			format!( "{}{}{masked}", name.as_str(), separator.as_str() )
		} ).into_owned()
	}
	fn value( &self, value: &Value, depth: usize, budget: &mut usize ) -> Result< Value, AgentError > {
		if depth > 64 { return Err( AgentError::LimitExceeded( "导出脱敏嵌套超过64层".into() ) ); }
		match value {
			Value::String( value ) => {
				if value.len() > *budget { return Err( AgentError::LimitExceeded( "导出脱敏文本超过64MiB".into() ) ); } *budget -= value.len();
				// Tool arguments can be a JSON string. Scrub their structured keys before rendering.
				if ( value.starts_with( '{' ) || value.starts_with( '[' ) ) && let Ok( structured @ ( Value::Object( _ ) | Value::Array( _ ) ) ) = serde_json::from_str::< Value >( value ) {
					let cleaned = match self.value( &structured, depth + 1, budget ) { Ok( value ) => value, Err( error ) => return Err( error ) };
					return match serde_json::to_string( &cleaned ) { Ok( value ) => Ok( Value::String( value ) ), Err( error ) => Err( AgentError::Storage( error.to_string() ) ) };
				}
				Ok( Value::String( self.text( value ) ) )
			},
			Value::Object( fields ) => {
				let mut copy = serde_json::Map::new(); let attachment = matches!( fields.get( "type" ).and_then( Value::as_str ), Some( "image" | "audio" | "video" | "document" | "text" ) ) && fields.contains_key( "data" );
				for ( name, value ) in fields {
					let value = if sensitive( name ) || attachment && matches!( name.as_str(), "data" | "text" ) { Value::String( MASK.into() ) } else { match self.value( value, depth + 1, budget ) { Ok( value ) => value, Err( error ) => return Err( error ) } };
					copy.insert( self.text( name ), value );
				} Ok( Value::Object( copy ) )
			},
			Value::Array( values ) => { let mut copy = Vec::with_capacity( values.len() ); for value in values { match self.value( value, depth + 1, budget ) { Ok( value ) => copy.push( value ), Err( error ) => return Err( error ) } } Ok( Value::Array( copy ) ) },
			_ => Ok( value.clone() ),
		}
	}
}

fn sensitive( name: &str ) -> bool {
	let normalized = name.to_ascii_lowercase().replace( [ '-', '.', ' ' ], "_" );
	normalized.split( '_' ).any( |part| matches!( part, "password" | "passwd" | "passphrase" | "secret" | "token" | "apikey" | "credential" | "authorization" | "cookie" | "auth" | "key" ) )
}

pub(super) fn copy( archive: &Value ) -> Result< Value, AgentError > {
	let filter = match FILTER.get_or_init( Filter::new ) { Ok( value ) => value, Err( error ) => return Err( AgentError::InvalidInput( error.clone() ) ) };
	let mut budget = 64 * 1024 * 1024; let mut copy = match filter.value( archive, 0, &mut budget ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if let Value::Object( fields ) = &mut copy { fields.insert( "redaction".into(), serde_json::json!( { "applied": true, "attachments_omitted": true, "notice": "按已知密钥、认证字段和URL规则隐藏；不能保证识别所有个人信息或自定义秘密。原始会话未修改。" } ) ); } Ok( copy )
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn secret_export_scrubs_nested_arguments_urls_headers_and_attachments_without_mutation() {
		let archive = serde_json::json!( { "session": { "title": "key sk-abcdefghijk1234567890" }, "messages": [ { "content": "Authorization: Bearer opaque-value\nhttps://user:password@example.test/?%61ccess_token=opaque-url&keep=yes\nAPI_KEY=\"secret-with-spaces value\"\n-----BEGIN PRIVATE KEY-----\nprivate-material\n-----END PRIVATE KEY-----", "arguments": "{\"password\":\"opaque-json\",\"count\":4}", "attachments": [ { "type": "image", "mime_type": "image/png", "data": "opaque-base64" } ] } ] } );
		let before = archive.to_string(); let result = match copy( &archive ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let result = result.to_string();
		for private in [ "sk-abcdefghijk1234567890", "opaque-value", "opaque-url", "secret-with-spaces", "private-material", "opaque-json", "opaque-base64", "user:password" ] { assert!( !result.contains( private ), "unmasked fixture: {private}" ); }
		assert!( result.contains( "keep=yes" ) ); assert_eq!( before, archive.to_string() ); assert!( result.contains( "redaction" ) );
	}
	#[ test ]
	fn redaction_omits_both_attachment_bytes_and_extracted_text() {
		let original = serde_json::json!( { "text": "问题", "attachments": [
			{ "type": "text", "name": "报告.docx", "data": "private-archive", "text": "private-body" },
			{ "type": "video", "name": "视频.mp4", "data": "private-video" }
		] } );
		let cleaned = match copy( &original ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		assert!( !cleaned.to_string().contains( "private-" ) );
		assert_eq!( cleaned["text"], "问题" );
		assert_eq!( cleaned["attachments"][0]["name"], "报告.docx" );
		assert_eq!( original["attachments"][0]["text"], "private-body" );
	}
	#[ test ]
	fn secret_export_keeps_regular_fields_and_is_idempotent() {
		let archive = serde_json::json!( { "keyboard": "value", "monkey": "banana", "content": "普通文本 count=7\nhttps://example.test/?page=2", "access_token": "opaque" } );
		let cleaned = match copy( &archive ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		assert_eq!( cleaned[ "keyboard" ], "value" ); assert_eq!( cleaned[ "content" ], archive[ "content" ] ); assert_eq!( cleaned[ "access_token" ], MASK );
		assert_eq!( match copy( &cleaned ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }, cleaned );
	}
}
