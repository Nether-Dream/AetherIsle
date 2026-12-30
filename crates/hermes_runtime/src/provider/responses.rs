//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/responses.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:25:00 Mon

use std::collections::BTreeMap;
use hermes_core::{ AgentError, Message, ModelResponse, ReasoningBlock, ToolSpec };
use serde_json::{ Value, json };
use super::{ OpenAiProvider, ProviderProtocol, wire };

pub fn request( provider: &OpenAiProvider, messages: &[ Message ], tools: &[ ToolSpec ] ) -> Result< Value, AgentError > {
	let mut input = Vec::new();
	for ( row, media ) in super::media::history( messages, provider.options.capabilities.image ) {
		let message = row.as_ref();
		match message {
			Message::System { content } => input.push( json!( { "type": "message", "role": "system", "content": [ { "type": "input_text", "text": content } ] } ) ),
			Message::User { content } => input.push( json!( { "type": "message", "role": "user", "content": [ { "type": "input_text", "text": content } ] } ) ),
			Message::UserRich { content, attachments } => {
				let mut parts = Vec::new();
				if !content.is_empty() { parts.push( json!( { "type": "input_text", "text": content } ) ); }
				for attachment in attachments { match wire::attachment( attachment, ProviderProtocol::Responses ) { Ok( part ) => parts.push( part ), Err( error ) => return Err( error ) } }
				input.push( json!( { "type": "message", "role": "user", "content": parts } ) );
			},
			Message::Assistant { content, .. } | Message::AssistantRich { content, .. } => {
				if let Message::AssistantRich { reasoning, .. } = message {
					for block in reasoning {
						match block {
							ReasoningBlock::Responses { issuer, model, id, encrypted_content, summary } => {
								if let Err( error ) = wire::bound( issuer, model, provider ) { return Err( error ); }
								let summary: Vec< Value > = summary.iter().map( |text| json!( { "type": "summary_text", "text": text } ) ).collect();
								let mut item = json!( { "type": "reasoning", "summary": summary } );
								if let Some( id ) = id { item[ "id" ] = json!( id ); }
								if let Some( encrypted ) = encrypted_content { item[ "encrypted_content" ] = json!( encrypted ); }
								input.push( item );
							},
							_ => return Err( wire::error( "Responses 不能重放其他协议的推理块；请开始新会话" ) ),
						}
					}
				}
				if !content.is_empty() { input.push( json!( { "type": "message", "role": "assistant", "status": "completed", "content": [ { "type": "output_text", "text": content, "annotations": [] } ] } ) ); }
				for call in message.tool_calls() { input.push( json!( { "type": "function_call", "call_id": call.id, "name": call.name, "arguments": call.arguments.to_string() } ) ); }
			},
			Message::Tool { tool_call_id, content, .. } => input.push( json!( { "type": "function_call_output", "call_id": tool_call_id, "output": super::media::native( content, media, ProviderProtocol::Responses ) } ) ),
		}
	}
	let mut body = json!( { "model": provider.model, "input": input, "stream": true, "store": false, "include": [ "reasoning.encrypted_content" ], "max_output_tokens": provider.options.max_output_tokens } );
	if !tools.is_empty() { body[ "tools" ] = Value::Array( tools.iter().map( |tool| json!( { "type": "function", "name": tool.name, "description": tool.description, "parameters": tool.parameters, "strict": false } ) ).collect() ); }
	if let Some( effort ) = &provider.options.reasoning_effort { body[ "reasoning" ] = json!( { "effort": effort } ); }
	if let Some( key ) = &provider.options.prompt_cache_key { body[ "prompt_cache_key" ] = json!( key ); }
	Ok( body )
}

#[ derive( Default ) ]
pub struct Completion {
	phases: BTreeMap< u64, String >,
	visible: String,
	result: Option< ModelResponse >,
	pub done: bool,
}

impl Completion {
	pub fn consume( &mut self, data: &str, provider: &OpenAiProvider ) -> Result< Vec< String >, AgentError > {
		let event = match wire::parse( data ) { Ok( event ) => event, Err( error ) => return Err( error ) };
		let kind = match wire::string( &event, "type" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match kind {
			"response.output_item.added" => {
				let index = match event[ "output_index" ].as_u64() { Some( index ) if index < 256 => index, _ => return Err( wire::error( "Responses output_index 缺失或过大" ) ) };
				if self.phases.contains_key( &index ) { return Err( wire::error( "Responses 重复输出项索引" ) ); }
				self.phases.insert( index, wire::text_or_empty( &event[ "item" ][ "phase" ] ) );
			},
			"response.output_text.delta" | "response.refusal.delta" => {
				let index = match event[ "output_index" ].as_u64() { Some( index ) => index, None => return Err( wire::error( "Responses 文本增量缺少输出索引" ) ) };
				let phase = match self.phases.get( &index ) { Some( phase ) => phase, None => return Err( wire::error( "Responses 文本增量引用尚未创建的输出项" ) ) };
				if phase == "commentary" { return Ok( Vec::new() ); }
				let text = match wire::string( &event, "delta" ) { Ok( text ) => text, Err( error ) => return Err( error ) };
				self.visible.push_str( text );
				return Ok( if text.is_empty() { Vec::new() } else { vec![ text.into() ] } );
			},
			"response.completed" => {
				let result = match full( &event[ "response" ], provider ) { Ok( result ) => result, Err( error ) => return Err( error ) };
				let suffix = match result.content.strip_prefix( &self.visible ) { Some( suffix ) => suffix.to_owned(), None => return Err( wire::error( "Responses 完成文本与已显示增量不一致，拒绝重复展示" ) ) };
				self.result = Some( result ); self.done = true;
				return Ok( if suffix.is_empty() { Vec::new() } else { vec![ suffix ] } );
			},
			"response.failed" | "response.incomplete" | "error" => return Err( wire::error( "Responses 请求失败或未完整结束；不执行部分工具调用" ) ),
			_ => {},
		}
		Ok( Vec::new() )
	}

	pub fn finish( self ) -> Result< ModelResponse, AgentError > { match self.result { Some( result ) if self.done => Ok( result ), _ => Err( wire::error( "Responses 缺少有效完成事件" ) ) } }
}

pub fn full( value: &Value, provider: &OpenAiProvider ) -> Result< ModelResponse, AgentError > {
	if value[ "status" ] != "completed" || value.get( "error" ).is_some_and( |error| !error.is_null() ) { return Err( wire::error( "Responses 响应没有成功完成" ) ); }
	let output = match wire::array( value, "output" ) { Ok( output ) => output, Err( error ) => return Err( error ) };
	if output.len() > 256 { return Err( AgentError::LimitExceeded( "Responses 输出项超过 256".into() ) ); }
	let mut content = String::new();
	let mut calls = Vec::new();
	let mut reasoning = Vec::new();
	for item in output {
		match item[ "type" ].as_str() {
			Some( "message" ) => {
				if item.get( "status" ).is_some_and( |status| status != "completed" ) { return Err( wire::error( "Responses 包含未完成消息" ) ); }
				if item[ "phase" ] == "commentary" { continue; }
				let parts = match wire::array( item, "content" ) { Ok( parts ) => parts, Err( error ) => return Err( error ) };
				for part in parts {
					let field = match part[ "type" ].as_str() { Some( "output_text" ) => "text", Some( "refusal" ) => "refusal", _ => return Err( wire::error( "Responses 消息包含未支持的内容类型" ) ) };
					let text = match wire::string( part, field ) { Ok( text ) => text, Err( error ) => return Err( error ) }; content.push_str( text );
				}
			},
			Some( "function_call" ) => {
				if item.get( "status" ).is_some_and( |status| status != "completed" ) { return Err( wire::error( "Responses 包含未完成函数调用" ) ); }
				let id = match wire::string( item, "call_id" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let name = match wire::string( item, "name" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let arguments = match wire::string( item, "arguments" ) { Ok( text ) => match wire::parse( text ) { Ok( value ) => value, Err( error ) => return Err( error ) }, Err( error ) => return Err( error ) };
				match wire::tool( id, name, arguments ) { Ok( call ) => calls.push( call ), Err( error ) => return Err( error ) }
			},
			Some( "reasoning" ) => {
				let id = item[ "id" ].as_str().map( str::to_owned );
				let encrypted_content = item[ "encrypted_content" ].as_str().map( str::to_owned );
				let mut summary = Vec::new();
				if let Some( parts ) = item[ "summary" ].as_array() { for part in parts { let text = match wire::string( part, "text" ) { Ok( text ) => text, Err( error ) => return Err( error ) }; summary.push( text.into() ); } }
				reasoning.push( ReasoningBlock::Responses { issuer: provider.endpoint.clone(), model: provider.model.clone(), id, encrypted_content, summary } );
			},
			_ => return Err( wire::error( "Responses 返回了当前未启用的内建工具或输出类型" ) ),
		}
	}
	if let Err( error ) = wire::tools_unique( &calls ) { return Err( error ); }
	Ok( ModelResponse { content, tool_calls: calls, usage: wire::usage( &value[ "usage" ], ProviderProtocol::Responses ), reasoning } )
}
