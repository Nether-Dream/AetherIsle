//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/lib.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:56:00 Sun

#![ forbid( unsafe_code ) ]

mod config;
mod mcp;
mod session_tools;
pub use session_tools::SessionTools;
mod hermes_native_plugins;
mod config_import;
mod context;
mod context_sources;
mod context_skills;
mod feedback;
mod local_models;
mod lifecycle;
mod interaction;
mod operator;
mod tool_selection;
mod account_service;
mod settings;
mod credentials;
mod vault;
mod vault_storage;
mod vault_external;
mod model_runtime;
pub mod extensions;
mod minimal;
pub use minimal::{ build_with_session_tools, TEXT_PROMPT, personal_model };
pub use minimal::{ offline_config, personal_providers, personal_connection, preset_config, text_model, list_local_models, minimal_config, discover_local_model, build_minimal_engine, build_personal_engine };
mod model_settings;
mod provider_bridge;
mod provider_moa;
mod memory;
mod provider;
mod summarizer;
pub mod scripts;
mod tools;

use std::sync::Arc;
use hermes_core::{ AgentError, Engine, EngineOptions, SessionStore, ToolExecutor };
use hermes_store::SqliteStore;

pub use config::{ RuntimeConfig, LaunchOptions, CompressionReview };
pub use mcp::{ check_mcp_root, import_mcp_document, McpServerConfig, McpTransport, PluginManifest, InstalledPlugin, McpTools, install_plugin, install_plugin_source, import_mcp_config, list_plugins, list_mcp_servers, remove_plugin, set_mcp_server_enabled, set_plugin_enabled };
pub use tool_selection::toolsets;
pub use config_import::{ ConfigImportReport, import_legacy_config };
pub use memory::AetherIsleMemory;
// 旧调用方可以逐步迁移，这两个名称仍指向相同的类型。
pub use memory::AetherIsleMemory as AiwsMemory;
pub use feedback::AetherIsleFeedback as AiwsFeedback;
pub use feedback::AetherIsleFeedback;
pub use local_models::{ LocalModels, LocalModelsConfig, LeaseOptions };
pub use provider::{ OpenAiProvider, ProviderOptions, ProviderProtocol, CacheTtl, EffortFormat };
pub use provider::{ AuthConfig, OAuthClient, OAuthFlow, TokenSet, DeviceAuthorization, DevicePoll, PkceAuthorization, read_token_file, write_token_file, RoutingConfig, ProviderPreset, provider_preset, PROVIDERS, PricingRates, CatalogConfig, ModelCapabilities, ModelRecord };
pub use summarizer::ModelContextCompressor;
pub use tools::{ BuiltinTools, ToolsConfig, ExecutionConfig, ExecutionEnvironment, ManagedModalConfig, NativeModalConfig, CloudBackend, BrowserConfig, ComputerConfig, MediaConfig, MediaServiceConfig, MediaProtocol };
pub use tools::extended::WebToolsConfig;
pub use tools::extended::documents::document_text;
pub use context_skills::{ SkillLibrary, SkillsConfig };
pub use context_sources::{ ContextSource, ContextSourceStatus, context_sources };
pub use interaction::{ InteractionHub, InteractionRequest };
pub use account_service::AccountService;
pub use settings::SettingsService;
pub use vault::VaultService;
pub use vault_external::{ VaultConfig, ExternalVaultConfig };
pub use model_runtime::{ MoaRuntimeConfig, MoaSlotConfig };
pub use model_settings::ModelSettings;
#[ cfg( feature = "native-speech" ) ]
mod native_speech;
#[ cfg( feature = "native-speech" ) ]
mod native_speech_worker;
#[ cfg( feature = "native-speech" ) ]
mod reference_audio;
mod speech_config;
pub use speech_config::{ LocalSpeechConfig, LocalSpeechModel };
// 由实际编译的 Runtime 提供能力标志，避免多包构建时前端误报。
pub const NATIVE_SPEECH: bool = cfg!( feature = "native-speech" );
#[ cfg( feature = "native-speech" ) ]
pub use native_speech_worker::run_native_speech_worker;
#[ cfg( feature = "native-speech" ) ]
mod speech_models;
#[ cfg( feature = "native-speech" ) ]
pub use speech_models::convert_neucodec;
mod profiles;
mod backup;
pub use backup::{ create_profile_backup, inspect_profile_backup, restore_profile_backup };
pub use profiles::{ PortableProfile, ProfileService, ProfileSelection };
pub use tools::FileCheckpoints;
pub use provider_bridge::{ BridgeConfig, BridgeKind, BridgeSandbox, BridgeProvider, BridgeApproval, DenyBridgeApproval };
pub use provider_moa::{ MoaConfig, MoaPrivacy, MoaDegradedPolicy, MoaReference, MoaProvider, MoaReport };

pub struct RuntimeServices { pub interactions: Arc< InteractionHub >, pub tools: Arc< BuiltinTools >, pub models: Arc< ModelSettings > }

pub async fn build_engine( config: &RuntimeConfig ) -> Result< ( Arc< Engine >, Arc< SqliteStore > ), AgentError > {
	match build_engine_with_services( config ).await { Ok( ( engine, store, _services ) ) => Ok( ( engine, store ) ), Err( error ) => Err( error ) }
}

async fn open_session_store( config: &RuntimeConfig ) -> Result< Arc< SqliteStore >, AgentError > {
	let store = match SqliteStore::open( config.home.join( "rust-state-v1.db" ) ) {
		Ok( store ) => Arc::new( store ),
		Err( error ) => return Err( error ),
	};
	if let Err( error ) = store.recover_interrupted().await { return Err( error ); }
	Ok( store )
}

pub async fn build_engine_with_services( config: &RuntimeConfig ) -> Result< ( Arc< Engine >, Arc< SqliteStore >, Arc< RuntimeServices > ), AgentError > {
	let store = match open_session_store( config ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	let memory = match AetherIsleMemory::new( config.home.clone() ) { Ok( memory ) => Arc::new( memory.with_store( store.clone() ) ), Err( error ) => return Err( error ) };
	let lifecycle = Arc::new( lifecycle::RuntimeLifecycle { memory: memory.clone(), store: store.clone() } );
	let models = match LocalModels::new( store.clone(), config.local_models.clone(), config.workspace.clone() ).await { Ok( models ) => Arc::new( models ), Err( error ) => return Err( error ) };
	let feedback = Arc::new( AetherIsleFeedback::new( config.home.clone(), store.clone() ) );
	let extended = match tools::extended::ExtendedTools::new( config.workspace.clone(), config.web_tools.clone() ) { Ok( tools ) => tools, Err( error ) => return Err( error ) };
	let mcp = match McpTools::load( &config.home ).await { Ok( mcp ) => Arc::new( mcp ), Err( error ) => return Err( error ) };
	let native_plugins = Arc::new( hermes_native_plugins::HermesNativePlugins::load( &config.home ).await );
	let tools = BuiltinTools::new( config.workspace.clone(), store.clone(), config.allow_shell ).with_memory( memory.clone() ).with_feedback( feedback.clone() ).with_local_models( models ).with_extended( extended ).with_mcp( mcp ).with_hermes_plugins( native_plugins );
	let tools = match tools.with_config( config.tools.clone() ) { Ok( tools ) => tools, Err( error ) => return Err( error ) };
	let checkpoints = match FileCheckpoints::open( &config.home, &config.workspace ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let tools = tools.with_checkpoints( checkpoints );
	let mut specifications = tools.specifications(); specifications.extend( operator::OperatorTools::extra_specifications() ); if config.tools.browser.is_some() { specifications.extend( VaultService::specifications() ); }
	if let Some( groups ) = &config.launch.toolsets { specifications = match tool_selection::filter_specs( specifications, groups ) { Ok( value ) => value, Err( error ) => return Err( error ) }; }
	let skills = Arc::new( SkillLibrary::new( config.home.clone(), config.workspace.clone(), config.skills.clone(), specifications.iter().map( |tool| tool.name.clone() ).collect() ) );
	let tools = Arc::new( tools.with_skills( skills.clone() ) );
	let interactions = Arc::new( InteractionHub::default() );
	let builtin = tools.clone();
	let vault = if config.tools.browser.is_some() { Some( Arc::new( VaultService::new( config.home.clone(), interactions.clone(), tools.clone(), true ).with_external( config.tools.vault.clone() ) ) ) } else { None };
	let tools = Arc::new( operator::OperatorTools { base: tools, hub: interactions.clone(), store: store.clone(), vault } );
	let tools: Arc< dyn ToolExecutor > = match &config.launch.toolsets { Some( groups ) => match tool_selection::SelectedTools::new( tools, groups ) { Ok( value ) => Arc::new( value ), Err( error ) => return Err( error ) }, None => tools };
	let provider = match model_runtime::build_provider( config, tools.clone(), store.clone(), interactions.clone() ) { Ok( provider ) => provider, Err( error ) => return Err( error ) };
	let models = Arc::new( ModelSettings { store: store.clone(), tools: tools.clone(), interactions: interactions.clone(), memory: memory.clone(), feedback: feedback.clone(), skills: skills.clone(), lifecycle: lifecycle.clone(), update: tokio::sync::Mutex::new( config.clone() ) } );
	let services = Arc::new( RuntimeServices { interactions, tools: builtin, models } );
	let context = match context::AetherIsleContext::new( store.clone(), config, &tools.specifications() ) {
		Ok( context ) => Arc::new( context.with_memory( memory ).with_feedback( feedback ).with_skills( skills ) ),
		Err( error ) => return Err( error ),
	};
	let options = EngineOptions { system_prompt: config.system_prompt.clone(), max_tool_rounds: config.max_tool_rounds };
	let mut engine = Engine::new( provider.clone(), tools, store.clone(), options ).with_context_provider( context ).with_lifecycle( lifecycle.clone() ).with_runtime_info( model_settings::info( config ) );
	if let Some( options ) = &config.compression {
		engine = match engine.with_compression( match ModelContextCompressor::configured( config, provider, store.clone(), lifecycle ) { Ok( value ) => value, Err( error ) => return Err( error ) }, store.clone(), options.clone() ) { Ok( engine ) => engine, Err( error ) => return Err( error ) };
	}
	Ok( ( Arc::new( engine ), store, services ) )
}
