//! ::  Project Path  ->  AetherIsle :: crates/app/src/transcript.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:55:34 Mon

use aetherisle_core::{ AgentError, Message };
use serde::Deserialize;
use serde_json::Value;

#[ path = "export_redaction.rs" ]
mod redaction;

pub fn render_export( archive: &Value, format: Format, redact: bool ) -> Result< Vec< u8 >, AgentError > {
	if !redact { return render( archive, format ); }
	let copy = match redaction::copy( archive ) { Ok( value ) => value, Err( error ) => return Err( error ) }; render( &copy, format )
}

#[ derive( Clone, Copy, Default, Deserialize, clap::ValueEnum ) ]
#[ serde( rename_all = "lowercase" ) ]
pub enum Format { #[ default ] Json, Md, Html }
impl Format {
	pub fn extension( self ) -> &'static str { match self { Self::Json => "json", Self::Md => "md", Self::Html => "html" } }
	pub fn content_type( self ) -> &'static str { match self { Self::Json => "application/json", Self::Md => "text/markdown; charset=utf-8", Self::Html => "text/html; charset=utf-8" } }
	pub fn from_path( path: &std::path::Path ) -> Result< Self, AgentError > { match path.extension().and_then( |value| value.to_str() ) { Some( value ) if value.eq_ignore_ascii_case( "json" ) => Ok( Self::Json ), Some( value ) if value.eq_ignore_ascii_case( "md" ) => Ok( Self::Md ), Some( value ) if value.eq_ignore_ascii_case( "html" ) => Ok( Self::Html ), _ => Err( AgentError::InvalidInput( "导出文件扩展名须为.json、.md或.html".into() ) ) } }
}
fn escape( value: &str ) -> String { value.replace( '&', "&amp;" ).replace( '<', "&lt;" ).replace( '>', "&gt;" ).replace( '"', "&quot;" ) }

pub fn render( archive: &Value, format: Format ) -> Result< Vec< u8 >, AgentError > {
	if matches!( format, Format::Json ) { return match serde_json::to_vec_pretty( archive ) { Ok( value ) if value.len() <= 64 * 1024 * 1024 => Ok( value ), Ok( _ ) => Err( AgentError::LimitExceeded( "会话导出超过64MiB".into() ) ), Err( error ) => Err( AgentError::Storage( error.to_string() ) ) }; }
	let title = match archive[ "session" ][ "title" ].as_str() { Some( value ) => value, None => "未命名会话" };
	let messages: Vec< Message > = match serde_json::from_value( archive[ "messages" ].clone() ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
	let html = matches!( format, Format::Html );
	let mut document = if html { include_str!( concat!( env!( "OUT_DIR" ), "/export-template.html" ) ).replace( "{{TITLE}}", &escape( title ) ) } else { format!( "# {}\n\n", title.replace( [ '\n', '\r' ], " " ) ) };
	let redacted = archive[ "redaction" ][ "applied" ] == true;
	if redacted { let notice = "此副本已按已知规则隐藏密钥，并省略附件原文；自定义秘密和个人信息仍需自行检查。"; document.push_str( &if html { format!( "<p>{notice}</p>\n" ) } else { format!( "{notice}\n\n" ) } ); }
	for message in &messages {
		let role = match message { Message::User { .. } | Message::UserRich { .. } => "你", Message::Assistant { .. } | Message::AssistantRich { .. } => "智能体", Message::Tool { name, .. } => name, Message::System { .. } => "系统资料" };
		let mut text = match message {
			Message::Tool { content, .. } => match aetherisle_core::ToolMedia::parse( content ) {
				Some( media ) => media.text(), None => content.clone(),
			},
			_ => message.text().to_string(),
		};
		match message {
			Message::UserRich { attachments, .. } => {
				use aetherisle_core::InputAttachment;
				for attachment in attachments {
					let ( name, kind ) = match attachment {
						InputAttachment::Image { mime_type, .. } => ( "图片", mime_type.as_str() ),
						InputAttachment::Audio { format, .. } => ( "音频", format.as_str() ),
						InputAttachment::Text { name, .. } => ( name.as_str(), "已提取文字" ),
						InputAttachment::Video { name, mime_type, .. } | InputAttachment::Document { name, mime_type, .. } => ( name.as_str(), mime_type.as_str() ),
					};
					let note = if redacted { "附件原文已省略" } else { "完整附件保存在JSON导出" };
					text.push_str( &format!( "\n[附件：{name} · {kind}；{note}]" ) );
				}
			},
			Message::Assistant { tool_calls, .. } | Message::AssistantRich { tool_calls, .. } => { for call in tool_calls { text.push_str( &format!( "\n[工具 {} · {}]\n{}", call.name, call.id, call.arguments ) ); } },
			_ => {},
		}
		if html { document.push_str( &format!( "<section><h2>{}</h2><pre>{}</pre></section>\n", escape( role ), escape( &text ) ) ); } else {
			let longest = text.split( |ch| ch != '`' ).map( str::len ).max(); let length = match longest { Some( value ) => value.saturating_add( 1 ).max( 3 ), None => 3 }; let fence = "`".repeat( length );
			document.push_str( &format!( "## {}\n\n{fence}text\n{text}\n{fence}\n\n", role.replace( [ '\n', '\r' ], " " ) ) );
		}
		if document.len() > 64 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "会话导出超过64MiB".into() ) ); }
	}
	if html { document.push_str( "</html>\n" ); } Ok( document.into_bytes() )
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn transcript_preserves_literal_unicode_without_executing_html_or_closing_fences() {
		let archive = serde_json::json!( { "session": { "title": "中文 <title>" }, "messages": [ Message::User { content: "<script>alert(1)</script>\n```\n你好".into() } ] } );
		let html = match render( &archive, Format::Html ) { Ok( bytes ) => match String::from_utf8( bytes ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }, Err( error ) => panic!( "{error}" ) }; assert!( !html.contains( "<script>" ) && html.contains( "&lt;script&gt;" ) && html.contains( "你好" ) );
		let md = match render( &archive, Format::Md ) { Ok( bytes ) => match String::from_utf8( bytes ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }, Err( error ) => panic!( "{error}" ) }; assert!( md.contains( "````text" ) ); assert!( md.contains( "<script>alert(1)</script>" ) );
	}
}
