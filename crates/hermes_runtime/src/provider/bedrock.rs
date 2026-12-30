//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/bedrock.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:30:00 Mon

use std::collections::BTreeMap;
use hermes_core::{ AgentError, Message, ModelResponse, ModelUsage, ReasoningBlock, ToolSpec };
use serde_json::{ Value, json };
use super::{ OpenAiProvider, ProviderProtocol, wire };

pub fn request( provider: &OpenAiProvider, messages: &[ Message ], tools: &[ ToolSpec ] ) -> Result< Value, AgentError > {
	let mut system = Vec::new(); let mut output = Vec::< Value >::new();
	for ( row, media ) in super::media::history( messages, provider.options.capabilities.image ) {
		let message = row.as_ref();
		let ( role, blocks ) = match message {
			Message::System { content } => { system.push( json!( { "text": content } ) ); continue; },
			Message::User { content } => ( "user", vec![ json!( { "text": content } ) ] ),
			Message::UserRich { content, attachments } => { let mut blocks = Vec::new(); if !content.is_empty() { blocks.push( json!( { "text": content } ) ); } for attachment in attachments { match wire::attachment( attachment, ProviderProtocol::BedrockConverse ) { Ok( value ) => blocks.push( value ), Err( error ) => return Err( error ) } } ( "user", blocks ) },
			Message::Assistant { content, tool_calls } | Message::AssistantRich { content, tool_calls, .. } => {
				let mut blocks = Vec::new();
				if let Message::AssistantRich { reasoning, .. } = message { for block in reasoning { match block { ReasoningBlock::Native { issuer, model, protocol, blocks: native } if protocol == "bedrock_converse" => { if let Err( error ) = wire::bound( issuer, model, provider ) { return Err( error ); } blocks.extend( native.clone() ); }, _ => return Err( wire::error( "其他协议的推理块不能转发到 Bedrock" ) ) } } }
				if !content.is_empty() { blocks.push( json!( { "text": content } ) ); } for call in tool_calls { blocks.push( json!( { "toolUse": { "toolUseId": call.id, "name": call.name, "input": call.arguments } } ) ); } ( "assistant", blocks )
			},
			Message::Tool { tool_call_id, content, is_error, .. } => ( "user", vec![ json!( { "toolResult": { "toolUseId": tool_call_id, "content": super::media::native( content, media, ProviderProtocol::BedrockConverse ), "status": if *is_error { "error" } else { "success" } } } ) ] ),
		};
		if let Some( previous ) = output.last_mut() && previous[ "role" ] == role && let Some( content ) = previous[ "content" ].as_array_mut() { content.extend( blocks ); } else { output.push( json!( { "role": role, "content": blocks } ) ); }
	}
	if provider.options.routing.bedrock_cache && !system.is_empty() { system.push( json!( { "cachePoint": { "type": "default" } } ) ); }
	let mut body = json!( { "messages": output, "inferenceConfig": { "maxTokens": provider.options.max_output_tokens } } );
	if !system.is_empty() { body[ "system" ] = json!( system ); }
	if !tools.is_empty() { let mut declarations = tools.iter().map( |tool| json!( { "toolSpec": { "name": tool.name, "description": tool.description, "inputSchema": { "json": tool.parameters } } } ) ).collect::< Vec< _ > >(); if provider.options.routing.bedrock_cache { declarations.push( json!( { "cachePoint": { "type": "default" } } ) ); } body[ "toolConfig" ] = json!( { "tools": declarations } ); }
	if let Some( budget ) = provider.options.thinking_budget_tokens { body[ "additionalModelRequestFields" ] = json!( { "thinking": { "type": "enabled", "budget_tokens": budget } } ); }
	Ok( body )
}

pub fn usage( value: &Value ) -> ModelUsage {
	let read = value.get( "cacheReadInputTokens" ).and_then( Value::as_u64 ); let write = value.get( "cacheWriteInputTokens" ).and_then( Value::as_u64 );
	let total = value.get( "inputTokens" ).and_then( Value::as_u64 ).and_then( |input| input.checked_add( match read { Some( count ) => count, None => 0 } ) ).and_then( |input| input.checked_add( match write { Some( count ) => count, None => 0 } ) );
	ModelUsage { input_tokens: total, output_tokens: value.get( "outputTokens" ).and_then( Value::as_u64 ), cached_input_tokens: read, cache_creation_input_tokens: write, reasoning_tokens: None, cost: None }
}

#[ derive( Default ) ]
struct Block { value: Value, arguments: String, stopped: bool }
#[ derive( Default ) ]
pub struct Completion { blocks: BTreeMap< u64, Block >, content: String, started: bool, stopped: bool, pub usage: Option< ModelUsage > }
impl Completion {
	pub fn consume( &mut self, kind: &str, value: &Value ) -> Result< Vec< String >, AgentError > {
		let mut deltas = Vec::new();
		match kind {
			"messageStart" => { if self.started || value[ "role" ] != "assistant" { return Err( wire::error( "Bedrock messageStart 无效" ) ); } self.started = true; },
			"contentBlockStart" => {
				if !self.started || self.stopped { return Err( wire::error( "Bedrock contentBlockStart 顺序无效" ) ); }
				let index = match value.get( "contentBlockIndex" ).and_then( Value::as_u64 ) { Some( value ) => value, None => return Err( wire::error( "Bedrock 缺少 block index" ) ) }; if self.blocks.contains_key( &index ) { return Err( wire::error( "Bedrock 重复 block index" ) ); }
				let start = &value[ "start" ]; let block = if start.get( "toolUse" ).is_some() { json!( { "toolUse": start[ "toolUse" ] } ) } else { json!( {} ) }; self.blocks.insert( index, Block { value: block, ..Block::default() } );
			},
			"contentBlockDelta" => {
				if !self.started || self.stopped { return Err( wire::error( "Bedrock delta 顺序无效" ) ); }
				let index = match value.get( "contentBlockIndex" ).and_then( Value::as_u64 ) { Some( value ) => value, None => return Err( wire::error( "Bedrock 缺少 block index" ) ) }; let block = self.blocks.entry( index ).or_insert_with( || Block { value: json!( {} ), ..Block::default() } );
				if block.stopped { return Err( wire::error( "Bedrock 在 block stop 后发送 delta" ) ); }
				let delta = &value[ "delta" ];
				if let Some( text ) = delta.get( "text" ).and_then( Value::as_str ) { self.content.push_str( text ); deltas.push( text.into() ); append( &mut block.value, "text", text ); }
				else if let Some( text ) = delta.get( "toolUse" ).and_then( |value| value.get( "input" ) ).and_then( Value::as_str ) { if block.value.get( "toolUse" ).is_none() { return Err( wire::error( "Bedrock 工具参数在 toolUse start 前出现" ) ); } block.arguments.push_str( text ); if block.arguments.len() > super::MAX_TOOL_ARGUMENT_BYTES { return Err( AgentError::LimitExceeded( "Bedrock 工具参数过大".into() ) ); } }
				else if let Some( reasoning ) = delta.get( "reasoningContent" ) {
					if let Some( data ) = reasoning.get( "redactedContent" ).and_then( Value::as_str ) { if block.value.get( "reasoningContent" ).is_none() { block.value[ "reasoningContent" ] = json!( {} ); } append( &mut block.value[ "reasoningContent" ], "redactedContent", data ); }
					else { if block.value.get( "reasoningContent" ).is_none() { block.value[ "reasoningContent" ] = json!( { "reasoningText": { "text": "", "signature": "" } } ); } for key in [ "text", "signature" ] { if let Some( text ) = reasoning.get( key ).and_then( Value::as_str ) { append( &mut block.value[ "reasoningContent" ][ "reasoningText" ], key, text ); } } }
				} else { return Err( wire::error( "Bedrock 返回未支持的 delta 类型" ) ); }
			},
			"contentBlockStop" => { let index = match value.get( "contentBlockIndex" ).and_then( Value::as_u64 ) { Some( value ) => value, None => return Err( wire::error( "Bedrock 缺少 block index" ) ) }; let block = match self.blocks.get_mut( &index ) { Some( value ) if !value.stopped => value, _ => return Err( wire::error( "Bedrock block stop 顺序无效" ) ) }; if block.value.get( "toolUse" ).is_some() { block.value[ "toolUse" ][ "input" ] = match wire::parse( &block.arguments ) { Ok( value ) if value.is_object() => value, _ => return Err( wire::error( "Bedrock 工具参数不是完整 JSON 对象" ) ) }; } block.stopped = true; },
			"messageStop" => {
				if !self.started || self.stopped || self.blocks.values().any( |block| !block.stopped ) { return Err( wire::error( "Bedrock messageStop 存在未完成内容块" ) ); }
				if !matches!( value.get( "stopReason" ).and_then( Value::as_str ), Some( "end_turn" | "tool_use" | "stop_sequence" ) ) { return Err( wire::error( "Bedrock 未正常结束回复" ) ); }
				self.stopped = true;
			},
			"metadata" => { if let Some( value ) = value.get( "usage" ) { self.usage = Some( usage( value ) ); } },
			_ => return Err( wire::error( "Bedrock 返回未知或异常事件" ) ),
		} Ok( deltas )
	}
	pub fn finish( self, provider: &OpenAiProvider ) -> Result< ModelResponse, AgentError > {
		if !self.stopped { return Err( wire::error( "Bedrock 流在 messageStop 前结束" ) ); }
		let parts = self.blocks.into_values().map( |block| block.value ).collect::< Vec< _ > >(); response( &parts, self.usage, provider )
	}
}
fn append( target: &mut Value, name: &str, text: &str ) { let previous = match target.get( name ).and_then( Value::as_str ) { Some( value ) => value, None => "" }; target[ name ] = json!( format!( "{previous}{text}" ) ); }
fn response( blocks: &[ Value ], usage: Option< ModelUsage >, provider: &OpenAiProvider ) -> Result< ModelResponse, AgentError > {
	let mut content = String::new(); let mut calls = Vec::new(); let mut reasoning = Vec::new();
	for block in blocks {
		if let Some( text ) = block.get( "text" ).and_then( Value::as_str ) { content.push_str( text ); }
		else if let Some( call ) = block.get( "toolUse" ) { let id = match wire::string( call, "toolUseId" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let name = match wire::string( call, "name" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; match wire::tool( id, name, call[ "input" ].clone() ) { Ok( call ) => calls.push( call ), Err( error ) => return Err( error ) } }
		else if block.get( "reasoningContent" ).is_some() { reasoning.push( block.clone() ); }
		else { return Err( wire::error( "Bedrock 返回未支持内容块" ) ); }
	}
	if let Err( error ) = wire::tools_unique( &calls ) { return Err( error ); }
	let reasoning = if reasoning.is_empty() { Vec::new() } else { vec![ ReasoningBlock::Native { issuer: provider.endpoint.clone(), model: provider.model.clone(), protocol: "bedrock_converse".into(), blocks: reasoning } ] };
	Ok( ModelResponse { content, tool_calls: calls, reasoning, usage } )
}
pub fn full( value: &Value, provider: &OpenAiProvider ) -> Result< ModelResponse, AgentError > {
	if !matches!( value.get( "stopReason" ).and_then( Value::as_str ), Some( "end_turn" | "tool_use" | "stop_sequence" ) ) { return Err( wire::error( "Bedrock 回复未完整结束" ) ); }
	let content = match wire::array( &value[ "output" ][ "message" ], "content" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; response( content, value.get( "usage" ).map( usage ), provider )
}
