//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/catalog.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:36:00 Mon

use std::{ collections::BTreeSet, path::PathBuf };
use hermes_core::AgentError;
use serde::{ Deserialize, Serialize };
use serde_json::Value;
use super::{ OpenAiProvider, ProviderProtocol, auth, aws, oauth, routing, wire };

#[ derive( Debug, Clone, Default, Deserialize, Serialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct ModelCapabilities {
	pub context_tokens: Option< u64 >,
	pub max_output_tokens: Option< u64 >,
	pub tools: Option< bool >,
	pub image: Option< bool >,
	pub audio: Option< bool >,
	pub video: Option< bool >,
	pub document: Option< bool >,
	pub reasoning: Option< bool >,
	pub source: Option< String >,
}

#[ derive( Debug, Clone, Deserialize, Serialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct CatalogConfig { pub ttl_seconds: u64, pub path: Option< String >, pub cache: bool }
impl Default for CatalogConfig { fn default() -> Self { Self { ttl_seconds: 3600, path: None, cache: true } } }

#[ derive( Debug, Clone, Deserialize, Serialize ) ]
pub struct ModelRecord { pub id: String, pub display_name: Option< String >, pub capabilities: ModelCapabilities, pub pricing: Option< Value >, pub source: String }
#[ derive( Serialize, Deserialize ) ]
struct Cache { at: u64, records: Vec< ModelRecord > }

impl OpenAiProvider {
	pub async fn list_models( &self, refresh: bool ) -> Result< Vec< ModelRecord >, AgentError > {
		if let Some( problem ) = &self.auth_problem { return Err( AgentError::Provider( problem.clone() ) ); }
		let default_header = self.auth_header(); let auth = match self.auth.resolve( &self.options.auth, &self.client, self.api_key.as_deref(), default_header ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut endpoint = self.catalog_endpoint();
		if let Some( path ) = &self.options.catalog.path { let base = match reqwest::Url::parse( &self.base_url ) { Ok( url ) => url, Err( _ ) => return Err( wire::error( "模型目录基地址无效" ) ) }; endpoint = match base.join( path ) { Ok( url ) if routing::same_origin( url.as_str(), &self.base_url ) => url.into(), _ => return Err( wire::error( "模型目录 path 不能切换主机或协议" ) ) }; }
		let cache_path = self.catalog_cache_path( &endpoint, &auth.fingerprint );
		if self.options.catalog.cache && !refresh && let Ok( bytes ) = oauth::read_bounded_file( &cache_path, 4 * 1024 * 1024 ) && bytes.len() <= 4 * 1024 * 1024 && let Ok( cache ) = serde_json::from_slice::< Cache >( &bytes ) && oauth::now().saturating_sub( cache.at ) <= self.options.catalog.ttl_seconds.min( 86400 ) { return Ok( cache.records ); }
		let mut records = Vec::new(); let mut seen = BTreeSet::new(); let original = endpoint.clone();
		for _ in 0..32 {
			let mut request = self.client.get( &endpoint ).headers( auth.headers.clone() ).timeout( std::time::Duration::from_secs( 30 ) );
			if self.options.protocol == ProviderProtocol::Anthropic { request = request.header( "anthropic-version", "2023-06-01" ); }
			if matches!( self.options.auth, super::AuthConfig::Aws { .. } ) { let credentials = match self.auth.aws.credentials( &self.options.auth ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let headers = match aws::signed_headers( &self.options.auth, "GET", &endpoint, &[], &credentials ) { Ok( value ) => value, Err( error ) => return Err( error ) }; request = request.headers( headers ); }
			let response = match request.send().await { Ok( response ) if response.status().is_success() => response, Ok( response ) => return Err( wire::error( &format!( "模型目录请求失败 HTTP {}", response.status() ) ) ), Err( _ ) => return Err( wire::error( "模型目录连接失败" ) ) };
			let value = match oauth::bounded_json( response ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let items = match value.get( "data" ).or_else( || value.get( "models" ) ).or_else( || value.get( "modelSummaries" ) ).and_then( Value::as_array ) { Some( value ) => value, None => return Err( wire::error( "模型目录缺少 data/models/modelSummaries 数组" ) ) };
			for item in items {
				let record = match parse_record( item, &original ) { Some( record ) => record, None => continue };
				if seen.insert( record.id.clone() ) { records.push( record ); }
				if records.len() > 10000 { return Err( AgentError::LimitExceeded( "模型目录超过 10000 项".into() ) ); }
			}
			let next = value.get( "nextPageToken" ).and_then( Value::as_str ).map( |value| ( "pageToken", value ) ).or_else( || if value.get( "has_more" ) == Some( &Value::Bool( true ) ) { value.get( "last_id" ).and_then( Value::as_str ).map( |value| ( "after_id", value ) ) } else { None } );
			match next { Some( ( name, value ) ) if !value.is_empty() => { let mut url = match reqwest::Url::parse( &original ) { Ok( value ) => value, Err( _ ) => return Err( wire::error( "目录分页地址无效" ) ) }; url.query_pairs_mut().append_pair( name, value ); endpoint = url.into(); }, _ => {
				if self.options.catalog.cache { write_cache( &self.cache_dir, &cache_path, &records ); }
				return Ok( records );
			} }
		}
		Err( AgentError::LimitExceeded( "模型目录分页超过 32 页".into() ) )
	}
	fn catalog_endpoint( &self ) -> String {
		if self.options.protocol == ProviderProtocol::BedrockConverse { return format!( "{}/foundation-models", self.base_url.replace( "bedrock-runtime.", "bedrock." ).trim_end_matches( '/' ) ); }
		format!( "{}/models", self.base_url.trim_end_matches( '/' ).trim_end_matches( "/chat/completions" ).trim_end_matches( "/responses" ).trim_end_matches( "/messages" ) )
	}
	fn catalog_cache_path( &self, endpoint: &str, identity: &str ) -> PathBuf { let cache_id = auth::fingerprint( format!( "{endpoint}|{identity}|{:?}", self.options.auth ).as_bytes() ); self.cache_dir.join( format!( "models-{cache_id}.json" ) ) }
	pub(super) fn cached_rates( &self, identity: &str ) -> Option< super::PricingRates > {
		if !self.options.catalog.cache || self.options.routing.service_tier.is_some() { return None; }
		let mut endpoint = self.catalog_endpoint(); if let Some( path ) = &self.options.catalog.path { endpoint = match reqwest::Url::parse( &self.base_url ).and_then( |url| url.join( path ) ) { Ok( value ) => value.into(), Err( _ ) => return None }; }
		let path = self.catalog_cache_path( &endpoint, identity ); let bytes = match oauth::read_bounded_file( &path, 4 * 1024 * 1024 ) { Ok( value ) if value.len() <= 4 * 1024 * 1024 => value, _ => return None }; let cache: Cache = match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( _ ) => return None };
		if oauth::now().saturating_sub( cache.at ) > self.options.catalog.ttl_seconds.min( 86400 ) { return None; }
		let record = cache.records.into_iter().find( |record| record.id == self.model ); match record { Some( record ) => record.pricing.as_ref().and_then( |pricing| super::pricing::catalog_rates( pricing, &record.source ) ), None => None }
	}
}

fn parse_record( value: &Value, source: &str ) -> Option< ModelRecord > {
	let id = value.get( "id" ).or_else( || value.get( "name" ) ).or_else( || value.get( "modelId" ) ).and_then( Value::as_str );
	let id = match id { Some( value ) if !value.is_empty() && value.len() <= 512 => value.trim_start_matches( "models/" ).to_owned(), _ => return None };
	if let Some( methods ) = value.get( "supportedGenerationMethods" ).and_then( Value::as_array ) && !methods.iter().any( |method| method == "generateContent" ) { return None; }
	let modalities = value.get( "architecture" ).and_then( |value| value.get( "input_modalities" ) ).or_else( || value.get( "inputModalities" ) ).and_then( Value::as_array );
	let modality = |name: &str| modalities.map( |values| values.iter().any( |value| matches!( value.as_str(), Some( text ) if text.eq_ignore_ascii_case( name ) ) ) );
	let capabilities = ModelCapabilities {
		context_tokens: value.get( "context_length" ).or_else( || value.get( "inputTokenLimit" ) ).or_else( || value.get( "context_window" ) ).and_then( Value::as_u64 ),
		max_output_tokens: value.get( "outputTokenLimit" ).or_else( || value.get( "max_output_tokens" ) ).or_else( || value.get( "top_provider" ).and_then( |value| value.get( "max_completion_tokens" ) ) ).and_then( Value::as_u64 ),
		tools: value.get( "supported_parameters" ).and_then( Value::as_array ).map( |values| values.iter().any( |value| value == "tools" ) ),
		image: modality( "image" ), audio: modality( "audio" ), video: modality( "video" ), document: modality( "file" ),
		reasoning: value.get( "reasoning" ).and_then( Value::as_bool ), source: Some( source.into() ),
	};
	Some( ModelRecord { id, display_name: value.get( "displayName" ).or_else( || value.get( "display_name" ) ).or_else( || value.get( "modelName" ) ).and_then( Value::as_str ).map( str::to_owned ), capabilities, pricing: value.get( "pricing" ).cloned(), source: source.into() } )
}
fn write_cache( directory: &PathBuf, path: &std::path::Path, records: &[ ModelRecord ] ) {
	if std::fs::create_dir_all( directory ).is_err() { return; } let bytes = match serde_json::to_vec( &Cache { at: oauth::now(), records: records.to_vec() } ) { Ok( value ) => value, Err( _ ) => return };
	let temporary = directory.join( format!( "catalog-{}.tmp", uuid::Uuid::new_v4() ) ); if std::fs::write( &temporary, bytes ).is_ok() && std::fs::rename( &temporary, path ).is_err() { let _ = std::fs::remove_file( temporary ); }
}
