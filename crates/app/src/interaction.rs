//! ::  Project Path  ->  AetherIsle :: crates/app/src/interaction.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:25:00 Mon

use std::io::Write;
use crossterm::event::{ Event, EventStream, KeyCode, KeyEventKind, KeyModifiers };
use futures_util::StreamExt;
use aetherisle_core::AgentError;
use aetherisle_runtime::{ InteractionHub, InteractionRequest };
use serde_json::{ Value, json };
use tokio::io::{ AsyncBufReadExt, BufReader };
use tokio_util::sync::CancellationToken;

struct RawInput;
impl Drop for RawInput { fn drop( &mut self ) { if let Err( error ) = crossterm::terminal::disable_raw_mode() { eprintln!( "恢复输入模式：{error}" ); } } }

pub async fn read_secret( cancel: &CancellationToken ) -> Result< String, AgentError > {
	if let Err( error ) = crossterm::terminal::enable_raw_mode() { return Err( AgentError::Io( error.to_string() ) ); }
	let _raw = RawInput; let mut events = EventStream::new(); let mut answer = String::new();
	loop {
		let event = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), event = events.next() => event };
		match event {
			Some( Ok( Event::Paste( text ) ) ) if answer.len().saturating_add( text.len() ) <= 8192 && !text.chars().any( char::is_control ) => answer.push_str( &text ),
			Some( Ok( Event::Key( key ) ) ) if key.kind != KeyEventKind::Release => match key.code {
				KeyCode::Enter => { eprintln!(); return Ok( answer ); },
				KeyCode::Esc => return Err( AgentError::Cancelled ),
				KeyCode::Char( 'c' ) if key.modifiers.contains( KeyModifiers::CONTROL ) => { cancel.cancel(); return Err( AgentError::Cancelled ); },
				KeyCode::Backspace => { answer.pop(); },
				KeyCode::Char( character ) if !key.modifiers.intersects( KeyModifiers::CONTROL | KeyModifiers::ALT ) && answer.len() < 8192 => answer.push( character ),
				_ => {},
			},
			Some( Ok( _ ) ) => {},
			Some( Err( error ) ) => return Err( AgentError::Io( error.to_string() ) ),
			None => return Err( AgentError::Cancelled ),
		}
	}
}

pub async fn drive< T >( operation: impl std::future::Future< Output = Result< T, AgentError > >, hub: &InteractionHub, session: aetherisle_core::SessionId, input: &mut BufReader< tokio::io::Stdin >, cancel: &CancellationToken ) -> Result< T, AgentError > {
	tokio::pin!( operation );
	let mut tick = tokio::time::interval( std::time::Duration::from_millis( 100 ) );
	loop {
		tokio::select! {
			result = &mut operation => return result,
			signal = tokio::signal::ctrl_c() => { if let Err( error ) = signal { eprintln!( "{error}" ); } cancel.cancel(); return operation.await; },
			_ = tick.tick() => {
				let pending = match hub.pending( Some( session ) ) { Ok( value ) => value, Err( error ) => { cancel.cancel(); return Err( error ); } };
				for request in pending {
					match tokio::time::timeout( std::time::Duration::from_secs( request.timeout_seconds ), answer( hub, &request, input, cancel ) ).await { Ok( Ok( () ) ) => {}, Ok( Err( error ) ) => { cancel.cancel(); return Err( error ); }, Err( _ ) => { cancel.cancel(); return Err( AgentError::Cancelled ); } }
				}
			},
		}
	}
}

async fn read_line( input: &mut BufReader< tokio::io::Stdin >, cancel: &CancellationToken ) -> Result< String, AgentError > {
	let mut answer = String::new();
	let read = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), signal = tokio::signal::ctrl_c() => { if let Err( error ) = signal { eprintln!( "{error}" ); } cancel.cancel(); return Err( AgentError::Cancelled ); }, read = input.read_line( &mut answer ) => read };
	match read { Ok( 0 ) => Err( AgentError::Cancelled ), Ok( _ ) => Ok( answer.trim_end_matches( [ '\r', '\n' ] ).into() ), Err( error ) => Err( AgentError::Io( error.to_string() ) ) }
}

pub async fn answer( hub: &InteractionHub, request: &InteractionRequest, input: &mut BufReader< tokio::io::Stdin >, cancel: &CancellationToken ) -> Result< (), AgentError > {
	eprintln!( "\n{}", request.title );
	if request.kind == "approval" { eprintln!( "{}\n输入 yes 批准这次操作；其他回答拒绝。", request.details ); }
	if let Some( options ) = request.details[ "options" ].as_array() { for option in options { if let Some( text ) = option.as_str() { eprintln!( "  {text}" ); } } }
	let response = if request.kind == "secret" {
		eprintln!( "输入内容不会回显。" );
		match read_secret( cancel ).await { Ok( value ) => Value::String( value ), Err( AgentError::Cancelled ) => Value::Null, Err( error ) => return Err( error ) }
	} else if let Some( questions ) = request.details[ "questions" ].as_array() {
		let mut answers = serde_json::Map::new();
		for question in questions {
			let Some( id ) = question[ "id" ].as_str() else { return Err( AgentError::InvalidInput( "交互问题缺少ID".into() ) ); };
			if let Some( title ) = question[ "question" ].as_str() { eprintln!( "{title}" ); }
			let response = if question[ "secret" ] == true { read_secret( cancel ).await } else { read_line( input, cancel ).await };
			let value = match response { Ok( value ) => value, Err( AgentError::Cancelled ) => return hub.reply( request.session, request.id, Value::Null ), Err( error ) => return Err( error ) };
			answers.insert( id.into(), json!( { "answers": [ value ] } ) );
		}
		json!( { "answers": answers } )
	} else {
		eprint!( "回答 > " ); if let Err( error ) = std::io::stderr().flush() { return Err( AgentError::Io( error.to_string() ) ); }
		let answer = match read_line( input, cancel ).await { Ok( answer ) => answer, Err( AgentError::Cancelled ) => return hub.reply( request.session, request.id, Value::Null ), Err( error ) => return Err( error ) };
		if request.kind == "approval" { Value::Bool( answer.trim() == "yes" ) } else { Value::String( answer ) }
	};
	hub.reply( request.session, request.id, response )
}
