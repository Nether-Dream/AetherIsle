//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/model_runtime.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:20:00 Mon

use std::sync::Arc;
use hermes_core::{ AgentError, ModelProvider, SessionStore, ToolExecutor };
use serde::Deserialize;
use crate::{ BridgeProvider, InteractionHub, MoaConfig, MoaProvider, MoaReference, OpenAiProvider, ProviderOptions, RuntimeConfig };

#[ derive( Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct MoaRuntimeConfig { #[ serde( default ) ] pub settings: MoaConfig, pub references: Vec< MoaSlotConfig > }

#[ derive( Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct MoaSlotConfig { pub label: String, pub model: String, pub base_url: String, #[ serde( default ) ] pub provider: ProviderOptions, pub api_key_env: Option< String >, #[ serde( default = "context_chars" ) ] pub context_chars: usize }
fn context_chars() -> usize { 64000 }

pub(crate) fn build_provider( config: &RuntimeConfig, tools: Arc< dyn ToolExecutor >, store: Arc< dyn SessionStore >, interactions: Arc< InteractionHub > ) -> Result< Arc< dyn ModelProvider >, AgentError > {
	let provider: Arc< dyn ModelProvider > = match &config.bridge {
		Some( bridge ) => match BridgeProvider::new( bridge.clone(), config.workspace.clone(), config.home.clone(), tools, store, interactions ) { Ok( provider ) => Arc::new( provider ), Err( error ) => return Err( error ) },
		None => match OpenAiProvider::new( config ) { Ok( provider ) => Arc::new( provider ), Err( error ) => return Err( error ) },
	};
	let Some( moa ) = &config.moa else { return Ok( provider ); };
	let mut references = Vec::new();
	for slot in &moa.references {
		let mut reference = config.clone();
		reference.model = slot.model.clone(); reference.base_url = slot.base_url.clone(); reference.provider = slot.provider.clone(); reference.bridge = None; reference.moa = None;
		reference.api_key = match &slot.api_key_env { Some( name ) => match std::env::var( name ) { Ok( value ) if !value.is_empty() => Some( value ), Ok( _ ) | Err( std::env::VarError::NotPresent ) => return Err( AgentError::InvalidInput( format!( "MoA参考模型 {} 缺少配置的认证环境变量", slot.label ) ) ), Err( _ ) => return Err( AgentError::InvalidInput( "MoA认证环境变量不是Unicode".into() ) ) }, None => None };
		let provider = match OpenAiProvider::new( &reference ) { Ok( provider ) => Arc::new( provider ), Err( error ) => return Err( error ) };
		references.push( MoaReference { label: slot.label.clone(), provider, context_chars: slot.context_chars } );
	}
	match MoaProvider::new( provider, references, moa.settings.clone() ) { Ok( provider ) => Ok( Arc::new( provider ) ), Err( error ) => Err( error ) }
}
