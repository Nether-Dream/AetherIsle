//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/provider/tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:13:00 Mon

use super::*;
use std::{ collections::VecDeque, sync::{ Arc, Mutex } };
use axum::{ Json, Router, body::Body, extract::State, http::{ HeaderMap, StatusCode, Uri }, response::Response, routing::post };
use aetherisle_core::{ InputAttachment, ReasoningBlock, ToolCall };
use serde_json::json;

#[ tokio::test ]
async fn context_rejection_is_typed_only_before_a_response_and_for_specific_errors() {
	for ( body, expected ) in [ ( json!( { "error": { "code": "context_length_exceeded" } } ), true ), ( json!( { "error": { "message": "prompt is too long: 200000 > 100000" } } ), true ), ( json!( { "error": { "message": "Invalid schema. Mentioning context_length_exceeded is not a context error." } } ), false ), ( json!( { "error": { "type": "invalid_request_error", "message": "bad tools" } } ), false ) ] {
		let reply = Reply { status: StatusCode::BAD_REQUEST, sse: false, body: body.to_string(), delay_ms: 0, retry_after: None }; let ( provider, state, task ) = fixture( ProviderProtocol::ChatCompletions, vec![ reply ] ).await; let ( tx, _rx ) = mpsc::channel( 8 ); let result = provider.complete( &user(), &[], &tx, &CancellationToken::new() ).await;
		assert_eq!( matches!( result, Err( AgentError::ContextWindowExceeded ) ), expected ); assert!( result.is_err() ); assert_eq!( state.requests().len(), 1 ); task.abort();
	}
}

struct Reply { status: StatusCode, sse: bool, body: String, delay_ms: u64, retry_after: Option< String > }
impl Reply {
	fn json( value: Value ) -> Self { Self { status: StatusCode::OK, sse: false, body: value.to_string(), delay_ms: 0, retry_after: None } }
	fn sse( values: &[ Value ], done: bool ) -> Self {
		let mut body = String::new();
		for value in values { body.push_str( &format!( "data: {value}\r\n\r\n" ) ); }
		if done { body.push_str( "data: [DONE]\r\n\r\n" ); }
		Self { status: StatusCode::OK, sse: true, body, delay_ms: 0, retry_after: None }
	}
}

#[ derive( Clone ) ]
struct Request { path: String, headers: HeaderMap, body: Value }
struct Fixture { requests: Mutex< Vec< Request > >, replies: Mutex< VecDeque< Reply > >, notified: tokio::sync::Notify }
impl Fixture { fn requests( &self ) -> Vec< Request > { match self.requests.lock() { Ok( requests ) => requests.clone(), Err( _ ) => panic!( "fixture request lock poisoned" ) } } }

async fn serve( State( fixture ): State< Arc< Fixture > >, uri: Uri, headers: HeaderMap, Json( body ): Json< Value > ) -> Response {
	match fixture.requests.lock() { Ok( mut requests ) => requests.push( Request { path: uri.path().into(), headers, body } ), Err( _ ) => panic!( "fixture request lock poisoned" ) }
	fixture.notified.notify_one();
	let reply = match fixture.replies.lock() { Ok( mut replies ) => match replies.pop_front() { Some( reply ) => reply, None => panic!( "unexpected extra request" ) }, Err( _ ) => panic!( "fixture reply lock poisoned" ) };
	let delay = reply.delay_ms;
	let chunks: VecDeque< Vec< u8 > > = reply.body.as_bytes().chunks( 3 ).map( |chunk| chunk.to_vec() ).collect();
	let stream = futures_util::stream::unfold( ( chunks, true ), move |( mut chunks, first )| async move {
		if first && delay > 0 { tokio::time::sleep( Duration::from_millis( delay ) ).await; }
		match chunks.pop_front() { Some( chunk ) => Some( ( Ok::< Vec< u8 >, std::io::Error >( chunk ), ( chunks, false ) ) ), None => None }
	} );
	let mut response = Response::new( Body::from_stream( stream ) );
	*response.status_mut() = reply.status;
	response.headers_mut().insert( reqwest::header::CONTENT_TYPE, axum::http::HeaderValue::from_static( if reply.sse { "text/event-stream" } else { "application/json" } ) );
	if let Some( value ) = reply.retry_after { let value = match axum::http::HeaderValue::from_str( &value ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; response.headers_mut().insert( reqwest::header::RETRY_AFTER, value ); }
	response
}

async fn fixture( protocol: ProviderProtocol, replies: Vec< Reply > ) -> ( OpenAiProvider, Arc< Fixture >, tokio::task::JoinHandle< () > ) {
	let state = Arc::new( Fixture { requests: Mutex::new( Vec::new() ), replies: Mutex::new( replies.into() ), notified: tokio::sync::Notify::new() } );
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( listener ) => listener, Err( error ) => panic!( "{error}" ) };
	let address = match listener.local_addr() { Ok( address ) => address, Err( error ) => panic!( "{error}" ) };
	let app = Router::new().route( "/v1/chat/completions", post( serve ) ).route( "/v1/messages", post( serve ) ).route( "/v1/responses", post( serve ) ).fallback( serve ).with_state( state.clone() );
	let task = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, app ).await { panic!( "{error}" ); } } );
	let suffix = match protocol { ProviderProtocol::ChatCompletions => "chat/completions", ProviderProtocol::Anthropic => "messages", ProviderProtocol::Responses => "responses", ProviderProtocol::Gemini => "models/fixture-model:streamGenerateContent", ProviderProtocol::BedrockConverse => "model/fixture-model/converse-stream" };
	let client = match reqwest::Client::builder().no_proxy().build() { Ok( client ) => client, Err( error ) => panic!( "{error}" ) };
	let options = ProviderOptions { protocol, retry_base_ms: 1, retry_max_delay_ms: 100, ..ProviderOptions::default() };
	( OpenAiProvider { client, endpoint: format!( "http://{address}/v1/{suffix}" ), model: "fixture-model".into(), api_key: Some( "fixture-not-a-real-key".into() ), auth_problem: None, timeout: Duration::from_secs( 3 ), options, base_url: format!( "http://{address}/v1" ), cache_dir: std::env::temp_dir().join( format!( "hermes-catalog-{}", uuid::Uuid::new_v4() ) ), auth: auth::AuthRuntime::default(), bedrock_anthropic: false }, state, task )
}

// 同一回合并行返回两张图，兼容接口必须等两个 tool 都配对后再发图。
#[ tokio::test ]
async fn media_projection_preserves_parallel_results_and_hides_disabled_bytes() {
	let ( mut provider, _, task ) = fixture( ProviderProtocol::ChatCompletions, vec![] ).await;
	task.abort();
	let calls = [ "first", "second" ].map( |id| ToolCall { id: id.into(), name: "read_image".into(), arguments: json!( {} ) } );
	let mut history = vec![ Message::User { content: "看图".into() }, Message::Assistant { content: String::new(), tool_calls: calls.to_vec() } ];
	for ( call, data ) in calls.into_iter().zip( [ "Zmlyc3Q=", "c2Vjb25k" ] ) {
		let content = json!( { "content": [ { "type": "text", "text": "图前" }, { "type": "image", "mimeType": "image/png", "data": data }, { "type": "text", "text": "图后" } ] } ).to_string();
		history.push( Message::Tool { tool_call_id: call.id, name: call.name, content, is_error: false } );
	}
	let original = history.clone();
	let summary = aetherisle_core::summary_projection( &history );
	assert!( summary[2].text().contains( "图前" ) && !summary[2].text().contains( "Zmlyc3Q=" ) );
	for capability in [ None, Some( false ), Some( true ) ] {
		provider.options.capabilities.image = capability;
		provider.model = "gemini-3-fixture".into();
		let Ok( chat ) = chat::request( &provider, &history, &[] ) else { panic!( "chat" ); };
		let Ok( responses ) = responses::request( &provider, &history, &[] ) else { panic!( "responses" ); };
		let Ok( bedrock ) = bedrock::request( &provider, &history, &[] ) else { panic!( "bedrock" ); };
		let Ok( anthropic ) = anthropic::request( &provider, &history, &[] ) else { panic!( "anthropic" ); };
		let Ok( gemini ) = gemini::request( &provider, &history, &[] ) else { panic!( "gemini" ); };
		for body in [ &chat, &responses, &bedrock, &anthropic, &gemini ] {
			let raw = body.to_string();
			assert!( raw.contains( "图前" ) && raw.contains( "图后" ) );
			for bytes in [ "Zmlyc3Q=", "c2Vjb25k" ] { assert_eq!( raw.matches( bytes ).count(), usize::from( capability == Some( true ) ) ); }
		}
		if capability == Some( true ) {
			let messages = &chat["messages"];
			assert_eq!( messages[2]["tool_call_id"], "first" );
			assert_eq!( messages[3]["tool_call_id"], "second" );
			assert_eq!( messages[4]["content"][1]["type"], "image_url" );
			assert_eq!( messages[4]["content"][3]["image_url"]["url"], "data:image/png;base64,c2Vjb25k" );
			let Some( results ) = responses["input"].as_array() else { panic!( "缺少请求项" ); };
			let Some( first ) = results.iter().find( |part| part["type"] == "function_call_output" && part["call_id"] == "first" ) else { panic!( "未配对工具结果" ); };
			assert_eq!( first["output"][1]["type"], "input_image" );
			assert_eq!( bedrock["messages"][2]["content"][0]["toolResult"]["content"][1]["image"]["source"]["bytes"], "Zmlyc3Q=" );
			assert_eq!( anthropic["messages"][2]["content"][1]["content"][1]["source"]["data"], "c2Vjb25k" );
			assert_eq!( gemini["contents"][2]["parts"][1]["functionResponse"]["parts"][0]["inlineData"]["data"], "c2Vjb25k" );
		}
	}
	assert_eq!( original, history );
}

#[ test ]
fn media_projection_keeps_recent_images_without_modifying_originals() {
	let messages = ( 0..10 ).map( |n| Message::UserRich { content: n.to_string(), attachments: vec![ InputAttachment::Image { mime_type: "image/png".into(), data: "YWJj".into() } ] } ).collect::< Vec< _ > >();
	let visible = media::history( &messages, Some( true ) ).map( |( row, _ )| row.into_owned() ).collect::< Vec< _ > >();
	assert!( matches!( &visible[1], Message::User { content } if content.starts_with( '1' ) ) );
	assert_eq!( visible[2..], messages[2..] );
	assert!( media::history( &messages, Some( false ) ).all( |( row, _ )| matches!( row.as_ref(), Message::User { .. } ) ) );
}

async fn complete( provider: &OpenAiProvider, messages: &[ Message ] ) -> ( Result< ModelResponse, AgentError >, String ) {
	let ( tx, mut rx ) = mpsc::channel( 256 );
	let cancel = CancellationToken::new();
	let result = provider.complete( messages, &[], &tx, &cancel ).await;
	let mut text = String::new();
	while let Ok( event ) = rx.try_recv() { if let AgentEvent::TextDelta { text: delta } = event { text.push_str( &delta ); } }
	( result, text )
}

fn user() -> Vec< Message > { vec![ Message::User { content: "测试".into() } ] }

// ND-Astralan · 在编码后的请求上检查，避免只测试菜单能否保存。
#[ tokio::test ]
async fn effort_defaults_off_and_overrides_have_distinct_wire_formats() {
	let ( mut provider, _, task ) = fixture( ProviderProtocol::ChatCompletions, vec![] ).await;
	task.abort();
	provider.options.name = Some( "deepseek".into() );
	let Ok( default ) = chat::request( &provider, &user(), &[] ) else { panic!( "默认请求" ) };
	assert!( default.get( "thinking" ).is_none() && default.get( "reasoning_effort" ).is_none() );
	provider.options.reasoning_effort = Some( "none".into() );
	let Ok( off ) = chat::request( &provider, &user(), &[] ) else { panic!( "关闭思考" ) };
	assert_eq!( off[ "thinking" ][ "type" ], "disabled" );
	assert!( off.get( "reasoning_effort" ).is_none() );
	provider.options.reasoning_effort = Some( "max".into() );
	let Ok( highest ) = chat::request( &provider, &user(), &[] ) else { panic!( "最高档" ) };
	assert_eq!( highest[ "thinking" ][ "type" ], "enabled" );
	assert_eq!( highest[ "reasoning_effort" ], "max" );

	provider.options.name = Some( "openai-api".into() );
	provider.options.reasoning_effort = Some( "none".into() );
	provider.options.chat_max_completion_tokens = true;
	let Ok( chat ) = chat::request( &provider, &user(), &[] ) else { panic!( "Chat 请求" ) };
	assert_eq!( chat[ "reasoning_effort" ], "none" );
	assert!( chat.get( "thinking" ).is_none() && chat.get( "max_tokens" ).is_none() );
	assert_eq!( chat[ "max_completion_tokens" ], provider.options.max_output_tokens );
	provider.options.chat_max_completion_tokens = false;
	provider.options.protocol = ProviderProtocol::Responses;
	provider.options.reasoning_effort = Some( "extra_high".into() );
	provider.options.effort_format = EffortFormat::Custom;
	let Ok( custom ) = responses::request( &provider, &user(), &[] ) else { panic!( "Responses 请求" ) };
	assert_eq!( custom[ "reasoning" ][ "effort" ], "extra_high" );
	assert!( custom.get( "reasoning_effort" ).is_none() );

	provider.options.name = Some( "anthropic".into() );
	provider.options.protocol = ProviderProtocol::Anthropic;
	provider.options.reasoning_effort = Some( "xhigh".into() );
	provider.options.effort_format = EffortFormat::Standard;
	let Ok( claude ) = anthropic::request( &provider, &user(), &[] ) else { panic!( "Claude 请求" ) };
	assert_eq!( claude[ "thinking" ][ "type" ], "adaptive" );
	assert_eq!( claude[ "output_config" ][ "effort" ], "xhigh" );
	provider.options.name = Some( "gemini".into() );
	provider.options.protocol = ProviderProtocol::Gemini;
	provider.options.reasoning_effort = Some( "minimal".into() );
	let Ok( gemini ) = gemini::request( &provider, &user(), &[] ) else { panic!( "Gemini 请求" ) };
	assert_eq!( gemini[ "generationConfig" ][ "thinkingConfig" ][ "thinkingLevel" ], "MINIMAL" );
}

#[ tokio::test ]
async fn gemini_stream_keeps_signatures_private_replays_native_parts_and_counts_thinking() {
	let parts = json!( [ { "text": "private", "thought": true, "thoughtSignature": "signature" }, { "text": "可见" }, { "functionCall": { "id": "native-call", "name": "read", "args": { "path": "a" } }, "thoughtSignature": "tool-signature" } ] );
	let reply = Reply::sse( &[ json!( { "candidates": [ { "content": { "parts": parts }, "finishReason": "STOP" } ], "usageMetadata": { "promptTokenCount": 10, "candidatesTokenCount": 4, "thoughtsTokenCount": 8, "cachedContentTokenCount": 2 } } ) ], false );
	let ( mut provider, state, task ) = fixture( ProviderProtocol::Gemini, vec![ reply ] ).await; provider.model = "gemini-3-fixture".into();
	let ( result, text ) = complete( &provider, &user() ).await; let result = match result { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( text, "可见" ); assert_eq!( result.tool_calls[ 0 ].id, "native-call" ); assert_eq!( result.usage.as_ref().and_then( |usage| usage.output_tokens ), Some( 12 ) );
	let headers = state.requests(); assert_eq!( headers[ 0 ].headers.get( "x-goog-api-key" ).and_then( |value| value.to_str().ok() ), Some( "fixture-not-a-real-key" ) ); assert!( headers[ 0 ].headers.get( "authorization" ).is_none() );
	let history = vec![ Message::AssistantRich { content: result.content, tool_calls: result.tool_calls, reasoning: result.reasoning }, Message::Tool { tool_call_id: "native-call".into(), name: "read".into(), content: "ok".into(), is_error: false } ];
	let body = match gemini::request( &provider, &history, &[] ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( body[ "contents" ][ 0 ][ "parts" ], parts ); assert_eq!( body[ "contents" ][ 1 ][ "parts" ][ 0 ][ "functionResponse" ][ "id" ], "native-call" );
	provider.endpoint.push_str( "/other" ); assert!( gemini::request( &provider, &history, &[] ).is_err() ); task.abort();
}

#[ tokio::test ]
async fn failed_stream_retains_usage_capture_and_does_not_emit_private_reasoning() {
	let reply = Reply::sse( &[ json!( { "type": "message_start", "message": { "role": "assistant", "content": [], "usage": { "input_tokens": 4, "output_tokens": 0, "cache_read_input_tokens": 6 } } } ), json!( { "type": "error", "error": { "message": "fixture" } } ) ], false );
	let ( provider, _, task ) = fixture( ProviderProtocol::Anthropic, vec![ reply ] ).await; let ( tx, _rx ) = mpsc::channel( 10 ); let capture = UsageCapture::default();
	assert!( provider.complete_tracked( &user(), &[], &tx, &CancellationToken::new(), &capture ).await.is_err() );
	let usage = match capture.snapshot() { Ok( Some( usage ) ) => usage, _ => panic!( "usage missing" ) }; assert_eq!( usage.input_tokens, Some( 10 ) ); task.abort();
}

fn aws_frame( kind: &str, value: &Value ) -> Vec< u8 > {
	let mut headers = Vec::new(); for ( name, value ) in [ ( ":message-type", "event" ), ( ":event-type", kind ) ] { headers.push( name.len() as u8 ); headers.extend_from_slice( name.as_bytes() ); headers.push( 7 ); headers.extend_from_slice( &( value.len() as u16 ).to_be_bytes() ); headers.extend_from_slice( value.as_bytes() ); }
	let payload = value.to_string(); let total = 16 + headers.len() + payload.len(); let mut bytes = Vec::new(); bytes.extend_from_slice( &( total as u32 ).to_be_bytes() ); bytes.extend_from_slice( &( headers.len() as u32 ).to_be_bytes() ); bytes.extend_from_slice( &crc32fast::hash( &bytes ).to_be_bytes() ); bytes.extend_from_slice( &headers ); bytes.extend_from_slice( payload.as_bytes() ); bytes.extend_from_slice( &crc32fast::hash( &bytes ).to_be_bytes() ); bytes
}

#[ tokio::test ]
async fn bedrock_eventstream_crc_fragmentation_tools_and_native_reasoning_round_trip() {
	let values = [
		( "messageStart", json!( { "role": "assistant" } ) ),
		( "contentBlockDelta", json!( { "contentBlockIndex": 0, "delta": { "reasoningContent": { "text": "secret", "signature": "signed" } } } ) ),
		( "contentBlockStop", json!( { "contentBlockIndex": 0 } ) ),
		( "contentBlockDelta", json!( { "contentBlockIndex": 1, "delta": { "text": "ok" } } ) ),
		( "contentBlockStop", json!( { "contentBlockIndex": 1 } ) ),
		( "contentBlockStart", json!( { "contentBlockIndex": 2, "start": { "toolUse": { "toolUseId": "call", "name": "read" } } } ) ),
		( "contentBlockDelta", json!( { "contentBlockIndex": 2, "delta": { "toolUse": { "input": "{\"path\":\"a\"}" } } } ) ),
		( "contentBlockStop", json!( { "contentBlockIndex": 2 } ) ),
		( "messageStop", json!( { "stopReason": "tool_use" } ) ),
		( "metadata", json!( { "usage": { "inputTokens": 5, "outputTokens": 4, "cacheReadInputTokens": 10, "cacheWriteInputTokens": 2 } } ) ),
	];
	let wire = values.iter().flat_map( |( kind, value )| aws_frame( kind, value ) ).collect::< Vec< _ > >(); let mut decoder = aws::EventDecoder::default(); let mut completion = bedrock::Completion::default(); let mut visible = String::new();
	for chunk in wire.chunks( 3 ) { for ( kind, value ) in match decoder.push( chunk ) { Ok( events ) => events, Err( error ) => panic!( "{error}" ) } { for delta in match completion.consume( &kind, &value ) { Ok( deltas ) => deltas, Err( error ) => panic!( "{error}" ) } { visible.push_str( &delta ); } } }
	assert!( decoder.is_empty() ); assert_eq!( visible, "ok" ); let ( provider, _, task ) = fixture( ProviderProtocol::BedrockConverse, Vec::new() ).await; let result = match completion.finish( &provider ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( result.tool_calls[ 0 ].arguments, json!( { "path": "a" } ) ); assert_eq!( result.usage.as_ref().and_then( |usage| usage.input_tokens ), Some( 17 ) );
	let history = vec![ Message::AssistantRich { content: result.content, tool_calls: result.tool_calls, reasoning: result.reasoning }, Message::Tool { tool_call_id: "call".into(), name: "read".into(), content: "out".into(), is_error: false } ];
	let body = match bedrock::request( &provider, &history, &[] ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( body[ "messages" ][ 0 ][ "content" ][ 0 ][ "reasoningContent" ][ "reasoningText" ][ "signature" ], "signed" ); assert_eq!( body[ "messages" ][ 1 ][ "content" ][ 0 ][ "toolResult" ][ "toolUseId" ], "call" );
	let mut corrupt = aws_frame( "messageStart", &json!( { "role": "assistant" } ) ); corrupt[ 14 ] ^= 1; assert!( aws::EventDecoder::default().push( &corrupt ).is_err() ); task.abort();
}

#[ test ]
fn sigv4_is_deterministic_and_covers_path_query_token_payload_and_time() {
	let credentials = aws::AwsCredentials { access_key: "fixture-id".into(), secret_key: "fixture-secret".into(), session_token: Some( "fixture-session".into() ) };
	let url = match reqwest::Url::parse( "https://bedrock-runtime.us-east-1.amazonaws.com/model/a%3Ab/converse-stream?b=2&a=1" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let signed = |body: &[ u8 ]| match aws::sign( "POST", &url, body, "us-east-1", "bedrock", &credentials, "20260101T000000Z" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let first = signed( b"{}" ); assert_eq!( first, signed( b"{}" ) ); assert_ne!( first.get( "authorization" ), signed( b"{ }" ).get( "authorization" ) ); assert_eq!( first.get( "x-amz-security-token" ).and_then( |value| value.to_str().ok() ), Some( "fixture-session" ) );
}

#[ test ]
fn pricing_fixed_point_uses_entire_request_tier_and_marks_missing_rates_partial() {
	use aetherisle_core::{ CostStatus, ModelUsage };
	let rates = PricingRates { input_per_million: Some( "2".into() ), output_per_million: Some( "10".into() ), cache_read_per_million: Some( "0.2".into() ), cache_write_per_million: Some( "2.5".into() ), source: "fixture".into(), above_threshold_tokens: Some( 100 ), above_threshold: Some( Box::new( PricingRates { input_per_million: Some( "4".into() ), source: "fixture-tier".into(), ..PricingRates::default() } ) ), ..PricingRates::default() };
	let usage = ModelUsage { input_tokens: Some( 120 ), output_tokens: Some( 10 ), cached_input_tokens: Some( 20 ), cache_creation_input_tokens: Some( 0 ), ..ModelUsage::default() };
	assert!( rates.validate().is_ok() ); let cost = rates.calculate( &usage ); assert_eq!( cost.status, CostStatus::Known ); assert_eq!( cost.amount_usd.as_deref(), Some( "0.000504" ) );
	let mut unknown = usage; unknown.output_tokens = None; assert_eq!( rates.calculate( &unknown ).status, CostStatus::Partial );
	let invalid = PricingRates { input_per_million: Some( "0.0000000001".into() ), source: "fixture".into(), ..PricingRates::default() }; assert!( invalid.validate().is_err() );
}

async fn oauth_fixture( replies: Vec< Value > ) -> ( OAuthClient, Arc< Mutex< Vec< String > > >, tokio::task::JoinHandle< () > ) {
	let requests = Arc::new( Mutex::new( Vec::new() ) ); let responses = Arc::new( Mutex::new( VecDeque::from( replies ) ) ); let captured = requests.clone();
	let app = Router::new().fallback( post( move |body: String| { let requests = captured.clone(); let replies = responses.clone(); async move { match requests.lock() { Ok( mut values ) => values.push( body ), Err( _ ) => panic!( "lock" ) }; let value = match replies.lock() { Ok( mut values ) => match values.pop_front() { Some( value ) => value, None => panic!( "unexpected auth request" ) }, Err( _ ) => panic!( "lock" ) }; Json( value ) } } ) );
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let address = match listener.local_addr() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let task = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, app ).await { panic!( "{error}" ); } } );
	let client = match OAuthClient::new( OAuthFlow { provider: "fixture".into(), client_id: "public-fixture-client".into(), token_url: format!( "http://{address}/token" ), device_url: Some( format!( "http://{address}/device" ) ), authorization_url: Some( format!( "http://{address}/authorize" ) ), scope: "read".into(), refresh_header: None } ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	( client, requests, task )
}

#[ tokio::test ]
async fn oauth_device_poll_refresh_rotation_and_pkce_state_are_real_http() {
	let ( client, requests, task ) = oauth_fixture( vec![ json!( { "device_code": "device-fixture", "user_code": "ABCD", "verification_uri": "https://login.example/verify", "expires_in": 600, "interval": 5 } ), json!( { "error": "authorization_pending" } ), json!( { "error": "slow_down" } ), json!( { "access_token": "access-fixture", "refresh_token": "refresh-fixture", "expires_in": 60 } ), json!( { "access_token": "access-rotated", "refresh_token": "refresh-rotated", "expires_in": 3600 } ), json!( { "access_token": "pkce-fixture", "expires_in": 3600 } ) ] ).await;
	let device = match client.start_device().await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let serialized = match serde_json::to_string( &device ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !serialized.contains( "device-fixture" ) ); assert!( matches!( client.poll_device( &device ).await, Ok( DevicePoll::Pending ) ) ); assert!( matches!( client.poll_device( &device ).await, Ok( DevicePoll::SlowDown ) ) );
	let token = match client.poll_device( &device ).await { Ok( DevicePoll::Complete( value ) ) => value, _ => panic!( "token missing" ) }; let rotated = match client.refresh( &token ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( rotated.refresh_token.as_deref(), Some( "refresh-rotated" ) ); assert!( !format!( "{rotated:?}" ).contains( "refresh-rotated" ) );
	let pending = match client.begin_pkce( "http://127.0.0.1:12345/callback" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( client.finish_pkce( pending, "code", "wrong-state" ).await.is_err() );
	let pending = match client.begin_pkce( "http://127.0.0.1:12345/callback" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let state = pending.state.clone(); assert!( matches!( client.finish_pkce( pending, "code", &state ).await, Ok( token ) if token.access_token == "pkce-fixture" ) );
	let requests = match requests.lock() { Ok( value ) => value.clone(), Err( _ ) => panic!( "lock" ) }; assert_eq!( requests.len(), 6 ); assert!( requests[ 4 ].contains( "refresh_token=refresh-fixture" ) ); assert!( requests[ 5 ].contains( "code_verifier=" ) ); task.abort();
}

#[ tokio::test ]
async fn oauth_wrong_issuer_fails_before_network_and_token_file_rotation_preserves_credentials() {
	let ( client, requests, task ) = oauth_fixture( Vec::new() ).await;
	let token = TokenSet { access_token: "fixture-access".into(), refresh_token: Some( "fixture-refresh".into() ), expires_at: Some( 1 ), account_id: None, issuer: "https://different.example/token".into() }; assert!( client.refresh( &token ).await.is_err() ); assert_eq!( match requests.lock() { Ok( value ) => value.len(), Err( _ ) => panic!( "lock" ) }, 0 );
	let directory = std::env::temp_dir().join( format!( "hermes-auth-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &directory ) { panic!( "{error}" ); } let path = directory.join( "oauth.json" );
	if let Err( error ) = write_token_file( &path, &token ) { panic!( "{error}" ); } let mut rotated = token.clone(); rotated.refresh_token = Some( "fixture-rotated".into() ); if let Err( error ) = write_token_file( &path, &rotated ) { panic!( "{error}" ); }
	assert!( matches!( read_token_file( &path ), Ok( token ) if token.refresh_token.as_deref() == Some( "fixture-rotated" ) ) ); if let Err( error ) = std::fs::remove_dir_all( &directory ) { panic!( "{error}" ); } task.abort();
}

#[ test ]
fn native_attachments_and_routes_reject_invalid_input_instead_of_losing_it() {
	let video = InputAttachment::Video { name: "test.mp4".into(), mime_type: "video/mp4".into(), data: "YWJj".into() };
	assert!( matches!( wire::attachment( &video, ProviderProtocol::Gemini ), Ok( body ) if body == json!( { "inlineData": { "mimeType": "video/mp4", "data": "YWJj" } } ) ) );
	assert!( wire::attachment( &video, ProviderProtocol::ChatCompletions ).is_err() );
	let audio = InputAttachment::Audio { format: "mp3".into(), data: "YWJj".into() }; assert!( wire::attachment( &audio, ProviderProtocol::Gemini ).is_ok() ); assert!( wire::attachment( &audio, ProviderProtocol::BedrockConverse ).is_err() );
	let pdf = InputAttachment::Document { mime_type: "application/pdf".into(), name: "a.pdf".into(), data: "YWJj".into() }; assert!( wire::attachment( &pdf, ProviderProtocol::BedrockConverse ).is_ok() );
	let routing = RoutingConfig { headers: std::collections::BTreeMap::from( [ ( "Authorization".into(), "never-output".into() ) ] ), ..RoutingConfig::default() }; assert!( routing.validate().is_err() );
	assert!( matches!( provider_preset( "google" ), Some( preset ) if preset.protocol == ProviderProtocol::Gemini ) ); assert!( !routing::same_origin( "https://api.example:443/v1", "https://api.example:8443/v1" ) );
}

#[ tokio::test ]
async fn google_service_account_jwt_is_signed_and_cached_by_credential_contents() {
	let ( client, requests, task ) = oauth_fixture( vec![ json!( { "access_token": "gcp-first", "expires_in": 3600 } ), json!( { "access_token": "gcp-second", "expires_in": 3600 } ) ] ).await;
	let directory = std::env::temp_dir().join( format!( "hermes-google-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &directory ) { panic!( "{error}" ); } let path = directory.join( "service-account.json" );
	let document = |email: &str| json!( { "type": "service_account", "client_email": email, "private_key": test_key::PRIVATE, "private_key_id": "fixture-key", "token_uri": client.flow().token_url } );
	if let Err( error ) = std::fs::write( &path, document( "first@fixture.invalid" ).to_string() ) { panic!( "{error}" ); }
	let runtime = auth::AuthRuntime::default(); let config = AuthConfig::Google { credentials_file: Some( path.clone() ) }; let http = reqwest::Client::new();
	for _ in 0..2 { let value = match runtime.resolve( &config, &http, None, "authorization" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( value.headers.get( "authorization" ).and_then( |value| value.to_str().ok() ), Some( "Bearer gcp-first" ) ); }
	let captured = match requests.lock() { Ok( value ) => value.clone(), Err( _ ) => panic!( "lock" ) }; assert_eq!( captured.len(), 1 ); let form = match reqwest::Url::parse( &format!( "http://fixture.invalid/{}{}", "?", captured[ 0 ] ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let assertion = match form.query_pairs().find( |( name, _ )| name == "assertion" ) { Some( ( _, value ) ) => value.into_owned(), None => panic!( "assertion missing" ) };
	let key = match jsonwebtoken::DecodingKey::from_rsa_pem( test_key::PUBLIC.as_bytes() ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let mut validation = jsonwebtoken::Validation::new( jsonwebtoken::Algorithm::RS256 ); validation.set_audience( &[ &client.flow().token_url ] ); let verified = match jsonwebtoken::decode::< Value >( &assertion, &key, &validation ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( verified.claims[ "iss" ], "first@fixture.invalid" ); assert_eq!( verified.header.kid.as_deref(), Some( "fixture-key" ) );
	if let Err( error ) = std::fs::write( &path, document( "other@fixture.invalid" ).to_string() ) { panic!( "{error}" ); } let result = match runtime.resolve( &config, &http, None, "authorization" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( result.headers.get( "authorization" ).and_then( |value| value.to_str().ok() ), Some( "Bearer gcp-second" ) );
	if let Err( error ) = std::fs::remove_dir_all( directory ) { panic!( "{error}" ); } task.abort();
}

#[ tokio::test ]
async fn model_catalog_is_cached_per_account_and_exposes_capabilities_without_tokens() {
	use axum::routing::get;
	let requests = Arc::new( Mutex::new( Vec::< String >::new() ) ); let captured = requests.clone();
	let app = Router::new().route( "/v1/models", get( move |headers: HeaderMap| { let requests = captured.clone(); async move { let auth = match headers.get( "authorization" ).and_then( |value| value.to_str().ok() ) { Some( value ) => value.to_owned(), None => String::new() }; match requests.lock() { Ok( mut values ) => values.push( auth.clone() ), Err( _ ) => panic!( "lock" ) }; Json( json!( { "data": [ { "id": if auth.ends_with( "second" ) { "second-model" } else { "fixture-model" }, "context_length": 65536, "architecture": { "input_modalities": [ "text", "image" ] }, "supported_parameters": [ "tools" ], "pricing": { "prompt": "0.000002", "completion": "0.000010", "input_cache_read": "0.0000002" } } ] } ) ) } } ) );
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let address = match listener.local_addr() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let task = tokio::spawn( async move { if let Err( error ) = axum::serve( listener, app ).await { panic!( "{error}" ); } } );
	let ( mut provider, _, other ) = fixture( ProviderProtocol::ChatCompletions, Vec::new() ).await; other.abort(); provider.base_url = format!( "http://{address}/v1" ); provider.api_key = Some( "first".into() );
	let first = match provider.list_models( false ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( first[ 0 ].capabilities.context_tokens, Some( 65536 ) ); assert_eq!( first[ 0 ].capabilities.image, Some( true ) ); assert_eq!( first[ 0 ].capabilities.tools, Some( true ) );
	assert_eq!( first[ 0 ].capabilities.video, Some( false ) );
	assert!( provider.list_models( false ).await.is_ok() ); let rates = match provider.cached_rates( &auth::fingerprint( b"first" ) ) { Some( value ) => value, None => panic!( "rates missing" ) }; assert_eq!( rates.input_per_million.as_deref(), Some( "2" ) );
	provider.api_key = Some( "second".into() ); assert!( matches!( provider.list_models( false ).await, Ok( records ) if records[ 0 ].id == "second-model" ) ); let captured = match requests.lock() { Ok( value ) => value.clone(), Err( _ ) => panic!( "lock" ) }; assert_eq!( captured.len(), 2 );
	for entry in match std::fs::read_dir( &provider.cache_dir ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } { let path = match entry { Ok( value ) => value.path(), Err( error ) => panic!( "{error}" ) }; let body = match std::fs::read_to_string( path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !body.contains( "Bearer" ) ); }
	if let Err( error ) = std::fs::remove_dir_all( &provider.cache_dir ) { panic!( "{error}" ); } task.abort();
}

#[ test ]
fn provider_reported_cost_accepts_exact_scientific_decimal_and_overrides_estimates() {
	let usage = match wire::usage( &json!( { "prompt_tokens": 4, "completion_tokens": 2, "cost": "1.23e-7" } ), ProviderProtocol::ChatCompletions ) { Some( value ) => value, None => panic!( "usage" ) }; assert_eq!( usage.cost.as_ref().and_then( |cost| cost.amount_usd.as_deref() ), Some( "0.000000123" ) ); assert!( pricing::reported_cost( &json!( "1e-2147483648" ) ).is_none() ); assert!( pricing::reported_cost( &json!( "-1" ) ).is_none() );
}
fn chat_reply() -> Value { json!( { "choices": [ { "index": 0, "message": { "content": "ok" }, "finish_reason": "stop" } ] } ) }

#[ test ]
fn sse_handles_utf8_split_crlf_and_multiline() {
	let mut decoder = SseDecoder::default();
	let mut frames = Vec::new();
	for byte in "data: 中文\r\ndata: second\r\n\r\n".as_bytes() { match decoder.push( &[ *byte ] ) { Ok( batch ) => frames.extend( batch ), Err( error ) => panic!( "{error}" ) } }
	assert_eq!( frames, vec![ "中文\nsecond" ] );
}

#[ tokio::test ]
async fn chat_stream_preserves_text_tools_reasoning_and_tail_usage() {
	let reply = Reply::sse( &[
		json!( { "choices": [ { "index": 0, "delta": { "content": "  中文", "reasoning_content": "private" } } ] } ),
		json!( { "choices": [ { "index": 0, "delta": { "tool_calls": [ { "index": 0, "id": "c1", "function": { "name": "read_file", "arguments": "{\"path\":" } } ] } } ] } ),
		json!( { "choices": [ { "index": 0, "delta": { "tool_calls": [ { "index": 0, "function": { "arguments": "\"a.txt\"}" } } ] }, "finish_reason": "tool_calls" } ] } ),
		json!( { "choices": [], "usage": { "prompt_tokens": 20, "completion_tokens": 4, "prompt_cache_hit_tokens": 5, "completion_tokens_details": { "reasoning_tokens": 2 } } } ),
	], true );
	let ( provider, state, task ) = fixture( ProviderProtocol::ChatCompletions, vec![ reply ] ).await;
	let ( result, text ) = complete( &provider, &user() ).await;
	let result = match result { Ok( result ) => result, Err( error ) => panic!( "{error}" ) };
	assert_eq!( text, "  中文" ); assert_eq!( result.content, text );
	assert_eq!( result.tool_calls[ 0 ].arguments, json!( { "path": "a.txt" } ) );
	assert!( matches!( result.reasoning.as_slice(), [ ReasoningBlock::Plain { text } ] if text == "private" ) );
	assert!( matches!( result.usage, Some( usage ) if usage.input_tokens == Some( 20 ) && usage.cached_input_tokens == Some( 5 ) && usage.reasoning_tokens == Some( 2 ) ) );
	let requests = state.requests(); assert_eq!( requests[ 0 ].path, "/v1/chat/completions" ); assert_eq!( requests[ 0 ].body[ "stream_options" ][ "include_usage" ], true );
	task.abort();
}

#[ tokio::test ]
async fn anthropic_stream_replays_signed_thinking_and_pairs_parallel_tools() {
	let mut events = vec![ json!( { "type": "message_start", "message": { "usage": { "input_tokens": 3, "cache_read_input_tokens": 10, "cache_creation_input_tokens": 2 } } } ), json!( { "type": "ping" } ) ];
	events.extend( [ json!( { "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "", "signature": "" } } ), json!( { "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "secret thought" } } ), json!( { "type": "content_block_delta", "index": 0, "delta": { "type": "signature_delta", "signature": "signed" } } ), json!( { "type": "content_block_stop", "index": 0 } ) ] );
	for index in 1..=2 { events.extend( [ json!( { "type": "content_block_start", "index": index, "content_block": { "type": "tool_use", "id": format!( "call{index}" ), "name": "read_file", "input": {} } } ), json!( { "type": "content_block_delta", "index": index, "delta": { "type": "input_json_delta", "partial_json": "{\"path\":\"a.txt\"}" } } ), json!( { "type": "content_block_stop", "index": index } ) ] ); }
	events.extend( [ json!( { "type": "message_delta", "delta": { "stop_reason": "tool_use" }, "usage": { "output_tokens": 7 } } ), json!( { "type": "message_stop" } ) ] );
	let reply = Reply::json( json!( { "type": "message", "stop_reason": "end_turn", "content": [ { "type": "text", "text": "完成" } ], "usage": { "input_tokens": 1, "output_tokens": 1 } } ) );
	let ( mut provider, state, task ) = fixture( ProviderProtocol::Anthropic, vec![ Reply::sse( &events, false ), reply ] ).await;
	provider.options.cache_ttl = Some( CacheTtl::FiveMinutes );
	let ( result, text ) = complete( &provider, &user() ).await;
	let result = match result { Ok( result ) => result, Err( error ) => panic!( "{error}" ) };
	assert!( text.is_empty() ); assert_eq!( result.tool_calls.len(), 2 );
	assert!( matches!( result.usage, Some( usage ) if usage.input_tokens == Some( 15 ) && usage.output_tokens == Some( 7 ) ) );
	let mut history = user();
	history.push( Message::AssistantRich { content: result.content, tool_calls: result.tool_calls, reasoning: result.reasoning } );
	for index in 1..=2 { history.push( Message::Tool { tool_call_id: format!( "call{index}" ), name: "read_file".into(), content: "result".into(), is_error: index == 2 } ); }
	let ( result, text ) = complete( &provider, &history ).await; assert!( result.is_ok() ); assert_eq!( text, "完成" );
	let requests = state.requests(); let request = &requests[ 1 ];
	assert_eq!( request.path, "/v1/messages" ); assert!( request.headers.get( "authorization" ).is_none() ); assert!( request.headers.get( "x-api-key" ).is_some() );
	assert_eq!( request.body[ "messages" ][ 1 ][ "content" ][ 0 ][ "signature" ], "signed" );
	assert_eq!( request.body[ "messages" ][ 2 ][ "content" ][ 1 ][ "tool_use_id" ], "call2" );
	assert_eq!( request.body[ "messages" ][ 2 ][ "content" ][ 1 ][ "is_error" ], true );
	assert_eq!( request.body[ "messages" ][ 2 ][ "content" ][ 1 ][ "cache_control" ][ "ttl" ], "5m" );
	task.abort();
}

#[ tokio::test ]
async fn responses_stream_uses_final_encrypted_item_and_call_id() {
	let final_response = json!( { "status": "completed", "output": [ { "type": "reasoning", "id": "r1", "encrypted_content": "final-encrypted", "summary": [] }, { "type": "message", "status": "completed", "content": [ { "type": "output_text", "text": "你好" } ] }, { "type": "function_call", "id": "fc-item", "call_id": "real-call", "name": "read_file", "arguments": "{\"path\":\"x\"}", "status": "completed" } ], "usage": { "input_tokens": 13, "output_tokens": 2, "input_tokens_details": { "cached_tokens": 3 } } } );
	let events = [ json!( { "type": "response.output_item.added", "output_index": 0, "item": { "type": "reasoning", "encrypted_content": "partial" } } ), json!( { "type": "response.output_item.added", "output_index": 1, "item": { "type": "message" } } ), json!( { "type": "response.output_text.delta", "output_index": 1, "delta": "你" } ), json!( { "type": "response.output_text.delta", "output_index": 1, "delta": "好" } ), json!( { "type": "response.completed", "response": final_response } ) ];
	let ( provider, state, task ) = fixture( ProviderProtocol::Responses, vec![ Reply::sse( &events, false ), Reply::json( json!( { "status": "completed", "output": [ { "type": "message", "content": [ { "type": "output_text", "text": "ok" } ] } ] } ) ) ] ).await;
	let ( result, text ) = complete( &provider, &user() ).await;
	let result = match result { Ok( result ) => result, Err( error ) => panic!( "{error}" ) };
	assert_eq!( text, "你好" ); assert_eq!( result.tool_calls[ 0 ].id, "real-call" );
	let mut history = user(); history.push( Message::AssistantRich { content: result.content, tool_calls: result.tool_calls, reasoning: result.reasoning } ); history.push( Message::Tool { tool_call_id: "real-call".into(), name: "read_file".into(), content: "result".into(), is_error: false } );
	assert!( complete( &provider, &history ).await.0.is_ok() );
	let requests = state.requests(); let body = &requests[ 1 ].body;
	assert_eq!( body[ "store" ], false ); assert_eq!( body[ "input" ][ 1 ][ "encrypted_content" ], "final-encrypted" ); assert_eq!( body[ "input" ][ 4 ][ "call_id" ], "real-call" ); assert_eq!( body[ "input" ][ 4 ][ "type" ], "function_call_output" );
	task.abort();
}

#[ tokio::test ]
async fn retries_recoverable_http_status_but_never_replays_truncated_stream() {
	let unavailable = Reply { status: StatusCode::SERVICE_UNAVAILABLE, sse: false, body: "ignored".into(), delay_ms: 0, retry_after: Some( "0".into() ) };
	let ( provider, state, task ) = fixture( ProviderProtocol::ChatCompletions, vec![ unavailable, Reply::json( chat_reply() ) ] ).await;
	let ( result, text ) = complete( &provider, &user() ).await; assert!( result.is_ok() ); assert_eq!( text, "ok" ); assert_eq!( state.requests().len(), 2 ); task.abort();
	let partial = Reply::sse( &[ json!( { "choices": [ { "delta": { "content": "once" } } ] } ) ], false );
	let ( provider, state, task ) = fixture( ProviderProtocol::ChatCompletions, vec![ partial ] ).await;
	let ( result, text ) = complete( &provider, &user() ).await; assert!( result.is_err() ); assert_eq!( text, "once" ); assert_eq!( state.requests().len(), 1 ); task.abort();
}

#[ tokio::test ]
async fn cancellation_interrupts_retry_wait_and_stream_wait() {
	for stream_wait in [ false, true ] {
		let reply = if stream_wait { Reply { delay_ms: 10_000, ..Reply::json( chat_reply() ) } } else { Reply { status: StatusCode::TOO_MANY_REQUESTS, sse: false, body: String::new(), delay_ms: 0, retry_after: Some( "10".into() ) } };
		let ( mut provider, state, task ) = fixture( ProviderProtocol::ChatCompletions, vec![ reply ] ).await; provider.options.retry_max_delay_ms = 10_000;
		let cancel = CancellationToken::new(); let cloned = cancel.clone(); let ( tx, _rx ) = mpsc::channel( 4 );
		let running = tokio::spawn( async move { provider.complete( &user(), &[], &tx, &cloned ).await } );
		state.notified.notified().await; tokio::time::sleep( Duration::from_millis( 20 ) ).await; cancel.cancel();
		let result = match tokio::time::timeout( Duration::from_secs( 1 ), running ).await { Ok( Ok( result ) ) => result, _ => panic!( "cancellation stalled" ) };
		assert!( matches!( result, Err( AgentError::Cancelled ) ) ); assert_eq!( state.requests().len(), 1 ); task.abort();
	}
}

#[ tokio::test ]
async fn unknown_usage_stays_unknown_and_zero_stays_zero() {
	let protocols = [ ( ProviderProtocol::ChatCompletions, chat_reply() ), ( ProviderProtocol::Anthropic, json!( { "type": "message", "stop_reason": "end_turn", "content": [ { "type": "text", "text": "ok" } ] } ) ), ( ProviderProtocol::Responses, json!( { "status": "completed", "output": [ { "type": "message", "content": [ { "type": "output_text", "text": "ok" } ] } ] } ) ) ];
	for ( protocol, reply ) in protocols {
		let ( provider, _, task ) = fixture( protocol, vec![ Reply::json( reply ) ] ).await;
		let ( result, _ ) = complete( &provider, &user() ).await; let result = match result { Ok( result ) => result, Err( error ) => panic!( "{error}" ) }; assert!( result.usage.is_none() ); task.abort();
	}
	assert!( matches!( wire::usage( &json!( { "input_tokens": 0, "output_tokens": 0 } ), ProviderProtocol::Responses ), Some( usage ) if usage.input_tokens == Some( 0 ) && usage.output_tokens == Some( 0 ) ) );
}

#[ tokio::test ]
async fn unsupported_attachments_cross_issuer_reasoning_and_bad_pairing_fail_before_http() {
	let ( provider, state, task ) = fixture( ProviderProtocol::Anthropic, Vec::new() ).await;
	let unsupported = vec![ Message::UserRich { content: "x".into(), attachments: vec![ InputAttachment::Audio { format: "wav".into(), data: "YQ==".into() } ] } ];
	assert!( complete( &provider, &unsupported ).await.0.is_err() );
	let foreign = vec![ Message::AssistantRich { content: "x".into(), tool_calls: Vec::new(), reasoning: vec![ ReasoningBlock::Anthropic { issuer: "https://other/v1/messages".into(), model: provider.model.clone(), text: "private".into(), signature: "sig".into() } ] } ];
	assert!( complete( &provider, &foreign ).await.0.is_err() );
	let invalid = vec![ Message::Assistant { content: String::new(), tool_calls: vec![ ToolCall { id: "expected".into(), name: "read_file".into(), arguments: json!( {} ) } ] }, Message::Tool { tool_call_id: "wrong".into(), name: "read_file".into(), content: "x".into(), is_error: false } ];
	assert!( complete( &provider, &invalid ).await.0.is_err() ); assert!( state.requests().is_empty() ); task.abort();
}

#[ tokio::test ]
async fn rich_content_is_encoded_for_each_supported_protocol() {
	for protocol in [ ProviderProtocol::ChatCompletions, ProviderProtocol::Anthropic, ProviderProtocol::Responses ] {
		let ( provider, _, task ) = fixture( protocol, Vec::new() ).await;
		let messages = vec![ Message::UserRich { content: "image".into(), attachments: vec![ InputAttachment::Image { mime_type: "image/png".into(), data: "YQ==".into() } ] } ];
		let body = match protocol { ProviderProtocol::ChatCompletions => chat::request( &provider, &messages, &[] ), ProviderProtocol::Anthropic => anthropic::request( &provider, &messages, &[] ), ProviderProtocol::Responses => responses::request( &provider, &messages, &[] ), ProviderProtocol::Gemini => gemini::request( &provider, &messages, &[] ), ProviderProtocol::BedrockConverse => bedrock::request( &provider, &messages, &[] ) };
		let body = match body { Ok( body ) => body, Err( error ) => panic!( "{error}" ) }; assert!( body.to_string().contains( "YQ==" ) ); task.abort();
	}
	let bad = InputAttachment::Image { mime_type: "image/png".into(), data: "not base64".into() }; assert!( wire::attachment( &bad, ProviderProtocol::Responses ).is_err() );
	let pdf = InputAttachment::Document { mime_type: "application/pdf".into(), name: "a.pdf".into(), data: "YQ==".into() };
	assert!( wire::attachment( &pdf, ProviderProtocol::Responses ).is_ok() ); assert!( wire::attachment( &pdf, ProviderProtocol::Anthropic ).is_ok() ); assert!( wire::attachment( &pdf, ProviderProtocol::ChatCompletions ).is_err() );
}

#[ test ]
fn partial_or_invalid_tool_responses_cannot_become_success() {
	let mut chat = chat::Completion::default(); assert!( chat.consume( "[DONE]" ).is_err() );
	let mut anthropic = anthropic::Completion::default(); assert!( anthropic.consume( r#"{"type":"message_stop"}"# ).is_err() );
	let incomplete = json!( { "choices": [ { "message": { "tool_calls": [ { "id": "x", "function": { "name": "read_file", "arguments": "broken" } } ] }, "finish_reason": "length" } ] } ); assert!( chat::full( &incomplete ).is_err() );
	assert!( matches!( retry_after_delay( "2" ), Some( value ) if value == Duration::from_secs( 2 ) ) );
	assert!( retry_after_delay( "Wed, 21 Oct 2015 07:28:00 GMT" ).is_some() ); assert!( retry_after_delay( "invalid" ).is_none() );
}

#[ tokio::test ]
async fn retry_limits_non_retryable_errors_and_total_timeout_are_bounded() {
	let unavailable = || Reply { status: StatusCode::SERVICE_UNAVAILABLE, sse: false, body: "fixture-not-a-real-key".into(), delay_ms: 0, retry_after: None };
	let ( mut provider, state, task ) = fixture( ProviderProtocol::ChatCompletions, vec![ unavailable(), unavailable() ] ).await; provider.options.max_retries = 1;
	let ( result, _ ) = complete( &provider, &user() ).await; assert!( result.is_err() ); assert_eq!( state.requests().len(), 2 ); task.abort();
	let unauthorized = Reply { status: StatusCode::UNAUTHORIZED, ..unavailable() };
	let ( provider, state, task ) = fixture( ProviderProtocol::ChatCompletions, vec![ unauthorized ] ).await;
	let ( result, _ ) = complete( &provider, &user() ).await; let error = match result { Err( error ) => error, Ok( _ ) => panic!( "401 must fail" ) }; assert!( !error.to_string().contains( "fixture-not-a-real-key" ) ); assert_eq!( state.requests().len(), 1 ); task.abort();
	let cooldown = Reply { retry_after: Some( "3600".into() ), ..unavailable() };
	let ( provider, state, task ) = fixture( ProviderProtocol::ChatCompletions, vec![ cooldown ] ).await;
	assert!( complete( &provider, &user() ).await.0.is_err() ); assert_eq!( state.requests().len(), 1 ); task.abort();
	let ( mut provider, state, task ) = fixture( ProviderProtocol::ChatCompletions, vec![ Reply { delay_ms: 10_000, ..Reply::json( chat_reply() ) } ] ).await; provider.timeout = Duration::from_millis( 30 );
	assert!( complete( &provider, &user() ).await.0.is_err() ); assert_eq!( state.requests().len(), 1 ); task.abort();
}

#[ tokio::test ]
async fn responses_incomplete_and_mismatched_final_text_fail_without_tool_calls() {
	let ( provider, _, task ) = fixture( ProviderProtocol::Responses, Vec::new() ).await;
	let mut completion = responses::Completion::default();
	assert!( completion.consume( &json!( { "type": "response.incomplete", "response": { "status": "incomplete" } } ).to_string(), &provider ).is_err() );
	for event in [ json!( { "type": "response.output_item.added", "output_index": 0, "item": { "type": "message", "phase": "commentary" } } ), json!( { "type": "response.output_text.delta", "output_index": 0, "delta": "private commentary" } ) ] {
		let deltas = match completion.consume( &event.to_string(), &provider ) { Ok( deltas ) => deltas, Err( error ) => panic!( "{error}" ) }; assert!( deltas.is_empty() );
	}
	for event in [ json!( { "type": "response.output_item.added", "output_index": 1, "item": { "type": "message" } } ), json!( { "type": "response.output_text.delta", "output_index": 1, "delta": "original" } ) ] { assert!( completion.consume( &event.to_string(), &provider ).is_ok() ); }
	let done = json!( { "type": "response.completed", "response": { "status": "completed", "output": [ { "type": "message", "content": [ { "type": "output_text", "text": "changed" } ] } ] } } );
	assert!( completion.consume( &done.to_string(), &provider ).is_err() ); task.abort();
}
