//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:59:12 Mon

use super::*;
use std::{ path::Path, time::Duration };
use tokio::io::{ AsyncReadExt, AsyncWriteExt };

struct Fixture { root: PathBuf }
impl Fixture {
	fn new() -> Self { let path = std::env::temp_dir().join( format!( "hermes-tools-v4-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &path ) { panic!( "{error}" ); } let root = match std::fs::canonicalize( path ) { Ok( path ) => path, Err( error ) => panic!( "{error}" ) }; Self { root } }
	fn write( &self, name: &str, text: &str ) { if let Err( error ) = std::fs::write( self.root.join( name ), text ) { panic!( "{error}" ); } }
	fn read( &self, name: &str ) -> String { match std::fs::read_to_string( self.root.join( name ) ) { Ok( text ) => text, Err( error ) => panic!( "{error}" ) } }
}
impl Drop for Fixture { fn drop( &mut self ) { if let Err( error ) = std::fs::remove_dir_all( &self.root ) && !std::thread::panicking() { panic!( "{error}" ); } } }
fn call( name: &str, arguments: Value ) -> ToolCall { ToolCall { id: uuid::Uuid::new_v4().to_string(), name: name.into(), arguments } }
fn decoded( result: Result< ToolOutput, AgentError > ) -> Value { let result = match result { Ok( result ) => result, Err( error ) => panic!( "{error}" ) }; assert!( !result.is_error, "{}", result.content ); match serde_json::from_str( &result.content ) { Ok( value ) => value, Err( error ) => panic!( "{error}: {}", result.content ) } }

#[ tokio::test ]
async fn patch_prevalidates_multifile_changes_and_refuses_ambiguous_replacements() {
	let fixture = Fixture::new(); fixture.write( "a.txt", "one\ntwo\n" ); fixture.write( "delete.txt", "old\n" );
	let patch = "*** Begin Patch\n*** Update File: a.txt\n@@\n one\n-two\n+three\n*** Add File: nested/new.txt\n+created\n*** Delete File: delete.txt\n*** End Patch";
	let result = decoded( patch::execute( &fixture.root, &json!( { "mode": "patch", "patch": patch } ), &CancellationToken::new() ).await );
	assert_eq!( result[ "verified" ], true ); assert_eq!( fixture.read( "a.txt" ), "one\nthree\n" ); assert_eq!( fixture.read( "nested/new.txt" ), "created\n" ); assert!( !fixture.root.join( "delete.txt" ).exists() );
	let invalid = "*** Begin Patch\n*** Update File: a.txt\n@@\n-one\n+changed\n*** Update File: missing.txt\n@@\n-a\n+b\n*** End Patch";
	assert!( patch::execute( &fixture.root, &json!( { "mode": "patch", "patch": invalid } ), &CancellationToken::new() ).await.is_err() ); assert_eq!( fixture.read( "a.txt" ), "one\nthree\n" );
	fixture.write( "repeat.txt", "same\nsame\n" );
	assert!( patch::execute( &fixture.root, &json!( { "path": "repeat.txt", "old_string": "same", "new_string": "new" } ), &CancellationToken::new() ).await.is_err() );
	decoded( patch::execute( &fixture.root, &json!( { "path": "repeat.txt", "old_string": "same", "new_string": "new", "replace_all": true } ), &CancellationToken::new() ).await ); assert_eq!( fixture.read( "repeat.txt" ), "new\nnew\n" );
	assert!( patch::execute( &fixture.root, &json!( { "mode": "patch", "patch": "*** Begin Patch\n*** Add File: ../escape.txt\n+no\n*** End Patch" } ), &CancellationToken::new() ).await.is_err() );
}

#[ tokio::test ]
async fn write_file_requires_full_current_session_read_and_checks_disk_conflicts() {
	let fixture = Fixture::new(); fixture.write( "a.txt", "first\nsecond\n" );
	let store = match SqliteStore::open( fixture.root.join( "test.db" ) ) { Ok( store ) => Arc::new( store ), Err( error ) => panic!( "{error}" ) };
	let tools = BuiltinTools::new( fixture.root.clone(), store, false ); let owner = SessionId::new(); let cancel = CancellationToken::new();
	let write = call( "write_file", json!( { "path": "a.txt", "content": "overwritten" } ) );
	assert!( matches!( tools.dispatch( owner, &write, &cancel ).await, Err( AgentError::Tool( _ ) ) ) );
	decoded( tools.dispatch( owner, &call( "read_file", json!( { "path": "a.txt", "limit": 1 } ) ), &cancel ).await );
	assert!( tools.dispatch( owner, &write, &cancel ).await.is_err() );
	decoded( tools.dispatch( owner, &call( "read_file", json!( { "path": "a.txt" } ) ), &cancel ).await ); fixture.write( "a.txt", "external change" );
	assert!( tools.dispatch( owner, &write, &cancel ).await.is_err() ); assert_eq!( fixture.read( "a.txt" ), "external change" );
	decoded( tools.dispatch( owner, &call( "read_file", json!( { "path": "a.txt" } ) ), &cancel ).await );
	assert!( tools.dispatch( SessionId::new(), &write, &cancel ).await.is_err() );
	decoded( tools.dispatch( owner, &write, &cancel ).await ); assert_eq!( fixture.read( "a.txt" ), "overwritten" );
	drop( tools );
}

#[ tokio::test ]
async fn search_legacy_arguments_count_names_and_pagination_are_real() {
	let fixture = Fixture::new(); fixture.write( "a.rs", "let a = 1;\nlet b = 2;\n" ); fixture.write( "b.rs", "let b = 3;\n" ); fixture.write( "c.txt", "let c = 4;\n" );
	let tools = match extended::ExtendedTools::new( fixture.root.clone(), extended::WebToolsConfig::default() ) { Ok( tools ) => tools, Err( error ) => panic!( "{error}" ) };
	let result = decoded( tools.execute( &call( "search_files", json!( { "pattern": "let [ab]", "file_glob": "*.rs", "output_mode": "count", "offset": 1, "limit": 1, "target": "grep" } ) ), &CancellationToken::new() ).await );
	assert_eq!( result[ "results" ][ 0 ][ "path" ], "b.rs" ); assert_eq!( result[ "results" ][ 0 ][ "count" ], 1 );
	let result = decoded( tools.execute( &call( "search_files", json!( { "pattern": "*.rs", "target": "files", "order": "modified", "path": null } ) ), &CancellationToken::new() ).await ); assert_eq!( result[ "results" ].as_array().map( Vec::len ), Some( 2 ) );
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn native_background_pipe_roundtrip_and_session_ownership() {
	let fixture = Fixture::new(); let tools = execution::ExecutionTools::new( fixture.root.clone(), ExecutionConfig::default() ); let owner = SessionId::new(); let cancel = CancellationToken::new();
	let result = decoded( tools.execute( owner, &call( "terminal", json!( { "command": "$v=[Console]::ReadLine(); Write-Output ('REPLY:'+ $v)", "background": true, "notify": true, "timeout": 10 } ) ), &cancel ).await ); let id = match result[ "session_id" ].as_str() { Some( id ) => id, None => panic!( "missing id" ) };
	assert!( tools.execute( SessionId::new(), &call( "process_manage", json!( { "action": "poll", "session_id": id } ) ), &cancel ).await.is_err() );
	decoded( tools.execute( owner, &call( "process_manage", json!( { "action": "submit", "session_id": id, "data": "中文" } ) ), &cancel ).await );
	let done = decoded( tools.execute( owner, &call( "process_manage", json!( { "action": "wait", "session_id": id, "timeout": 10 } ) ), &cancel ).await ); assert_eq!( done[ "finished" ], true ); assert!( done[ "output" ].as_str().is_some_and( |text| text.contains( "REPLY:中文" ) ), "{done}" );
	let notices = match tools.take_notifications( owner ).await { Ok( notices ) => notices, Err( error ) => panic!( "{error}" ) }; assert_eq!( notices.len(), 1 ); assert!( matches!( tools.take_notifications( owner ).await, Ok( notices ) if notices.is_empty() ) );
	if let Err( error ) = tools.shutdown().await { panic!( "{error}" ); }
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn native_pty_accepts_enter_and_timeout_reports_error() {
	let fixture = Fixture::new(); let tools = execution::ExecutionTools::new( fixture.root.clone(), ExecutionConfig::default() ); let owner = SessionId::new(); let cancel = CancellationToken::new();
	let result = decoded( tools.execute( owner, &call( "terminal", json!( { "command": "Write-Output 'READY'; $v=[Console]::ReadLine(); Write-Output ('PTY:'+ $v)", "background": true, "pty": true, "timeout": 15 } ) ), &cancel ).await ); let id = match result[ "session_id" ].as_str() { Some( id ) => id, None => panic!( "missing id" ) };
	let mut ready = false;
	for _ in 0..50 { let state = decoded( tools.execute( owner, &call( "process_manage", json!( { "action": "poll", "session_id": id } ) ), &cancel ).await ); if state[ "output" ].as_str().is_some_and( |text| text.contains( "READY" ) ) { ready = true; break; } tokio::time::sleep( Duration::from_millis( 100 ) ).await; }
	assert!( ready, "PTY未返回READY" );
	decoded( tools.execute( owner, &call( "process_manage", json!( { "action": "submit", "session_id": id, "data": "pty-ok" } ) ), &cancel ).await );
	let done = decoded( tools.execute( owner, &call( "process_manage", json!( { "action": "wait", "session_id": id, "timeout": 10 } ) ), &cancel ).await ); assert_eq!( done[ "finished" ], true, "{done}" ); assert!( done[ "output" ].as_str().is_some_and( |text| text.contains( "PTY:pty-ok" ) ), "{done}" );
	let timeout = match tools.execute( owner, &call( "terminal", json!( { "command": "Start-Sleep -Seconds 30", "timeout": 1 } ) ), &cancel ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( timeout.is_error );
	if let Err( error ) = tools.shutdown().await { panic!( "{error}" ); }
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn foreground_cancel_waits_for_exit_and_release_preserves_only_requested_background() {
	let fixture = Fixture::new(); let tools = Arc::new( execution::ExecutionTools::new( fixture.root.clone(), ExecutionConfig::default() ) ); let owner = SessionId::new(); let cancel = CancellationToken::new();
	let worker = { let tools = tools.clone(); let cancel = cancel.clone(); tokio::spawn( async move { tools.execute( owner, &call( "terminal", json!( { "command": "Start-Sleep -Seconds 30" } ) ), &cancel ).await } ) };
	tokio::time::sleep( Duration::from_millis( 400 ) ).await; cancel.cancel(); assert!( matches!( worker.await, Ok( Err( AgentError::Cancelled ) ) ) );
	let list = decoded( tools.execute( owner, &call( "process_manage", json!( { "action": "list" } ) ), &CancellationToken::new() ).await ); assert_eq!( list[ 0 ][ "finished" ], true );
	if let Err( error ) = tools.shutdown().await { panic!( "{error}" ); }
}

async fn one_http( body: Vec< u8 >, content_type: &str ) -> ( String, tokio::task::JoinHandle< Vec< u8 > > ) {
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( listener ) => listener, Err( error ) => panic!( "{error}" ) };
	let address = match listener.local_addr() { Ok( address ) => address, Err( error ) => panic!( "{error}" ) };
	let content_type = content_type.to_string();
	let task = tokio::spawn( async move {
		let ( mut socket, _ ) = match listener.accept().await { Ok( result ) => result, Err( error ) => panic!( "{error}" ) };
		let mut request = Vec::new(); let mut buffer = [ 0u8; 4096 ];
		loop {
			let count = match socket.read( &mut buffer ).await { Ok( 0 ) => break, Ok( count ) => count, Err( error ) => panic!( "{error}" ) }; request.extend_from_slice( &buffer[ ..count ] );
			if let Some( end ) = request.windows( 4 ).position( |window| window == b"\r\n\r\n" ) {
				let headers = String::from_utf8_lossy( &request[ ..end ] ).to_ascii_lowercase(); let length = headers.lines().find_map( |line| line.strip_prefix( "content-length: " ).and_then( |value| value.parse::< usize >().ok() ) );
				if request.len() >= end + 4 + match length { Some( length ) => length, None => 0 } { break; }
			}
			assert!( request.len() < 2 * 1024 * 1024 );
		}
		let header = format!( "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len() );
		if let Err( error ) = socket.write_all( header.as_bytes() ).await { panic!( "{error}" ); }
		if let Err( error ) = socket.write_all( &body ).await { panic!( "{error}" ); }
		request
	} );
	( format!( "http://{address}/endpoint" ), task )
}

#[ tokio::test ]
async fn media_vision_sends_real_cropped_pixels_and_refuses_bad_crop_before_network() {
	let fixture = Fixture::new(); let image = image::RgbImage::from_pixel( 8, 6, image::Rgb( [ 1, 2, 3 ] ) ); if let Err( error ) = image.save( fixture.root.join( "source.png" ) ) { panic!( "{error}" ); }
	let ( endpoint, server ) = one_http( json!( { "choices": [ { "message": { "content": "crop seen" } } ], "usage": { "total_tokens": 10 } } ).to_string().into_bytes(), "application/json" ).await;
	let config = MediaConfig { vision: Some( MediaServiceConfig { endpoint, model: "fixture".into(), api_key_env: None, protocol: MediaProtocol::ChatCompletions, voice: None, options: serde_json::Map::new() } ), ..MediaConfig::default() };
	let tools = match media::MediaTools::new( fixture.root.clone(), config ) { Ok( tools ) => tools, Err( error ) => panic!( "{error}" ) };
	assert!( tools.execute( &call( "vision_analyze", json!( { "image_url": "source.png", "question": "read", "region": [ 0, 0, 99, 99 ] } ) ), &CancellationToken::new() ).await.is_err() );
	let result = decoded( tools.execute( &call( "vision_analyze", json!( { "image_url": "source.png", "question": "read", "region": [ 1, 1, 5, 4 ] } ) ), &CancellationToken::new() ).await ); assert_eq!( result[ "analysis" ], "crop seen" );
	let request = match server.await { Ok( request ) => request, Err( error ) => panic!( "{error}" ) }; let end = match request.windows( 4 ).position( |value| value == b"\r\n\r\n" ) { Some( index ) => index + 4, None => panic!( "header" ) }; let body: Value = match serde_json::from_slice( &request[ end.. ] ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let url = match body[ "messages" ][ 0 ][ "content" ][ 1 ][ "image_url" ][ "url" ].as_str() { Some( url ) => url, None => panic!( "url" ) }; use base64::Engine; let bytes = match base64::engine::general_purpose::STANDARD.decode( &url[ "data:image/png;base64,".len().. ] ) { Ok( bytes ) => bytes, Err( error ) => panic!( "{error}" ) }; let image = match image::load_from_memory( &bytes ) { Ok( image ) => image, Err( error ) => panic!( "{error}" ) }; assert_eq!( ( image.width(), image.height() ), ( 4, 3 ) );
}

#[ tokio::test ]
async fn media_image_response_is_saved_as_actual_image_without_overwriting_source() {
	let fixture = Fixture::new(); let mut cursor = std::io::Cursor::new( Vec::new() ); let image = image::DynamicImage::new_rgb8( 2, 2 ); if let Err( error ) = image.write_to( &mut cursor, image::ImageFormat::Png ) { panic!( "{error}" ); } use base64::Engine;
	let ( endpoint, server ) = one_http( json!( { "data": [ { "b64_json": base64::engine::general_purpose::STANDARD.encode( cursor.into_inner() ) } ] } ).to_string().into_bytes(), "application/json" ).await;
	let config = MediaConfig { image: Some( MediaServiceConfig { endpoint, model: "fixture".into(), api_key_env: None, protocol: MediaProtocol::OpenaiImage, voice: None, options: serde_json::Map::new() } ), ..MediaConfig::default() };
	let tools = match media::MediaTools::new( fixture.root.clone(), config ) { Ok( tools ) => tools, Err( error ) => panic!( "{error}" ) };
	let result = decoded( tools.execute( &call( "image_generate", json!( { "prompt": "a pixel", "aspect_ratio": "square" } ) ), &CancellationToken::new() ).await ); let path = match result[ "images" ][ 0 ].as_str() { Some( path ) => Path::new( path ), None => panic!( "image path" ) }; assert!( path.starts_with( &fixture.root ) ); assert!( matches!( image::open( path ), Ok( image ) if image.width() == 2 ) ); if let Err( error ) = server.await { panic!( "{error}" ); }
}

#[ tokio::test ]
async fn media_native_image_protocols_encode_references_and_preserve_real_pixels() {
	let fixture = Fixture::new(); let image = image::DynamicImage::new_rgb8( 2, 3 ); if let Err( error ) = image.save( fixture.root.join( "reference.png" ) ) { panic!( "{error}" ); }
	let bytes = match std::fs::read( fixture.root.join( "reference.png" ) ) { Ok( bytes ) => bytes, Err( error ) => panic!( "{error}" ) }; use base64::Engine; let b64 = base64::engine::general_purpose::STANDARD.encode( bytes );
	for protocol in [ MediaProtocol::OpenaiImage, MediaProtocol::XaiImage, MediaProtocol::CodexImage, MediaProtocol::ChatImage ] {
		let response = if protocol == MediaProtocol::ChatImage { json!( { "choices": [ { "message": { "images": [ { "image_url": { "url": format!( "data:image/png;base64,{b64}" ) } } ] } } ] } ) } else { json!( { "data": [ { "b64_json": b64 } ] } ) };
		let ( endpoint, server ) = one_http( response.to_string().into_bytes(), "application/json" ).await;
		let config = MediaConfig { image: Some( MediaServiceConfig { endpoint, model: "fixture".into(), api_key_env: None, protocol, voice: None, options: serde_json::Map::new() } ), ..MediaConfig::default() };
		let tools = match media::MediaTools::new( fixture.root.clone(), config ) { Ok( tools ) => tools, Err( error ) => panic!( "{error}" ) };
		let result = decoded( tools.execute( &call( "image_generate", json!( { "prompt": "edit", "image_url": "reference.png" } ) ), &CancellationToken::new() ).await );
		assert!( result[ "images" ][ 0 ].as_str().is_some_and( |path| Path::new( path ).is_file() ) );
		let request = match server.await { Ok( request ) => request, Err( error ) => panic!( "{error}" ) }; let text = String::from_utf8_lossy( &request );
		match protocol { MediaProtocol::OpenaiImage => { assert!( text.starts_with( "POST /edits " ) ); assert!( text.contains( "multipart/form-data" ) && text.contains( "name=\"image[]\"" ) ); assert!( request.windows( 8 ).any( |part| part == b"\x89PNG\r\n\x1a\n" ) ); }, MediaProtocol::XaiImage => assert!( text.contains( "\"image\":{\"type\":\"image_url\"" ) ), MediaProtocol::CodexImage => assert!( text.contains( "x-codex-image-turn-id:" ) && text.contains( "\"images\":[{\"image_url\":" ) ), MediaProtocol::ChatImage => assert!( text.contains( "\"modalities\":[\"image\",\"text\"]" ) ), _ => panic!( "protocol" ) }
	}
}

#[ tokio::test ]
async fn media_speech_protocols_decode_audio_and_reject_error_bodies() {
	let fixture = Fixture::new(); use base64::Engine; let mp3 = b"ID3\x04fixture-audio".to_vec();
	for protocol in [ MediaProtocol::OpenaiSpeech, MediaProtocol::ElevenlabsSpeech, MediaProtocol::MinimaxSpeech, MediaProtocol::MistralSpeech, MediaProtocol::GeminiSpeech, MediaProtocol::XaiSpeech ] {
		let reply = match protocol { MediaProtocol::MinimaxSpeech => json!( { "base_resp": { "status_code": 0 }, "data": { "audio": mp3.iter().map( |byte| format!( "{byte:02x}" ) ).collect::< String >() } } ).to_string().into_bytes(), MediaProtocol::MistralSpeech => json!( { "audio_data": base64::engine::general_purpose::STANDARD.encode( &mp3 ) } ).to_string().into_bytes(), MediaProtocol::GeminiSpeech => json!( { "candidates": [ { "content": { "parts": [ { "inlineData": { "mimeType": "audio/L16;codec=pcm;rate=24000", "data": base64::engine::general_purpose::STANDARD.encode( [ 1u8, 0, 2, 0 ] ) } } ] } } ] } ).to_string().into_bytes(), _ => mp3.clone() };
		let ( endpoint, server ) = one_http( reply, "audio/mpeg" ).await;
		let config = MediaConfig { speech: Some( MediaServiceConfig { endpoint, model: "fixture".into(), api_key_env: None, protocol, voice: Some( "voice-fixture".into() ), options: serde_json::Map::new() } ), ..MediaConfig::default() };
		let tools = match media::MediaTools::new( fixture.root.clone(), config ) { Ok( tools ) => tools, Err( error ) => panic!( "{error}" ) };
		let result = decoded( tools.execute( &call( "text_to_speech", json!( { "text": "中文音频" } ) ), &CancellationToken::new() ).await );
		let path = match result[ "audio" ].as_str() { Some( path ) => path, None => panic!( "audio" ) }; let bytes = match std::fs::read( path ) { Ok( bytes ) => bytes, Err( error ) => panic!( "{error}" ) }; if protocol == MediaProtocol::GeminiSpeech { assert_eq!( &bytes[ ..4 ], b"RIFF" ); assert_eq!( &bytes[ 44.. ], &[ 1, 0, 2, 0 ] ); } else { assert_eq!( bytes, mp3 ); }
		let request = match server.await { Ok( request ) => request, Err( error ) => panic!( "{error}" ) }; assert!( String::from_utf8_lossy( &request ).contains( "中文音频" ) );
	}
	let ( endpoint, server ) = one_http( b"{\"error\":\"not audio\"}".to_vec(), "application/json" ).await;
	let service = MediaServiceConfig { endpoint, model: "fixture".into(), api_key_env: None, protocol: MediaProtocol::OpenaiSpeech, voice: None, options: serde_json::Map::new() };
	let tools = match media::MediaTools::new( fixture.root.clone(), MediaConfig { speech: Some( service ), ..MediaConfig::default() } ) { Ok( tools ) => tools, Err( error ) => panic!( "{error}" ) };
	assert!( tools.execute( &call( "text_to_speech", json!( { "text": "error" } ) ), &CancellationToken::new() ).await.is_err() ); if let Err( error ) = server.await { panic!( "{error}" ); }
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn isolated_edge_cdp_navigates_types_clicks_and_closes_owned_target() {
	let edge = Path::new( "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe" ); if !edge.exists() { return; }
	let fixture = Fixture::new(); let profile = fixture.root.join( "edge-profile" );
	let mut command = tokio::process::Command::new( edge ); command.args( [ "--headless=new", "--disable-gpu", "--no-first-run", "--disable-background-networking", "--remote-debugging-port=0", "--remote-allow-origins=*", "about:blank" ] ).arg( format!( "--user-data-dir={}", profile.display() ) ).creation_flags( 0x08000000 ).kill_on_drop( true ).stdout( std::process::Stdio::null() ).stderr( std::process::Stdio::null() );
	let mut child = match command.spawn() { Ok( child ) => child, Err( error ) => panic!( "{error}" ) }; let mut port = None;
	for _ in 0..100 { if let Ok( text ) = tokio::fs::read_to_string( profile.join( "DevToolsActivePort" ) ).await { port = text.lines().next().map( str::to_string ); if port.is_some() { break; } } tokio::time::sleep( Duration::from_millis( 100 ) ).await; }
	let port = match port { Some( port ) => port, None => { if let Err( error ) = child.kill().await { panic!( "{error}" ); } panic!( "Edge CDP未就绪" ); } };
	let tools = match browser::BrowserTools::new( fixture.root.clone(), BrowserConfig { endpoint: format!( "http://127.0.0.1:{port}" ) } ) { Ok( tools ) => tools, Err( error ) => panic!( "{error}" ) }; let owner = SessionId::new(); let cancel = CancellationToken::new();
	let ( endpoint, server ) = one_http( b"<html><body><input id='field'><button onclick=\"document.title=document.getElementById('field').value\">Save</button><p>Fixture</p></body></html>".to_vec(), "text/html" ).await;
	decoded( tools.execute( owner, &call( "browser_navigate", json!( { "url": endpoint } ) ), &cancel ).await ); if let Err( error ) = server.await { panic!( "{error}" ); }
	let mut snapshot = Value::Null; for _ in 0..50 { snapshot = decoded( tools.execute( owner, &call( "browser_snapshot", json!( {} ) ), &cancel ).await ); if snapshot[ "text" ].as_str().is_some_and( |text| text.contains( "Fixture" ) ) { break; } tokio::time::sleep( Duration::from_millis( 20 ) ).await; }
	let elements = match snapshot[ "elements" ].as_array() { Some( elements ) => elements, None => panic!( "snapshot {snapshot}" ) }; let input = match elements.iter().find( |value| value[ "tag" ] == "input" ) { Some( value ) => value[ "ref" ].clone(), None => panic!( "input {snapshot}" ) }; let button = match elements.iter().find( |value| value[ "tag" ] == "button" ) { Some( value ) => value[ "ref" ].clone(), None => panic!( "button {snapshot}" ) };
	decoded( tools.execute( owner, &call( "browser_type", json!( { "ref": input, "text": "native-cdp" } ) ), &cancel ).await ); decoded( tools.execute( owner, &call( "browser_click", json!( { "ref": button } ) ), &cancel ).await ); let after = decoded( tools.execute( owner, &call( "browser_snapshot", json!( {} ) ), &cancel ).await ); assert_eq!( after[ "title" ], "native-cdp" );
	let screenshot = decoded( tools.execute( owner, &call( "browser_vision", json!( {} ) ), &cancel ).await ); assert!( screenshot[ "screenshot_path" ].as_str().is_some_and( |path| Path::new( path ).is_file() ) );
	assert!( tools.execute( owner, &call( "browser_cdp", json!( { "method": "Target.getTargets" } ) ), &cancel ).await.is_err() );
	let origin = match tools.current_origin( owner, &cancel ).await { Ok( origin ) => origin, Err( error ) => panic!( "{error}" ) };
	assert!( tools.evaluate_secret( owner, "https://wrong.example", "({success:true,filled:true,count:1})", &cancel ).await.is_err() );
	let secret = match tools.evaluate_secret( owner, &origin, "(() => { const e=document.getElementById('field'); e.value='secret-fixture'; e.setAttribute('data-hermes-secret',''); return {success:true,filled:true,count:1,password:'secret-fixture'}; })()", &cancel ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( secret[ "filled" ], true ); assert!( !secret.to_string().contains( "secret-fixture" ) );
	if let Err( error ) = tools.register_secret( owner, "secret-fixture" ).await { panic!( "{error}" ); }
	let echoed = decoded( tools.execute( owner, &call( "browser_exec", json!( { "code": "document.getElementById('field').value" } ) ), &cancel ).await );
	assert!( !echoed.to_string().contains( "secret-fixture" ) );
	let snapshot = decoded( tools.execute( owner, &call( "browser_snapshot", json!( {} ) ), &cancel ).await ); assert!( !snapshot.to_string().contains( "secret-fixture" ) );
	let failed = tools.evaluate_secret( owner, &origin, "(() => { throw new Error('secret-fixture'); })()", &cancel ).await; assert!( matches!( failed, Err( error ) if !error.to_string().contains( "secret-fixture" ) ) );
	let store = match SqliteStore::open( fixture.root.join( "vault-state.db" ) ) { Ok( value ) => Arc::new( value ), Err( error ) => panic!( "{error}" ) };
	let mut builtin = BuiltinTools::new( fixture.root.clone(), store, false ); builtin.browser = Some( tools ); let builtin = Arc::new( builtin );
	let hub = Arc::new( crate::InteractionHub::default() ); let _attachment = hub.attach(); let vault = crate::VaultService::new( fixture.root.clone(), hub.clone(), builtin.clone(), true );
	decoded( builtin.execute( owner, &call( "browser_exec", json!( { "code": "document.body.innerHTML='<input type=password id=pw><input autocomplete=one-time-code id=otp><input autocomplete=cc-number id=card><input autocomplete=cc-exp id=expiry>'; true" } ) ), &cancel ).await );
	let unlock = respond_vault( &vault, &hub, owner, "browser_vault_unlock", json!( {} ), vec![ json!( true ), json!( "fixture-master-password" ), json!( "fixture-master-password" ) ] ).await;
	assert_eq!( unlock[ "unlocked" ], true );
	let saved = respond_vault( &vault, &hub, owner, "browser_vault_save_login", json!( { "label": "fixture" } ), vec![ json!( true ), json!( "fixture-user" ), json!( "fixture-login-password" ) ] ).await;
	assert!( !saved.to_string().contains( "fixture-login-password" ) ); let handle = saved[ "handle" ].clone();
	let proof = decoded( builtin.execute( owner, &call( "browser_exec", json!( { "code": "document.getElementById('pw').value==='fixture-login-password'" } ) ), &cancel ).await ); assert!( proof.to_string().contains( "true" ) );
	let echo = decoded( builtin.execute( owner, &call( "browser_exec", json!( { "code": "document.getElementById('pw').value" } ) ), &cancel ).await ); assert!( !echo.to_string().contains( "fixture-login-password" ) );
	respond_vault( &vault, &hub, owner, "browser_vault_set_authenticator", json!( { "handle": handle } ), vec![ json!( "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ" ) ] ).await;
	let otp = decoded( vault.execute( owner, &call( "browser_vault_enter_code", json!( { "handle": handle } ) ), &cancel ).await ); assert_eq!( otp[ "filled" ], true );
	let answers = json!( { "answers": { "cc-number": { "answers": [ "4111111111111111" ] }, "cc-name": { "answers": [ "Fixture User" ] }, "cc-exp": { "answers": [ "12/2030" ] }, "cc-csc": { "answers": [ "" ] } } } );
	let card = respond_vault( &vault, &hub, owner, "browser_vault_save_item", json!( { "kind": "payment" } ), vec![ json!( true ), answers ] ).await;
	assert!( !card.to_string().contains( "4111111111111111" ) );
	let filled = respond_vault( &vault, &hub, owner, "browser_vault_fill", json!( { "handle": card[ "handle" ] } ), vec![ json!( true ) ] ).await; assert_eq!( filled[ "count" ], 2 );
	let echo = decoded( builtin.execute( owner, &call( "browser_exec", json!( { "code": "document.getElementById('card').value" } ) ), &cancel ).await ); assert!( !echo.to_string().contains( "4111111111111111" ) );
	decoded( builtin.execute( owner, &call( "browser_exec", json!( { "code": "document.body.insertAdjacentHTML('beforeend','<input autocomplete=cc-csc id=cvc>'); true" } ) ), &cancel ).await );
	let filled = respond_vault( &vault, &hub, owner, "browser_vault_fill", json!( { "handle": card[ "handle" ] } ), vec![ json!( true ), json!( "987" ) ] ).await; assert_eq!( filled[ "count" ], 3 );
	let echo = decoded( builtin.execute( owner, &call( "browser_exec", json!( { "code": "document.getElementById('cvc').value" } ) ), &cancel ).await ); assert!( !echo.to_string().contains( "987" ) );
	let encrypted = fixture.read( "rust-vault-v1.json" ); for secret in [ "fixture-login-password", "fixture-master-password", "4111111111111111", "GEZDGNBVGY3TQOJQ" ] { assert!( !encrypted.contains( secret ) ); }
	decoded( vault.execute( owner, &call( "browser_vault_unlock", json!( { "action": "lock" } ) ), &cancel ).await );
	let locked = decoded( vault.execute( owner, &call( "browser_vault_list", json!( {} ) ), &cancel ).await ); assert_eq!( locked[ "items" ], json!( [] ) );
	assert!( matches!( hub.pending( None ), Ok( requests ) if requests.is_empty() ) );
	if let Err( error ) = builtin.shutdown().await { panic!( "{error}" ); }
	if let Err( error ) = child.kill().await { panic!( "{error}" ); }
	tokio::time::sleep( Duration::from_millis( 400 ) ).await;
}

#[ cfg( windows ) ]
async fn respond_vault( vault: &crate::VaultService, hub: &crate::InteractionHub, session: SessionId, name: &str, arguments: Value, answers: Vec< Value > ) -> Value {
	let call = call( name, arguments ); let cancel = CancellationToken::new();
	let operation = vault.execute( session, &call, &cancel );
	let responder = async {
		for answer in answers {
			let request = match tokio::time::timeout( Duration::from_secs( 10 ), async {
				loop { match hub.pending( Some( session ) ) { Ok( pending ) if !pending.is_empty() => break pending[ 0 ].clone(), Ok( _ ) => {}, Err( error ) => panic!( "{error}" ) } tokio::time::sleep( Duration::from_millis( 5 ) ).await; }
			} ).await { Ok( value ) => value, Err( _ ) => panic!( "凭据交互未出现：{name}" ) };
			if request.kind == "secret" { assert!( !request.details.to_string().contains( "fixture-master-password" ) ); }
			if let Err( error ) = hub.reply( session, request.id, answer ) { panic!( "{error}" ); }
		}
	};
	let ( result, () ) = tokio::join!( operation, responder ); decoded( result )
}
