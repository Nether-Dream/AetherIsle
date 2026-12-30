//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/anthropic.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:20:00 Mon

use std::collections::BTreeMap;
use hermes_core::{ AgentError, Message, ModelResponse, ReasoningBlock, ToolSpec };
use serde_json::{ Value, json };
use super::{ CacheTtl, OpenAiProvider, ProviderProtocol, MAX_TOOL_ARGUMENT_BYTES, wire };

pub fn request( provider: &OpenAiProvider, messages: &[ Message ], tools: &[ ToolSpec ] ) -> Result< Value, AgentError > {
	let mut system = Vec::new();
	let mut output: Vec< Value > = Vec::new();
	for ( row, media ) in super::media::history( messages, provider.options.capabilities.image ) {
		let message = row.as_ref();
		let ( role, mut parts ) = match message {
			Message::System { content } => { if !content.is_empty() { system.push( json!( { "type": "text", "text": content } ) ); } continue; },
			Message::User { content } => ( "user", vec![ json!( { "type": "text", "text": content } ) ] ),
			Message::UserRich { content, attachments } => {
				let mut parts = Vec::new();
				if !content.is_empty() { parts.push( json!( { "type": "text", "text": content } ) ); }
				for attachment in attachments { match wire::attachment( attachment, ProviderProtocol::Anthropic ) { Ok( part ) => parts.push( part ), Err( error ) => return Err( error ) } }
				( "user", parts )
			},
			Message::Assistant { content, .. } | Message::AssistantRich { content, .. } => {
				let mut parts = Vec::new();
				if let Message::AssistantRich { reasoning, .. } = message {
					for block in reasoning {
						let item = match block {
							ReasoningBlock::Anthropic { issuer, model, text, signature } => { if let Err( error ) = wire::bound( issuer, model, provider ) { return Err( error ); } json!( { "type": "thinking", "thinking": text, "signature": signature } ) },
							ReasoningBlock::AnthropicRedacted { issuer, model, data } => { if let Err( error ) = wire::bound( issuer, model, provider ) { return Err( error ); } json!( { "type": "redacted_thinking", "data": data } ) },
							_ => return Err( wire::error( "Anthropic 不能重放其他协议的推理块；请开始新会话" ) ),
						};
						parts.push( item );
					}
				}
				if !content.is_empty() { parts.push( json!( { "type": "text", "text": content } ) ); }
				for call in message.tool_calls() { parts.push( json!( { "type": "tool_use", "id": call.id, "name": call.name, "input": call.arguments } ) ); }
				( "assistant", parts )
			},
			Message::Tool { tool_call_id, content, is_error, .. } => ( "user", vec![ json!( { "type": "tool_result", "tool_use_id": tool_call_id, "content": super::media::native( content, media, ProviderProtocol::Anthropic ), "is_error": is_error } ) ] ),
		};
		if let Some( last ) = output.last_mut() && last[ "role" ].as_str() == Some( role ) && let Some( content ) = last[ "content" ].as_array_mut() { content.append( &mut parts ); continue; }
		output.push( json!( { "role": role, "content": parts } ) );
	}
	let mut tools: Vec< Value > = tools.iter().map( |tool| json!( { "name": tool.name, "description": tool.description, "input_schema": tool.parameters } ) ).collect();
	if let Some( ttl ) = provider.options.cache_ttl {
		let ttl = match ttl { CacheTtl::FiveMinutes => "5m", CacheTtl::OneHour => "1h" };
		let control = json!( { "type": "ephemeral", "ttl": ttl } );
		if let Some( last ) = system.last_mut() { last[ "cache_control" ] = control.clone(); }
		if let Some( last ) = tools.last_mut() { last[ "cache_control" ] = control.clone(); }
		if let Some( last ) = output.iter_mut().rev().find( |item| item[ "role" ] == "user" ) && let Some( parts ) = last[ "content" ].as_array_mut() && let Some( part ) = parts.last_mut() { part[ "cache_control" ] = control; }
	}
	let mut body = json!( { "model": provider.model, "messages": output, "max_tokens": provider.options.max_output_tokens, "stream": true } );
	if !system.is_empty() { body[ "system" ] = json!( system ); }
	if !tools.is_empty() { body[ "tools" ] = json!( tools ); }
	if let Some( budget ) = provider.options.thinking_budget_tokens { body[ "thinking" ] = json!( { "type": "enabled", "budget_tokens": budget } ); }
	if let Some( effort ) = &provider.options.reasoning_effort { body[ "thinking" ] = json!( { "type": "adaptive" } ); body[ "output_config" ] = json!( { "effort": effort } ); }
	Ok( body )
}

struct Block { value: Value, arguments: String, closed: bool }

#[ derive( Default ) ]
pub struct Completion {
	started: bool,
	blocks: BTreeMap< u64, Block >,
	usage: Value,
	stop: Option< String >,
	pub done: bool,
}

impl Completion {
	pub fn consume( &mut self, data: &str ) -> Result< Vec< String >, AgentError > {
		let event = match wire::parse( data ) { Ok( event ) => event, Err( error ) => return Err( error ) };
		let kind = match wire::string( &event, "type" ) { Ok( kind ) => kind, Err( error ) => return Err( error ) };
		let mut deltas = Vec::new();
		match kind {
			"message_start" => {
				if self.started { return Err( wire::error( "重复 Anthropic message_start" ) ); }
				self.started = true;
				self.usage = event[ "message" ][ "usage" ].clone();
			},
			"content_block_start" => {
				if !self.started || self.stop.is_some() { return Err( wire::error( "Anthropic 内容块顺序无效" ) ); }
				let index = match event[ "index" ].as_u64() { Some( index ) if index < 256 => index, _ => return Err( wire::error( "Anthropic 内容块索引无效" ) ) };
				if self.blocks.contains_key( &index ) { return Err( wire::error( "重复 Anthropic 内容块索引" ) ); }
				let value = event[ "content_block" ].clone();
				if value[ "type" ] == "text" { let text = match wire::string( &value, "text" ) { Ok( text ) => text, Err( error ) => return Err( error ) }; if !text.is_empty() { deltas.push( text.into() ); } }
				self.blocks.insert( index, Block { value, arguments: String::new(), closed: false } );
			},
			"content_block_delta" | "content_block_stop" => {
				let index = match event[ "index" ].as_u64() { Some( index ) => index, None => return Err( wire::error( "Anthropic 内容块缺少索引" ) ) };
				let block = match self.blocks.get_mut( &index ) { Some( block ) if !block.closed => block, _ => return Err( wire::error( "Anthropic 增量引用未知或已结束内容块" ) ) };
				if kind == "content_block_stop" {
					if !block.arguments.is_empty() { block.value[ "input" ] = match wire::parse( &block.arguments ) { Ok( value ) => value, Err( error ) => return Err( error ) }; }
					block.closed = true;
					return Ok( deltas );
				}
				let delta = &event[ "delta" ];
				let ( expected, field, value ) = match delta[ "type" ].as_str() {
					Some( "text_delta" ) => ( "text", "text", &delta[ "text" ] ),
					Some( "thinking_delta" ) => ( "thinking", "thinking", &delta[ "thinking" ] ),
					Some( "signature_delta" ) => ( "thinking", "signature", &delta[ "signature" ] ),
					Some( "input_json_delta" ) => ( "tool_use", "input", &delta[ "partial_json" ] ),
					Some( "citations_delta" ) if block.value[ "type" ] == "text" => return Ok( deltas ),
					_ => return Err( wire::error( "不支持的 Anthropic 内容增量类型" ) ),
				};
				if block.value[ "type" ] != expected { return Err( wire::error( "Anthropic 增量类型与内容块不匹配" ) ); }
				let text = match value.as_str() { Some( text ) => text, None => return Err( wire::error( "Anthropic 增量字段不是字符串" ) ) };
				if field == "input" {
					if block.value[ "input" ].as_object().is_some_and( |object| !object.is_empty() ) { return Err( wire::error( "Anthropic 工具块同时返回完整参数和参数增量" ) ); }
					block.arguments.push_str( text );
					if block.arguments.len() > MAX_TOOL_ARGUMENT_BYTES { return Err( AgentError::LimitExceeded( "工具参数超过上限".into() ) ); }
				} else {
					let mut current = wire::text_or_empty( &block.value[ field ] ); current.push_str( text ); block.value[ field ] = Value::String( current );
					if field == "text" && !text.is_empty() { deltas.push( text.into() ); }
				}
			},
			"message_delta" => {
				if !self.started || self.blocks.values().any( |block| !block.closed ) { return Err( wire::error( "Anthropic message_delta 早于内容块完成" ) ); }
				if let Some( stop ) = event[ "delta" ][ "stop_reason" ].as_str() { self.stop = Some( stop.into() ); }
				if let Some( update ) = event[ "usage" ].as_object() {
					if !self.usage.is_object() { self.usage = json!( {} ); }
					for ( key, value ) in update { self.usage[ key ] = value.clone(); }
				}
			},
			"message_stop" => { if !self.started || self.stop.is_none() || self.blocks.values().any( |block| !block.closed ) { return Err( wire::error( "Anthropic 消息未完整结束" ) ); } self.done = true; },
			"error" => return Err( wire::error( "Anthropic 流返回错误" ) ),
			_ => {},
		}
		Ok( deltas )
	}

	pub fn finish( self, provider: &OpenAiProvider ) -> Result< ModelResponse, AgentError > {
		if !self.done { return Err( wire::error( "Anthropic 消息缺少 message_stop" ) ); }
		let blocks: Vec< Value > = self.blocks.into_values().map( |block| block.value ).collect();
		full( &json!( { "type": "message", "content": blocks, "stop_reason": self.stop, "usage": self.usage } ), provider )
	}
}

pub fn full( value: &Value, provider: &OpenAiProvider ) -> Result< ModelResponse, AgentError > {
	if value[ "type" ] != "message" || !matches!( value[ "stop_reason" ].as_str(), Some( "end_turn" | "tool_use" | "stop_sequence" ) ) { return Err( wire::error( "Anthropic 消息未完整结束或达到输出上限" ) ); }
	let blocks = match wire::array( value, "content" ) { Ok( blocks ) => blocks, Err( error ) => return Err( error ) };
	let mut content = String::new();
	let mut calls = Vec::new();
	let mut reasoning = Vec::new();
	for block in blocks {
		match block[ "type" ].as_str() {
			Some( "text" ) => { let text = match wire::string( block, "text" ) { Ok( text ) => text, Err( error ) => return Err( error ) }; content.push_str( text ); },
			Some( "tool_use" ) => {
				if !block[ "input" ].is_object() { return Err( wire::error( "Anthropic 工具输入必须是对象" ) ); }
				let id = match wire::string( block, "id" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let name = match wire::string( block, "name" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				match wire::tool( id, name, block[ "input" ].clone() ) { Ok( call ) => calls.push( call ), Err( error ) => return Err( error ) }
			},
			Some( "thinking" ) => {
				let text = match wire::string( block, "thinking" ) { Ok( value ) => value.into(), Err( error ) => return Err( error ) };
				let signature = match wire::string( block, "signature" ) { Ok( value ) if !value.is_empty() => value.into(), _ => return Err( wire::error( "Anthropic thinking 缺少签名" ) ) };
				reasoning.push( ReasoningBlock::Anthropic { issuer: provider.endpoint.clone(), model: provider.model.clone(), text, signature } );
			},
			Some( "redacted_thinking" ) => {
				let data = match wire::string( block, "data" ) { Ok( value ) => value.into(), Err( error ) => return Err( error ) };
				reasoning.push( ReasoningBlock::AnthropicRedacted { issuer: provider.endpoint.clone(), model: provider.model.clone(), data } );
			},
			_ => return Err( wire::error( "Anthropic 返回了当前未启用的内容块类型" ) ),
		}
	}
	if let Err( error ) = wire::tools_unique( &calls ) { return Err( error ); }
	Ok( ModelResponse { content, tool_calls: calls, usage: wire::usage( &value[ "usage" ], ProviderProtocol::Anthropic ), reasoning } )
}
