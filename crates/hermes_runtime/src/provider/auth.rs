//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/auth.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:10:00 Mon

use std::{ collections::BTreeMap, path::PathBuf };
use hermes_core::AgentError;
use serde::{ Deserialize, Serialize };
use serde_json::{ Value, json };
use sha2::{ Digest, Sha256 };
use tokio::sync::Mutex;
use super::{ oauth::{ self, OAuthClient, OAuthFlow, TokenSet }, wire };

#[ path = "wif.rs" ]
mod wif;

#[ derive( Debug, Clone, Default, Deserialize, Serialize ) ]
#[ serde( tag = "type", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum AuthConfig {
	#[ default ] Legacy,
	None,
	Stored { id: String },
	ApiKey { env: String, #[ serde( default ) ] header: Option< String > },
	Bearer { env: String },
	#[ serde( rename = "oauth" ) ]
	OAuth { provider: String, token_file: PathBuf },
	#[ serde( rename = "oauth_custom" ) ]
	OAuthCustom { flow: OAuthFlow, token_file: PathBuf },
	Google { #[ serde( default ) ] credentials_file: Option< PathBuf > },
	Azure { #[ serde( default = "azure_scope" ) ] scope: String, #[ serde( default = "azure_authority" ) ] authority: String },
	Aws { #[ serde( default = "aws_region" ) ] region: String, #[ serde( default ) ] profile: Option< String >, #[ serde( default ) ] credentials_file: Option< PathBuf > },
	Copilot { #[ serde( default = "copilot_env" ) ] token_env: String, #[ serde( default ) ] token_file: Option< PathBuf > },
	Pool { envs: Vec< String >, #[ serde( default ) ] header: Option< String >, #[ serde( default = "cooldown" ) ] cooldown_seconds: u64 },
}
fn azure_scope() -> String { "https://ai.azure.com/.default".into() }
fn azure_authority() -> String { "https://login.microsoftonline.com".into() }
fn aws_region() -> String { "us-east-1".into() }
fn copilot_env() -> String { "COPILOT_GITHUB_TOKEN".into() }
fn cooldown() -> u64 { 60 }

impl AuthConfig {
	pub fn validate( &self ) -> Result< (), AgentError > {
		match self {
			Self::Stored { id } => match uuid::Uuid::parse_str( id ) { Ok( _ ) => Ok( () ), Err( _ ) => Err( wire::error( "保存的凭据引用无效" ) ) },
			Self::OAuth { provider, .. } => match OAuthFlow::preset( provider ) { Ok( flow ) => flow.validate(), Err( error ) => Err( error ) },
			Self::OAuthCustom { flow, .. } => flow.validate(),
			Self::Azure { authority, scope } => { if scope.is_empty() { return Err( wire::error( "Azure scope 不能为空" ) ); } match oauth::secure_url( authority ) { Ok( _ ) => Ok( () ), Err( error ) => Err( error ) } },
			Self::Pool { envs, cooldown_seconds, .. } if envs.is_empty() || envs.len() > 32 || *cooldown_seconds > 3600 => Err( wire::error( "凭据池须为 1..32 项，冷却不超过 3600 秒" ) ),
			_ => Ok( () ),
		}
	}
}

pub struct AuthRuntime { token: Mutex< Option< ( String, TokenSet ) > >, pool: Mutex< BTreeMap< String, u64 > >, pub(super) aws: super::aws::CredentialRuntime }
impl Default for AuthRuntime { fn default() -> Self { Self { token: Mutex::new( None ), pool: Mutex::new( BTreeMap::new() ), aws: super::aws::CredentialRuntime::default() } } }

pub struct AuthHeaders { pub headers: reqwest::header::HeaderMap, pub fingerprint: String, pub pool_key: Option< String > }

pub fn env( name: &str ) -> Option< String > { match std::env::var( name ) { Ok( value ) if !value.trim().is_empty() => Some( value ), _ => None } }
fn required_env( name: &str ) -> Result< String, AgentError > { match env( name ) { Some( value ) => Ok( value ), None => Err( wire::error( &format!( "认证环境变量 {name} 缺失" ) ) ) } }
pub fn fingerprint( value: &[ u8 ] ) -> String { format!( "{:x}", Sha256::digest( value ) ) }

fn headers( header: &str, value: &str, bearer: bool ) -> Result< AuthHeaders, AgentError > {
	let name = match reqwest::header::HeaderName::from_bytes( header.as_bytes() ) { Ok( name ) => name, Err( _ ) => return Err( wire::error( "认证 header 名称无效" ) ) };
	if matches!( name.as_str(), "host" | "content-length" | "transfer-encoding" ) { return Err( wire::error( "认证 header 不得覆盖传输字段" ) ); }
	let value_string = if bearer { format!( "Bearer {value}" ) } else { value.to_owned() };
	let mut parsed = match reqwest::header::HeaderValue::from_str( &value_string ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "认证 header 含非法字符" ) ) }; parsed.set_sensitive( true );
	let mut headers = reqwest::header::HeaderMap::new(); headers.insert( name, parsed ); Ok( AuthHeaders { headers, fingerprint: fingerprint( value.as_bytes() ), pool_key: None } )
}

impl AuthRuntime {
	pub async fn resolve( &self, config: &AuthConfig, client: &reqwest::Client, legacy: Option< &str >, default_header: &str ) -> Result< AuthHeaders, AgentError > {
		match config {
			AuthConfig::Stored { .. } => Err( wire::error( "保存的凭据尚未加载；请使用 /config key 配置后重试" ) ),
			AuthConfig::None => Ok( AuthHeaders { headers: reqwest::header::HeaderMap::new(), fingerprint: "anonymous".into(), pool_key: None } ),
			AuthConfig::Aws { .. } => { let credentials = match self.aws.credentials( config ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let identity = fingerprint( format!( "{}|{:?}", credentials.access_key, credentials.session_token ).as_bytes() ); Ok( AuthHeaders { headers: reqwest::header::HeaderMap::new(), fingerprint: identity, pool_key: None } ) },
			AuthConfig::Legacy => match legacy { Some( value ) => headers( default_header, value, default_header == "authorization" ), None => Ok( AuthHeaders { headers: reqwest::header::HeaderMap::new(), fingerprint: "anonymous".into(), pool_key: None } ) },
			AuthConfig::ApiKey { env, header } => { let key = match required_env( env ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let header = match header.as_deref() { Some( value ) => value, None => default_header }; headers( header, &key, header == "authorization" ) },
			AuthConfig::Bearer { env } => match required_env( env ) { Ok( value ) => headers( "authorization", &value, true ), Err( error ) => Err( error ) },
			AuthConfig::Pool { envs, header, .. } => {
				let state = self.pool.lock().await;
				for name in envs {
					if let Some( deadline ) = state.get( name ) && *deadline > oauth::now() { continue; }
					if let Some( key ) = env( name ) { let header = match header.as_deref() { Some( value ) => value, None => default_header }; let mut result = match headers( header, &key, header == "authorization" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; result.pool_key = Some( name.clone() ); return Ok( result ); }
				}
				Err( wire::error( "凭据池没有可用凭据；所有凭据缺失或仍在冷却" ) )
			},
			AuthConfig::OAuth { provider, token_file } => { let flow = match OAuthFlow::preset( provider ) { Ok( flow ) => flow, Err( error ) => return Err( error ) }; self.oauth( flow, token_file ).await },
			AuthConfig::OAuthCustom { flow, token_file } => self.oauth( flow.clone(), token_file ).await,
			AuthConfig::Google { credentials_file } => self.google( client, credentials_file.as_ref() ).await,
			AuthConfig::Azure { scope, authority } => self.azure( client, scope, authority ).await,
			AuthConfig::Copilot { token_env, token_file } => self.copilot( client, token_env, token_file.as_ref() ).await,
		}
	}
	pub async fn cool( &self, config: &AuthConfig, key: &str, retry_after: Option< u64 > ) {
		if let AuthConfig::Pool { cooldown_seconds, .. } = config { let seconds = match retry_after { Some( value ) => value.max( *cooldown_seconds ), None => *cooldown_seconds }; self.pool.lock().await.insert( key.into(), oauth::now().saturating_add( seconds ) ); }
	}
	async fn oauth( &self, flow: OAuthFlow, path: &std::path::Path ) -> Result< AuthHeaders, AgentError > {
		// Serialize refresh and re-read disk inside the lock to retain a rotated refresh token.
		let _guard = self.token.lock().await;
		let previous = match oauth::read_token_file( path ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if previous.issuer != flow.token_url { return Err( wire::error( "OAuth 凭据属于其他认证端点" ) ); }
		let usable = match previous.expires_at { Some( time ) => time > oauth::now().saturating_add( 120 ), None => true };
		if usable { return oauth_headers( &previous ); }
		let oauth = match OAuthClient::new( flow ) { Ok( client ) => client, Err( error ) => return Err( error ) };
		let token = match oauth.refresh( &previous ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Err( error ) = oauth::write_token_file( path, &token ) { return Err( error ); }
		oauth_headers( &token )
	}
	async fn google( &self, client: &reqwest::Client, configured: Option< &PathBuf > ) -> Result< AuthHeaders, AgentError > {
		let path = match configured { Some( value ) => value.clone(), None => match env( "VERTEX_CREDENTIALS_PATH" ).or_else( || env( "GOOGLE_APPLICATION_CREDENTIALS" ) ) { Some( value ) => PathBuf::from( value ), None => match env( "APPDATA" ).or_else( || env( "HOME" ).map( |path| format!( "{path}/.config" ) ) ) { Some( value ) => PathBuf::from( value ).join( "gcloud/application_default_credentials.json" ), None => return Err( wire::error( "未找到 Google ADC 或服务账号凭据文件" ) ) } } };
		if !path.exists() && configured.is_none() && env( "VERTEX_CREDENTIALS_PATH" ).is_none() && env( "GOOGLE_APPLICATION_CREDENTIALS" ).is_none() { return self.google_metadata().await; }
		let bytes = match oauth::read_bounded_file( &path, 1024 * 1024 ) { Ok( bytes ) => bytes, Err( _ ) => return Err( wire::error( "Google 凭据文件不可读或过大" ) ) };
		let value: Value = match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "Google 凭据 JSON 无效" ) ) };
		let mut material = bytes;
		if value[ "type" ] == "external_account" && let Some( path ) = value[ "credential_source" ][ "file" ].as_str() { let subject = match oauth::read_bounded_file( std::path::Path::new( path ), 65536 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; material.extend_from_slice( &subject ); }
		let key = fingerprint( &material ); let mut cache = self.token.lock().await;
		if let Some( ( existing, token ) ) = cache.as_ref() && existing == &key && matches!( token.expires_at, Some( expires ) if expires > oauth::now().saturating_add( 120 ) ) { return headers( "authorization", &token.access_token, true ); }
		let token_url = match value.get( "token_uri" ).or_else( || value.get( "token_url" ) ).and_then( Value::as_str ) { Some( value ) => value, None if value[ "type" ] == "external_account" => "https://sts.googleapis.com/v1/token", None => "https://oauth2.googleapis.com/token" };
		if let Err( error ) = oauth::secure_url( token_url ) { return Err( error ); }
		let request = match value.get( "type" ).and_then( Value::as_str ) {
			Some( "service_account" ) => {
				let email = match wire::string( &value, "client_email" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let pem = match wire::string( &value, "private_key" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let encoding = match jsonwebtoken::EncodingKey::from_rsa_pem( pem.as_bytes() ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "Google 服务账号 RSA 私钥无效" ) ) };
				let claims = json!( { "iss": email, "scope": "https://www.googleapis.com/auth/cloud-platform", "aud": token_url, "iat": oauth::now(), "exp": oauth::now().saturating_add( 3600 ) } );
				let mut header = jsonwebtoken::Header::new( jsonwebtoken::Algorithm::RS256 ); header.kid = value.get( "private_key_id" ).and_then( Value::as_str ).map( str::to_owned );
				let signed = match jsonwebtoken::encode( &header, &claims, &encoding ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "Google 服务账号 JWT 签名失败" ) ) };
				client.post( token_url ).form( &[ ( "grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer" ), ( "assertion", &signed ) ] )
			},
			Some( "authorized_user" ) => {
				let mut form = BTreeMap::new(); form.insert( "grant_type", "refresh_token" ); for field in [ "client_id", "client_secret", "refresh_token" ] { let text = match wire::string( &value, field ) { Ok( value ) => value, Err( error ) => return Err( error ) }; form.insert( field, text ); } client.post( token_url ).form( &form )
			},
			Some( "external_account" ) => {
				let subject = match wif::subject( client, &value ).await { Ok( value ) => zeroize::Zeroizing::new( value ), Err( error ) => return Err( error ) };
				let audience = match wire::string( &value, "audience" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let subject_type = match wire::string( &value, "subject_token_type" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				client.post( token_url ).form( &[ ( "grant_type", "urn:ietf:params:oauth:grant-type:token-exchange" ), ( "audience", audience ), ( "requested_token_type", "urn:ietf:params:oauth:token-type:access_token" ), ( "subject_token_type", subject_type ), ( "subject_token", subject.as_str() ), ( "scope", "https://www.googleapis.com/auth/cloud-platform" ) ] )
			},
			_ => return Err( wire::error( "Google ADC 类型不支持；支持 service_account、authorized_user、external_account" ) ),
		};
		let mut token = match exchange( request, token_url ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Some( endpoint ) = value.get( "service_account_impersonation_url" ).and_then( Value::as_str ) {
			if let Err( error ) = oauth::secure_url( endpoint ) { return Err( error ); }
			let response = match client.post( endpoint ).bearer_auth( &token.access_token ).json( &json!( { "scope": [ "https://www.googleapis.com/auth/cloud-platform" ], "lifetime": "3600s" } ) ).send().await { Ok( response ) if response.status().is_success() => response, _ => return Err( wire::error( "Google service account impersonation 失败" ) ) };
			let value = match oauth::bounded_json( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; token.access_token = match wire::string( &value, "accessToken" ) { Ok( value ) => value.into(), Err( error ) => return Err( error ) };
			token.expires_at = value.get( "expireTime" ).and_then( Value::as_str ).and_then( |text| match time::OffsetDateTime::parse( text, &time::format_description::well_known::Rfc3339 ) { Ok( value ) => u64::try_from( value.unix_timestamp() ).ok(), Err( _ ) => None } );
		}
		let result = headers( "authorization", &token.access_token, true ); *cache = Some( ( key, token ) ); result
	}
	async fn google_metadata( &self ) -> Result< AuthHeaders, AgentError > {
		let endpoint = "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token";
		let mut cache = self.token.lock().await; if let Some( ( existing, token ) ) = cache.as_ref() && existing == endpoint && matches!( token.expires_at, Some( expires ) if expires > oauth::now().saturating_add( 120 ) ) { return headers( "authorization", &token.access_token, true ); }
		let client = match reqwest::Client::builder().no_proxy().redirect( reqwest::redirect::Policy::none() ).timeout( std::time::Duration::from_secs( 5 ) ).build() { Ok( value ) => value, Err( _ ) => return Err( wire::error( "无法创建 Google metadata 客户端" ) ) };
		let token = match exchange( client.get( endpoint ).header( "Metadata-Flavor", "Google" ), endpoint ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let result = headers( "authorization", &token.access_token, true ); *cache = Some( ( endpoint.into(), token ) ); result
	}
	async fn azure( &self, client: &reqwest::Client, scope: &str, authority: &str ) -> Result< AuthHeaders, AgentError > {
		if env( "AZURE_TENANT_ID" ).is_none() || env( "AZURE_CLIENT_ID" ).is_none() { return self.azure_managed( scope ).await; }
		let tenant = match required_env( "AZURE_TENANT_ID" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let id = match required_env( "AZURE_CLIENT_ID" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let endpoint = format!( "{}/{}/oauth2/v2.0/token", authority.trim_end_matches( '/' ), super::routing::segment( &tenant ) );
		let mut fields = BTreeMap::from( [ ( "client_id", id ), ( "scope", scope.into() ), ( "grant_type", "client_credentials".into() ) ] );
		if let Some( secret ) = env( "AZURE_CLIENT_SECRET" ) { fields.insert( "client_secret", secret ); } else if let Some( path ) = env( "AZURE_FEDERATED_TOKEN_FILE" ) {
			let assertion = match std::fs::read_to_string( path ) { Ok( value ) if value.len() <= 65536 => value, _ => return Err( wire::error( "Azure workload assertion 文件不可读或过大" ) ) };
			fields.insert( "client_assertion_type", "urn:ietf:params:oauth:client-assertion-type:jwt-bearer".into() ); fields.insert( "client_assertion", assertion.trim().into() );
		} else { return Err( wire::error( "Azure 认证需要 AZURE_CLIENT_SECRET 或 AZURE_FEDERATED_TOKEN_FILE" ) ); }
		let key = fingerprint( format!( "{endpoint}{fields:?}" ).as_bytes() ); let mut cache = self.token.lock().await;
		if let Some( ( existing, token ) ) = cache.as_ref() && existing == &key && matches!( token.expires_at, Some( expires ) if expires > oauth::now().saturating_add( 120 ) ) { return headers( "authorization", &token.access_token, true ); }
		let token = match exchange( client.post( &endpoint ).form( &fields ), &endpoint ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let result = headers( "authorization", &token.access_token, true ); *cache = Some( ( key, token ) ); result
	}
	async fn azure_managed( &self, scope: &str ) -> Result< AuthHeaders, AgentError > {
		let resource = scope.trim_end_matches( "/.default" ); let endpoint = match env( "IDENTITY_ENDPOINT" ) { Some( value ) => value, None => "http://169.254.169.254/metadata/identity/oauth2/token".into() };
		let mut url = match reqwest::Url::parse( &endpoint ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "Azure managed identity 地址无效" ) ) };
		let version = if env( "IDENTITY_ENDPOINT" ).is_some() { "2019-08-01" } else { "2018-02-01" }; url.query_pairs_mut().extend_pairs( [ ( "api-version", version ), ( "resource", resource ) ] ); if let Some( id ) = env( "AZURE_CLIENT_ID" ) { url.query_pairs_mut().append_pair( "client_id", &id ); }
		let key = fingerprint( url.as_str().as_bytes() ); let mut cache = self.token.lock().await;
		if let Some( ( existing, token ) ) = cache.as_ref() && existing == &key && matches!( token.expires_at, Some( expires ) if expires > oauth::now().saturating_add( 120 ) ) { return headers( "authorization", &token.access_token, true ); }
		let client = match reqwest::Client::builder().no_proxy().redirect( reqwest::redirect::Policy::none() ).timeout( std::time::Duration::from_secs( 5 ) ).build() { Ok( value ) => value, Err( _ ) => return Err( wire::error( "无法创建 metadata 客户端" ) ) }; let mut request = client.get( url ).header( "Metadata", "true" ); if let Some( header ) = env( "IDENTITY_HEADER" ) { request = request.header( "X-IDENTITY-HEADER", header ); }
		let token = match exchange( request, &endpoint ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let result = headers( "authorization", &token.access_token, true ); *cache = Some( ( key, token ) ); result
	}
	async fn copilot( &self, client: &reqwest::Client, token_env: &str, file: Option< &PathBuf > ) -> Result< AuthHeaders, AgentError > {
		let raw = match file { Some( path ) => match oauth::read_token_file( path ) { Ok( token ) if token.issuer == "https://github.com/login/oauth/access_token" => token.access_token, _ => return Err( wire::error( "Copilot 登录记录无效或不属于 GitHub" ) ) }, None => match required_env( token_env ) { Ok( value ) => value, Err( error ) => return Err( error ) } };
		if ![ "gho_", "ghu_", "github_pat_" ].iter().any( |prefix| raw.starts_with( prefix ) ) { return Err( wire::error( "Copilot 需要 OAuth 或 fine-grained GitHub token，不支持 classic PAT" ) ); }
		let key = fingerprint( raw.as_bytes() ); let mut cache = self.token.lock().await;
		if let Some( ( existing, token ) ) = cache.as_ref() && existing == &key && matches!( token.expires_at, Some( expires ) if expires > oauth::now().saturating_add( 120 ) ) { return headers( "authorization", &token.access_token, true ); }
		let endpoint = "https://api.github.com/copilot_internal/v2/token";
		let response = match client.get( endpoint ).bearer_auth( &raw ).header( "Editor-Version", "vscode/1.104.1" ).header( "User-Agent", "GitHubCopilotChat/0.26.7" ).send().await { Ok( response ) if response.status().is_success() => response, _ => return Err( wire::error( "Copilot token exchange 失败；没有把原始 GitHub token 发送到模型端点" ) ) };
		let value = match oauth::bounded_json( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let access = match wire::string( &value, "token" ) { Ok( value ) => value.into(), Err( error ) => return Err( error ) };
		let token = TokenSet { access_token: access, refresh_token: None, expires_at: value.get( "expires_at" ).and_then( Value::as_u64 ), account_id: None, issuer: endpoint.into() };
		let result = headers( "authorization", &token.access_token, true ); *cache = Some( ( key, token ) ); result
	}
}

fn oauth_headers( token: &TokenSet ) -> Result< AuthHeaders, AgentError > {
	let mut value = match headers( "authorization", &token.access_token, true ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if let Some( account ) = &token.account_id && token.issuer == "https://auth.openai.com/oauth/token" { let header = match reqwest::header::HeaderValue::from_str( account ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "OAuth account routing ID 无效" ) ) }; value.headers.insert( "chatgpt-account-id", header ); }
	Ok( value )
}

async fn exchange( request: reqwest::RequestBuilder, issuer: &str ) -> Result< TokenSet, AgentError > {
	let response = match request.send().await { Ok( response ) if response.status().is_success() => response, _ => return Err( wire::error( "云身份认证失败；未显示凭据或错误正文" ) ) };
	let value = match oauth::bounded_json( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let token = match wire::string( &value, "access_token" ) { Ok( value ) if !value.is_empty() => value.into(), _ => return Err( wire::error( "云身份认证没有返回 access_token" ) ) };
	let count = |field: &str| match value.get( field ) { Some( Value::String( value ) ) => value.parse::< u64 >().ok(), Some( value ) => value.as_u64(), None => None };
	Ok( TokenSet { access_token: token, refresh_token: None, expires_at: count( "expires_in" ).map( |seconds| oauth::now().saturating_add( seconds ) ).or_else( || count( "expires_on" ) ), account_id: None, issuer: issuer.into() } )
}
