//! ::  Project Path  ->  AetherIsle :: crates/runtime/tests/text_runtime.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15

use std::{ fs, path::PathBuf };
use axum::{ Json, Router, routing::post };
use aetherisle_core::{ SessionStore, ToolCall, ToolExecutor };
use aetherisle_runtime::{ RuntimeConfig, build_engine_with_services };
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;

struct Home( PathBuf );

impl Home {
	fn new() -> Self {
		let path = std::env::temp_dir().join( format!( "aiws-text-test-{}", uuid::Uuid::new_v4() ) );
		if let Err( error ) = fs::create_dir( &path ) { panic!( "{error}" ); }
		Self( path )
	}

	fn config( &self, extra: &str ) -> RuntimeConfig {
		let source = format!( "api_key_env = 'AIWS_UNUSED_TEXT_TEST_KEY'\n{extra}" );
		if let Err( error ) = fs::write( self.0.join( "rust-config.toml" ), source ) { panic!( "{error}" ); }
		match RuntimeConfig::load( Some( self.0.clone() ), Some( self.0.clone() ), Some( "fixture".into() ), Some( "http://127.0.0.1:9/v1".into() ) ) {
			Ok( config ) => config, Err( error ) => panic!( "{error}" ),
		}
	}
}

impl Drop for Home {
	fn drop( &mut self ) {
		if self.0.parent() == Some( std::env::temp_dir().as_path() ) && self.0.file_name().is_some_and( |name| name.to_string_lossy().starts_with( "aiws-text-test-" ) ) {
			if let Err( error ) = fs::remove_dir_all( &self.0 ) { eprintln!( "{error}" ); }
		}
	}
}

// 直接在测试进程内模拟独立 MCP 服务，避免让文本版的验收依赖 Python 或外部模型。
async fn rpc( Json( request ): Json< Value > ) -> Json< Value > {
	let result = match request[ "method" ].as_str() {
		Some( "server/discover" ) => json!( { "supportedVersions": [ "2026-07-28" ] } ),
		Some( "tools/list" ) => json!( { "tools": [ { "name": "echo", "description": "本地回显", "inputSchema": { "type": "object" } } ] } ),
		Some( "tools/call" ) if request[ "params" ][ "name" ] == "echo" => json!( {
			"content": [ { "type": "text", "text": request[ "params" ][ "arguments" ][ "text" ] } ]
		} ),
		_ => panic!( "意外的 MCP 请求" ),
	};
	Json( json!( { "jsonrpc": "2.0", "id": request[ "id" ], "result": result } ) )
}

#[ tokio::test ]
async fn standalone_mcp_works_without_a_model_request() {
	let home = Home::new();
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let address = match listener.local_addr() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let task = tokio::spawn( async move { axum::serve( listener, Router::new().route( "/mcp", post( rpc ) ) ).await } );
	let dir = home.0.join( "mcp-servers/fixture" );
	if let Err( error ) = fs::create_dir_all( &dir ) { panic!( "{error}" ); }
	let config = json!( { "name": "fixture", "enabled": true, "transport": "streamable-http", "url": format!( "http://{address}/mcp" ) } );
	if let Err( error ) = fs::write( dir.join( "server.json" ), config.to_string() ) { panic!( "{error}" ); }
	let ( _engine, store, services ) = match build_engine_with_services( &home.config( "" ) ).await { Ok( runtime ) => runtime, Err( error ) => panic!( "{error}" ) };
	let session = match store.create_session( &home.0.to_string_lossy(), "text" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let call = ToolCall { id: "test".into(), name: "mcp__fixture__echo".into(), arguments: json!( { "text": "星澜" } ) };
	assert!( services.tools.specifications().iter().any( |spec| spec.name == call.name ) );
	match services.tools.execute( session.id, &call, &CancellationToken::new() ).await {
		Ok( output ) => assert!( !output.is_error && output.content.contains( "星澜" ), "{}", output.content ),
		Err( error ) => panic!( "{error}" ),
	}
	task.abort();
}

#[ cfg( not( feature = "native-speech" ) ) ]
#[ tokio::test ]
async fn local_voice_setting_does_not_silently_fall_back_to_cloud() {
	let home = Home::new();
	let config = home.config( r#"
[tools.media.local_speech]
phonemizer = "fixture"
[tools.media.local_speech.model]
engine = "piper"
model = "fixture"
config = "fixture"
"# );
	match build_engine_with_services( &config ).await {
		Err( error ) => assert!( error.to_string().contains( "native-speech" ), "{error}" ),
		Ok( _ ) => panic!( "不能静默忽略本地语音配置" ),
	}
}
