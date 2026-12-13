//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/wif.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 16:15:00 Mon

use std::{ collections::BTreeMap, path::Path, process::Stdio, time::Duration };
use hermes_core::AgentError;
use serde_json::{ Value, json };
use tokio::io::AsyncReadExt;
use zeroize::Zeroizing;
use super::{ env, oauth, wire };
use super::super::{ aws, routing };

const LIMIT: usize = 65536;
const AWS_TYPE: &str = "urn:ietf:params:aws:token-type:aws4_request";

pub(super) async fn subject( client: &reqwest::Client, config: &Value ) -> Result< String, AgentError > {
	let source = &config[ "credential_source" ];
	if let Some( environment ) = source.get( "environment_id" ) { if environment != "aws1" { return Err( wire::error( "Google WIF environment_id 不支持" ) ); } return aws_subject( config ).await; }
	if source.get( "executable" ).is_some() { return executable( config, env( "GOOGLE_EXTERNAL_ACCOUNT_ALLOW_EXECUTABLES" ).as_deref() == Some( "1" ) ).await; }
	let bytes = if let Some( file ) = source[ "file" ].as_str() {
		match oauth::read_bounded_file( Path::new( file ), LIMIT ) { Ok( value ) => Zeroizing::new( value ), Err( error ) => return Err( error ) }
	} else if let Some( endpoint ) = source[ "url" ].as_str() {
		let url = match oauth::secure_url( endpoint ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut request = client.get( url ).timeout( Duration::from_secs( 30 ) );
		if let Some( headers ) = source[ "headers" ].as_object() { for ( key, value ) in headers { let text = match value.as_str() { Some( value ) => value, None => return Err( wire::error( "Google WIF headers 必须是字符串" ) ) }; let name = match reqwest::header::HeaderName::from_bytes( key.as_bytes() ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "Google WIF header 名无效" ) ) }; let mut value = match reqwest::header::HeaderValue::from_str( text ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "Google WIF header 值无效" ) ) }; value.set_sensitive( true ); request = request.header( name, value ); } }
		let response = match request.send().await { Ok( value ) if value.status().is_success() => value, _ => return Err( wire::error( "Google WIF URL 读取失败" ) ) };
		match oauth::bounded_bytes( response ).await { Ok( value ) if value.len() <= LIMIT => Zeroizing::new( value ), _ => return Err( wire::error( "Google WIF URL 响应无效或过大" ) ) }
	} else { return Err( wire::error( "Google WIF 缺少 file、url、aws1 或 executable 来源" ) ); };
	match source[ "format" ][ "type" ].as_str() {
		Some( "json" ) => { let value: Value = match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "Google WIF JSON 来源无效" ) ) }; let field = match wire::string( &source[ "format" ], "subject_token_field_name" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; token_text( &value, field ) },
		None | Some( "text" ) => match std::str::from_utf8( &bytes ) { Ok( value ) if !value.trim().is_empty() && !value.contains( '\0' ) => Ok( value.trim().into() ), _ => Err( wire::error( "Google WIF 文本来源无效" ) ) },
		_ => Err( wire::error( "Google WIF 来源格式不支持" ) ),
	}
}

fn token_text( value: &Value, field: &str ) -> Result< String, AgentError > { match value[ field ].as_str() { Some( value ) if !value.trim().is_empty() && value.len() <= LIMIT && !value.contains( '\0' ) => Ok( value.into() ), _ => Err( wire::error( "Google WIF token 缺失、无效或过大" ) ) } }

// https://google.aip.dev/auth/4117 : the executable is an explicit, opt-in credential source.
async fn executable( config: &Value, enabled: bool ) -> Result< String, AgentError > {
	if !enabled { return Err( wire::error( "Google WIF executable 未启用；需显式设置 GOOGLE_EXTERNAL_ACCOUNT_ALLOW_EXECUTABLES=1" ) ); }
	let source = &config[ "credential_source" ][ "executable" ];
	let audience = match wire::string( config, "audience" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let token_type = match wire::string( config, "subject_token_type" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let millis = match source.get( "timeout_millis" ) { Some( value ) => match value.as_u64() { Some( value ) if ( 5000..=120000 ).contains( &value ) => value, _ => return Err( wire::error( "Google WIF executable timeout_millis 必须为 5000..120000" ) ) }, None => 30000 };
	let output = match source.get( "output_file" ) { Some( value ) => match value.as_str() { Some( value ) if Path::new( value ).is_absolute() => Some( value ), _ => return Err( wire::error( "Google WIF output_file 必须为绝对路径" ) ) }, None => None };
	if let Some( path ) = output && Path::new( path ).exists() {
		let bytes = match oauth::read_bounded_file( Path::new( path ), LIMIT ) { Ok( value ) => Zeroizing::new( value ), Err( error ) => return Err( error ) };
		match executable_token( &bytes, token_type, true, oauth::now() ) { Ok( Some( value ) ) => return Ok( value ), Ok( None ) => {}, Err( error ) => return Err( error ) }
	}
	let command = match wire::string( source, "command" ) { Ok( value ) if value.len() <= 32768 => value, _ => return Err( wire::error( "Google WIF executable command 无效" ) ) };
	let words = match shlex::split( command ) { Some( value ) => value, None => return Err( wire::error( "Google WIF executable command 引号不配对" ) ) }; let program = match words.first() { Some( value ) if Path::new( value ).is_absolute() && Path::new( value ).is_file() => value, _ => return Err( wire::error( "Google WIF executable 需要带引号的绝对可执行文件路径" ) ) };
	let mut process = tokio::process::Command::new( program ); process.args( &words[ 1.. ] ).stdin( Stdio::null() ).stdout( Stdio::piped() ).stderr( Stdio::null() ).kill_on_drop( true ).env( "GOOGLE_EXTERNAL_ACCOUNT_AUDIENCE", audience ).env( "GOOGLE_EXTERNAL_ACCOUNT_TOKEN_TYPE", token_type ).env_remove( "GOOGLE_EXTERNAL_ACCOUNT_IMPERSONATED_EMAIL" ).env_remove( "GOOGLE_EXTERNAL_ACCOUNT_OUTPUT_FILE" );
	if let Some( path ) = output { process.env( "GOOGLE_EXTERNAL_ACCOUNT_OUTPUT_FILE", path ); }
	if let Some( endpoint ) = config[ "service_account_impersonation_url" ].as_str() { let url = match oauth::secure_url( endpoint ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let email = match url.path().rsplit( "/serviceAccounts/" ).next().and_then( |value| value.strip_suffix( ":generateAccessToken" ) ) { Some( value ) if value.contains( '@' ) && !value.contains( '/' ) => value, _ => return Err( wire::error( "Google WIF 模拟身份地址缺少服务账号邮件" ) ) }; process.env( "GOOGLE_EXTERNAL_ACCOUNT_IMPERSONATED_EMAIL", email ); }
	#[ cfg( windows ) ] process.creation_flags( 0x08000000 );
	let mut child = match process.spawn() { Ok( value ) => value, Err( _ ) => return Err( wire::error( "Google WIF executable 启动失败" ) ) }; let stdout = match child.stdout.take() { Some( value ) => value, None => return Err( wire::error( "Google WIF executable 没有输出管道" ) ) };
	let work = async { let mut bytes = Zeroizing::new( Vec::new() ); if stdout.take( LIMIT as u64 + 1 ).read_to_end( &mut bytes ).await.is_err() || bytes.len() > LIMIT { return Err( wire::error( "Google WIF executable 输出读取失败或超过 64 KiB" ) ); } match child.wait().await { Ok( status ) if status.success() => Ok( bytes ), _ => Err( wire::error( "Google WIF executable 返回失败；未显示输出内容" ) ) } };
	let bytes = match tokio::time::timeout( Duration::from_millis( millis ), work ).await { Ok( Ok( value ) ) => value, failure => { let _ = child.kill().await; return match failure { Ok( Err( error ) ) => Err( error ), _ => Err( wire::error( "Google WIF executable 超时，已终止直接子进程" ) ) }; } };
	match executable_token( &bytes, token_type, output.is_some(), oauth::now() ) { Ok( Some( value ) ) => Ok( value ), Ok( None ) => Err( wire::error( "Google WIF executable 返回已过期凭据" ) ), Err( error ) => Err( error ) }
}

fn executable_token( bytes: &[ u8 ], expected: &str, cached: bool, now: u64 ) -> Result< Option< String >, AgentError > {
	let value: Value = match serde_json::from_slice( bytes ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "Google WIF executable 输出不是有效 JSON" ) ) };
	if value[ "version" ].as_u64() != Some( 1 ) || value[ "success" ] != true || value[ "token_type" ] != expected { return Err( wire::error( "Google WIF executable 协议版本、状态或 token 类型无效" ) ); }
	let field = match expected { "urn:ietf:params:oauth:token-type:jwt" | "urn:ietf:params:oauth:token-type:id_token" => "id_token", "urn:ietf:params:oauth:token-type:saml2" => "saml_response", _ => return Err( wire::error( "Google WIF executable 仅支持 OIDC 或 SAML" ) ) };
	let token = match token_text( &value, field ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	match value.get( "expiration_time" ) { Some( value ) => match value.as_u64() { Some( time ) if time > now => Ok( Some( token ) ), Some( _ ) => Ok( None ), None => Err( wire::error( "Google WIF executable 过期时间无效" ) ) }, None if !cached => Ok( Some( token ) ), None => Err( wire::error( "Google WIF executable 缓存必须包含过期时间" ) ) }
}

fn metadata_url( endpoint: &str ) -> Result< reqwest::Url, AgentError > {
	let url = match reqwest::Url::parse( endpoint ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS WIF metadata 地址无效" ) ) };
	if url.scheme() != "http" || !matches!( url.host_str(), Some( "169.254.169.254" | "[fd00:ec2::254]" ) ) || url.port().is_some() || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() || url.query().is_some() { return Err( wire::error( "AWS WIF metadata 仅允许固定 EC2 链路本地地址" ) ); } Ok( url )
}

async fn metadata_get( client: &reqwest::Client, endpoint: &str, session: Option< &str > ) -> Result< Zeroizing< Vec< u8 > >, AgentError > {
	let url = match metadata_url( endpoint ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let mut request = client.get( url ); if let Some( session ) = session { let mut value = match reqwest::header::HeaderValue::from_str( session ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS IMDSv2 token 无效" ) ) }; value.set_sensitive( true ); request = request.header( "X-aws-ec2-metadata-token", value ); }
	let response = match request.send().await { Ok( value ) if value.status().is_success() => value, _ => return Err( wire::error( "AWS WIF metadata 请求失败" ) ) }; match oauth::bounded_bytes( response ).await { Ok( value ) if value.len() <= LIMIT => Ok( Zeroizing::new( value ) ), _ => Err( wire::error( "AWS WIF metadata 响应无效或过大" ) ) }
}

async fn aws_subject( config: &Value ) -> Result< String, AgentError > {
	if config[ "subject_token_type" ] != AWS_TYPE { return Err( wire::error( "AWS WIF subject_token_type 无效" ) ); }
	let source = &config[ "credential_source" ]; let mut region = env( "AWS_REGION" ).or_else( || env( "AWS_DEFAULT_REGION" ) );
	let credentials = match ( env( "AWS_ACCESS_KEY_ID" ), env( "AWS_SECRET_ACCESS_KEY" ) ) { ( Some( access_key ), Some( secret_key ) ) => Some( aws::AwsCredentials { access_key, secret_key, session_token: env( "AWS_SESSION_TOKEN" ) } ), ( None, None ) => None, _ => return Err( wire::error( "AWS WIF 环境凭据不完整" ) ) };
	let mut session = None;
	let client = match reqwest::Client::builder().no_proxy().redirect( reqwest::redirect::Policy::none() ).timeout( Duration::from_secs( 5 ) ).build() { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS WIF metadata 客户端初始化失败" ) ) };
	if ( region.is_none() || credentials.is_none() ) && let Some( endpoint ) = source[ "imdsv2_session_token_url" ].as_str() {
		let url = match metadata_url( endpoint ) { Ok( value ) if value.path() == "/latest/api/token" => value, _ => return Err( wire::error( "AWS IMDSv2 token 地址无效" ) ) }; let response = match client.put( url ).header( "X-aws-ec2-metadata-token-ttl-seconds", "300" ).send().await { Ok( value ) if value.status().is_success() => value, _ => return Err( wire::error( "AWS IMDSv2 token 获取失败" ) ) }; let bytes = match oauth::bounded_bytes( response ).await { Ok( value ) if value.len() <= LIMIT => Zeroizing::new( value ), _ => return Err( wire::error( "AWS IMDSv2 token 响应无效" ) ) }; session = match String::from_utf8( bytes.to_vec() ) { Ok( value ) if !value.trim().is_empty() => Some( Zeroizing::new( value ) ), _ => return Err( wire::error( "AWS IMDSv2 token 为空或无效" ) ) };
	}
	let session = session.as_ref().map( |value| value.as_str() );
	if region.is_none() { let endpoint = match wire::string( source, "region_url" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let bytes = match metadata_get( &client, endpoint, session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let zone = match std::str::from_utf8( &bytes ) { Ok( value ) => value.trim(), Err( _ ) => return Err( wire::error( "AWS WIF availability zone 无效" ) ) }; region = match zone.strip_suffix( |c: char| c.is_ascii_alphabetic() ) { Some( value ) => Some( value.into() ), None => return Err( wire::error( "AWS WIF availability zone 缺少区域后缀" ) ) }; }
	let region = match region { Some( value ) if valid_region( &value ) => value, _ => return Err( wire::error( "AWS WIF region 无效" ) ) };
	let credentials = match credentials { Some( value ) => value, None => {
		let endpoint = match wire::string( source, "url" ) { Ok( value ) => value.trim_end_matches( '/' ), Err( error ) => return Err( error ) }; let bytes = match metadata_get( &client, endpoint, session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let role = match std::str::from_utf8( &bytes ) { Ok( value ) if !value.trim().is_empty() && value.trim().len() <= 128 && value.trim().bytes().all( |c| c.is_ascii_alphanumeric() || b"+=,.@_-".contains( &c ) ) => value.trim(), _ => return Err( wire::error( "AWS WIF metadata 角色名无效" ) ) }; let bytes = match metadata_get( &client, &format!( "{endpoint}/{role}" ), session ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let value: Value = match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS WIF 角色凭据 JSON 无效" ) ) }; if value[ "Code" ] != "Success" { return Err( wire::error( "AWS WIF 角色凭据不可用" ) ); }
		let access_key = match token_text( &value, "AccessKeyId" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let secret_key = match token_text( &value, "SecretAccessKey" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let token = match token_text( &value, "Token" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; aws::AwsCredentials { access_key, secret_key, session_token: Some( token ) }
	} };
	let timestamp = match time::OffsetDateTime::now_utc().format( time::macros::format_description!( "[year][month][day]T[hour][minute][second]Z" ) ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS WIF 签名日期无效" ) ) }; aws_subject_signed( config, &region, &credentials, &timestamp )
}

fn valid_region( region: &str ) -> bool { !region.is_empty() && region.len() <= 64 && region.bytes().all( |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' ) }

fn aws_subject_signed( config: &Value, region: &str, credentials: &aws::AwsCredentials, timestamp: &str ) -> Result< String, AgentError > {
	if !valid_region( region ) { return Err( wire::error( "AWS WIF region 无效" ) ); }
	let audience = match wire::string( config, "audience" ) { Ok( value ) if !value.is_empty() && value.len() <= 4096 => value, _ => return Err( wire::error( "AWS WIF audience 无效" ) ) };
	let template = match wire::string( &config[ "credential_source" ], "regional_cred_verification_url" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let url = match reqwest::Url::parse( &template.replace( "{region}", region ) ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS WIF STS 地址无效" ) ) };
	let hostname = format!( "sts.{region}.amazonaws.com" ); let china = format!( "sts.{region}.amazonaws.com.cn" ); let query = url.query_pairs().collect::< Vec< _ > >();
	if url.scheme() != "https" || !matches!( url.host_str(), Some( host ) if host == hostname || host == china ) || url.port().is_some() || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() || url.path() != "/" || query.len() != 2 || !query.iter().any( |( k, v )| k == "Action" && v == "GetCallerIdentity" ) || !query.iter().any( |( k, v )| k == "Version" && v == "2011-06-15" ) { return Err( wire::error( "AWS WIF 验证仅允许区域 STS GetCallerIdentity 地址" ) ); }
	let headers = match aws::sign_request( aws::SignatureRequest { method: "POST", url: &url, body: b"", region, service: "sts", timestamp, google_resource: Some( audience ) }, credentials ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let mut ordered = BTreeMap::new(); for ( name, value ) in &headers { let text = match value.to_str() { Ok( value ) => value, Err( _ ) => return Err( wire::error( "AWS WIF 签名 header 无效" ) ) }; ordered.insert( name.as_str(), text ); }
	let headers = ordered.into_iter().map( |( key, value )| json!( { "key": key, "value": value } ) ).collect::< Vec< _ > >(); let data = json!( { "url": url.as_str(), "method": "POST", "headers": headers } ); match serde_json::to_string( &data ) { Ok( value ) => Ok( routing::segment( &value ) ), Err( _ ) => Err( wire::error( "AWS WIF 签名请求编码失败" ) ) }
}

#[ cfg( test ) ]
#[ path = "wif_tests.rs" ]
mod tests;
