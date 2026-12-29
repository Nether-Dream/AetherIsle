//! ::  Project Path  ->  AetherIsle :: crates/app/tests/minimal_chat.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15
//! 以回环服务捕获真实 CLI 请求，不需要下载模型或配置密钥。

use axum::{ Json, Router, http::HeaderMap, routing::{ get, post } };
use serde_json::{ Value, json };
use std::{ fs, process::Command };

#[ tokio::test( flavor = "multi_thread", worker_threads = 2 ) ]
async fn minimal_chat_isolated_and_resumable() {
	let Ok( listener ) = tokio::net::TcpListener::bind( "127.0.0.1:0" ).await else { panic!( "回环监听失败" ) };
	let Ok( address ) = listener.local_addr() else { panic!( "无法读取端口" ) };
	let base = format!( "http://{address}/v1" );
	let ( tx, mut rx ) = tokio::sync::mpsc::unbounded_channel();
	let app = Router::new()
		.route( "/v1/models", get( |headers: HeaderMap| async move {
			assert!( !headers.contains_key( "authorization" ) );
			Json( json!( { "data": [ { "id": "local-test" } ] } ) )
		} ) )
		.route( "/v1/chat/completions", post( move |headers: HeaderMap, Json( body ): Json< Value >| async move {
			assert!( tx.send( ( headers, body ) ).is_ok() );
			( [ ( "content-type", "text/event-stream" ) ], "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ack\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n" )
		} ) );
	let server = tokio::spawn( async move { assert!( axum::serve( listener, app ).await.is_ok() ); } );
	let root = std::env::temp_dir().join( format!( "aetherisle-test-{}", uuid::Uuid::new_v4() ) );
	assert!( fs::create_dir( &root ).is_ok() );
	assert!( fs::write( root.join( "rust-config.toml" ), "[invalid" ).is_ok() );
	assert!( fs::write( root.join( "SOUL.md" ), "private-marker" ).is_ok() );
	let run = |args: &[ &str ]| {
		let Ok( output ) = Command::new( env!( "CARGO_BIN_EXE_app" ) )
			.env( "AETHERISLE_API_KEY", "test-key" ).env( "OPENAI_API_KEY", "unrelated" )
			.env( "HERMES_HOME", root.join( "unused" ) ).arg( "--home" ).arg( &root ).args( args ).output()
			else { panic!( "无法启动 CLI" ) };
		output
	};
	for args in [ vec![ "--local", "--base-url", &base, "-z", "first" ],
		vec![ "--local", "--base-url", &base, "--continue", "latest", "-z", "second" ],
		vec![ "--minimal", "--base-url", &base, "--model", "explicit", "-z", "third" ] ] {
		let output = run( &args );
		assert!( output.status.success(), "{}", String::from_utf8_lossy( &output.stderr ) );
		let Ok( ( headers, body ) ) = rx.try_recv() else { panic!( "未收到请求" ) };
		assert!( body.get( "tools" ).is_none() );
		assert!( !body.to_string().contains( "private-marker" ) );
		if args[ 0 ] == "--local" {
			assert!( !headers.contains_key( "authorization" ) );
			assert_eq!( body[ "model" ], "local-test" );
			if args.contains( &"second" ) {
				let Some( messages ) = body[ "messages" ].as_array() else { panic!( "缺少消息" ) };
				assert_eq!( messages.len(), 4 );
				assert_eq!( messages[ 1 ][ "content" ], "first" );
				assert_eq!( messages[ 2 ][ "content" ], "ack" );
				assert_eq!( messages[ 3 ][ "content" ], "second" );
			}
		} else {
			assert_eq!( headers[ "authorization" ], "Bearer test-key" );
			assert_eq!( body[ "model" ], "explicit" );
			assert!( !body.to_string().contains( "first" ) );
		}
	}
	assert!( !run( &[ "--local", "--base-url", "https://example.invalid/v1", "-z", "blocked" ] ).status.success() );
	assert!( !root.join( "unused" ).exists() );
	server.abort();
	// 仅回收本次测试自行创建的临时目录。
	assert!( fs::remove_dir_all( root ).is_ok() );
}
