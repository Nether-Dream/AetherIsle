//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/wif_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 16:22:00 Mon

use super::*;

#[ track_caller ]
fn take< T, E: std::fmt::Debug >( value: Result< T, E > ) -> T { match value { Ok( value ) => value, Err( error ) => panic!( "{error:?}" ) } }
struct Directory( std::path::PathBuf );
impl Directory { fn new() -> Self { let path = std::env::temp_dir().join( format!( "hermes-wif-{}", uuid::Uuid::new_v4() ) ); take( std::fs::create_dir( &path ) ); Self( path ) } }
impl Drop for Directory { fn drop( &mut self ) { let _ = std::fs::remove_dir_all( &self.0 ); } }

#[ test ]
fn aws_subject_matches_independent_sigv4_vector_and_binds_target() {
	let credentials = aws::AwsCredentials { access_key: "fixture-key".into(), secret_key: "fixture-secret".into(), session_token: Some( "fixture-session".into() ) };
	let mut config = json!( { "audience": "//iam.googleapis.com/projects/123/locations/global/workloadIdentityPools/fixture/providers/aws", "credential_source": { "regional_cred_verification_url": "https://sts.{region}.amazonaws.com?Action=GetCallerIdentity&Version=2011-06-15" } } );
	let signed = take( aws_subject_signed( &config, "us-east-1", &credentials, "20261026T080000Z" ) );
	let url = take( reqwest::Url::parse( &format!( "https://fixture.invalid/?subject={signed}" ) ) ); let decoded = match url.query_pairs().next() { Some( ( _, value ) ) => value.into_owned(), None => panic!( "subject missing" ) }; let value: Value = take( serde_json::from_str( &decoded ) );
	assert_eq!( value[ "method" ], "POST" ); assert_eq!( value[ "url" ], "https://sts.us-east-1.amazonaws.com/?Action=GetCallerIdentity&Version=2011-06-15" );
	let headers = match value[ "headers" ].as_array() { Some( value ) => value, None => panic!( "headers missing" ) }; assert!(!headers.iter().any( |item| item[ "key" ] == "x-amz-content-sha256" ));
	let authorization = match headers.iter().find( |item| item[ "key" ] == "authorization" ) { Some( value ) => take( wire::string( value, "value" ) ), None => panic!( "authorization missing" ) };
	assert_eq!( authorization, "AWS4-HMAC-SHA256 Credential=fixture-key/20261026/us-east-1/sts/aws4_request, SignedHeaders=host;x-amz-date;x-amz-security-token;x-goog-cloud-target-resource, Signature=5c16b0670eb593e1b6c71be76f31d4d9d39d63e943bb54ed5ba605bb69eea763" );
	config[ "audience" ] = json!( "different-target" ); assert_ne!( take( aws_subject_signed( &config, "us-east-1", &credentials, "20261026T080000Z" ) ), signed );
	for endpoint in [ "https://evil.invalid?Action=GetCallerIdentity&Version=2011-06-15", "https://sts.us-east-1.amazonaws.com?Action=AssumeRole&Version=2011-06-15", "http://sts.us-east-1.amazonaws.com?Action=GetCallerIdentity&Version=2011-06-15", "https://sts.us-east-1.amazonaws.com?Action=GetCallerIdentity&Version=2011-06-15&Extra=yes" ] { config[ "credential_source" ][ "regional_cred_verification_url" ] = json!( endpoint ); assert!( aws_subject_signed( &config, "us-east-1", &credentials, "20261026T080000Z" ).is_err() ); }
	for endpoint in [ "http://169.254.169.254/latest/api/token", "http://[fd00:ec2::254]/latest/api/token" ] { assert!( metadata_url( endpoint ).is_ok() ); }
	for endpoint in [ "http://127.0.0.1/latest/api/token", "http://169.254.169.254.evil.invalid/latest/api/token", "http://user@169.254.169.254/a", "http://169.254.169.254/a?b=1" ] { assert!( metadata_url( endpoint ).is_err() ); }
}

#[ test ]
fn executable_protocol_rejects_invalid_type_expiry_and_missing_cache_expiry() {
	let kind = "urn:ietf:params:oauth:token-type:jwt";
	let mut value = json!( { "version": 1, "success": true, "token_type": kind, "id_token": "fixture-token", "expiration_time": 101 } );
	assert_eq!( take( executable_token( &take( serde_json::to_vec( &value ) ), kind, true, 100 ) ), Some( "fixture-token".into() ) ); assert_eq!( take( executable_token( &take( serde_json::to_vec( &value ) ), kind, true, 101 ) ), None );
	for ( key, bad ) in [ ( "version", json!( 2 ) ), ( "success", json!( false ) ), ( "token_type", json!( "other" ) ), ( "id_token", json!( "" ) ), ( "expiration_time", json!( "101" ) ) ] { let mut changed = value.clone(); changed[ key ] = bad; assert!( executable_token( &take( serde_json::to_vec( &changed ) ), kind, false, 100 ).is_err() ); }
	if let Some( object ) = value.as_object_mut() { object.remove( "expiration_time" ); }
	assert!( executable_token( &take( serde_json::to_vec( &value ) ), kind, true, 100 ).is_err() ); assert_eq!( take( executable_token( &take( serde_json::to_vec( &value ) ), kind, false, 100 ) ), Some( "fixture-token".into() ) );
	value[ "token_type" ] = json!( "urn:ietf:params:oauth:token-type:saml2" ); value[ "saml_response" ] = json!( "<fixture/>" ); assert_eq!( take( executable_token( &take( serde_json::to_vec( &value ) ), "urn:ietf:params:oauth:token-type:saml2", false, 100 ) ), Some( "<fixture/>".into() ) );
}

#[ tokio::test ]
async fn file_url_sources_exchange_and_file_rotation_invalidates_cache() {
	use axum::{ extract::{ Form, State }, routing::get, Json, Router };
	type Requests = std::sync::Arc< std::sync::Mutex< Vec< BTreeMap< String, String > > > >;
	let requests = std::sync::Arc::new( std::sync::Mutex::new( Vec::< BTreeMap< String, String > >::new() ) );
	let listener = take( tokio::net::TcpListener::bind( "127.0.0.1:0" ).await ); let base = format!( "http://{}", take( listener.local_addr() ) );
	let router = Router::new().route( "/subject", get( || async { Json( json!( { "oidc": "url-fixture" } ) ) } ) ).route( "/token", axum::routing::post( |State( requests ): State< Requests >, Form( fields ): Form< BTreeMap< String, String > >| async move { take( requests.lock() ).push( fields ); Json( json!( { "access_token": "exchange-fixture", "expires_in": 3600, "token_type": "Bearer" } ) ) } ) ).with_state( requests.clone() );
	let server = tokio::spawn( async move { let _ = axum::serve( listener, router ).await; } );
	let dir = Directory::new(); let file = dir.0.join( "subject.txt" ); let adc = dir.0.join( "adc.json" ); take( std::fs::write( &file, "first-fixture" ) );
	let mut config = json!( { "type": "external_account", "audience": "audience-fixture", "subject_token_type": "urn:ietf:params:oauth:token-type:jwt", "token_url": format!( "{base}/token" ), "credential_source": { "file": file } } ); take( std::fs::write( &adc, take( serde_json::to_vec( &config ) ) ) );
	let runtime = super::super::AuthRuntime::default(); let client = take( reqwest::Client::builder().no_proxy().redirect( reqwest::redirect::Policy::none() ).build() );
	take( runtime.google( &client, Some( &adc ) ).await ); take( runtime.google( &client, Some( &adc ) ).await ); assert_eq!( take( requests.lock() ).len(), 1 );
	take( std::fs::write( &file, "second-fixture" ) ); take( runtime.google( &client, Some( &adc ) ).await ); assert_eq!( take( requests.lock() )[ 1 ].get( "subject_token" ).map( String::as_str ), Some( "second-fixture" ) );
	config[ "credential_source" ] = json!( { "url": format!( "{base}/subject" ), "format": { "type": "json", "subject_token_field_name": "oidc" } } ); take( std::fs::write( &adc, take( serde_json::to_vec( &config ) ) ) ); take( runtime.google( &client, Some( &adc ) ).await ); assert_eq!( take( requests.lock() )[ 2 ].get( "subject_token" ).map( String::as_str ), Some( "url-fixture" ) );
	config[ "credential_source" ] = json!( { "environment_id": "aws2" } ); assert!( subject( &client, &config ).await.is_err() ); server.abort();
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn executable_is_opt_in_and_reuses_only_valid_cache_with_scoped_environment() {
	let dir = Directory::new(); let script = dir.0.join( "credential helper.ps1" ); let cache = dir.0.join( "cached.json" );
	take( std::fs::write( &script, "if ($env:GOOGLE_EXTERNAL_ACCOUNT_AUDIENCE -ne 'fixture-audience' -or $env:GOOGLE_EXTERNAL_ACCOUNT_TOKEN_TYPE -ne 'urn:ietf:params:oauth:token-type:jwt') { exit 4 }; if ($env:GOOGLE_EXTERNAL_ACCOUNT_IMPERSONATED_EMAIL) { exit 5 }; @{version=1;success=$true;token_type=$env:GOOGLE_EXTERNAL_ACCOUNT_TOKEN_TYPE;id_token='helper-fixture';expiration_time=4102444800} | ConvertTo-Json -Compress" ) );
	let root = match std::env::var( "SystemRoot" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let program = Path::new( &root ).join( "System32/WindowsPowerShell/v1.0/powershell.exe" );
	let command = format!( "\"{}\" -NoLogo -NoProfile -NonInteractive -File \"{}\"", program.display(), script.display() );
	let mut config = json!( { "audience": "fixture-audience", "subject_token_type": "urn:ietf:params:oauth:token-type:jwt", "credential_source": { "executable": { "command": command, "timeout_millis": 5000, "output_file": cache } } } );
	assert!( executable( &config, false ).await.is_err() ); assert_eq!( take( executable( &config, true ).await ), "helper-fixture" );
	let output = json!( { "version": 1, "success": true, "token_type": "urn:ietf:params:oauth:token-type:jwt", "id_token": "cached-fixture", "expiration_time": 4102444800u64 } ); take( std::fs::write( &cache, take( serde_json::to_vec( &output ) ) ) ); config[ "credential_source" ][ "executable" ][ "command" ] = json!( "missing.exe" );
	assert_eq!( take( executable( &config, true ).await ), "cached-fixture" ); assert!( executable( &config, false ).await.is_err() ); let mut expired = output; expired[ "expiration_time" ] = json!( 1 ); take( std::fs::write( &cache, take( serde_json::to_vec( &expired ) ) ) ); assert!( executable( &config, true ).await.is_err() ); config[ "credential_source" ][ "executable" ][ "command" ] = json!( command ); assert_eq!( take( executable( &config, true ).await ), "helper-fixture" );
	take( std::fs::write( &cache, "invalid-json" ) ); assert!( executable( &config, true ).await.is_err() ); take( std::fs::remove_file( &cache ) ); take( std::fs::write( &script, "exit 4" ) ); assert!( executable( &config, true ).await.is_err() ); take( std::fs::write( &script, "[Console]::Out.Write(('x' * 65537))" ) ); assert!( executable( &config, true ).await.is_err() );
	config[ "credential_source" ][ "executable" ][ "timeout_millis" ] = json!( 1 ); assert!( executable( &config, true ).await.is_err() ); config[ "credential_source" ][ "executable" ][ "timeout_millis" ] = json!( 5000 ); take( std::fs::write( &script, "Start-Sleep -Seconds 30" ) ); let start = std::time::Instant::now(); assert!( executable( &config, true ).await.is_err() ); assert!( start.elapsed() < Duration::from_secs( 12 ) );
}
