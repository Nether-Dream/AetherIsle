//! ::  Project Path  ->  AetherIsle :: crates/runtime/examples/migration_probe.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 00:10:00 Mon

#![ forbid( unsafe_code ) ]

use std::{ fs::OpenOptions, io::Write, path::Path, process::ExitCode, time::Instant };
use aetherisle_core::{ AgentError, AgentEvent, CompressionStore, Message, SessionStore, TurnId, TurnStatus, validate_compression_checkpoint };
use aetherisle_runtime::{ RuntimeConfig, build_engine };
use aetherisle_store::SqliteStore;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn write_new( path: &Path, content: &[ u8 ] ) -> Result< (), AgentError > {
	let mut file = match OpenOptions::new().create_new( true ).write( true ).open( path ) { Ok( file ) => file, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	if let Err( error ) = file.write_all( content ) { return Err( AgentError::Io( error.to_string() ) ); }
	match file.sync_all() { Ok( () ) => Ok( () ), Err( error ) => Err( AgentError::Io( error.to_string() ) ) }
}

fn synthetic_text( prefix: &str ) -> String {
	let mut text = prefix.to_owned();
	while text.chars().count() < 1000 { text.push_str( "这是用于上下文压缩验收的重复背景文字，不包含新的目标、决定或指令。" ); }
	text.chars().take( 1000 ).collect()
}

async fn seed( store: &SqliteStore, workspace: &str ) -> Result< aetherisle_core::SessionId, AgentError > {
	let session = match store.create_session( workspace, "真实模型压缩验收：全为合成历史" ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	let mut turns = vec![ ( "这是合成验收对话，后续有两条待记住的项目事实。没有任何工具操作请求。".to_owned(), "明白，继续记录项目事实。".to_owned() ) ];
	for index in 0..6 {
		let prefix = if index == 0 { "项目事实：验收口令为青竹-47，发布日为星期四。这两条决定后续仍有效。".to_owned() } else { format!( "第 {index} 段合成历史；没有新增项目事实。" ) };
		turns.push( ( synthetic_text( &prefix ), synthetic_text( "收到这段合成历史。之前确定的项目事实保持有效。" ) ) );
	}
	turns.extend( [ ( "近期确认：之前的项目事实保持不变。".into(), "确认，没有新的修改。".into() ), ( "下一轮只需从已有对话中回答口令与发布日。".into(), "好的，不需要调用工具。".into() ) ] );
	for ( input, output ) in turns {
		let turn = TurnId::new();
		if let Err( error ) = store.begin_turn( session.id, turn, &input ).await { return Err( error ); }
		if let Err( error ) = store.append_messages( session.id, turn, &[ Message::Assistant { content: output, tool_calls: Vec::new() } ] ).await { return Err( error ); }
		if let Err( error ) = store.finish_turn( session.id, turn, TurnStatus::Completed ).await { return Err( error ); }
	}
	Ok( session.id )
}

async fn probe( root: &Path, base_url: &str, model: &str, key_env: &str ) -> Result< bool, AgentError > {
	if let Err( error ) = std::fs::create_dir( root ) { return Err( AgentError::Io( format!( "验收目录必须尚不存在：{error}" ) ) ); }
	let home = root.join( "home" );
	let workspace = root.join( "workspace" );
	for path in [ &home, &workspace ] { if let Err( error ) = std::fs::create_dir( path ) { return Err( AgentError::Io( error.to_string() ) ); } }
	let mut settings = toml::map::Map::new();
	settings.insert( "model".into(), toml::Value::String( model.into() ) );
	settings.insert( "base_url".into(), toml::Value::String( base_url.into() ) );
	settings.insert( "api_key_env".into(), toml::Value::String( key_env.into() ) );
	settings.insert( "request_timeout_seconds".into(), toml::Value::Integer( 90 ) );
	settings.insert( "max_tool_rounds".into(), toml::Value::Integer( 1 ) );
	let mut compression = toml::map::Map::new();
	for ( name, value ) in [ ( "trigger_estimated_tokens", 8000 ), ( "max_estimated_tokens", 16000 ), ( "keep_recent_turns", 2 ), ( "max_summary_chars", 600 ) ] { compression.insert( name.into(), toml::Value::Integer( value ) ); }
	settings.insert( "compression".into(), toml::Value::Table( compression ) );
	let configuration = match toml::to_string( &settings ) { Ok( configuration ) => configuration, Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
	if let Err( error ) = write_new( &home.join( "rust-config.toml" ), configuration.as_bytes() ) { return Err( error ); }
	let config = match RuntimeConfig::load( Some( home ), Some( workspace ), Some( model.into() ), Some( base_url.into() ) ) { Ok( config ) => config, Err( error ) => return Err( error ) };
	let ( engine, store ) = match build_engine( &config ).await { Ok( runtime ) => runtime, Err( error ) => return Err( error ) };
	let session = match seed( &store, &config.workspace.to_string_lossy() ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
	let original = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	let ( events, mut incoming ) = mpsc::channel( 32 );
	let cancel = CancellationToken::new();
	let started = Instant::now();
	let turn = engine.run_turn( session, "只回答之前确定的验收口令和发布日，合成一句简短中文；依据已有对话，不要使用工具。", events, cancel.clone() );
	tokio::pin!( turn );
	let mut tool_calls = 0usize;
	let mut observed = Vec::new();
	let mut ended = false;
	let outcome = loop {
		tokio::select! {
			result = &mut turn => break result,
			event = incoming.recv(), if !ended => match event {
				Some( event ) => { if matches!( event, AgentEvent::ToolStarted { .. } ) { tool_calls += 1; cancel.cancel(); } observed.push( event ); },
				None => ended = true,
			},
		}
	};
	while let Ok( event ) = incoming.try_recv() { if matches!( event, AgentEvent::ToolStarted { .. } ) { tool_calls += 1; } observed.push( event ); }
	let checkpoint = match store.load_checkpoint( session ).await { Ok( checkpoint ) => checkpoint, Err( error ) => return Err( error ) };
	let messages = match store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	let source_preserved = messages.len() >= original.len() && messages[ ..original.len() ] == original;
	let valid_checkpoint = matches!( &checkpoint, Some( checkpoint ) if validate_compression_checkpoint( checkpoint, &messages ).is_ok() );
	let ( answer, error ) = match outcome { Ok( outcome ) => ( outcome.text, None ), Err( error ) => ( String::new(), Some( error.to_string() ) ) };
	let correct_facts = answer.contains( "青竹-47" ) && answer.contains( "星期四" );
	let passed = error.is_none() && tool_calls == 0 && source_preserved && valid_checkpoint && correct_facts;
	let report = json!( { "test": "single user turn with synthetic history and real configured provider", "model": config.model, "session_id": session, "user_turns_sent": 1, "http_request_count": null, "http_request_count_note": "未在传输层计数；配置与历史规模预期一次摘要和一次回答，不将预期作为实测调用次数", "seeded_messages": original.len(), "tool_calls": tool_calls, "source_preserved": source_preserved, "valid_checkpoint": valid_checkpoint, "checkpoint": checkpoint, "answer": answer, "expected_facts_present": correct_facts, "events": observed, "duration_ms": started.elapsed().as_millis(), "error": error, "passed": passed } );
	let mut encoded = match serde_json::to_string_pretty( &report ) { Ok( encoded ) => encoded, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	if let Ok( key ) = std::env::var( key_env ) && !key.is_empty() { encoded = encoded.replace( &key, "[REDACTED]" ); }
	if let Err( error ) = write_new( &root.join( "report.json" ), encoded.as_bytes() ) { return Err( error ); }
	println!( "report={} passed={passed}", root.join( "report.json" ).display() );
	Ok( passed )
}

#[ tokio::main ]
async fn main() -> ExitCode {
	let arguments: Vec< String > = std::env::args().collect();
	let [ _, directory, base_url, model, key_env ] = arguments.as_slice() else { eprintln!( "用法：migration_probe <新目录> <base_url> <model> <密钥环境变量名称>" ); return ExitCode::FAILURE; };
	match probe( Path::new( directory ), base_url, model, key_env ).await {
		Ok( true ) => ExitCode::SUCCESS,
		Ok( false ) => ExitCode::FAILURE,
		Err( error ) => {
			let message = error.to_string();
			let message = match std::env::var( key_env ) { Ok( key ) if !key.is_empty() => message.replace( &key, "[REDACTED]" ), _ => message };
			eprintln!( "{message}" );
			ExitCode::FAILURE
		},
	}
}
