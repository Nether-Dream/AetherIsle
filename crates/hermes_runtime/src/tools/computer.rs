//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/computer.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:41:17 Mon

use std::{ collections::HashMap, path::PathBuf, process::Stdio, time::Duration };
use base64::Engine;
use hermes_core::{ AgentError, SessionId, ToolOutput, ToolSpec };
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio::{ io::{ AsyncBufReadExt, AsyncWriteExt, BufReader }, process::{ Child, ChildStdin, ChildStdout, Command }, sync::Mutex };
use tokio_util::sync::CancellationToken;
use super::{ output, spec };

#[ derive( Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct ComputerConfig { pub executable: PathBuf, #[ serde( default ) ] pub args: Vec< String > }
struct Driver { child: Child, input: ChildStdin, reader: BufReader< ChildStdout >, id: u64, session: String, pid: Option< u64 >, window: Option< u64 >, tools: HashMap< String, Value > }
pub struct ComputerTools { config: ComputerConfig, workspace: PathBuf, drivers: Mutex< HashMap< SessionId, Driver > > }

impl ComputerTools {
	pub fn new( workspace: PathBuf, config: ComputerConfig ) -> Self { Self { workspace, config, drivers: Mutex::new( HashMap::new() ) } }
	pub fn specification() -> ToolSpec {
		spec( "computer_use", "通过显式配置的原生cua-driver控制桌面；Rust直接管理stdio协议和会话，不启动Python宿主。先capture或list_windows建立目标，默认后台输入，保留driver权限检查与结果。", json!( { "action": { "type": "string", "enum": [ "capture", "click", "double_click", "right_click", "middle_click", "drag", "scroll", "type", "key", "set_value", "wait", "list_apps", "list_windows", "focus_app" ] }, "mode": { "type": "string", "enum": [ "som", "vision", "ax" ] }, "app": { "type": "string" }, "pid": { "type": "integer" }, "window_id": { "type": "integer" }, "element": { "type": "integer" }, "coordinate": { "type": "array", "items": { "type": "integer" }, "minItems": 2, "maxItems": 2 }, "button": { "type": "string" }, "modifiers": { "type": "array", "items": { "type": "string" } }, "from_element": { "type": "integer" }, "to_element": { "type": "integer" }, "from_coordinate": { "type": "array", "items": { "type": "integer" } }, "to_coordinate": { "type": "array", "items": { "type": "integer" } }, "direction": { "type": "string" }, "amount": { "type": "integer" }, "value": { "type": "string" }, "text": { "type": "string" }, "keys": { "type": "string" }, "seconds": { "type": "number", "minimum": 0, "maximum": 30 }, "raise_window": { "type": "boolean" }, "delivery_mode": { "type": "string", "enum": [ "background", "foreground" ] }, "bring_to_front": { "type": "boolean" }, "capture_after": { "type": "boolean" } } ), &[ "action" ] )
	}
	pub async fn execute( &self, owner: SessionId, args: &Value, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let result = tokio::time::timeout( Duration::from_secs( 60 ), self.execute_inner( owner, args, cancel ) ).await;
		match result { Ok( result ) => result, Err( _ ) => Err( AgentError::Tool( "cua-driver操作超时；输入可能已执行，请先重新capture核实".into() ) ) }
	}
	async fn execute_inner( &self, owner: SessionId, args: &Value, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let action = match args[ "action" ].as_str() { Some( action ) => action, None => return Err( AgentError::Tool( "computer_use需要action".into() ) ) };
		if action == "wait" { let seconds = match args[ "seconds" ].as_f64() { Some( value ) if ( 0.0..=30.0 ).contains( &value ) => value, None => 1.0, _ => return Err( AgentError::Tool( "seconds为0..30".into() ) ) }; tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), _ = tokio::time::sleep( Duration::from_secs_f64( seconds ) ) => {} } return output( &json!( { "waited_seconds": seconds } ) ); }
		let mut drivers = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), drivers = self.drivers.lock() => drivers };
		if !drivers.contains_key( &owner ) {
			if drivers.len() >= 8 { return Err( AgentError::LimitExceeded( "最多8个桌面会话".into() ) ); }
			let driver = match Driver::start( &self.config, owner, cancel ).await { Ok( driver ) => driver, Err( error ) => return Err( error ) };
			drivers.insert( owner, driver );
		}
		let driver = match drivers.get_mut( &owner ) { Some( driver ) => driver, None => return Err( AgentError::Tool( "桌面会话丢失".into() ) ) };
		if let Some( pid ) = args[ "pid" ].as_u64() { driver.pid = Some( pid ); }
		if let Some( window ) = args[ "window_id" ].as_u64() { driver.window = Some( window ); }
		if matches!( action, "capture" | "focus_app" ) && ( args[ "app" ].is_string() || driver.pid.is_none() || driver.window.is_none() ) && args[ "app" ] != "screen" && args[ "app" ] != "desktop" {
			let result = match driver.tool( "list_windows", json!( { "on_screen_only": true } ), cancel ).await { Ok( result ) => result, Err( error ) => return Err( error ) };
			let windows = windows( &result );
			let app = args[ "app" ].as_str();
			let window = windows.iter().find( |window| match app { Some( app ) => [ "app_name", "name", "title", "bundle_id" ].iter().any( |key| window[ key ].as_str().is_some_and( |name| name.eq_ignore_ascii_case( app ) ) ), None => true } );
			if let Some( window ) = window { driver.pid = window[ "pid" ].as_u64(); driver.window = match window[ "window_id" ].as_u64() { Some( id ) => Some( id ), None => window[ "id" ].as_u64() }; } else { return Err( AgentError::Tool( "未发现指定窗口。先list_windows并显式提供pid/window_id，避免猜测目标".into() ) ); }
		}
		let mut params = json!( {} );
		if let Some( pid ) = driver.pid { params[ "pid" ] = json!( pid ); }
		if let Some( window ) = driver.window { params[ "window_id" ] = json!( window ); }
		let tool = match action {
			"list_apps" => "list_apps",
			"list_windows" => { params = json!( { "on_screen_only": true } ); "list_windows" },
			"capture" => { params[ "max_elements" ] = json!( 200 ); if matches!( args[ "app" ].as_str(), Some( "screen" | "desktop" ) ) { params = json!( {} ); "get_desktop_state" } else { "get_window_state" } },
			"focus_app" => { if args[ "raise_window" ].as_bool() != Some( true ) { return output( &json!( { "targeted": true, "pid": driver.pid, "window_id": driver.window, "raised": false } ) ); } "bring_to_front" },
			"click" | "double_click" | "right_click" | "middle_click" => { let button = match action { "right_click" => "right", "middle_click" => "middle", _ => match args[ "button" ].as_str() { Some( button ) => button, None => "left" } }; params[ "button" ] = json!( button ); if action == "double_click" { "double_click" } else { "click" } },
			"type" => { params[ "text" ] = args[ "text" ].clone(); "type_text" },
			"key" => { let keys = match args[ "keys" ].as_str() { Some( keys ) => keys, None => return Err( AgentError::Tool( "key需要keys".into() ) ) }; let parts: Vec< &str > = keys.split( '+' ).collect(); if parts.len() > 1 { params[ "keys" ] = json!( parts ); "hotkey" } else { params[ "key" ] = json!( keys ); "press_key" } },
			"scroll" => { params[ "direction" ] = args[ "direction" ].clone(); params[ "amount" ] = match args[ "amount" ].as_u64() { Some( amount ) => json!( amount.clamp( 1, 50 ) ), None => json!( 3 ) }; "scroll" },
			"drag" => "drag",
			"set_value" => { params[ "value" ] = args[ "value" ].clone(); "set_value" },
			_ => return Err( AgentError::Tool( "未知computer_use action".into() ) ),
		};
		let input = !matches!( action, "capture" | "list_apps" | "list_windows" | "focus_app" );
		if input {
			if driver.pid.is_none() || driver.window.is_none() { return Err( AgentError::Tool( "输入前必须capture确定目标窗口".into() ) ); }
			if let Some( value ) = args.get( "element" ) { params[ "element_index" ] = value.clone(); }
			if let Some( values ) = args[ "coordinate" ].as_array() { if values.len() != 2 || values.iter().any( |value| !value.is_i64() ) { return Err( AgentError::Tool( "coordinate须为两个整数".into() ) ); } params[ "x" ] = values[ 0 ].clone(); params[ "y" ] = values[ 1 ].clone(); }
			for name in [ "from_element", "to_element" ] { if let Some( value ) = args.get( name ) { params[ name ] = value.clone(); } }
			for prefix in [ "from", "to" ] { if let Some( values ) = args[ format!( "{prefix}_coordinate" ) ].as_array() { if values.len() != 2 || values.iter().any( |value| !value.is_i64() ) { return Err( AgentError::Tool( "drag坐标须为两个整数".into() ) ); } params[ format!( "{prefix}_x" ) ] = values[ 0 ].clone(); params[ format!( "{prefix}_y" ) ] = values[ 1 ].clone(); } }
			if let Some( modifiers ) = args.get( "modifiers" ) { params[ "modifier" ] = modifiers.clone(); }
			if args[ "delivery_mode" ] == "foreground" { params[ "delivery_mode" ] = json!( "foreground" ); }
			if args[ "bring_to_front" ].as_bool() == Some( true ) {
				if args[ "delivery_mode" ] != "foreground" { return Err( AgentError::Tool( "bring_to_front需要delivery_mode=foreground".into() ) ); }
				if let Err( error ) = driver.tool( "bring_to_front", json!( { "pid": driver.pid, "window_id": driver.window } ), cancel ).await { return Err( error ); }
			}
		}
		let mut result = match driver.tool( tool, params, cancel ).await { Ok( result ) => result, Err( error ) => return Err( error ) };
		if input && args[ "capture_after" ].as_bool() == Some( true ) { match driver.tool( "get_window_state", json!( { "pid": driver.pid, "window_id": driver.window, "max_elements": 200 } ), cancel ).await { Ok( capture ) => result[ "capture_after" ] = capture, Err( error ) => result[ "capture_error" ] = json!( error.to_string() ) } }
		if let Err( error ) = save_images( &self.workspace, &mut result, cancel ).await { return Err( error ); }
		output( &result )
	}
	pub async fn release( &self, owner: SessionId ) -> Result< (), AgentError > {
		let driver = self.drivers.lock().await.remove( &owner );
		if let Some( mut driver ) = driver { let result = tokio::time::timeout( Duration::from_secs( 3 ), driver.tool( "end_session", json!( {} ), &CancellationToken::new() ) ).await; if let Err( error ) = driver.child.kill().await { return Err( AgentError::Tool( error.to_string() ) ); } match result { Ok( Ok( _ ) ) => {}, Ok( Err( error ) ) => return Err( error ), Err( _ ) => return Err( AgentError::Tool( "桌面会话结束超时，代理子进程已终止".into() ) ) } }
		Ok( () )
	}
	pub async fn shutdown( &self ) -> Result< (), AgentError > { let owners: Vec< SessionId > = self.drivers.lock().await.keys().copied().collect(); for owner in owners { if let Err( error ) = self.release( owner ).await { return Err( error ); } } Ok( () ) }
}

impl Driver {
	async fn start( config: &ComputerConfig, owner: SessionId, cancel: &CancellationToken ) -> Result< Self, AgentError > {
		let mut command = Command::new( &config.executable );
		if config.args.is_empty() { command.arg( "mcp" ); } else { command.args( &config.args ); }
		command.stdin( Stdio::piped() ).stdout( Stdio::piped() ).stderr( Stdio::null() ).kill_on_drop( true );
		#[ cfg( windows ) ]
		command.creation_flags( 0x08000000 );
		let mut child = match command.spawn() { Ok( child ) => child, Err( error ) => return Err( AgentError::Tool( format!( "启动cua-driver失败：{error}" ) ) ) };
		let input = match child.stdin.take() { Some( input ) => input, None => return Err( AgentError::Tool( "cua-driver缺少输入管道".into() ) ) };
		let stdout = match child.stdout.take() { Some( stdout ) => stdout, None => return Err( AgentError::Tool( "cua-driver缺少输出管道".into() ) ) };
		let mut driver = Self { child, input, reader: BufReader::new( stdout ), id: 1, session: format!( "hermes-{owner}" ), pid: None, window: None, tools: HashMap::new() };
		if let Err( error ) = driver.rpc( "initialize", json!( { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "HermesAgentRust", "version": "0.1.0" } } ), cancel ).await { return Err( error ); }
		if let Err( error ) = driver.input.write_all( b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n" ).await { return Err( AgentError::Tool( error.to_string() ) ); }
		let tools = match driver.rpc( "tools/list", json!( {} ), cancel ).await { Ok( tools ) => tools, Err( error ) => return Err( error ) };
		if let Some( tools ) = tools[ "tools" ].as_array() { for tool in tools { if let Some( name ) = tool[ "name" ].as_str() { driver.tools.insert( name.into(), tool[ "inputSchema" ].clone() ); } } }
		if let Err( error ) = driver.tool( "start_session", json!( {} ), cancel ).await { return Err( error ); }
		Ok( driver )
	}
	async fn tool( &mut self, name: &str, mut args: Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if !self.tools.contains_key( name ) { return Err( AgentError::Tool( format!( "当前cua-driver没有{name}能力，未调用替代动作" ) ) ); }
		args[ "session" ] = json!( self.session );
		let result = match self.rpc( "tools/call", json!( { "name": name, "arguments": args } ), cancel ).await { Ok( result ) => result, Err( error ) => return Err( error ) };
		if result[ "isError" ].as_bool() == Some( true ) { return Err( AgentError::Tool( format!( "cua-driver拒绝或失败：{result}" ) ) ); }
		Ok( result )
	}
	async fn rpc( &mut self, method: &str, params: Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let id = self.id;
		self.id += 1;
		let message = format!( "{}\n", json!( { "jsonrpc": "2.0", "id": id, "method": method, "params": params } ) );
		if let Err( error ) = self.input.write_all( message.as_bytes() ).await { return Err( AgentError::Tool( error.to_string() ) ); }
		if let Err( error ) = self.input.flush().await { return Err( AgentError::Tool( error.to_string() ) ); }
		loop {
			let mut line = Vec::new();
			loop {
				let data = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), data = self.reader.fill_buf() => data };
				let data = match data { Ok( data ) if !data.is_empty() => data, Ok( _ ) => return Err( AgentError::Tool( "cua-driver连接已关闭".into() ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
				let end = data.iter().position( |byte| *byte == b'\n' );
				let count = match end { Some( index ) => index + 1, None => data.len() };
				if line.len() + count > 24 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "cua-driver单帧超过24 MiB".into() ) ); }
				line.extend_from_slice( &data[ ..count ] );
				self.reader.consume( count );
				if end.is_some() { break; }
			}
			let response = match serde_json::from_slice::< Value >( &line ) { Ok( response ) => response, Err( error ) => return Err( AgentError::Tool( format!( "cua-driver协议错误：{error}" ) ) ) };
			if response[ "id" ].as_u64() != Some( id ) { continue; }
			if let Some( error ) = response.get( "error" ) { return Err( AgentError::Tool( format!( "cua-driver协议错误：{error}" ) ) ); }
			return Ok( response[ "result" ].clone() );
		}
	}
}

fn windows( value: &Value ) -> Vec< Value > {
	if let Some( windows ) = value[ "structuredContent" ][ "windows" ].as_array() { return windows.clone(); }
	if let Some( windows ) = value[ "structuredContent" ].as_array() { return windows.clone(); }
	if let Some( content ) = value[ "content" ].as_array() {
		for block in content {
			if let Some( text ) = block[ "text" ].as_str() && let Ok( value ) = serde_json::from_str::< Value >( text ) {
				if let Some( windows ) = value.as_array() { return windows.clone(); }
				if let Some( windows ) = value[ "windows" ].as_array() { return windows.clone(); }
			}
		}
	}
	Vec::new()
}

async fn save_images( workspace: &std::path::Path, value: &mut Value, cancel: &CancellationToken ) -> Result< (), AgentError > {
	let mut blocks = Vec::new();
	if let Some( content ) = value[ "content" ].as_array() { blocks.extend( content.clone() ); }
	if let Some( content ) = value[ "capture_after" ][ "content" ].as_array() { blocks.extend( content.clone() ); }
	let mut images = Vec::new();
	for block in blocks.iter().filter( |block| block[ "type" ] == "image" ).take( 4 ) {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		let data = match block[ "data" ].as_str() { Some( data ) => data, None => continue };
		let bytes = match base64::engine::general_purpose::STANDARD.decode( data ) { Ok( bytes ) if bytes.len() <= 16 * 1024 * 1024 => bytes, Ok( _ ) => return Err( AgentError::LimitExceeded( "桌面截图超过16 MiB".into() ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let extension = if block[ "mimeType" ] == "image/jpeg" { "jpg" } else { "png" };
		let path = match super::files::ensure_parent( workspace, &format!( ".hermes-computer/{}.{extension}", uuid::Uuid::new_v4() ) ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
		if let Err( error ) = tokio::fs::write( &path, bytes ).await { return Err( AgentError::Tool( error.to_string() ) ); }
		images.push( json!( { "path": path, "media_type": block[ "mimeType" ] } ) );
	}
	if let Some( content ) = value[ "content" ].as_array_mut() { content.retain( |block| block[ "type" ] != "image" ); }
	if let Some( content ) = value[ "capture_after" ][ "content" ].as_array_mut() { content.retain( |block| block[ "type" ] != "image" ); }
	value[ "screenshots" ] = json!( images );
	Ok( () )
}
