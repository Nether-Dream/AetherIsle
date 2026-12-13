//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/browser.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:41:17 Mon

use std::{ collections::{ HashMap, VecDeque }, path::PathBuf, sync::Arc, time::Duration };
use base64::Engine;
use futures_util::{ SinkExt, StreamExt };
use hermes_core::{ AgentError, SessionId, ToolCall, ToolOutput, ToolSpec };
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio::sync::Mutex;
use tokio_tungstenite::{ MaybeTlsStream, WebSocketStream, tungstenite::{ Message, protocol::WebSocketConfig } };
use tokio_util::sync::CancellationToken;
use super::{ output, spec };

#[ derive( Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct BrowserConfig { pub endpoint: String }

type Socket = WebSocketStream< MaybeTlsStream< tokio::net::TcpStream > >;
struct BrowserSession { socket: Socket, next_id: u64, target: String, attached: String, events: VecDeque< Value > }
pub struct BrowserTools { config: BrowserConfig, workspace: PathBuf, sessions: Mutex< HashMap< SessionId, Arc< Mutex< BrowserSession > > > >, secrets: Mutex< HashMap< SessionId, Vec< zeroize::Zeroizing< String > > > > }

impl BrowserTools {
	pub fn new( workspace: PathBuf, config: BrowserConfig ) -> Result< Self, AgentError > {
		let url = match reqwest::Url::parse( &config.endpoint ) { Ok( url ) => url, Err( error ) => return Err( AgentError::InvalidInput( format!( "CDP endpoint无效：{error}" ) ) ) };
		if !matches!( url.scheme(), "http" | "https" | "ws" | "wss" ) || url.password().is_some() || !url.username().is_empty() { return Err( AgentError::InvalidInput( "CDP endpoint须为无内嵌凭据的HTTP(S)/WS(S)".into() ) ); }
		Ok( Self { config, workspace, sessions: Mutex::new( HashMap::new() ), secrets: Mutex::new( HashMap::new() ) } )
	}
	pub fn specifications() -> Vec< ToolSpec > {
		vec![
			spec( "browser_navigate", "在当前会话独立CDP标签页导航；HTTP(S)/about:blank。返回导航结果，下一步snapshot检查页面。", json!( { "url": { "type": "string" } } ), &[ "url" ] ),
			spec( "browser_snapshot", "读取当前DOM文字与可交互元素ref；最多2000元素/60000字符，密码值不返回。ref与当前页面绑定。", json!( { "full": { "type": "boolean" }, "user_task": { "type": "string" } } ), &[] ),
			spec( "browser_click", "点击当前snapshot中的ref元素。", json!( { "ref": { "type": "string" } } ), &[ "ref" ] ),
			spec( "browser_type", "向当前snapshot中的ref输入文本并触发input/change。", json!( { "ref": { "type": "string" }, "text": { "type": "string" } } ), &[ "ref", "text" ] ),
			spec( "browser_scroll", "滚动当前页面。", json!( { "direction": { "type": "string", "enum": [ "up", "down", "left", "right" ] }, "amount": { "type": "integer", "minimum": 1, "maximum": 10000 } } ), &[] ),
			spec( "browser_back", "返回当前标签页的上一条浏览历史。", json!( {} ), &[] ),
			spec( "browser_press", "向当前标签页发送按键或组合键，如Enter、Tab、Control+a。", json!( { "key": { "type": "string" } } ), &[ "key" ] ),
			spec( "browser_get_images", "列出当前页面图像URL、alt和尺寸，最多200项。", json!( {} ), &[] ),
			spec( "browser_vision", "截取当前标签页PNG并保存到工作区，返回路径；图像语义分析需要vision_analyze配置。", json!( { "question": { "type": "string" }, "annotate": { "type": "boolean" } } ), &[] ),
			spec( "browser_console", "读取有界CDP控制台事件，或显式执行expression并返回值。", json!( { "clear": { "type": "boolean" }, "expression": { "type": "string" } } ), &[] ),
			spec( "browser_exec", "在当前标签页执行JavaScript表达式；Rust直接调用CDP，不执行旧Python browser-use代码。可返回Promise。", json!( { "code": { "type": "string" }, "language": { "type": "string", "enum": [ "javascript" ] }, "session": { "type": "string" }, "timeout_s": { "type": "number", "minimum": 1, "maximum": 60 } } ), &[ "code" ] ),
			spec( "browser_cdp", "向当前会话独立标签页发送CDP方法及参数，返回原始协议结果。target_id仅允许当前会话标签页。", json!( { "method": { "type": "string" }, "params": { "type": "object" }, "target_id": { "type": "string" }, "frame_id": { "type": "string" }, "timeout": { "type": "number", "minimum": 1, "maximum": 60 } } ), &[ "method" ] ),
			spec( "browser_dialog", "读取或处理JavaScript弹窗：list/accept/dismiss。", json!( { "action": { "type": "string", "enum": [ "list", "accept", "dismiss" ] }, "prompt_text": { "type": "string" }, "dialog_id": { "type": "string" } } ), &[ "action" ] ),
		]
	}
	async fn session( &self, owner: SessionId, cancel: &CancellationToken ) -> Result< Arc< Mutex< BrowserSession > >, AgentError > {
		let mut sessions = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), guard = self.sessions.lock() => guard };
		if let Some( session ) = sessions.get( &owner ) { return Ok( session.clone() ); }
		if sessions.len() >= 16 { return Err( AgentError::LimitExceeded( "CDP最多16个活动会话".into() ) ); }
		let endpoint = if self.config.endpoint.starts_with( "http" ) {
			let client = match reqwest::Client::builder().redirect( reqwest::redirect::Policy::none() ).timeout( Duration::from_secs( 15 ) ).build() { Ok( client ) => client, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
			let response = match client.get( format!( "{}/json/version", self.config.endpoint.trim_end_matches( '/' ) ) ).send().await { Ok( response ) if response.status().is_success() => response, Ok( response ) => return Err( AgentError::Tool( format!( "CDP发现HTTP{}", response.status() ) ) ), Err( error ) => return Err( AgentError::Tool( format!( "CDP发现失败：{error}" ) ) ) };
			let mut bytes = Vec::new();
			let mut stream = response.bytes_stream();
			while let Some( chunk ) = stream.next().await { let chunk = match chunk { Ok( chunk ) => chunk, Err( _ ) => return Err( AgentError::Tool( "CDP发现响应中断".into() ) ) }; if bytes.len() + chunk.len() > 1024 * 1024 { return Err( AgentError::LimitExceeded( "CDP发现响应过大".into() ) ); } bytes.extend_from_slice( &chunk ); }
			let value = match serde_json::from_slice::< Value >( &bytes ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
			match value[ "webSocketDebuggerUrl" ].as_str() { Some( value ) => value.to_string(), None => return Err( AgentError::Tool( "CDP发现未返回webSocketDebuggerUrl".into() ) ) }
		} else { self.config.endpoint.clone() };
		let config = WebSocketConfig::default().max_message_size( Some( 24 * 1024 * 1024 ) ).max_frame_size( Some( 24 * 1024 * 1024 ) );
		let connection = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), result = tokio::time::timeout( Duration::from_secs( 15 ), tokio_tungstenite::connect_async_with_config( &endpoint, Some( config ), false ) ) => result };
		let socket = match connection { Ok( Ok( ( socket, _ ) ) ) => socket, Ok( Err( error ) ) => return Err( AgentError::Tool( format!( "CDP连接失败：{error}" ) ) ), Err( _ ) => return Err( AgentError::Tool( "CDP连接超时".into() ) ) };
		let mut state = BrowserSession { socket, next_id: 1, target: String::new(), attached: String::new(), events: VecDeque::new() };
		let created = match state.call( "Target.createTarget", json!( { "url": "about:blank" } ), false, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		state.target = match created[ "targetId" ].as_str() { Some( target ) => target.to_string(), None => return Err( AgentError::Tool( "CDP未返回targetId；endpoint须是browser调试连接而非page连接".into() ) ) };
		let attached = match state.call( "Target.attachToTarget", json!( { "targetId": state.target, "flatten": true } ), false, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		state.attached = match attached[ "sessionId" ].as_str() { Some( value ) => value.to_string(), None => return Err( AgentError::Tool( "CDP未返回sessionId".into() ) ) };
		for method in [ "Page.enable", "Runtime.enable", "Log.enable" ] { if let Err( error ) = state.call( method, json!( {} ), true, cancel ).await { return Err( error ); } }
		let session = Arc::new( Mutex::new( state ) );
		sessions.insert( owner, session.clone() );
		Ok( session )
	}
	pub async fn execute( &self, owner: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let timeout = match call.arguments.get( "timeout" ).or_else( || call.arguments.get( "timeout_s" ) ) { Some( value ) => match value.as_f64() { Some( value ) if ( 1.0..=60.0 ).contains( &value ) => value, _ => return Err( AgentError::Tool( "浏览器timeout为1..60秒".into() ) ) }, None => 30.0 };
		let result = match tokio::time::timeout( Duration::from_secs_f64( timeout ), self.execute_inner( owner, call, cancel ) ).await { Ok( result ) => result, Err( _ ) => Err( AgentError::Tool( "浏览器操作超时；动作可能已发出，先snapshot核实再重试".into() ) ) };
		let secrets = self.secrets.lock().await;
		let Some( values ) = secrets.get( &owner ) else { return result; };
		match result {
			Ok( mut output ) => { let mut value = match serde_json::from_str::< Value >( &output.content ) { Ok( value ) => value, Err( _ ) => Value::String( output.content ) }; redact_secrets( &mut value, values ); output.content = value.to_string(); Ok( output ) },
			Err( AgentError::Cancelled ) => Err( AgentError::Cancelled ),
			Err( error ) => { let mut value = Value::String( error.to_string() ); redact_secrets( &mut value, values ); match value { Value::String( text ) => Err( AgentError::Tool( text ) ), _ => Err( AgentError::Tool( "浏览器操作失败".into() ) ) } },
		}
	}
	pub async fn register_secret( &self, owner: SessionId, value: &str ) -> Result< (), AgentError > {
		if value.is_empty() || value.len() > 8192 { return Err( AgentError::InvalidInput( "凭据长度无效".into() ) ); }
		let mut secrets = self.secrets.lock().await; let entries = match secrets.entry( owner ) { std::collections::hash_map::Entry::Occupied( entry ) => entry.into_mut(), std::collections::hash_map::Entry::Vacant( entry ) => entry.insert( Vec::new() ) };
		if entries.iter().any( |entry| entry.as_str() == value ) { return Ok( () ); }
		if entries.len() >= 64 { return Err( AgentError::LimitExceeded( "当前会话已保护64项秘密，请关闭会话后新建".into() ) ); }
		entries.push( zeroize::Zeroizing::new( value.to_owned() ) ); entries.sort_by_key( |value| std::cmp::Reverse( value.len() ) ); Ok( () )
	}
	async fn execute_inner( &self, owner: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let session = match self.session( owner, cancel ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
		let mut session = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), guard = session.lock() => guard };
		let args = &call.arguments;
		let value = match call.name.as_str() {
			"browser_navigate" => {
				let url = match string( args, "url" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				if url != "about:blank" && !url.starts_with( "https://" ) && !url.starts_with( "http://" ) { return Err( AgentError::Tool( "导航只接受HTTP(S)/about:blank".into() ) ); }
				session.call( "Page.navigate", json!( { "url": url } ), true, cancel ).await
			},
			"browser_snapshot" => session.evaluate( SNAPSHOT, cancel ).await,
			"browser_click" | "browser_type" => {
				let reference = match string( args, "ref" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let text = if call.name == "browser_type" { match string( args, "text" ) { Ok( value ) => Some( value ), Err( error ) => return Err( error ) } } else { None };
				let data = json!( { "reference": reference, "text": text } );
				let expression = format!( "(() => {{ const a={data}; const e=document.querySelector('[data-hermes-ref=\"'+CSS.escape(a.reference)+'\"]'); if(!e) throw new Error('ref stale; capture snapshot again'); e.focus(); if(a.text===null) e.click(); else {{ if(e.type==='password') throw new Error('Use secure vault fill for password fields'); const p=Object.getOwnPropertyDescriptor(Object.getPrototypeOf(e),'value'); if(p&&p.set) p.set.call(e,a.text); else if(e.isContentEditable) e.textContent=a.text; else e.value=a.text; e.dispatchEvent(new Event('input',{{bubbles:true}})); e.dispatchEvent(new Event('change',{{bubbles:true}})); }} return {{success:true,ref:a.reference}}; }})()" );
				session.evaluate( &expression, cancel ).await
			},
			"browser_scroll" => {
				let direction = match args[ "direction" ].as_str() { Some( value ) => value, None => "down" };
				let amount = match args[ "amount" ].as_i64() { Some( amount ) if ( 1..=10000 ).contains( &amount ) => amount, None => 700, _ => return Err( AgentError::Tool( "amount为1..10000".into() ) ) };
				let ( x, y ) = match direction { "down" => ( 0, amount ), "up" => ( 0, -amount ), "left" => ( -amount, 0 ), "right" => ( amount, 0 ), _ => return Err( AgentError::Tool( "滚动方向无效".into() ) ) };
				session.evaluate( &format!( "(() => {{ scrollBy({x},{y}); return {{x:scrollX,y:scrollY}}; }})()" ), cancel ).await
			},
			"browser_back" => session.evaluate( "(() => { history.back(); return {requested:true}; })()", cancel ).await,
			"browser_press" => {
				let key = match string( args, "key" ) { Ok( key ) => key, Err( error ) => return Err( error ) };
				let mut parts: Vec< &str > = key.split( '+' ).collect();
				let key = match parts.pop() { Some( key ) => key, None => return Err( AgentError::Tool( "key不能为空".into() ) ) };
				let mut modifiers = 0;
				for part in parts { modifiers |= match part.to_ascii_lowercase().as_str() { "alt" => 1, "control" | "ctrl" => 2, "meta" | "cmd" => 4, "shift" => 8, _ => return Err( AgentError::Tool( "组合键修饰符无效".into() ) ) }; }
				let code = match key.to_ascii_lowercase().as_str() { "enter" | "return" => 13, "tab" => 9, "escape" | "esc" => 27, "backspace" => 8, "delete" => 46, "arrowleft" => 37, "arrowup" => 38, "arrowright" => 39, "arrowdown" => 40, _ => match key.chars().next() { Some( value ) if key.chars().count() == 1 => value.to_ascii_uppercase() as u32, _ => return Err( AgentError::Tool( "按键名称未支持，可用browser_cdp Input.dispatchKeyEvent".into() ) ) } };
				if let Err( error ) = session.call( "Input.dispatchKeyEvent", json!( { "type": "keyDown", "key": key, "windowsVirtualKeyCode": code, "modifiers": modifiers } ), true, cancel ).await { return Err( error ); }
				session.call( "Input.dispatchKeyEvent", json!( { "type": "keyUp", "key": key, "windowsVirtualKeyCode": code, "modifiers": modifiers } ), true, cancel ).await
			},
			"browser_get_images" => session.evaluate( "Array.from(document.images).slice(0,200).map(i=>({url:i.currentSrc||i.src,alt:i.alt,width:i.naturalWidth,height:i.naturalHeight}))", cancel ).await,
			"browser_console" => {
				if let Some( expression ) = args[ "expression" ].as_str() { session.evaluate( expression, cancel ).await } else {
					if let Err( error ) = session.evaluate( "true", cancel ).await { return Err( error ); }
					let events: Vec< Value > = session.events.iter().filter( |event| matches!( event[ "method" ].as_str(), Some( "Runtime.consoleAPICalled" | "Runtime.exceptionThrown" | "Log.entryAdded" ) ) ).cloned().collect();
					if args[ "clear" ].as_bool() == Some( true ) { session.events.clear(); }
					Ok( json!( { "events": events } ) )
				}
			},
			"browser_exec" => {
				if let Some( language ) = args[ "language" ].as_str() && language != "javascript" { return Err( AgentError::Tool( "Rust browser_exec仅执行JavaScript/CDP，不运行Python浏览器宿主".into() ) ); }
				let code = match string( args, "code" ) { Ok( code ) => code, Err( error ) => return Err( error ) };
				session.evaluate( code, cancel ).await
			},
			"browser_cdp" => {
				if let Some( target ) = args[ "target_id" ].as_str() && target != session.target { return Err( AgentError::Tool( "禁止跨会话CDP目标".into() ) ); }
				let method = match string( args, "method" ) { Ok( method ) => method, Err( error ) => return Err( error ) };
				if method.starts_with( "Browser." ) || method.starts_with( "Target." ) { return Err( AgentError::Tool( "原始CDP限制为当前标签页，禁止全局Browser/Target方法".into() ) ); }
				let params = match args.get( "params" ) { Some( Value::Object( value ) ) => Value::Object( value.clone() ), None | Some( Value::Null ) => json!( {} ), _ => return Err( AgentError::Tool( "params须为对象".into() ) ) };
				session.call( method, params, true, cancel ).await
			},
			"browser_dialog" => {
				match args[ "action" ].as_str() {
					Some( "list" ) => { if let Err( error ) = session.call( "Page.getFrameTree", json!( {} ), true, cancel ).await { return Err( error ); } Ok( json!( { "events": session.events.iter().filter( |event| event[ "method" ] == "Page.javascriptDialogOpening" ).collect::< Vec< _ > >() } ) ) },
					Some( "accept" | "dismiss" ) => { let text = match args[ "prompt_text" ].as_str() { Some( value ) => value, None => "" }; session.call( "Page.handleJavaScriptDialog", json!( { "accept": args[ "action" ] == "accept", "promptText": text } ), true, cancel ).await },
					_ => return Err( AgentError::Tool( "dialog action须为list/accept/dismiss".into() ) ),
				}
			},
			"browser_vision" => {
				let value = match session.call( "Page.captureScreenshot", json!( { "format": "png", "captureBeyondViewport": false } ), true, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
				let data = match value[ "data" ].as_str() { Some( value ) => value, None => return Err( AgentError::Tool( "截图未返回图像".into() ) ) };
				let bytes = match base64::engine::general_purpose::STANDARD.decode( data ) { Ok( bytes ) if bytes.len() <= 16 * 1024 * 1024 => bytes, Ok( _ ) => return Err( AgentError::LimitExceeded( "截图超过16 MiB".into() ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
				let relative = format!( ".hermes-browser/{}.png", uuid::Uuid::new_v4() );
				let path = match super::files::ensure_parent( &self.workspace, &relative ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
				if let Err( error ) = tokio::fs::write( &path, bytes ).await { return Err( AgentError::Tool( error.to_string() ) ); }
				Ok( json!( { "screenshot_path": path, "media_type": "image/png", "analysis_performed": false, "question": args[ "question" ], "annotated": false } ) )
			},
			_ => return Err( AgentError::Tool( "未知浏览器工具".into() ) ),
		};
		match value { Ok( value ) => output( &value ), Err( error ) => Err( error ) }
	}
	pub async fn current_origin( &self, owner: SessionId, cancel: &CancellationToken ) -> Result< String, AgentError > {
		let session = match self.session( owner, cancel ).await { Ok( session ) => session, Err( error ) => return Err( error ) };
		let mut session = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), session = session.lock() => session };
		match session.evaluate( "location.origin", cancel ).await { Ok( Value::String( origin ) ) if origin.starts_with( "https://" ) || origin.starts_with( "http://" ) => Ok( origin ), Ok( _ ) => Err( AgentError::Tool( "当前页面没有HTTP(S)来源".into() ) ), Err( _ ) => Err( AgentError::Tool( "无法读取当前页面来源".into() ) ) }
	}
	pub async fn evaluate_secret( &self, owner: SessionId, expected_origin: &str, expression: &str, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let origin = match reqwest::Url::parse( expected_origin ) { Ok( url ) if matches!( url.scheme(), "https" | "http" ) && url.origin().ascii_serialization() == expected_origin => url.origin().ascii_serialization(), _ => return Err( AgentError::Tool( "凭据来源必须是精确HTTP(S) origin".into() ) ) };
		let session = match self.session( owner, cancel ).await { Ok( session ) => session, Err( _ ) => return Err( AgentError::Tool( "无法连接凭据目标标签页".into() ) ) };
		let mut session = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), session = session.lock() => session };
		let before = match session.evaluate( "location.origin", cancel ).await { Ok( Value::String( value ) ) if value == origin => value, _ => return Err( AgentError::Tool( "页面来源已变化，未填充凭据".into() ) ) };
		let expected = match serde_json::to_string( &origin ) { Ok( value ) => value, Err( _ ) => return Err( AgentError::Tool( "凭据来源编码失败".into() ) ) };
		let wrapped = format!( "(() => {{ if(location.origin!=={expected}) throw new Error('origin changed'); return ({expression}); }})()" );
		let result = session.evaluate( &wrapped, cancel ).await;
		session.events.clear();
		let after = session.evaluate( "location.origin", cancel ).await;
		session.events.clear();
		if !matches!( after, Ok( Value::String( ref value ) ) if value == &before ) { return Err( AgentError::Tool( "填充期间页面来源变化，不能确认完成；未返回任何凭据内容".into() ) ); }
		match result {
			Ok( value ) => Ok( json!( { "success": value[ "success" ] == true, "filled": value[ "filled" ] == true, "count": match value[ "count" ].as_u64() { Some( count ) => count.min( 100 ), None => 0 }, "origin": origin } ) ),
			Err( AgentError::Cancelled ) => Err( AgentError::Cancelled ),
			Err( _ ) => Err( AgentError::Tool( "凭据填充失败；已隐藏页面异常内容".into() ) ),
		}
	}
	pub async fn release( &self, owner: SessionId ) -> Result< (), AgentError > {
		let session = self.sessions.lock().await.remove( &owner );
		if let Some( session ) = session {
			let mut session = session.lock().await;
			let target = session.target.clone();
			let result = tokio::time::timeout( Duration::from_secs( 5 ), session.call( "Target.closeTarget", json!( { "targetId": target } ), false, &CancellationToken::new() ) ).await;
			match result { Ok( Ok( _ ) ) => {}, Ok( Err( error ) ) => return Err( error ), Err( _ ) => return Err( AgentError::Tool( "关闭CDP标签页超时".into() ) ) }
		}
		self.secrets.lock().await.remove( &owner );
		Ok( () )
	}
	pub async fn shutdown( &self ) -> Result< (), AgentError > { let owners: Vec< SessionId > = self.sessions.lock().await.keys().copied().collect(); for owner in owners { if let Err( error ) = self.release( owner ).await { return Err( error ); } } Ok( () ) }
}

fn redact_secrets( value: &mut Value, secrets: &[ zeroize::Zeroizing< String > ] ) {
	match value {
		Value::String( text ) => { for secret in secrets { *text = text.replace( secret.as_str(), "[redacted]" ); } },
		Value::Array( values ) => for value in values { redact_secrets( value, secrets ); },
		Value::Object( fields ) => { let previous = std::mem::take( fields ); for ( mut key, mut value ) in previous { for secret in secrets { key = key.replace( secret.as_str(), "[redacted]" ); } redact_secrets( &mut value, secrets ); fields.insert( key, value ); } },
		Value::Number( number ) if secrets.iter().any( |secret| number.to_string() == secret.as_str() ) => { *value = json!( "[redacted]" ); },
		_ => {},
	}
}

impl BrowserSession {
	async fn call( &mut self, method: &str, params: Value, attach: bool, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let id = self.next_id;
		self.next_id += 1;
		let mut request = json!( { "id": id, "method": method, "params": params } );
		if attach { request[ "sessionId" ] = Value::String( self.attached.clone() ); }
		if let Err( error ) = self.socket.send( Message::Text( request.to_string().into() ) ).await { return Err( AgentError::Tool( format!( "CDP发送失败：{error}" ) ) ); }
		loop {
			let message = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), message = self.socket.next() => message };
			let message = match message { Some( Ok( message ) ) => message, Some( Err( error ) ) => return Err( AgentError::Tool( format!( "CDP接收失败：{error}" ) ) ), None => return Err( AgentError::Tool( "CDP连接已关闭".into() ) ) };
			if let Message::Text( text ) = message {
				let value = match serde_json::from_str::< Value >( &text ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "CDP响应无效：{error}" ) ) ) };
				if value[ "id" ].as_u64() == Some( id ) { if let Some( error ) = value.get( "error" ) { return Err( AgentError::Tool( format!( "CDP错误：{error}" ) ) ); } return Ok( value[ "result" ].clone() ); }
				if value.get( "method" ).is_some() && text.len() <= 65536 { if self.events.len() >= 100 { self.events.pop_front(); } self.events.push_back( value ); }
			}
		}
	}
	async fn evaluate( &mut self, expression: &str, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if expression.len() > 128 * 1024 { return Err( AgentError::LimitExceeded( "JavaScript超过128 KiB".into() ) ); }
		let result = match self.call( "Runtime.evaluate", json!( { "expression": expression, "returnByValue": true, "awaitPromise": true, "timeout": 25000 } ), true, cancel ).await { Ok( result ) => result, Err( error ) => return Err( error ) };
		if result.get( "exceptionDetails" ).is_some() { return Err( AgentError::Tool( format!( "页面JavaScript执行失败：{}", result[ "exceptionDetails" ] ) ) ); }
		match result[ "result" ].get( "value" ) { Some( value ) => Ok( value.clone() ), None => Ok( result[ "result" ].clone() ) }
	}
}

fn string< 'a >( value: &'a Value, name: &str ) -> Result< &'a str, AgentError > { match value[ name ].as_str() { Some( value ) => Ok( value ), None => Err( AgentError::Tool( format!( "{name}必须为字符串" ) ) ) } }

const SNAPSHOT: &str = "(() => { let n=0; const prefix=crypto.randomUUID().slice(0,8); const elements=[]; for(const e of document.querySelectorAll('a,button,input,textarea,select,[role],[contenteditable]')) { if(n>=2000) break; const r=e.getBoundingClientRect(); if(r.width===0||r.height===0) continue; const ref=prefix+'-'+(++n); e.setAttribute('data-hermes-ref',ref); elements.push({ref,tag:e.tagName.toLowerCase(),role:e.getAttribute('role'),type:e.type,label:(e.getAttribute('aria-label')||e.innerText||e.getAttribute('placeholder')||'').slice(0,300),value:e.type==='password'||e.hasAttribute('data-hermes-secret')?undefined:e.value,href:e.href}); } return {url:location.href,title:document.title,text:(document.body?.innerText||'').slice(0,60000),elements,truncated:n>=2000}; })()";
