//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/gemini.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:25:00 Mon

use hermes_core::{ AgentError, Message, ModelResponse, ModelUsage, ReasoningBlock, ToolCall, ToolSpec };
use serde_json::{ Value, json };
use super::{ OpenAiProvider, ProviderProtocol, wire };

fn ids( model: &str ) -> bool { let model = model.trim_start_matches( "models/" ).trim_start_matches( "google/" ); model.starts_with( "gemini-3" ) || model.starts_with( "gemini-4" ) }

pub fn request( provider: &OpenAiProvider, messages: &[ Message ], tools: &[ ToolSpec ] ) -> Result< Value, AgentError > {
	let mut system = Vec::new(); let mut contents = Vec::< Value >::new(); let include_ids = ids( &provider.model );
	for ( row, media ) in super::media::history( messages, provider.options.capabilities.image ) {
		let message = row.as_ref();
		let ( role, parts ) = match message {
			Message::System { content } => { system.push( json!( { "text": content } ) ); continue; },
			Message::User { content } => ( "user", vec![ json!( { "text": content } ) ] ),
			Message::UserRich { content, attachments } => { let mut parts = Vec::new(); if !content.is_empty() { parts.push( json!( { "text": content } ) ); } for attachment in attachments { match wire::attachment( attachment, ProviderProtocol::Gemini ) { Ok( part ) => parts.push( part ), Err( error ) => return Err( error ) } } ( "user", parts ) },
			Message::Assistant { content, tool_calls } | Message::AssistantRich { content, tool_calls, .. } => {
				let mut native = None;
				if let Message::AssistantRich { reasoning, .. } = message {
					for block in reasoning { match block {
						ReasoningBlock::Native { issuer, model, protocol, blocks } if protocol == "gemini" => {
							if let Err( error ) = wire::bound( issuer, model, provider ) { return Err( error ); }
							if native.is_some() { return Err( wire::error( "Gemini 历史存在重复原生内容块" ) ); }
							native = Some( blocks.clone() );
						},
						_ => return Err( wire::error( "其他协议的推理块不能转发到 Gemini；请开启新会话" ) ),
					} }
				}
				let parts = match native { Some( parts ) => parts, None => {
					let mut parts = Vec::new(); if !content.is_empty() { parts.push( json!( { "text": content } ) ); }
					for call in tool_calls { let mut function = json!( { "name": call.name, "args": call.arguments } ); if include_ids { function[ "id" ] = json!( call.id ); } parts.push( json!( { "functionCall": function } ) ); } parts
				} }; ( "model", parts )
			},
			Message::Tool { tool_call_id, name, content, is_error } => {
				let mut files = Vec::new();
				let output: Value = match media {
					Some( result ) if include_ids => json!( super::media::split( result, ProviderProtocol::Gemini, tool_call_id, &mut files ) ),
					Some( result ) => json!( result.text() ),
					None => match serde_json::from_str( content ) { Ok( value ) => value, Err( _ ) => json!( content ) },
				};
				let mut response = json!( { "name": name, "response": { "result": output, "is_error": is_error } } ); if include_ids { response[ "id" ] = json!( tool_call_id ); }
				if !files.is_empty() { response["parts"] = Value::Array( files ); }
				let part = json!( { "functionResponse": response } );
				if let Some( last ) = contents.last_mut() && last[ "role" ] == "user" && last[ "parts" ][ 0 ].get( "functionResponse" ).is_some() && let Some( parts ) = last[ "parts" ].as_array_mut() { parts.push( part ); continue; }
				( "user", vec![ part ] )
			},
		};
		contents.push( json!( { "role": role, "parts": parts } ) );
	}
	let mut body = json!( { "contents": contents, "generationConfig": { "maxOutputTokens": provider.options.max_output_tokens } } );
	if !system.is_empty() { body[ "systemInstruction" ] = json!( { "parts": system } ); }
	if !tools.is_empty() { body[ "tools" ] = json!( [ { "functionDeclarations": tools.iter().map( |tool| json!( { "name": tool.name, "description": tool.description, "parametersJsonSchema": tool.parameters } ) ).collect::< Vec< _ > >() } ] ); }
	if let Some( budget ) = provider.options.thinking_budget_tokens { body[ "generationConfig" ][ "thinkingConfig" ] = json!( { "thinkingBudget": budget, "includeThoughts": true } ); }
	if let Some( level ) = &provider.options.reasoning_effort { body[ "generationConfig" ][ "thinkingConfig" ] = json!( { "thinkingLevel": level.to_uppercase(), "includeThoughts": true } ); }
	Ok( body )
}

pub fn usage( value: &Value ) -> ModelUsage {
	let visible = value.get( "candidatesTokenCount" ).and_then( Value::as_u64 ); let reasoning = value.get( "thoughtsTokenCount" ).and_then( Value::as_u64 );
	let output = match ( visible, reasoning ) { ( Some( visible ), Some( reasoning ) ) => visible.checked_add( reasoning ), ( Some( visible ), None ) => Some( visible ), _ => None };
	ModelUsage { input_tokens: value.get( "promptTokenCount" ).and_then( Value::as_u64 ), output_tokens: output, cached_input_tokens: value.get( "cachedContentTokenCount" ).and_then( Value::as_u64 ), cache_creation_input_tokens: None, reasoning_tokens: reasoning, cost: None }
}

#[ derive( Default ) ]
pub struct Completion { content: String, calls: Vec< ToolCall >, parts: Vec< Value >, pub usage: Option< ModelUsage >, stopped: bool }
impl Completion {
	pub fn consume( &mut self, data: &str, provider: &OpenAiProvider ) -> Result< Vec< String >, AgentError > {
		let value = match wire::parse( data ) { Ok( value ) => value, Err( error ) => return Err( error ) }; self.consume_value( &value, provider )
	}
	fn consume_value( &mut self, value: &Value, provider: &OpenAiProvider ) -> Result< Vec< String >, AgentError > {
		if value.get( "error" ).is_some() || value.get( "promptFeedback" ).and_then( |value| value.get( "blockReason" ) ).is_some() { return Err( wire::error( "Gemini 返回错误或阻止了请求" ) ); }
		if let Some( value ) = value.get( "usageMetadata" ) { self.usage = Some( usage( value ) ); }
		let candidates = match value.get( "candidates" ).and_then( Value::as_array ) { Some( value ) => value, None if self.usage.is_some() => return Ok( Vec::new() ), _ => return Err( wire::error( "Gemini 响应缺少 candidates" ) ) };
		if candidates.len() != 1 { return Err( wire::error( "Gemini 必须返回单个 candidate" ) ); }
		let candidate = &candidates[ 0 ]; let mut deltas = Vec::new();
		if let Some( parts ) = candidate.get( "content" ).and_then( |value| value.get( "parts" ) ).and_then( Value::as_array ) {
			if self.stopped && !parts.is_empty() { return Err( wire::error( "Gemini 在完成后继续返回内容" ) ); }
			for part in parts {
				if let Some( text ) = part.get( "text" ).and_then( Value::as_str ) { if part.get( "thought" ) != Some( &Value::Bool( true ) ) { self.content.push_str( text ); deltas.push( text.into() ); } }
				else if let Some( function ) = part.get( "functionCall" ) {
					let name = match wire::string( function, "name" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
					let id = match function.get( "id" ).and_then( Value::as_str ) { Some( value ) if !value.is_empty() => value.to_owned(), _ if ids( &provider.model ) => return Err( wire::error( "Gemini 3+ functionCall 缺少 id" ) ), _ => format!( "gemini-{}", uuid::Uuid::new_v4().simple() ) };
					let args = match function.get( "args" ) { Some( args ) if args.is_object() => args.clone(), None => json!( {} ), _ => return Err( wire::error( "Gemini functionCall args 不是完整对象" ) ) };
					let call = match wire::tool( &id, name, args ) { Ok( value ) => value, Err( error ) => return Err( error ) }; self.calls.push( call );
				} else if part.get( "thoughtSignature" ).is_none() { return Err( wire::error( "Gemini 返回当前未支持的非文本内容块" ) ); }
				self.parts.push( part.clone() );
			}
		}
		if let Some( reason ) = candidate.get( "finishReason" ).and_then( Value::as_str ) { if reason != "STOP" { return Err( wire::error( &format!( "Gemini 未正常完成：{reason}" ) ) ); } self.stopped = true; }
		Ok( deltas )
	}
	pub fn finish( self, provider: &OpenAiProvider ) -> Result< ModelResponse, AgentError > {
		if !self.stopped { return Err( wire::error( "Gemini 流在 finishReason 前结束；未执行不完整工具调用" ) ); }
		if let Err( error ) = wire::tools_unique( &self.calls ) { return Err( error ); }
		let reasoning = if self.parts.iter().any( |part| part.get( "thoughtSignature" ).is_some() || part.get( "thought" ) == Some( &Value::Bool( true ) ) ) { vec![ ReasoningBlock::Native { issuer: provider.endpoint.clone(), model: provider.model.clone(), protocol: "gemini".into(), blocks: self.parts } ] } else { Vec::new() };
		Ok( ModelResponse { content: self.content, tool_calls: self.calls, reasoning, usage: self.usage } )
	}
}
pub fn full( value: &Value, provider: &OpenAiProvider ) -> Result< ModelResponse, AgentError > { let mut state = Completion::default(); if let Err( error ) = state.consume_value( value, provider ) { return Err( error ); } state.finish( provider ) }
