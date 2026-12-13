//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider_bridge_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:16:14 Mon

use super::*;
use hermes_core::TurnStatus;
use hermes_store::SqliteStore;
use std::sync::atomic::{ AtomicUsize, Ordering };

fn tool() -> ToolSpec { ToolSpec { name: "test_tool".into(), description: "fixture only".into(), parameters: json!( { "type": "object", "properties": {} } ) } }

#[ test ]
fn acp_tools_validate_json_ids_names_and_model_permissions() {
	let text = "before<tool_call>{\"id\":\"a\",\"function\":{\"name\":\"test_tool\",\"arguments\":\"{}\"}}</tool_call>after";
	let ( content, calls ) = match extract_tool_calls( text, &[ tool() ] ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( content, "beforeafter" ); assert_eq!( calls[ 0 ].name, "test_tool" );
	assert!( extract_tool_calls( &format!( "{text}{text}" ), &[ tool() ] ).is_err() ); assert!( extract_tool_calls( text, &[] ).is_err() ); assert!( extract_tool_calls( "<tool_call>broken", &[ tool() ] ).is_err() );
	let bare = "{\"function\":{\"name\":\"test_tool\",\"arguments\":{}}}"; assert!( matches!( extract_tool_calls( bare, &[ tool() ] ), Ok( ( _, calls ) ) if calls.len() == 1 ) );
	let session = json!( { "sessionId": "s", "configOptions": [ { "id": "model", "options": [ { "value": "allowed" }, { "value": "disabled", "_meta": { "copilotEnablement": "disabled" } } ] } ] } ); assert!( acp_model_selection( &session, "disabled" ).is_err() ); assert!( acp_model_selection( &session, "absent" ).is_err() ); let selected = match acp_model_selection( &session, "allowed" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( selected.0, "session/set_config_option" );
}

#[ test ]
fn approvals_require_explicit_boolean_and_do_not_grant_session_permissions() {
	for answer in [ json!( "true" ), json!( { "decision": "accept" } ), json!( 1 ), json!( false ) ] { let result = match approval_answer( "item/commandExecution/requestApproval", &json!( {} ), answer ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( result[ "decision" ], "decline" ); }
	let params = json!( { "permissions": { "fileSystem": { "write": [ "D:/workspace" ] } } } ); let result = match approval_answer( "item/permissions/requestApproval", &params, json!( true ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( result[ "permissions" ], params[ "permissions" ] ); assert_eq!( result[ "scope" ], "turn" );
	let filtered = approval_details( &json!( { "command": "echo harmless", "env": { "PRIVATE_TOKEN": "private" }, "authorization": "private" } ) ); assert!( filtered.get( "env" ).is_none() && filtered.get( "authorization" ).is_none() );
}

#[ test ]
fn usage_counts_all_model_steps_once_without_previous_thread_history() {
	let mut projection = Projection::default();
	let first = project_usage( &json!( { "last": { "inputTokens": 10, "outputTokens": 3 }, "total": { "inputTokens": 110, "outputTokens": 23 } } ), &mut projection ); assert_eq!( first.input_tokens, Some( 10 ) );
	let second = project_usage( &json!( { "last": { "inputTokens": 7, "outputTokens": 4 }, "total": { "inputTokens": 117, "outputTokens": 27 } } ), &mut projection ); assert_eq!( second.input_tokens, Some( 17 ) ); assert_eq!( second.output_tokens, Some( 7 ) );
	let repeated = project_usage( &json!( { "last": { "inputTokens": 7, "outputTokens": 4 }, "total": { "inputTokens": 117, "outputTokens": 27 } } ), &mut projection ); assert_eq!( repeated.input_tokens, Some( 17 ) );
}

#[ tokio::test ]
async fn persisted_unknown_tool_request_is_never_executed_again() {
	let root = std::env::temp_dir().join( format!( "hermes-bridge-test-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
	let store = match SqliteStore::open( root.join( "state.db" ) ) { Ok( value ) => Arc::new( value ), Err( error ) => panic!( "{error}" ) }; let session = match store.create_session( &root.to_string_lossy(), "fixture" ).await { Ok( value ) => value.id, Err( error ) => panic!( "{error}" ) }; let turn = TurnId::new(); if let Err( error ) = store.begin_turn( session, turn, "test" ).await { panic!( "{error}" ); }
	let tools = Arc::new( CounterTools { store: store.clone(), calls: AtomicUsize::new( 0 ) } ); let provider = match BridgeProvider::new( BridgeConfig::default(), root.clone(), root.clone(), tools.clone(), store.clone(), Arc::new( DenyBridgeApproval ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let call = ToolCall { id: "unknown-execution".into(), name: "test_tool".into(), arguments: json!( {} ) };
	if let Err( error ) = store.append_messages( session, turn, &[ Message::Assistant { content: String::new(), tool_calls: vec![ call.clone() ] } ] ).await { panic!( "{error}" ); }
	let ( events, _receiver ) = mpsc::channel( 32 ); let cancel = CancellationToken::new(); let capture = UsageCapture::default(); let specs = [ tool() ]; let context = RequestContext { session, turn: Some( turn ), events: &events, cancel: &cancel, capture: &capture, deadline: Instant::now() + Duration::from_secs( 5 ), thread_id: None, tools: &specs }; let mut projection = Projection { prompt_started: true, ..Projection::default() };
	assert!( provider.execute_tool( call.clone(), &context, &mut projection ).await.is_err() ); assert_eq!( tools.calls.load( Ordering::SeqCst ), 0 );
	if let Err( error ) = store.append_messages( session, turn, &[ Message::Tool { tool_call_id: call.id.clone(), name: call.name.clone(), content: "already completed".into(), is_error: false } ] ).await { panic!( "{error}" ); }
	let mut recovered = Projection { prompt_started: true, ..Projection::default() }; let result = match provider.execute_tool( call, &context, &mut recovered ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( result.content, "already completed" ); assert_eq!( tools.calls.load( Ordering::SeqCst ), 0 );
	drop( provider ); drop( tools ); drop( store ); if root.parent() == Some( std::env::temp_dir().as_path() ) && matches!( root.file_name().and_then( |value| value.to_str() ), Some( value ) if value.starts_with( "hermes-bridge-test-" ) ) && let Err( error ) = std::fs::remove_dir_all( root ) { panic!( "{error}" ); }
}

struct CounterTools { store: Arc< SqliteStore >, calls: AtomicUsize }
#[ async_trait ]
impl ToolExecutor for CounterTools {
	fn specifications( &self ) -> Vec< ToolSpec > { vec![ tool() ] }
	async fn execute( &self, session: SessionId, call: &ToolCall, _cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > { let messages = match self.store.load_messages( session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; assert!( messages.iter().flat_map( Message::tool_calls ).any( |stored| stored == call ) ); self.calls.fetch_add( 1, Ordering::SeqCst ); Ok( ToolOutput { content: "fixture tool finished".into(), is_error: false } ) }
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn codex_stdio_dynamic_tools_usage_persistent_resume_and_shutdown() {
	let root = std::env::temp_dir().join( format!( "hermes-bridge-test-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
	let script = root.join( "fixture.ps1" );
	let source = r#"$ErrorActionPreference = 'Stop'
function Send($value) { [Console]::Out.WriteLine(($value | ConvertTo-Json -Depth 30 -Compress)); [Console]::Out.Flush() }
while ($null -ne ($line = [Console]::In.ReadLine())) {
	$request = $line | ConvertFrom-Json
	switch ($request.method) {
		'initialize' { Send @{id=$request.id;result=@{}} }
		'initialized' { }
		'thread/start' { Add-Content -LiteralPath (Join-Path $PSScriptRoot 'requests.log') -Value 'start'; Send @{id=$request.id;result=@{thread=@{id='fixture-thread';turns=@()}}} }
		'thread/resume' { Add-Content -LiteralPath (Join-Path $PSScriptRoot 'requests.log') -Value 'resume'; Send @{id=$request.id;result=@{thread=@{id=$request.params.threadId;turns=@()}}} }
		'turn/start' {
			$turn = [guid]::NewGuid().ToString()
			$hostCall = [guid]::NewGuid().ToString()
			Send @{id=$request.id;result=@{turn=@{id=$turn;status='inProgress'}}}
			Send @{method='thread/tokenUsage/updated';params=@{threadId='fixture-thread';tokenUsage=@{last=@{inputTokens=10;outputTokens=3;cachedInputTokens=2}}}}
			Send @{id=700;method='item/commandExecution/requestApproval';params=@{threadId='fixture-thread';turnId=$turn;command='fixture command'}}
			$approval = [Console]::In.ReadLine() | ConvertFrom-Json
			if ($approval.result.decision -ne 'decline') { exit 9 }
			Send @{id=701;method='item/tool/call';params=@{threadId='fixture-thread';turnId=$turn;callId=$hostCall;tool='test_tool';arguments=@{}}}
			$reply = [Console]::In.ReadLine() | ConvertFrom-Json
			if ($reply.result.success -ne $true) { exit 8 }
			Send @{method='item/agentMessage/delta';params=@{threadId='fixture-thread';turnId=$turn;delta='done'}}
			Send @{method='item/completed';params=@{threadId='fixture-thread';turnId=$turn;item=@{id='answer';type='agentMessage';text='done'}}}
			Send @{method='turn/completed';params=@{threadId='fixture-thread';turn=@{id=$turn;status='completed'}}}
		}
		'turn/interrupt' { Send @{id=$request.id;result=@{}} }
	}
}
"#;
	if let Err( error ) = std::fs::write( &script, source ) { panic!( "{error}" ); }
	let store = match SqliteStore::open( root.join( "state.db" ) ) { Ok( value ) => Arc::new( value ), Err( error ) => panic!( "{error}" ) }; let tools = Arc::new( CounterTools { store: store.clone(), calls: AtomicUsize::new( 0 ) } ); let config = BridgeConfig { command: "powershell.exe".into(), args: vec![ "-NoProfile".into(), "-NonInteractive".into(), "-ExecutionPolicy".into(), "Bypass".into(), "-File".into(), script.to_string_lossy().into_owned() ], timeout_secs: 15, ..BridgeConfig::default() };
	let session = match store.create_session( &root.to_string_lossy(), "fixture" ).await { Ok( value ) => value.id, Err( error ) => panic!( "{error}" ) };
	for input in [ "first", "second after restart" ] {
		let provider = match BridgeProvider::new( config.clone(), root.clone(), root.clone(), tools.clone(), store.clone(), Arc::new( DenyBridgeApproval ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let turn = TurnId::new(); let messages = match store.begin_turn( session, turn, input ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let ( events, mut receiver ) = mpsc::channel( 32 ); let drain = tokio::spawn( async move { while receiver.recv().await.is_some() {} } ); let capture = UsageCapture::default();
		let response = match provider.complete_for_session( session, Some( turn ), &messages, &[ tool() ], &events, &CancellationToken::new(), &capture ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( response.content, "done" ); assert!( response.tool_calls.is_empty() ); assert_eq!( response.usage.and_then( |usage| usage.input_tokens ), Some( 10 ) );
		if let Err( error ) = store.append_messages( session, turn, &[ Message::Assistant { content: response.content, tool_calls: Vec::new() } ] ).await { panic!( "{error}" ); }
		if let Err( error ) = store.finish_turn( session, turn, TurnStatus::Completed ).await { panic!( "{error}" ); }
		if let Err( error ) = provider.shutdown().await { panic!( "{error}" ); } drop( events ); if let Err( error ) = drain.await { panic!( "{error}" ); }
	}
	assert_eq!( tools.calls.load( Ordering::SeqCst ), 2 ); let log = match std::fs::read_to_string( root.join( "requests.log" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( log.lines().collect::< Vec< _ > >(), vec![ "start", "resume" ] );
	drop( tools ); drop( store ); if root.parent() == Some( std::env::temp_dir().as_path() ) && matches!( root.file_name().and_then( |value| value.to_str() ), Some( value ) if value.starts_with( "hermes-bridge-test-" ) ) && let Err( error ) = std::fs::remove_dir_all( &root ) { panic!( "{error}" ); }
}
