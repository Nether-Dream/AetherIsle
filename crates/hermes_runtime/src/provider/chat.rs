//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/chat.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:15:00 Mon

use std::borrow::Cow;
use std::collections::BTreeMap;
use hermes_core::{ AgentError, Message, ModelResponse, ModelUsage, ReasoningBlock, ToolSpec };
use serde_json::{ Value, json };
use super::{ OpenAiProvider, ProviderProtocol, MAX_TOOL_ARGUMENT_BYTES, wire };

pub fn request( provider: &OpenAiProvider, messages: &[ Message ], tools: &[ ToolSpec ] ) -> Result< Value, AgentError > {
	let mut output = Vec::new();
	let mut images = Vec::new();
	for ( row, media ) in super::media::history( messages, provider.options.capabilities.image ) {
		let message = row.as_ref();
		if !images.is_empty() && !matches!( message, Message::Tool { .. } ) {
			output.push( json!( { "role": "user", "content": std::mem::take( &mut images ) } ) );
		}
		let mut item = match message {
			Message::System { content } => json!( { "role": "system", "content": content } ),
			Message::User { content } => json!( { "role": "user", "content": content } ),
			Message::UserRich { content, attachments } => {
				let mut parts = vec![ json!( { "type": "text", "text": content } ) ];
				for attachment in attachments { match wire::attachment( attachment, ProviderProtocol::ChatCompletions ) { Ok( value ) => parts.push( value ), Err( error ) => return Err( error ) } }
				json!( { "role": "user", "content": parts } )
			},
			Message::Assistant { content, .. } | Message::AssistantRich { content, .. } => json!( { "role": "assistant", "content": content } ),
			Message::Tool { tool_call_id, content, .. } => {
				let text = match media {
					Some( result ) => Cow::Owned( super::media::split( result, ProviderProtocol::ChatCompletions, tool_call_id, &mut images ) ),
					None => Cow::Borrowed( content.as_str() ),
				};
				json!( { "role": "tool", "tool_call_id": tool_call_id, "content": text } )
			},
		};
		if !message.tool_calls().is_empty() { item[ "tool_calls" ] = Value::Array( message.tool_calls().iter().map( |call| json!( { "id": call.id, "type": "function", "function": { "name": call.name, "arguments": call.arguments.to_string() } } ) ).collect() ); }
		if let Message::AssistantRich { reasoning, .. } = message {
			let mut text = String::new();
			for block in reasoning { match block { ReasoningBlock::Plain { text: part } => text.push_str( part ), _ => return Err( wire::error( "Chat Completions 不能接收其他协议的签名或加密推理块；请开始新会话" ) ) } }
			if !text.is_empty() { item[ "reasoning_content" ] = Value::String( text ); }
		}
		output.push( item );
	}
	if !images.is_empty() { output.push( json!( { "role": "user", "content": images } ) ); }
	let mut body = json!( { "model": provider.model, "messages": output, "stream": true } );
	let limit_field = if provider.options.chat_max_completion_tokens { "max_completion_tokens" } else { "max_tokens" };
	body[ limit_field ] = json!( provider.options.max_output_tokens );
	if provider.options.stream_usage { body[ "stream_options" ] = json!( { "include_usage": true } ); }
	if !tools.is_empty() { body[ "tools" ] = Value::Array( tools.iter().map( |tool| json!( { "type": "function", "function": { "name": tool.name, "description": tool.description, "parameters": tool.parameters } } ) ).collect() ); }
	// DeepSeek 的 Chat 接口用 thinking.type 关思考，默认档则两个字段都不指定。
	if let Some( effort ) = &provider.options.reasoning_effort {
		let deepseek = provider.options.effort_format == super::EffortFormat::DeepSeek || provider.options.name.as_deref() == Some( "deepseek" );
		if deepseek && effort == "none" {
			body[ "thinking" ] = json!( { "type": "disabled" } );
		} else {
			if deepseek { body[ "thinking" ] = json!( { "type": "enabled" } ); }
			body[ "reasoning_effort" ] = json!( effort );
		}
	}
	if let Some( key ) = &provider.options.prompt_cache_key { body[ "prompt_cache_key" ] = json!( key ); }
	Ok( body )
}

#[ derive( Default ) ]
struct PartialTool { id: String, name: String, arguments: String }

#[ derive( Default ) ]
pub struct Completion {
	content: String,
	reasoning: String,
	tools: BTreeMap< u64, PartialTool >,
	usage: Option< ModelUsage >,
	pub done: bool,
	finished: bool,
}

impl Completion {
	pub fn consume( &mut self, data: &str ) -> Result< Vec< String >, AgentError > {
		if data.trim() == "[DONE]" { if !self.finished { return Err( wire::error( "模型没有提供完整结束原因" ) ); } self.done = true; return Ok( Vec::new() ); }
		let chunk = match wire::parse( data ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if chunk.get( "error" ).is_some_and( |error| !error.is_null() ) { return Err( wire::error( "模型在流中返回错误" ) ); }
		if let Some( usage ) = wire::usage( &chunk[ "usage" ], ProviderProtocol::ChatCompletions ) { self.usage = Some( usage ); }
		let choices = match wire::array( &chunk, "choices" ) { Ok( choices ) => choices, Err( error ) => return Err( error ) };
		let mut deltas = Vec::new();
		for choice in choices {
			if choice.get( "index" ).is_some_and( |value| value.as_u64() != Some( 0 ) ) { continue; }
			let delta = &choice[ "delta" ];
			if self.finished && delta.as_object().is_some_and( |object| !object.is_empty() ) { return Err( wire::error( "结束标记后仍有模型内容" ) ); }
			if let Some( text ) = delta[ "content" ].as_str() { self.content.push_str( text ); if !text.is_empty() { deltas.push( text.into() ); } }
			if let Some( text ) = delta[ "reasoning_content" ].as_str() { self.reasoning.push_str( text ); }
			if let Some( tools ) = delta[ "tool_calls" ].as_array() {
				for tool in tools {
					let index = match tool[ "index" ].as_u64() { Some( index ) if index < 64 => index, _ => return Err( wire::error( "工具调用 index 缺失或超过 63" ) ) };
					let partial = match self.tools.entry( index ) { std::collections::btree_map::Entry::Occupied( entry ) => entry.into_mut(), std::collections::btree_map::Entry::Vacant( entry ) => entry.insert( PartialTool::default() ) };
					if let Some( id ) = tool[ "id" ].as_str() { partial.id.push_str( id ); }
					if let Some( name ) = tool[ "function" ][ "name" ].as_str() { partial.name.push_str( name ); }
					if let Some( args ) = tool[ "function" ][ "arguments" ].as_str() { partial.arguments.push_str( args ); }
					if partial.arguments.len() > MAX_TOOL_ARGUMENT_BYTES || partial.id.len() > 256 || partial.name.len() > 256 { return Err( AgentError::LimitExceeded( "工具调用数据过大".into() ) ); }
				}
			}
			if let Some( reason ) = choice[ "finish_reason" ].as_str() {
				if !matches!( reason, "stop" | "tool_calls" ) { return Err( wire::error( "模型未完整结束回答" ) ); }
				self.finished = true;
			}
		}
		Ok( deltas )
	}

	pub fn finish( self ) -> Result< ModelResponse, AgentError > {
		if !self.done || !self.finished { return Err( wire::error( "模型响应未完整结束" ) ); }
		let mut calls = Vec::new();
		for ( _, partial ) in self.tools {
			let arguments = match wire::parse( &partial.arguments ) { Ok( value ) => value, Err( _ ) => Value::String( partial.arguments ) };
			match wire::tool( &partial.id, &partial.name, arguments ) { Ok( call ) => calls.push( call ), Err( error ) => return Err( error ) }
		}
		if let Err( error ) = wire::tools_unique( &calls ) { return Err( error ); }
		let reasoning = if self.reasoning.is_empty() { Vec::new() } else { vec![ ReasoningBlock::Plain { text: self.reasoning } ] };
		Ok( ModelResponse { content: self.content, tool_calls: calls, usage: self.usage, reasoning } )
	}
}

pub fn full( value: &Value ) -> Result< ModelResponse, AgentError > {
	let choices = match wire::array( value, "choices" ) { Ok( choices ) => choices, Err( error ) => return Err( error ) };
	let choice = match choices.iter().find( |choice| matches!( choice[ "index" ].as_u64(), None | Some( 0 ) ) ) { Some( choice ) => choice, None => return Err( wire::error( "模型没有返回候选消息" ) ) };
	if !matches!( choice[ "finish_reason" ].as_str(), Some( "stop" | "tool_calls" ) ) { return Err( wire::error( "模型未完整结束回答" ) ); }
	let message = &choice[ "message" ];
	let mut calls = Vec::new();
	if let Some( tools ) = message[ "tool_calls" ].as_array() {
		for tool in tools {
			let id = match wire::string( tool, "id" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let name = match wire::string( &tool[ "function" ], "name" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let arguments = match wire::string( &tool[ "function" ], "arguments" ) { Ok( value ) => match wire::parse( value ) { Ok( parsed ) => parsed, Err( _ ) => Value::String( value.into() ) }, Err( error ) => return Err( error ) };
			match wire::tool( id, name, arguments ) { Ok( call ) => calls.push( call ), Err( error ) => return Err( error ) }
		}
	}
	if let Err( error ) = wire::tools_unique( &calls ) { return Err( error ); }
	let text = wire::text_or_empty( &message[ "reasoning_content" ] );
	let reasoning = if text.is_empty() { Vec::new() } else { vec![ ReasoningBlock::Plain { text } ] };
	Ok( ModelResponse { content: wire::text_or_empty( &message[ "content" ] ), tool_calls: calls, usage: wire::usage( &value[ "usage" ], ProviderProtocol::ChatCompletions ), reasoning } )
}
