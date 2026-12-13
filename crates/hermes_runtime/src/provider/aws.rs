//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/aws.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:18:00 Mon

use std::collections::BTreeMap;
use hermes_core::AgentError;
use hmac::{ Hmac, Mac };
use sha2::{ Digest, Sha256 };
use super::{ auth::AuthConfig, routing, wire };
use aws_credential_types::provider::{ ProvideCredentials, SharedCredentialsProvider };
use zeroize::Zeroize;

pub struct AwsCredentials { pub access_key: String, pub secret_key: String, pub session_token: Option< String > }
impl Drop for AwsCredentials { fn drop( &mut self ) { self.secret_key.zeroize(); self.session_token.zeroize(); } }

#[ derive( Default ) ]
pub struct CredentialRuntime { cache: tokio::sync::Mutex< Option< ( String, SharedCredentialsProvider ) > > }
impl CredentialRuntime {
	pub async fn credentials( &self, config: &AuthConfig ) -> Result< AwsCredentials, AgentError > {
		let ( region, profile, file ) = match config { AuthConfig::Aws { region, profile, credentials_file } => ( region, profile, credentials_file ), _ => return Err( wire::error( "AWS 签名需要 auth.type = aws" ) ) };
		let signature = if let Some( file ) = file { let bytes = match super::oauth::read_bounded_file( file, 1024 * 1024 ) { Ok( value ) => zeroize::Zeroizing::new( value ), Err( _ ) => return Err( wire::error( "指定AWS凭据文件不可读或过大" ) ) }; format!( "{:x}", Sha256::digest( &*bytes ) ) } else { String::new() };
		let key = format!( "{region}|{profile:?}|{file:?}|{signature}" );
		let work = async {
			let mut cache = self.cache.lock().await;
			if cache.as_ref().is_none_or( |( previous, _ )| previous != &key ) {
				let mut loader = aws_config::defaults( aws_config::BehaviorVersion::latest() ).region( aws_types::region::Region::new( region.clone() ) );
				if profile.is_some() || file.is_some() {
					let config = aws_config::provider_config::ProviderConfig::default().with_region( Some( aws_types::region::Region::new( region.clone() ) ) ).with_behavior_version( Some( aws_config::BehaviorVersion::latest() ) );
					let mut provider = aws_config::profile::ProfileFileCredentialsProvider::builder().configure( &config );
					if let Some( profile ) = profile { provider = provider.profile_name( profile ); }
					if let Some( file ) = file { let files = aws_runtime::env_config::file::EnvConfigFiles::builder().with_file( aws_runtime::env_config::file::EnvConfigFileKind::Credentials, file ).build(); provider = provider.profile_files( files ); }
					loader = loader.credentials_provider( provider.build() );
				}
				let sdk = loader.load().await;
				let provider = match sdk.credentials_provider() { Some( value ) => value, None => return Err( wire::error( "AWS凭据链没有provider" ) ) }; *cache = Some( ( key, provider ) );
			}
			let provider = match cache.as_ref() { Some( ( _, provider ) ) => provider.clone(), None => return Err( wire::error( "AWS凭据链未初始化" ) ) }; drop( cache );
			let value = match provider.provide_credentials().await { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS凭据链解析失败；检查所选profile、角色、SSO登录或云实例身份，未输出凭据内容" ) ) };
			Ok( AwsCredentials { access_key: value.access_key_id().into(), secret_key: value.secret_access_key().into(), session_token: value.session_token().map( str::to_owned ) } )
		};
		match tokio::time::timeout( std::time::Duration::from_secs( 30 ), work ).await { Ok( value ) => value, Err( _ ) => Err( wire::error( "AWS凭据链解析超过30秒" ) ) }
	}
}

fn hmac( key: &[ u8 ], value: &[ u8 ] ) -> Result< Vec< u8 >, AgentError > { let mut mac = match Hmac::< Sha256 >::new_from_slice( key ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS HMAC key 无效" ) ) }; mac.update( value ); Ok( mac.finalize().into_bytes().to_vec() ) }

pub fn sign( method: &str, url: &reqwest::Url, body: &[ u8 ], region: &str, service: &str, credentials: &AwsCredentials, timestamp: &str ) -> Result< reqwest::header::HeaderMap, AgentError > {
	sign_request( SignatureRequest { method, url, body, region, service, timestamp, google_resource: None }, credentials )
}

pub(super) struct SignatureRequest< 'a > { pub method: &'a str, pub url: &'a reqwest::Url, pub body: &'a [ u8 ], pub region: &'a str, pub service: &'a str, pub timestamp: &'a str, pub google_resource: Option< &'a str > }

pub(super) fn sign_request( request: SignatureRequest< '_ >, credentials: &AwsCredentials ) -> Result< reqwest::header::HeaderMap, AgentError > {
	let SignatureRequest { method, url, body, region, service, timestamp, google_resource } = request;
	if timestamp.len() != 16 || !timestamp.is_ascii() { return Err( wire::error( "AWS 签名时间格式无效" ) ); }
	let date = &timestamp[ ..8 ]; let hash = format!( "{:x}", Sha256::digest( body ) );
	let host = match url.host_str() { Some( host ) => match url.port() { Some( port ) => format!( "{host}:{port}" ), None => host.into() }, None => return Err( wire::error( "AWS 地址缺少 host" ) ) };
	let mut values = BTreeMap::from( [ ( "host", host ), ( "x-amz-date", timestamp.into() ) ] );
	if let Some( resource ) = google_resource { values.insert( "x-goog-cloud-target-resource", resource.into() ); } else { values.insert( "x-amz-content-sha256", hash.clone() ); }
	if let Some( token ) = &credentials.session_token { values.insert( "x-amz-security-token", token.clone() ); }
	let canonical_headers = values.iter().map( |( name, value )| format!( "{name}:{}\n", value.split_whitespace().collect::< Vec< _ > >().join( " " ) ) ).collect::< String >();
	let signed_headers = values.keys().copied().collect::< Vec< _ > >().join( ";" );
	let mut query = url.query_pairs().map( |( name, value )| ( routing::segment( &name ), routing::segment( &value ) ) ).collect::< Vec< _ > >(); query.sort();
	let query = query.into_iter().map( |( name, value )| format!( "{name}={value}" ) ).collect::< Vec< _ > >().join( "&" );
	// SigV4 services other than S3 canonicalize an already-encoded request path again.
	let path = url.path().split( '/' ).map( routing::segment ).collect::< Vec< _ > >().join( "/" );
	let canonical = format!( "{method}\n{path}\n{query}\n{canonical_headers}\n{signed_headers}\n{hash}" );
	let scope = format!( "{date}/{region}/{service}/aws4_request" ); let string_to_sign = format!( "AWS4-HMAC-SHA256\n{timestamp}\n{scope}\n{:x}", Sha256::digest( canonical.as_bytes() ) );
	let mut key = format!( "AWS4{}", credentials.secret_key ).into_bytes();
	for value in [ date, region, service, "aws4_request" ] { key = match hmac( &key, value.as_bytes() ) { Ok( key ) => key, Err( error ) => return Err( error ) }; }
	let signature = match hmac( &key, string_to_sign.as_bytes() ) { Ok( value ) => value.iter().map( |byte| format!( "{byte:02x}" ) ).collect::< String >(), Err( error ) => return Err( error ) };
	let authorization = format!( "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}", credentials.access_key );
	values.insert( "authorization", authorization ); let mut headers = reqwest::header::HeaderMap::new();
	for ( name, value ) in values { let name = match reqwest::header::HeaderName::from_bytes( name.as_bytes() ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS header 名称无效" ) ) }; let mut value = match reqwest::header::HeaderValue::from_str( &value ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS header 值无效" ) ) }; value.set_sensitive( true ); headers.insert( name, value ); }
	Ok( headers )
}

pub fn signed_headers( config: &AuthConfig, method: &str, endpoint: &str, body: &[ u8 ], credentials: &AwsCredentials ) -> Result< reqwest::header::HeaderMap, AgentError > {
	let region = match config { AuthConfig::Aws { region, .. } => region, _ => return Err( wire::error( "缺少 AWS 签名配置" ) ) };
	let url = match reqwest::Url::parse( endpoint ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS endpoint 无效" ) ) };
	let format = time::macros::format_description!( "[year][month][day]T[hour][minute][second]Z" );
	let timestamp = match time::OffsetDateTime::now_utc().format( format ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS 日期格式化失败" ) ) };
	sign( method, &url, body, region, "bedrock", credentials, &timestamp )
}

#[ derive( Default ) ]
pub struct EventDecoder { pending: Vec< u8 > }
impl EventDecoder {
	pub fn push( &mut self, bytes: &[ u8 ] ) -> Result< Vec< ( String, serde_json::Value ) >, AgentError > {
		self.pending.extend_from_slice( bytes ); let mut events = Vec::new();
		loop {
			if self.pending.len() < 12 { break; }
			let length = read_u32( &self.pending[ ..4 ] ) as usize; let headers = read_u32( &self.pending[ 4..8 ] ) as usize; let prelude_crc = read_u32( &self.pending[ 8..12 ] );
			if !( 16..=super::MAX_EVENT_BYTES ).contains( &length ) || headers > length - 16 || crc32fast::hash( &self.pending[ ..8 ] ) != prelude_crc { return Err( wire::error( "AWS EventStream prelude 长度或 CRC 无效" ) ); }
			if self.pending.len() < length { break; }
			if crc32fast::hash( &self.pending[ ..length - 4 ] ) != read_u32( &self.pending[ length - 4..length ] ) { return Err( wire::error( "AWS EventStream 消息 CRC 无效" ) ); }
			let mut cursor = 12; let end = 12 + headers; let mut event_type = None; let mut message_type = None;
			while cursor < end {
				let size = self.pending[ cursor ] as usize; cursor += 1;
				if cursor + size + 1 > end { return Err( wire::error( "AWS EventStream header 截断" ) ); }
				let name = match std::str::from_utf8( &self.pending[ cursor..cursor + size ] ) { Ok( value ) => value.to_owned(), Err( _ ) => return Err( wire::error( "AWS header UTF-8 无效" ) ) }; cursor += size;
				let kind = self.pending[ cursor ]; cursor += 1;
				let size = match kind { 0 | 1 => 0, 2 => 1, 3 => 2, 4 => 4, 5 | 8 => 8, 9 => 16, 6 | 7 => { if cursor + 2 > end { return Err( wire::error( "AWS header 长度截断" ) ); } let size = u16::from_be_bytes( [ self.pending[ cursor ], self.pending[ cursor + 1 ] ] ) as usize; cursor += 2; size }, _ => return Err( wire::error( "AWS header 类型无效" ) ) };
				if cursor + size > end { return Err( wire::error( "AWS header 值截断" ) ); }
				if name == ":event-type" || name == ":message-type" || name == ":exception-type" {
					if kind != 7 { return Err( wire::error( "AWS 协议 header 必须是字符串" ) ); }
					let value = match std::str::from_utf8( &self.pending[ cursor..cursor + size ] ) { Ok( value ) => value.into(), Err( _ ) => return Err( wire::error( "AWS 协议 header UTF-8 无效" ) ) };
					if name == ":message-type" { message_type = Some( value ); } else { event_type = Some( value ); }
				} cursor += size;
			}
			if message_type.as_deref() != Some( "event" ) { return Err( wire::error( "AWS 返回流式 exception/error；没有重播请求" ) ); }
			let event = match event_type { Some( value ) => value, None => return Err( wire::error( "AWS 缺少 event-type" ) ) };
			let body = match serde_json::from_slice( &self.pending[ end..length - 4 ] ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS EventStream JSON 无效" ) ) };
			events.push( ( event, body ) ); self.pending.drain( ..length );
		} Ok( events )
	}
	pub fn is_empty( &self ) -> bool { self.pending.is_empty() }
}
fn read_u32( bytes: &[ u8 ] ) -> u32 { u32::from_be_bytes( [ bytes[ 0 ], bytes[ 1 ], bytes[ 2 ], bytes[ 3 ] ] ) }

#[ cfg( test ) ]
mod credential_tests {
	use super::*;
	#[ tokio::test ]
	async fn explicit_profile_uses_native_chain_and_observes_rotation_without_fallback() {
		let path = std::env::temp_dir().join( format!( "hermes-aws-{}.ini", uuid::Uuid::new_v4() ) );
		let content = "[default]\naws_access_key_id = default-key\naws_secret_access_key = default-secret\n[fixture]\naws_access_key_id = fixture-key\naws_secret_access_key = fixture-secret\naws_session_token = fixture-session\n";
		if let Err( error ) = std::fs::write( &path, content ) { panic!( "{error}" ); }
		let runtime = CredentialRuntime::default();
		let config = AuthConfig::Aws { region: "us-east-1".into(), profile: Some( "fixture".into() ), credentials_file: Some( path.clone() ) };
		let first = match runtime.credentials( &config ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		assert_eq!( first.access_key, "fixture-key" ); assert_eq!( first.session_token.as_deref(), Some( "fixture-session" ) );
		if let Err( error ) = std::fs::write( &path, content.replace( "fixture-key", "rotated-key" ) ) { panic!( "{error}" ); }
		let next = match runtime.credentials( &config ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( next.access_key, "rotated-key" );
		assert!( runtime.credentials( &AuthConfig::Aws { region: "us-east-1".into(), profile: Some( "absent".into() ), credentials_file: Some( path.clone() ) } ).await.is_err() );
		if let Err( error ) = std::fs::remove_file( path ) { panic!( "{error}" ); }
	}
}
