//! ::  Project Path  ->  AetherIsle :: crates/app/src/plugins.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-13

use clap::Subcommand;
use aetherisle_core::AgentError;
use serde_json::json;

#[derive(Subcommand)]
pub enum PluginAction {
	List,
	Install { source: String },
	Enable { name: String },
	Disable { name: String },
	Remove { name: String },
}

#[derive(Subcommand)]
pub enum McpAction { List, Add { source: std::path::PathBuf }, Enable { name: String }, Disable { name: String } }

// ND-Astralan：个人模式复用安装与启停流程，入口限定为本地静态提示包。
pub fn run_personal( home: &std::path::Path, profile: &std::path::Path, action: &PluginAction ) -> Result< serde_json::Value, AgentError > {
	use aetherisle_runtime::extensions::{ check_installed, check_package, check_root };
	if let Err( error ) = check_root( home ) { return Err( error ); }
	match action {
		PluginAction::Install { source } => {
			let path = std::path::Path::new( source );
			if let Err( error ) = check_package( path, false ) { return Err( error ); }
			let raw = match std::fs::read( path.join( "plugin.json" ) ) { Ok( raw ) => raw, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
			return match aetherisle_runtime::extensions::install_document( home, &raw ) {
				Ok( plugin ) => Ok( json!( { "installed": plugin, "enabled": false } ) ),
				Err( error ) => Err( error ),
			};
		},
		PluginAction::List => return match aetherisle_runtime::extensions::list_for( home, profile ) {
			Ok( items ) => Ok( json!( { "plugins": items } ) ), Err( error ) => Err( error ),
		},
		PluginAction::Enable { name } | PluginAction::Disable { name } => {
			let enabled = matches!( action, PluginAction::Enable { .. } );
			return match aetherisle_runtime::extensions::set_enabled_for( home, profile, name, enabled ) {
				Ok( () ) => Ok( json!( { "name": name, "enabled": enabled } ) ), Err( error ) => Err( error ),
			};
		},
		PluginAction::Remove { name } => {
			if let Err( error ) = check_installed( home, name ) { return Err( error ); }
		},
	}
	run( home, action )
}

fn server_summary(server: &aetherisle_runtime::McpServerConfig) -> serde_json::Value {
	let url = match server.url.as_deref() {
		Some(url) => {
			let safe_url = match url.find('?') { Some(index) => format!("{}?…", &url[..index]), None => url.to_owned() };
			Some(safe_url)
		},
		None => None,
	};
	json!({
		"name": server.name,
		"enabled": server.enabled,
		"transport": server.transport,
		"command": server.command,
		"url": url,
		"source_plugin": server.source_plugin,
		"env_keys": server.env.keys().collect::<Vec<_>>(),
		"header_names": server.headers.keys().collect::<Vec<_>>(),
		"tools_include": server.tools_include,
		"tools_exclude": server.tools_exclude,
	})
}

pub fn run_mcp(home: &std::path::Path, action: &McpAction) -> Result<serde_json::Value, AgentError> {
	if let Err( error ) = aetherisle_runtime::check_mcp_root( home ) { return Err( error ); }
	match action {
		McpAction::List => match aetherisle_runtime::list_mcp_servers(home) {
			Ok(servers) => {
				let summaries: Vec<serde_json::Value> = servers.iter().map(server_summary).collect();
				Ok(json!({"servers": summaries}))
			},
			Err(error) => Err(error),
		},
		McpAction::Add { source } => match aetherisle_runtime::import_mcp_config(home, source) { Ok(servers) => Ok(json!({"imported": servers.iter().map(server_summary).collect::<Vec<_>>(), "enabled": false})), Err(error) => Err(error) },
		McpAction::Enable { name } => match aetherisle_runtime::set_mcp_server_enabled(home, name, true) { Ok(()) => Ok(json!({"name": name, "enabled": true})), Err(error) => Err(error) },
		McpAction::Disable { name } => match aetherisle_runtime::set_mcp_server_enabled(home, name, false) { Ok(()) => Ok(json!({"name": name, "enabled": false})), Err(error) => Err(error) },
	}
}

pub fn run(home: &std::path::Path, action: &PluginAction) -> Result<serde_json::Value, AgentError> {
	match action {
		PluginAction::List => match aetherisle_runtime::list_plugins(home) { Ok(plugins) => Ok(json!({"plugins": plugins})), Err(error) => Err(error) },
		PluginAction::Install { source } => match aetherisle_runtime::install_plugin_source(home, source) { Ok(plugin) => Ok(json!({"installed": plugin, "enabled": false})), Err(error) => Err(error) },
		PluginAction::Enable { name } => match aetherisle_runtime::set_plugin_enabled(home, name, true) { Ok(()) => Ok(json!({"name": name, "enabled": true})), Err(error) => Err(error) },
		PluginAction::Disable { name } => match aetherisle_runtime::set_plugin_enabled(home, name, false) { Ok(()) => Ok(json!({"name": name, "enabled": false})), Err(error) => Err(error) },
		PluginAction::Remove { name } => match aetherisle_runtime::remove_plugin(home, name) { Ok(()) => Ok(json!({"name": name, "removed": true, "mcp_server_configs_preserved": true})), Err(error) => Err(error) },
	}
}
