//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/extended/network/tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:23:30 Mon

use super::*;
use tokio::io::{ AsyncReadExt, AsyncWriteExt };

async fn serve_once( response: String ) -> ( String, tokio::task::JoinHandle< String > ) {
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( listener ) => listener, Err( error ) => panic!( "{error}" ) };
	let address = match listener.local_addr() { Ok( address ) => address, Err( error ) => panic!( "{error}" ) };
	let task = tokio::spawn( async move {
		let ( mut connection, _ ) = match listener.accept().await { Ok( connection ) => connection, Err( error ) => panic!( "{error}" ) };
		let mut bytes = Vec::new();
		let mut buffer = [ 0u8; 1024 ];
		loop {
			let count = match connection.read( &mut buffer ).await { Ok( count ) => count, Err( error ) => panic!( "{error}" ) };
			if count == 0 { break; }
			bytes.extend_from_slice( &buffer[ ..count ] );
			if let Some( end ) = bytes.windows( 4 ).position( |part| part == b"\r\n\r\n" ) {
				let header = String::from_utf8_lossy( &bytes[ ..end ] );
				let length = match header.lines().filter_map( |line| line.split_once( ':' ) ).find( |( name, _ )| name.eq_ignore_ascii_case( "content-length" ) ) { Some( ( _, value ) ) => match value.trim().parse::< usize >() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }, None => 0 };
				if bytes.len() >= end + 4 + length { break; }
			}
			assert!( bytes.len() < 16384 );
		}
		if let Err( error ) = connection.write_all( response.as_bytes() ).await { panic!( "{error}" ); }
		match String::from_utf8( bytes ) { Ok( text ) => text, Err( error ) => panic!( "{error}" ) }
	} );
	( format!( "http://{address}/search" ), task )
}

fn ok_response( content_type: &str, body: &str ) -> String { format!( "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len() ) }

#[ tokio::test ]
async fn configured_extract_preserves_requested_format_and_rejects_failed_page_without_fallback() {
	use super::super::ExtractProvider;
	for provider in [ ExtractProvider::Tavily, ExtractProvider::Exa, ExtractProvider::Firecrawl, ExtractProvider::Parallel, ExtractProvider::ParallelBeta, ExtractProvider::Keenable ] {
		let page = json!( { "url": "https://1.1.1.1/article", "title": "source", "raw_content": "甲乙丙丁", "text": "甲乙丙丁", "markdown": "甲乙丙丁", "full_content": "甲乙丙丁", "content": "甲乙丙丁" } );
		let body = match provider { ExtractProvider::Firecrawl => json!( { "success": true, "data": page } ), ExtractProvider::Keenable => page, _ => json!( { "results": [ page ] } ) };
		let ( endpoint, server ) = serve_once( ok_response( "application/json", &body.to_string() ) ).await;
		let endpoint = match checked_url( &endpoint ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		let network = NetworkTools { search: None, allow_private_search: false, extract: Some( extract::ConfiguredExtract { provider, endpoint, key: Some( "fixture-secret".into() ) } ), allow_private_extract: true };
		assert!( network.extract( "http://127.0.0.1:1/private", 3, "markdown", &CancellationToken::new() ).await.is_err() );
		let result = match network.extract( "https://1.1.1.1/article", 3, "markdown", &CancellationToken::new() ).await { Ok( value ) => value, Err( error ) => panic!( "{provider:?}: {error}" ) }; assert_eq!( result[ "text" ], "甲乙丙" ); assert_eq!( result[ "truncated" ], true ); assert_eq!( result[ "requested_url" ], "https://1.1.1.1/article" );
		let request = match server.await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		if matches!( provider, ExtractProvider::Keenable ) { assert!( request.starts_with( "GET /search?url=https" ) ); } else {
			let body = match request.split_once( "\r\n\r\n" ) { Some( ( _, body ) ) => body, None => panic!( "body" ) }; let body: Value = match serde_json::from_str( body ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
			match provider { ExtractProvider::Parallel => assert_eq!( body[ "advanced_settings" ][ "full_content" ], true ), ExtractProvider::ParallelBeta => assert_eq!( body[ "full_content" ], true ), ExtractProvider::Exa => assert_eq!( body[ "text" ], true ), ExtractProvider::Firecrawl => assert_eq!( body[ "formats" ], json!( [ "markdown" ] ) ), _ => assert_eq!( body[ "urls" ], json!( [ "https://1.1.1.1/article" ] ) ) }
		}
	}
	let ( endpoint, server ) = serve_once( ok_response( "application/json", r#"{"results":[],"errors":[{"content":"fixture-secret"}]}"# ) ).await;
	let network = match NetworkTools::new( WebToolsConfig { extract: Some( super::super::ExtractConfig { provider: ExtractProvider::Parallel, endpoint, api_key_env: None } ), allow_private_extract: true, ..WebToolsConfig::default() } ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( matches!( network.extract( "https://1.1.1.1/article", 100, "markdown", &CancellationToken::new() ).await, Err( error ) if !error.to_string().contains( "fixture-secret" ) ) ); if let Err( error ) = server.await { panic!( "{error}" ); }
}

#[ tokio::test ]
async fn search_protocols_encode_real_http_and_reject_error_envelopes() {
	for provider in [ SearchProvider::Tavily, SearchProvider::Exa, SearchProvider::Firecrawl, SearchProvider::Parallel, SearchProvider::Perplexity, SearchProvider::Keenable, SearchProvider::Xai ] {
		let item = json!( { "title": "来源", "url": "https://example.com/source", "snippet": "核对结果" } );
		let body = match provider { SearchProvider::Firecrawl => json!( { "success": true, "data": { "web": [ item ] } } ), SearchProvider::Xai => json!( { "status": "completed", "output": [ { "content": [ { "type": "output_text", "text": json!( { "results": [ item ] } ).to_string() } ] } ] } ), _ => json!( { "results": [ item ] } ) };
		let ( endpoint, server ) = serve_once( ok_response( "application/json", &body.to_string() ) ).await;
		let endpoint = match Url::parse( &endpoint ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		let search = ConfiguredSearch { provider, endpoint, key: Some( "fixture-secret".into() ), model: Some( "fixture-model".into() ) };
		assert!( search.results( br#"{"error":{"message":"secret-credential"}}"# ).is_err() );
		let network = NetworkTools { search: Some( search ), allow_private_search: true, extract: None, allow_private_extract: false };
		let result = match network.search( SearchArgs { query: "Rust 中文".into(), limit: Some( 3 ) }, &CancellationToken::new() ).await { Ok( value ) => value, Err( error ) => panic!( "{provider:?}: {error}" ) };
		assert!( result.content.contains( "https://example.com/source" ) && !result.content.contains( "fixture-secret" ) );
		let request = match server.await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		assert!( request.starts_with( "POST /search" ) );
		let body = match request.split_once( "\r\n\r\n" ) { Some( ( _, body ) ) => body, None => panic!( "missing request body" ) };
		let body: Value = match serde_json::from_str( body ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( body.to_string().contains( "Rust 中文" ) );
		let header = if matches!( provider, SearchProvider::Exa | SearchProvider::Parallel ) { "x-api-key: fixture-secret" } else { "authorization: Bearer fixture-secret" };
		assert!( request.to_ascii_lowercase().contains( &header.to_ascii_lowercase() ) );
	}
	let endpoint = match Url::parse( "https://html.duckduckgo.com/html/" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let search = ConfiguredSearch { provider: SearchProvider::Ddgs, endpoint, key: None, model: None };
	assert!( search.results( b"<form action='anomaly.js'>captcha</form>" ).is_err() );
	let rows = match search.results( br#"<div class="result"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fx">source</a><div class="result__snippet">summary</div></div>"# ) { Ok( rows ) => rows, Err( error ) => panic!( "{error}" ) };
	assert_eq!( rows[ 0 ][ "url" ], "https://example.com/x" );
}

#[ test ]
fn public_address_policy_rejects_private_mapped_and_reserved_networks() {
	for address in [ "127.0.0.1", "10.2.3.4", "169.254.169.254", "100.64.0.1", "192.0.2.1", "198.18.0.1", "203.0.113.1", "::1", "::ffff:127.0.0.1", "fd00::1", "fe80::1", "2001:db8::1", "2002:7f00:1::1", "2001:0::1", "3fff::1" ] {
		let ip = match address.parse() { Ok( ip ) => ip, Err( error ) => panic!( "{error}" ) };
		assert!( !public_ip( ip ), "{address}" );
	}
	for address in [ "8.8.8.8", "1.1.1.1", "2606:4700:4700::1111" ] {
		let ip = match address.parse() { Ok( ip ) => ip, Err( error ) => panic!( "{error}" ) };
		assert!( public_ip( ip ), "{address}" );
	}
	assert!( checked_url( "http://user:secret@example.com" ).is_err() );
	assert!( checked_url( "ftp://example.com" ).is_err() );
}

#[ tokio::test ]
async fn cancelling_an_active_body_closes_connection_without_partial_success() {
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:0" ).await { Ok( listener ) => listener, Err( error ) => panic!( "{error}" ) };
	let address = match listener.local_addr() { Ok( address ) => address, Err( error ) => panic!( "{error}" ) };
	let ( ready, started ) = tokio::sync::oneshot::channel();
	let server = tokio::spawn( async move {
		let ( mut socket, _ ) = match listener.accept().await { Ok( connection ) => connection, Err( error ) => panic!( "{error}" ) };
		let mut buffer = [ 0u8; 4096 ];
		if let Err( error ) = socket.read( &mut buffer ).await { panic!( "{error}" ); }
		if let Err( error ) = socket.write_all( b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 100\r\nConnection: close\r\n\r\nx" ).await { panic!( "{error}" ); }
		if ready.send( () ).is_err() { panic!( "receiver closed" ); }
		match tokio::time::timeout( Duration::from_secs( 3 ), socket.read( &mut buffer ) ).await { Ok( Ok( 0 ) ) => {}, Ok( Err( _ ) ) => {}, other => panic!( "connection did not close: {other:?}" ) }
	} );
	let cancel = CancellationToken::new();
	let child = cancel.clone();
	let url = match checked_url( &format!( "http://{address}/slow" ) ) { Ok( url ) => url, Err( error ) => panic!( "{error}" ) };
	let task = tokio::spawn( async move { fetch( url, true, None, false, &child ).await } );
	if let Err( error ) = started.await { panic!( "{error}" ); }
	cancel.cancel();
	match tokio::time::timeout( Duration::from_secs( 3 ), task ).await { Ok( Ok( Err( AgentError::Cancelled ) ) ) => {}, _ => panic!( "active fetch did not cancel" ) }
	if let Err( error ) = server.await { panic!( "{error}" ); }
}

#[ tokio::test ]
async fn explicit_search_endpoint_queries_real_http_and_preserves_source_results() {
	let ( endpoint, server ) = serve_once( ok_response( "application/json", r#"{"results":[{"title":"中文来源","url":"https://example.com/a","content":"需要核对"}]}"# ) ).await;
	let network = match NetworkTools::new( WebToolsConfig { search: Some( super::super::SearchConfig { provider: SearchProvider::Searxng, endpoint, api_key_env: None, model: None } ), allow_private_search: true, ..WebToolsConfig::default() } ) { Ok( network ) => network, Err( error ) => panic!( "{error}" ) };
	let output = match network.search( SearchArgs { query: "Rust 中文 & q=not-injected".into(), limit: Some( 5 ) }, &CancellationToken::new() ).await { Ok( output ) => output, Err( error ) => panic!( "{error}" ) };
	let value: Value = match serde_json::from_str( &output.content ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( value[ "results" ][ 0 ][ "title" ], "中文来源" );
	let request = match server.await { Ok( request ) => request, Err( error ) => panic!( "{error}" ) };
	assert!( request.contains( "q=Rust+" ) && request.contains( "%26+q%3Dnot-injected" ) && request.contains( "format=json" ) );
	assert!( !request.to_ascii_lowercase().contains( "authorization:" ) );
}

#[ tokio::test ]
async fn http_failure_limits_redirect_and_cancel_are_reported_without_response_body() {
	let ( endpoint, server ) = serve_once( "HTTP/1.1 403 Forbidden\r\nContent-Length: 17\r\nConnection: close\r\n\r\nsecret-credential".into() ).await;
	let url = match checked_url( &endpoint ) { Ok( url ) => url, Err( error ) => panic!( "{error}" ) };
	let error = match fetch( url, true, None, false, &CancellationToken::new() ).await { Err( error ) => error.to_string(), Ok( _ ) => panic!( "should fail" ) };
	assert!( error.contains( "403" ) && !error.contains( "secret-credential" ) );
	if let Err( error ) = server.await { panic!( "{error}" ); }
	let ( endpoint, server ) = serve_once( "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into() ).await;
	let url = match checked_url( &endpoint ) { Ok( url ) => url, Err( error ) => panic!( "{error}" ) };
	assert!( fetch( url.clone(), true, None, false, &CancellationToken::new() ).await.is_err() );
	if let Err( error ) = server.await { panic!( "{error}" ); }
	let cancel = CancellationToken::new(); cancel.cancel();
	assert!( matches!( fetch( url, true, None, false, &cancel ).await, Err( AgentError::Cancelled ) ) );
	let ( endpoint, server ) = serve_once( format!( "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", MAX_RESPONSE + 1 ) ).await;
	let url = match checked_url( &endpoint ) { Ok( url ) => url, Err( error ) => panic!( "{error}" ) };
	assert!( matches!( fetch( url, true, None, false, &CancellationToken::new() ).await, Err( AgentError::LimitExceeded( _ ) ) ) );
	if let Err( error ) = server.await { panic!( "{error}" ); }
}
