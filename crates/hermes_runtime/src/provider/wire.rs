//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/wire.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:12:00 Mon

use std::collections::{ BTreeMap, BTreeSet };
use base64::Engine;
use hermes_core::{ AgentError, InputAttachment, Message, ModelUsage, ToolCall };
use serde_json::{ Value, json };
use super::{ OpenAiProvider, ProviderProtocol, MAX_TOOL_ARGUMENT_BYTES };

pub fn error( text: &str ) -> AgentError { AgentError::Provider( text.into() ) }
pub fn parse( text: &str ) -> Result< Value, AgentError > { match serde_json::from_str( text ) { Ok( value ) => Ok( value ), Err( _ ) => Err( error( "模型事件 JSON 无效" ) ) } }
pub fn string< 'a >( value: &'a Value, field: &str ) -> Result< &'a str, AgentError > { match value.get( field ).and_then( Value::as_str ) { Some( text ) => Ok( text ), None => Err( error( &format!( "模型协议字段 {field} 缺失或不是字符串" ) ) ) } }
pub fn array< 'a >( value: &'a Value, field: &str ) -> Result< &'a Vec< Value >, AgentError > { match value.get( field ).and_then( Value::as_array ) { Some( array ) => Ok( array ), None => Err( error( &format!( "模型协议字段 {field} 缺失或不是数组" ) ) ) } }
pub fn text_or_empty( value: &Value ) -> String { match value.as_str() { Some( text ) => text.into(), None => String::new() } }

pub fn validate_history( messages: &[ Message ] ) -> Result< (), AgentError > {
	let mut pending = BTreeMap::new();
	let mut seen = BTreeSet::new();
	for message in messages {
		match message {
			Message::Tool { tool_call_id, name, .. } => match pending.remove( tool_call_id ) {
				Some( expected ) if expected == *name => {},
				_ => return Err( error( "历史工具结果与待完成调用的 ID/名称不匹配" ) ),
			},
			_ => {
				if !pending.is_empty() { return Err( error( "历史工具调用尚无完整结果，不能继续发送其他消息" ) ); }
				for call in message.tool_calls() {
					if call.id.is_empty() || call.name.is_empty() || !seen.insert( call.id.clone() ) { return Err( error( "历史工具调用 ID 为空或重复" ) ); }
					pending.insert( call.id.clone(), call.name.clone() );
				}
			},
		}
	}
	if !pending.is_empty() { return Err( error( "历史末尾存在没有结果的工具调用" ) ); }
	Ok( () )
}

pub fn tool( id: &str, name: &str, arguments: Value ) -> Result< ToolCall, AgentError > {
	if id.is_empty() || name.is_empty() { return Err( error( "模型工具调用缺少 ID 或名称" ) ); }
	if id.len() > 256 || name.len() > 256 || arguments.to_string().len() > MAX_TOOL_ARGUMENT_BYTES { return Err( AgentError::LimitExceeded( "工具调用数据过大".into() ) ); }
	Ok( ToolCall { id: id.into(), name: name.into(), arguments } )
}

pub fn tools_unique( calls: &[ ToolCall ] ) -> Result< (), AgentError > {
	if calls.len() > 64 { return Err( AgentError::LimitExceeded( "单次回复工具调用超过 64".into() ) ); }
	let mut ids = BTreeSet::new();
	for call in calls { if !ids.insert( &call.id ) { return Err( error( "模型返回重复工具调用 ID" ) ); } }
	Ok( () )
}

pub fn bound( issuer: &str, model: &str, provider: &OpenAiProvider ) -> Result< (), AgentError > {
	if issuer != provider.endpoint || model != provider.model { return Err( AgentError::InvalidInput( "历史推理块属于其他模型或服务地址；请切回原配置或开始新会话，不能跨服务转发签名/密文".into() ) ); }
	Ok( () )
}

pub fn attachment( attachment: &InputAttachment, protocol: ProviderProtocol ) -> Result< Value, AgentError > {
	let data = attachment.data();
	if data.is_empty() || data.len() > 12 * 1024 * 1024 || base64::engine::general_purpose::STANDARD.decode( data ).is_err() { return Err( AgentError::InvalidInput( "附件必须是非空且不超过 12 MiB 的 base64 数据".into() ) ); }
	match attachment {
		InputAttachment::Text { .. } => Err( AgentError::InvalidInput( "文字附件需要先由运行时提取正文".into() ) ),
		InputAttachment::Video { mime_type, data, .. } => {
			if protocol != ProviderProtocol::Gemini { return Err( AgentError::InvalidInput( "当前接口不支持视频输入，请选择可读视频的 Gemini 接口或移除视频".into() ) ); }
			if !matches!( mime_type.as_str(), "video/mp4" | "video/webm" | "video/quicktime" ) { return Err( AgentError::InvalidInput( "视频请使用 MP4、WebM 或 MOV".into() ) ); }
			Ok( json!( { "inlineData": { "mimeType": mime_type, "data": data } } ) )
		},
		InputAttachment::Image { mime_type, data } => {
			if !matches!( mime_type.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp" ) { return Err( AgentError::InvalidInput( "图片只支持 PNG/JPEG/GIF/WebP MIME".into() ) ); }
			match protocol {
				ProviderProtocol::ChatCompletions => Ok( json!( { "type": "image_url", "image_url": { "url": format!( "data:{mime_type};base64,{data}" ) } } ) ),
				ProviderProtocol::Anthropic => Ok( json!( { "type": "image", "source": { "type": "base64", "media_type": mime_type, "data": data } } ) ),
				ProviderProtocol::Responses => Ok( json!( { "type": "input_image", "image_url": format!( "data:{mime_type};base64,{data}" ) } ) ),
				ProviderProtocol::Gemini => Ok( json!( { "inlineData": { "mimeType": mime_type, "data": data } } ) ),
				ProviderProtocol::BedrockConverse => Ok( json!( { "image": { "format": mime_type.trim_start_matches( "image/" ), "source": { "bytes": data } } } ) ),
			}
		},
		InputAttachment::Audio { format, data } => {
			if protocol == ProviderProtocol::Gemini && matches!( format.as_str(), "wav" | "mp3" ) { return Ok( json!( { "inlineData": { "mimeType": if format == "mp3" { "audio/mpeg" } else { "audio/wav" }, "data": data } } ) ); }
			if protocol != ProviderProtocol::ChatCompletions || !matches!( format.as_str(), "wav" | "mp3" ) { return Err( AgentError::InvalidInput( "音频输入需要支持 WAV 或 MP3 的 Chat Completions 或 Gemini 模型".into() ) ); }
			Ok( json!( { "type": "input_audio", "input_audio": { "data": data, "format": format } } ) )
		},
		InputAttachment::Document { mime_type, name, data } => {
			if mime_type != "application/pdf" || name.is_empty() || name.len() > 256 { return Err( AgentError::InvalidInput( "原生文档输入仅支持带文件名（1..256 字节）的 PDF".into() ) ); }
			match protocol {
				ProviderProtocol::Gemini => Ok( json!( { "inlineData": { "mimeType": mime_type, "data": data } } ) ),
				ProviderProtocol::BedrockConverse => Ok( json!( { "document": { "format": "pdf", "name": "User document", "source": { "bytes": data } } } ) ),
				ProviderProtocol::Anthropic => Ok( json!( { "type": "document", "title": name, "source": { "type": "base64", "media_type": mime_type, "data": data } } ) ),
				ProviderProtocol::Responses => Ok( json!( { "type": "input_file", "filename": name, "file_data": format!( "data:{mime_type};base64,{data}" ) } ) ),
				ProviderProtocol::ChatCompletions => Err( AgentError::InvalidInput( "当前 Chat Completions 适配器不发送原生文档；请使用文档工具提取内容或选择支持 PDF 的协议/模型".into() ) ),
			}
		},
	}
}

pub fn usage( value: &Value, protocol: ProviderProtocol ) -> Option< ModelUsage > {
	if !value.is_object() { return None; }
	let ( input, output, cached, created, reasoning ) = match protocol {
		ProviderProtocol::Gemini => return Some( super::gemini::usage( value ) ),
		ProviderProtocol::BedrockConverse => return Some( super::bedrock::usage( value ) ),
		ProviderProtocol::ChatCompletions => {
			let cached = match value[ "prompt_tokens_details" ][ "cached_tokens" ].as_u64() { Some( count ) => Some( count ), None => value[ "prompt_cache_hit_tokens" ].as_u64() };
			( value[ "prompt_tokens" ].as_u64(), value[ "completion_tokens" ].as_u64(), cached, None, value[ "completion_tokens_details" ][ "reasoning_tokens" ].as_u64() )
		},
		ProviderProtocol::Responses => ( value[ "input_tokens" ].as_u64(), value[ "output_tokens" ].as_u64(), value[ "input_tokens_details" ][ "cached_tokens" ].as_u64(), None, value[ "output_tokens_details" ][ "reasoning_tokens" ].as_u64() ),
		ProviderProtocol::Anthropic => {
			let cached = value[ "cache_read_input_tokens" ].as_u64();
			let created = value[ "cache_creation_input_tokens" ].as_u64();
			let input = match value[ "input_tokens" ].as_u64() { Some( count ) => { let cached = match cached { Some( value ) => value, None => 0 }; let created = match created { Some( value ) => value, None => 0 }; match count.checked_add( cached ) { Some( count ) => count.checked_add( created ), None => None } }, None => None };
			( input, value[ "output_tokens" ].as_u64(), cached, created, None )
		},
	};
	let cost = value.get( "cost" ).and_then( super::pricing::reported_cost );
	if input.is_none() && output.is_none() && cached.is_none() && created.is_none() && reasoning.is_none() && cost.is_none() { return None; }
	Some( ModelUsage { input_tokens: input, output_tokens: output, cached_input_tokens: cached, cache_creation_input_tokens: created, reasoning_tokens: reasoning, cost } )
}
