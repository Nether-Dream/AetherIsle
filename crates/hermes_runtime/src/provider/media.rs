//! ::  Project Path  ->  AetherIsle :: crates/hermes_runtime/src/provider/media.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-30
//! 只裁剪本次请求。完整工具输出、用户原件和工具调用 ID 始终留在原会话。
use std::borrow::Cow;
use hermes_core::{ InputAttachment, Message, ToolMedia, ToolPart };
use serde_json::{ Value, json };
use super::{ ProviderProtocol, wire };

struct Budget { left: usize, bytes: usize }

impl Budget {
	fn take( &mut self, file: &InputAttachment ) -> bool {
		if self.left == 0 || file.data().len() > self.bytes { return false; }
		self.left -= 1;
		self.bytes -= file.data().len();
		true
	}
}

// 最新图片优先，随后恢复原顺序。没有显式视觉能力时不替工具主动发送图片。
// 用户自己提交的图片仍服从原有能力校验，明确不支持时只省略历史中的图片。
pub(super) fn history( messages: &[ Message ], image: Option< bool > ) -> impl Iterator< Item = ( Cow< '_, Message >, Option< ToolMedia > ) > {
	let mut budget = Budget { left: 8, bytes: 3 * 1024 * 1024 };
	let mut rows = Vec::with_capacity( messages.len() );
	for original in messages.iter().rev() {
		let mut message = Cow::Borrowed( original );
		let mut media = None;
		match original {
			Message::UserRich { content, attachments } => {
				let mut keep = Vec::new();
				for file in attachments.iter().rev() {
					if !matches!( file, InputAttachment::Image { .. } ) || ( image != Some( false ) && budget.take( file ) ) {
						keep.push( file );
					}
				}
				if keep.len() != attachments.len() {
					let content = format!( "{content}\n[本次请求省略 {} 张历史图片，原图仍在会话中]", attachments.len() - keep.len() );
					message = Cow::Owned( if keep.is_empty() { Message::User { content } } else {
						Message::UserRich { content, attachments: keep.into_iter().rev().cloned().collect() }
					} );
				}
			},
			Message::Tool { content, .. } => {
				if let Some( mut result ) = ToolMedia::parse( content ) {
					for part in result.parts.iter_mut().rev() {
						if let ToolPart::Image( file ) = part {
							let note = if image != Some( true ) { "[模型未启用工具图片，原图保存在会话中]" }
								else if !budget.take( file ) { "[本次请求省略较早的工具图片，原图保存在会话中]" }
								else { continue; };
							*part = ToolPart::Text( note.into() );
						}
					}
					media = Some( result );
				}
			},
			_ => (),
		}
		rows.push( ( message, media ) );
	}
	rows.into_iter().rev()
}

// 三种可直接在工具结果中混排图文的协议。普通文本保持原协议格式。
pub(super) fn native( content: &str, media: Option< ToolMedia >, protocol: ProviderProtocol ) -> Value {
	let Some( media ) = media else {
		return if protocol == ProviderProtocol::BedrockConverse { json!( [ { "text": content } ] ) } else { json!( content ) };
	};
	let mut blocks = Vec::new();
	for part in media.parts {
		let text = match part {
			ToolPart::Text( text ) => text,
			ToolPart::Image( file ) => match wire::attachment( &file, protocol ) {
				Ok( block ) => { blocks.push( block ); continue; },
				Err( _ ) => "[工具图片格式无效]".into(),
			},
		};
		if text.is_empty() { continue; }
		blocks.push( match protocol {
			ProviderProtocol::Anthropic => json!( { "type": "text", "text": text } ),
			ProviderProtocol::Responses => json!( { "type": "input_text", "text": text } ),
			_ => json!( { "text": text } ),
		} );
	}
	Value::Array( blocks )
}

// Chat 的 tool 角色只放文字，等同一组调用全部配对后，再按调用 ID 补发图片。
// Gemini 则把二进制块放进对应 functionResponse.parts，不混进 result 文本。
pub(super) fn split( media: ToolMedia, protocol: ProviderProtocol, call: &str, files: &mut Vec< Value > ) -> String {
	let mut lines = Vec::new();
	let mut index = 0;
	for part in media.parts {
		match part {
			ToolPart::Text( text ) => lines.push( text ),
			ToolPart::Image( file ) => match wire::attachment( &file, protocol ) {
				Ok( image ) => {
					index += 1;
					let label = format!( "[工具图片 {call} · {index}]" );
					if protocol == ProviderProtocol::ChatCompletions { files.push( json!( { "type": "text", "text": label } ) ); }
					files.push( image );
					lines.push( label );
				},
				Err( _ ) => lines.push( "[工具图片格式无效]".into() ),
			},
		}
	}
	lines.join( "\n" )
}
