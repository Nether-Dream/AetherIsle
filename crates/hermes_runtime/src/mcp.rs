//! MCP server configuration and plugin package metadata.

use std::path::{Path, PathBuf};
use hermes_core::AgentError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfig {
	pub name: String,
	#[serde(default)]
	pub enabled: bool,
	#[serde(default)]
	pub transport: McpTransport,
	pub command: Option<String>,
	#[serde(default)]
	pub args: Vec<String>,
	#[serde(default)]
	pub env: std::collections::BTreeMap<String, String>,
	pub url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum McpTransport {
	#[default]
	Stdio,
	StreamableHttp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
	pub name: String,
	pub version: String,
	#[serde(default)]
	pub description: String,
	#[serde(default)]
	pub skills: Vec<String>,
	#[serde(default)]
	pub mcp_servers: Vec<String>,
}

pub fn validate_name(name: &str) -> Result<(), AgentError> {
	if name.is_empty() || name.len() > 64 || !name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-') || name.starts_with('-') || name.ends_with('-') || name.contains("--") {
		return Err(AgentError::InvalidInput("名称须符合 Agent Plugins 标识规则".into()));
	}
	Ok(())
}

pub fn server_directory(home: &Path, name: &str) -> Result<PathBuf, AgentError> {
	validate_name(name)?;
	Ok(home.join("mcp-servers").join(name))
}

pub fn plugin_directory(home: &Path, name: &str) -> Result<PathBuf, AgentError> {
	validate_name(name)?;
	Ok(home.join("plugins").join(name))
}
