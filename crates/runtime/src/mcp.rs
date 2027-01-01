//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/mcp.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-13

//! MCP server configuration and plugin package metadata.

use std::path::{Path, PathBuf};
use aetherisle_core::AgentError;
use serde::{Deserialize, Serialize};
use aetherisle_core::{ToolCall, ToolOutput, ToolSpec};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio_util::sync::CancellationToken;
use serde_json::{json, Value};
use futures_util::StreamExt;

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
	pub cwd: Option<String>,
	#[serde(default)]
	pub plugin_root: Option<PathBuf>,
	#[serde(default)]
	pub plugin_data: Option<PathBuf>,
	#[serde(default)]
	pub args: Vec<String>,
	#[serde(default)]
	pub env: std::collections::BTreeMap<String, String>,
	#[serde(default)]
	pub headers: std::collections::BTreeMap<String, String>,
	pub url: Option<String>,
	#[serde(default)]
	pub source_plugin: Option<String>,
	#[serde(default = "default_mcp_timeout")]
	pub timeout_seconds: u64,
	#[serde(default = "default_mcp_connect_timeout")]
	pub connect_timeout_seconds: u64,
	#[serde(default)]
	pub tools_include: Vec<String>,
	#[serde(default)]
	pub tools_exclude: Vec<String>,
}

fn default_mcp_timeout() -> u64 { 120 }
fn default_mcp_connect_timeout() -> u64 { 60 }
const MCP_MODERN_VERSION: &str = "2026-07-28";
const MCP_LEGACY_VERSION: &str = "2025-11-25";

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
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub context_hint: Option<String>,
	#[serde(default)]
	pub scope: crate::extensions::Scope,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub page: Option<String>,
	#[serde(default)]
	pub mcp_servers: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstalledPlugin {
	pub manifest: PluginManifest,
	pub release_channel: &'static str,
	pub enabled: bool,
	pub directory: PathBuf,
	pub warnings: Vec<String>,
}

#[derive(Clone)]
pub struct McpTools {
	servers: Vec<McpServerConfig>,
	tools: Vec<ToolSpec>,
	routes: std::collections::HashMap<String, (String, String)>,
	http_annotations: std::collections::HashMap<String, Vec<McpHeaderBinding>>,
	sessions: std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<McpSession>>>,
}

#[derive(Clone)]
struct McpHeaderBinding { path: Vec<String>, name: String }

enum McpSession {
	Stdio(StdioSession),
	Http(HttpSession),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum McpProtocolMode { Modern, Legacy }

struct StdioSession {
	_child: Child,
	stdin: ChildStdin,
	stdout: BufReader<ChildStdout>,
	next_id: u64,
	timeout_seconds: u64,
	mode: McpProtocolMode,
}

struct HttpSession {
	id: Option<String>,
	next_id: u64,
	mode: McpProtocolMode,
}

impl McpServerConfig {
	// 仅允许用户明确选中的独立程序跟随任务目录。相对命令不能从任意项目里解析。
	pub fn supports_task_directory(&self) -> bool {
		matches!(self.transport, McpTransport::Stdio) && self.source_plugin.is_none() && self.plugin_root.is_none()
			&& self.cwd.is_none() && self.command.as_deref().is_some_and(|command| Path::new(command).is_absolute())
	}
}

impl McpTools {
	pub async fn load(home: &Path) -> Result<Self, AgentError> { Self::discover(home, None, None).await }

	// 只启动用户为本次会话选中的服务，其他服务连握手也不发。
	pub async fn load_named(home: &Path, name: &str) -> Result<Self, AgentError> {
		Self::discover(home, Some(name), None).await
	}

	pub(crate) async fn load_at(home: &Path, name: &str, project: &Path) -> Result<Self, AgentError> {
		Self::discover(home, Some(name), Some(project)).await
	}

	async fn discover(home: &Path, selected: Option<&str>, project: Option<&Path>) -> Result<Self, AgentError> {
		if let Err(error) = check_mcp_root(home) { return Err(error); }
		let root = home.join("mcp-servers");
		let entries = match std::fs::read_dir(root) { Ok(entries) => entries, Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self { servers: Vec::new(), tools: Vec::new(), routes: std::collections::HashMap::new(), http_annotations: std::collections::HashMap::new(), sessions: std::collections::HashMap::new() }), Err(error) => return Err(AgentError::Io(error.to_string())) };
		let mut servers = Vec::new();
		let mut tools = Vec::new();
		let mut routes = std::collections::HashMap::new();
		let mut http_annotations = std::collections::HashMap::new();
		let mut sessions = std::collections::HashMap::new();
		for entry in entries {
			let entry = match entry { Ok(entry) => entry, Err(error) => return Err(AgentError::Io(error.to_string())) };
			let directory = match std::fs::symlink_metadata(entry.path()) { Ok(metadata) if metadata.is_dir() && !is_link_or_reparse(&metadata) => entry.path(), Ok(_) => continue, Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue, Err(error) => return Err(AgentError::Io(error.to_string())) };
			let config_path = directory.join("server.json");
			let config_metadata = match std::fs::symlink_metadata(&config_path) { Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata) => metadata, Ok(_) => continue, Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue, Err(error) => return Err(AgentError::Io(error.to_string())) };
			if config_metadata.len() > 256 * 1024 { eprintln!("MCP server configuration too large, skipped: {}", entry.file_name().to_string_lossy()); continue; }
			let bytes = match std::fs::read(config_path) { Ok(bytes) => bytes, Err(error) => return Err(AgentError::Io(error.to_string())) };
			let mut server: McpServerConfig = match serde_json::from_slice(&bytes) { Ok(server) => server, Err(_) => { eprintln!("MCP server configuration ignored: {}", entry.file_name().to_string_lossy()); continue; } };
		let expected_directory = match server_directory(home, &server.name) { Ok(path) => path, Err(_) => { eprintln!("MCP server configuration has an invalid name: {}", entry.file_name().to_string_lossy()); continue; } };
		if directory != expected_directory { eprintln!("MCP server directory does not match its configured name: {}", entry.file_name().to_string_lossy()); continue; }
			if !server.enabled || selected.is_some_and(|name| name != server.name) { continue; }
			if let Some(path) = project {
				if !server.supports_task_directory() || !path.is_absolute() || !path.is_dir() {
					return Err(AgentError::InvalidInput("仅可为未指定工作目录且使用绝对程序路径的独立 stdio 服务选择任务目录".into()));
				}
				let Some(value) = path.to_str() else { return Err(AgentError::InvalidInput("工作区路径编码不受支持".into())); };
				server.cwd = Some(value.to_owned());
			}
			if let Some(plugin) = server.source_plugin.as_deref() {
				let plugin_path = match plugin_directory(home, plugin) { Ok(path) => path, Err(_) => { eprintln!("MCP server has an invalid plugin association: {}", server.name); continue; } };
				if !plugin_enabled(&plugin_path) || !declared_server(home, plugin, &server.name) { eprintln!("MCP server disabled or no longer declared: {}", server.name); continue; }
				server.plugin_root = match dunce::canonicalize(plugin_path) { Ok(path) => Some(path), Err(_) => continue };
				server.plugin_data = match dunce::canonicalize(home) { Ok(path) => Some(path.join("plugin-data").join(plugin)), Err(_) => continue };
			}
			if !(1..=3600).contains(&server.timeout_seconds) || !(1..=3600).contains(&server.connect_timeout_seconds) { eprintln!("MCP server timeout configuration invalid, skipped: {}", server.name); continue; }
			let connection = match server.transport { McpTransport::Stdio => discover_stdio_tools(&server).await, McpTransport::StreamableHttp => discover_http_tools(&server).await };
			let (listed, session) = match connection { Ok(connection) => connection, Err(error) if selected.is_some() => return Err(error), Err(error) => { eprintln!("MCP server unavailable, skipped: {}: {error}", server.name); continue; } };
			let include = match compile_tool_patterns(&server.tools_include) { Ok(patterns) => patterns, Err(error) => { eprintln!("MCP server tool filter invalid, skipped: {}: {error}", server.name); continue; } };
			let exclude = match compile_tool_patterns(&server.tools_exclude) { Ok(patterns) => patterns, Err(error) => { eprintln!("MCP server tool filter invalid, skipped: {}: {error}", server.name); continue; } };
			sessions.insert(server.name.clone(), std::sync::Arc::new(tokio::sync::Mutex::new(session)));
			for tool in listed {
				let original = match tool.get("name").and_then(Value::as_str) { Some(name) if !name.is_empty() => name, _ => continue };
				let parameters = match tool.get("inputSchema") { Some(schema) if schema.is_object() => schema.clone(), _ => { eprintln!("MCP 工具缺少有效 inputSchema，已跳过：{} / {original}", server.name); continue; } };
				let annotations = if server.transport == McpTransport::StreamableHttp { match collect_http_annotations(&parameters) { Some(annotations) => annotations, None => { eprintln!("MCP HTTP 工具含无效 x-mcp-header，已跳过：{} / {original}", server.name); continue; } } } else { Vec::new() };
				let included = !include.is_empty() && include.is_match(original);
				let excluded = exclude.is_match(original);
				if if include.is_empty() { excluded } else { !included } { continue; }
				let mut exposed = format!("mcp__{}__{}", safe_tool_segment(&server.name), safe_tool_segment(original));
				if exposed.len() > 64 || routes.contains_key(&exposed) {
					use sha2::{Digest, Sha256};
					let identity = format!("{}\0{}", server.name, original);
					let digest = Sha256::digest(identity.as_bytes());
					let suffix = format!("__{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3]);
					let prefix: String = exposed.chars().take(64 - suffix.len()).collect();
					exposed = format!("{prefix}{suffix}");
				}
				if routes.contains_key(&exposed) { continue; }
				let description = match tool.get("description").and_then(Value::as_str) { Some(description) => description.to_owned(), None => format!("MCP server {} 提供的工具 {original}", server.name) };
				routes.insert(exposed.clone(), (server.name.clone(), original.to_owned()));
				if !annotations.is_empty() { http_annotations.insert(exposed.clone(), annotations); }
				tools.push(ToolSpec { name: exposed, description, parameters });
			}
			servers.push(server);
		}
		Ok(Self { servers, tools, routes, http_annotations, sessions })
	}

	pub fn specifications(&self) -> Vec<ToolSpec> { self.tools.clone() }

	pub async fn execute(&self, call: &ToolCall, cancel: &CancellationToken) -> Result<ToolOutput, AgentError> {
		let (server_name, tool_name) = match self.routes.get(&call.name) { Some(route) => (&route.0, route.1.as_str()), None => return Err(AgentError::NotFound(format!("MCP 工具 {}", call.name))) };
		let server = match self.servers.iter().find(|server| &server.name == server_name) { Some(server) => server, None => return Err(AgentError::NotFound("MCP 工具对应的服务器".into())) };
		let session = match self.sessions.get(&server.name) { Some(session) => session, None => return Err(AgentError::NotFound(format!("MCP server session {}", server.name))) };
		let mut session = session.lock().await;
		let annotations = match self.http_annotations.get(&call.name) { Some(annotations) => annotations.as_slice(), None => &[] };
		let result = match &mut *session { McpSession::Stdio(session) => call_stdio_tool(session, tool_name, call.arguments.clone(), cancel).await, McpSession::Http(session) => call_http_tool(server, session, tool_name, call.arguments.clone(), annotations, cancel).await };
		let result = match result { Ok(result) => result, Err(error) => return Err(error) };
		let is_error = match result.get("isError").and_then(Value::as_bool) { Some(value) => value, None => false };
		Ok(ToolOutput { content: result.to_string(), is_error })
	}
}

async fn discover_stdio_tools(server: &McpServerConfig) -> Result<(Vec<Value>, McpSession), AgentError> {
	let mut child = match spawn_stdio(server) { Ok(child) => child, Err(error) => return Err(error) };
	let stdin = match child.stdin.take() { Some(stdin) => stdin, None => return Err(AgentError::Tool("MCP stdin 不可用".into())) };
	let stdout = match child.stdout.take() { Some(stdout) => stdout, None => return Err(AgentError::Tool("MCP stdout 不可用".into())) };
	let mut session = StdioSession { _child: child, stdin, stdout: BufReader::new(stdout), next_id: 1, timeout_seconds: server.connect_timeout_seconds, mode: McpProtocolMode::Modern };
	let request_id = session.next_id;
	let discovery = rpc(&mut session, request_id, "server/discover", json!({}), &CancellationToken::new()).await;
	session.next_id = session.next_id.saturating_add(1);
	let modern = match discovery {
		Ok(response) if response.pointer("/result/supportedVersions").and_then(Value::as_array).is_some_and(|versions| versions.iter().any(|version| version.as_str() == Some(MCP_MODERN_VERSION))) => true,
		Ok(response) if response.pointer("/error/code").and_then(Value::as_i64) == Some(-32022) && !supports_protocol_version(&response, MCP_LEGACY_VERSION) => return Err(AgentError::Tool(format!("MCP server {} 不支持客户端可用的协议版本", server.name))),
		Ok(_) | Err(_) => false,
	};
	if !modern {
		session.mode = McpProtocolMode::Legacy;
		session.next_id = 1;
		let response = match rpc(&mut session, 1, "initialize", json!({"protocolVersion":MCP_LEGACY_VERSION,"capabilities":{},"clientInfo":{"name":"AetherIsle","version":env!("CARGO_PKG_VERSION")}}), &CancellationToken::new()).await { Ok(response) => response, Err(error) => return Err(error) };
		session.next_id = 2;
		if response.get("error").is_some() || response.pointer("/result/protocolVersion").and_then(Value::as_str) != Some(MCP_LEGACY_VERSION) { return Err(AgentError::Tool(format!("MCP 初始化协商失败：{}", server.name))); }
		if let Err(error) = send_notification(&mut session, "notifications/initialized").await { return Err(error); }
	}
	let mut tools = Vec::new();
	let mut cursor: Option<String> = None;
	for _ in 0..128 {
		let mut params = json!({}); if let Some(cursor) = &cursor { params["cursor"] = Value::String(cursor.clone()); }
		let request_id = session.next_id;
		let response = match rpc(&mut session, request_id, "tools/list", params, &CancellationToken::new()).await { Ok(response) => response, Err(error) => return Err(error) };
		session.next_id = session.next_id.saturating_add(1);
		let page = match response.pointer("/result/tools").and_then(Value::as_array) { Some(tools) => tools, None => return Err(AgentError::Tool(format!("MCP tools/list 响应无效：{}", server.name))) };
		if tools.len().saturating_add(page.len()) > 4096 { return Err(AgentError::LimitExceeded("MCP server 工具数超过4096".into())); }
		tools.extend(page.iter().cloned());
		cursor = response.pointer("/result/nextCursor").and_then(Value::as_str).map(str::to_owned);
		if cursor.is_none() { session.timeout_seconds = server.timeout_seconds; return Ok((tools, McpSession::Stdio(session))); }
	}
	Err(AgentError::LimitExceeded("MCP tools/list 分页超过128页".into()))
}

async fn discover_http_tools(server: &McpServerConfig) -> Result<(Vec<Value>, McpSession), AgentError> {
	let discovery = http_rpc(server, 1, "server/discover", json!({}), None, McpProtocolMode::Modern, &[], &CancellationToken::new()).await;
	let (mut session, mode, mut next_id) = match discovery {
		Ok((response, session, status)) if status.is_success() && response.pointer("/result/supportedVersions").and_then(Value::as_array).is_some_and(|versions| versions.iter().any(|version| version.as_str() == Some(MCP_MODERN_VERSION))) => (session, McpProtocolMode::Modern, 2u64),
		Ok((response, _, _)) if supports_protocol_version(&response, MCP_LEGACY_VERSION) => {
			let init = match http_rpc(server, 1, "initialize", json!({"protocolVersion":MCP_LEGACY_VERSION,"capabilities":{},"clientInfo":{"name":"AetherIsle","version":env!("CARGO_PKG_VERSION")}}), None, McpProtocolMode::Legacy, &[], &CancellationToken::new()).await { Ok(value) => value, Err(error) => return Err(error) };
			if !init.2.is_success() || init.0.get("error").is_some() || init.0.pointer("/result/protocolVersion").and_then(Value::as_str) != Some(MCP_LEGACY_VERSION) { return Err(AgentError::Tool(format!("MCP HTTP 初始化协商失败：{}", server.name))); }
			if let Err(error) = http_notification(server, "notifications/initialized", init.1.as_deref(), McpProtocolMode::Legacy, &CancellationToken::new()).await { return Err(error); }
			(init.1, McpProtocolMode::Legacy, 2u64)
		}
		Ok((response, _, _)) if response.pointer("/error/code").and_then(Value::as_i64) == Some(-32022) => return Err(AgentError::Tool(format!("MCP server {} 不支持客户端可用的协议版本", server.name))),
		Ok((response, _, status)) if status == reqwest::StatusCode::BAD_REQUEST && !matches!(response.pointer("/error/code").and_then(Value::as_i64), Some(-32020 | -32021 | -32022)) => {
			let init = match http_rpc(server, 1, "initialize", json!({"protocolVersion":MCP_LEGACY_VERSION,"capabilities":{},"clientInfo":{"name":"AetherIsle","version":env!("CARGO_PKG_VERSION")}}), None, McpProtocolMode::Legacy, &[], &CancellationToken::new()).await { Ok(value) => value, Err(error) => return Err(error) };
			if !init.2.is_success() || init.0.get("error").is_some() || init.0.pointer("/result/protocolVersion").and_then(Value::as_str) != Some(MCP_LEGACY_VERSION) { return Err(AgentError::Tool(format!("MCP HTTP 初始化协商失败：{}", server.name))); }
			if let Err(error) = http_notification(server, "notifications/initialized", init.1.as_deref(), McpProtocolMode::Legacy, &CancellationToken::new()).await { return Err(error); }
			(init.1, McpProtocolMode::Legacy, 2u64)
		}
		Ok((_, _, status)) => return Err(AgentError::Tool(format!("MCP server {} 现代协议探测失败，HTTP 状态 {status}", server.name))),
		Err(error) => return Err(error),
	};
	let mut tools = Vec::new();
	let mut cursor: Option<String> = None;
	for _ in 0..128 {
		let mut params = json!({}); if let Some(cursor) = &cursor { params["cursor"] = Value::String(cursor.clone()); }
		let listed = match http_rpc(server, next_id, "tools/list", params, session.as_deref(), mode, &[], &CancellationToken::new()).await { Ok(value) => value, Err(error) => return Err(error) };
		next_id = next_id.saturating_add(1);
		if let Some(session_id) = listed.1 { session = Some(session_id); }
		if !listed.2.is_success() { return Err(AgentError::Tool(format!("MCP HTTP 返回状态 {}", listed.2))); }
		let page = match listed.0.pointer("/result/tools").and_then(Value::as_array) { Some(tools) => tools, None => return Err(AgentError::Tool(format!("MCP tools/list 响应无效：{}", server.name))) };
		if tools.len().saturating_add(page.len()) > 4096 { return Err(AgentError::LimitExceeded("MCP server 工具数超过4096".into())); }
		tools.extend(page.iter().cloned());
		cursor = listed.0.pointer("/result/nextCursor").and_then(Value::as_str).map(str::to_owned);
		if cursor.is_none() { return Ok((tools, McpSession::Http(HttpSession { id: session, next_id, mode }))); }
	}
	Err(AgentError::LimitExceeded("MCP tools/list 分页超过128页".into()))
}

async fn call_http_tool(server: &McpServerConfig, session: &mut HttpSession, tool: &str, arguments: Value, annotations: &[McpHeaderBinding], cancel: &CancellationToken) -> Result<Value, AgentError> {
	let request_id = session.next_id;
	session.next_id = session.next_id.saturating_add(1);
	let mut headers = Vec::new();
	if session.mode == McpProtocolMode::Modern {
		for annotation in annotations {
			if let Some(raw) = value_at_path(&arguments, &annotation.path) { if !raw.is_null() { let text = match header_parameter_value(raw) { Some(text) => text, None => return Err(AgentError::InvalidInput(format!("MCP 工具参数无法转换为安全 header 值：{tool}"))) }; headers.push((format!("Mcp-Param-{}", annotation.name), encode_mcp_header_value(&text))); } }
		}
	}
	let response = match http_rpc(server, request_id, "tools/call", json!({"name":tool,"arguments":arguments}), session.id.as_deref(), session.mode, &headers, cancel).await { Ok(value) => value, Err(error) => return Err(error) };
	if let Some(session_id) = response.1 { session.id = Some(session_id); }
	if !response.2.is_success() { return Err(AgentError::Tool(format!("MCP HTTP 返回状态 {}", response.2))); }
	if let Some(error) = response.0.get("error") { return Err(AgentError::Tool(format!("MCP 工具调用失败：{error}"))); }
	Ok(match response.0.get("result") { Some(value) => value.clone(), None => json!({"isError":true,"content":[{"type":"text","text":"MCP 返回缺少 result"}]}) })
}

async fn http_notification(server: &McpServerConfig, method: &str, session: Option<&str>, mode: McpProtocolMode, cancel: &CancellationToken) -> Result<(), AgentError> {
	let payload = json!({"jsonrpc":"2.0","method":method});
	match http_send(server, &payload, session, mode, &[], cancel).await { Ok((_, _, status)) if status.is_success() => Ok(()), Ok((_, _, status)) => Err(AgentError::Tool(format!("MCP HTTP 返回状态 {status}"))), Err(error) => Err(error) }
}

async fn http_rpc(server: &McpServerConfig, id: u64, method: &str, params: Value, session: Option<&str>, mode: McpProtocolMode, extra_headers: &[(String, String)], cancel: &CancellationToken) -> Result<(Value, Option<String>, reqwest::StatusCode), AgentError> {
	let params = if mode == McpProtocolMode::Modern { modern_params(params) } else { params };
	let payload = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
	http_send(server, &payload, session, mode, extra_headers, cancel).await.map(|(response, session, status)| (match response { Some(value) => value, None => Value::Null }, session, status))
}

async fn http_send(server: &McpServerConfig, payload: &Value, session: Option<&str>, mode: McpProtocolMode, extra_headers: &[(String, String)], cancel: &CancellationToken) -> Result<(Option<Value>, Option<String>, reqwest::StatusCode), AgentError> {
	let address = match server.url.as_deref() { Some(address) => address, None => return Err(AgentError::InvalidInput(format!("MCP server {} 缺少 URL", server.name))) };
	let url = match validate_http_url(address) { Ok(url) => url, Err(error) => return Err(error) };
	let method = match payload.get("method").and_then(Value::as_str) { Some(method) => method, None => "" };
	let timeout_seconds = if matches!(method, "initialize" | "tools/list") { server.connect_timeout_seconds } else { server.timeout_seconds };
	let client = match reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(timeout_seconds)).build() { Ok(client) => client, Err(error) => return Err(AgentError::Io(error.to_string())) };
	let protocol_version = if mode == McpProtocolMode::Modern { MCP_MODERN_VERSION } else { MCP_LEGACY_VERSION };
	let mut request = client.post(url).header("accept", "application/json, text/event-stream").header("content-type", "application/json").header("MCP-Protocol-Version", protocol_version).json(payload);
	if mode == McpProtocolMode::Modern {
		request = request.header("Mcp-Method", method);
		if method == "tools/call" { if let Some(name) = payload.pointer("/params/name").and_then(Value::as_str) { request = request.header("Mcp-Name", encode_mcp_header_value(name)); } }
	} else if let Some(session) = session { request = request.header("Mcp-Session-Id", session); }
	let mut configured_headers = std::collections::BTreeSet::new();
	for (key, value) in &server.headers {
		let name = match reqwest::header::HeaderName::from_bytes(key.as_bytes()) { Ok(name) => name, Err(_) => return Err(AgentError::InvalidInput("MCP header 名称无效".into())) };
		if !configured_headers.insert(name.as_str().to_owned()) { return Err(AgentError::InvalidInput(format!("MCP 配置包含重复 HTTP header：{key}"))); }
		if matches!(name.as_str(), "accept" | "content-type" | "mcp-protocol-version" | "mcp-session-id" | "mcp-method" | "mcp-name" | "host" | "content-length") || name.as_str().starts_with("mcp-param-") { continue; }
		let configured_value = if server.source_plugin.is_none() { expand_environment_vars(value) } else { value.clone() };
		if server.source_plugin.is_none() && has_unresolved_environment_var(&configured_value) { return Err(AgentError::InvalidInput(format!("MCP server {} header 引用了未设置的环境变量", server.name))); }
		let value = match reqwest::header::HeaderValue::from_str(&configured_value) { Ok(value) => value, Err(_) => return Err(AgentError::InvalidInput("MCP header 值无效".into())) };
		request = request.header(name, value);
	}
	for (name, value) in extra_headers { request = request.header(name, value); }
	let response = tokio::select! { biased; _ = cancel.cancelled() => return Err(AgentError::Cancelled), response = request.send() => match response { Ok(response) => response, Err(error) => return Err(AgentError::Tool(format!("MCP HTTP 请求失败：{error}"))) } };
	let status = response.status();
	let session = response.headers().get("Mcp-Session-Id").and_then(|value| value.to_str().ok()).map(str::to_owned).or_else(|| session.map(str::to_owned));
	if status == reqwest::StatusCode::ACCEPTED || status == reqwest::StatusCode::NO_CONTENT { return Ok((None, session, status)); }
	let event_stream = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|value| value.to_str().ok()).is_some_and(|value| value.to_ascii_lowercase().contains("text/event-stream"));
	let expected_id = payload.get("id").cloned();
	let mut stream = response.bytes_stream();
	let mut body = Vec::new();
	let mut last = None;
	loop {
		let chunk = tokio::select! { biased; _ = cancel.cancelled() => return Err(AgentError::Cancelled), chunk = stream.next() => match chunk { Some(Ok(chunk)) => chunk, Some(Err(error)) => return Err(AgentError::Tool(format!("读取 MCP HTTP 响应失败：{error}"))), None => break } };
		if body.len().saturating_add(chunk.len()) > 1024 * 1024 { return Err(AgentError::LimitExceeded("MCP HTTP 响应超过1MiB".into())); }
		body.extend_from_slice(&chunk);
		let text = match std::str::from_utf8(&body) { Ok(text) => text, Err(_) => continue };
		if event_stream {
			for line in text.lines() { if let Some(data) = line.strip_prefix("data:") && let Ok(value) = serde_json::from_str::<Value>(data.trim()) && expected_id.as_ref().is_some_and(|id| value.get("id") == Some(id)) { last = Some(value); break; } }
		} else { last = match serde_json::from_str::<Value>(text) { Ok(value) if expected_id.as_ref().is_some_and(|id| value.get("id") == Some(id)) => Some(value), _ => None }; }
		if last.is_some() { break; }
	}
	Ok((last, session, status))
}

fn encode_mcp_header_value(value: &str) -> String {
	let sentinel = value.starts_with("=?base64?") && value.ends_with("?=");
	let safe_ascii = value.is_ascii() && value.trim() == value && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte) || byte == b' ' || byte == b'\t');
	if safe_ascii && !sentinel { return value.to_owned(); }
	let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, value.as_bytes());
	format!("=?base64?{encoded}?=")
}

fn value_at_path<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
	let mut current = value;
	for part in path { current = match current.get(part) { Some(value) => value, None => return None }; }
	Some(current)
}

fn header_parameter_value(value: &Value) -> Option<String> {
	if let Some(value) = value.as_str() { return Some(value.to_owned()); }
	if let Some(value) = value.as_i64() { if value.unsigned_abs() <= 9_007_199_254_740_991 { return Some(value.to_string()); } return None; }
	if let Some(value) = value.as_u64() { if value <= 9_007_199_254_740_991 { return Some(value.to_string()); } return None; }
	value.as_bool().map(|value| value.to_string())
}

fn collect_http_annotations(schema: &Value) -> Option<Vec<McpHeaderBinding>> {
	let mut bindings = Vec::new();
	let mut names = std::collections::BTreeSet::new();
	if !collect_schema_annotations(schema, &mut Vec::new(), &mut bindings, &mut names, true) { return None; }
	Some(bindings)
}

fn collect_schema_annotations(schema: &Value, path: &mut Vec<String>, bindings: &mut Vec<McpHeaderBinding>, names: &mut std::collections::BTreeSet<String>, root: bool) -> bool {
	let Some(object) = schema.as_object() else { return !contains_header_annotation(schema); };
	if let Some(annotation) = object.get("x-mcp-header") {
		if root { return false; }
		let Some(name) = annotation.as_str() else { return false; };
		if name.is_empty() || reqwest::header::HeaderName::from_bytes(format!("Mcp-Param-{name}").as_bytes()).is_err() || !names.insert(name.to_ascii_lowercase()) { return false; }
		if !matches!(object.get("type").and_then(Value::as_str), Some("string" | "integer" | "boolean")) { return false; }
		bindings.push(McpHeaderBinding { path: path.clone(), name: name.to_owned() });
	}
	for (key, value) in object {
		if key == "x-mcp-header" { continue; }
		if key == "properties" {
			let Some(properties) = value.as_object() else { if contains_header_annotation(value) { return false; } else { continue; } };
			for (property, child) in properties {
				path.push(property.clone());
				let valid = collect_schema_annotations(child, path, bindings, names, false);
				path.pop();
				if !valid { return false; }
			}
		} else if contains_header_annotation(value) { return false; }
	}
	true
}

fn contains_header_annotation(value: &Value) -> bool {
	match value {
		Value::Object(object) => object.iter().any(|(key, value)| key == "x-mcp-header" || contains_header_annotation(value)),
		Value::Array(values) => values.iter().any(contains_header_annotation),
		_ => false,
	}
}

fn expand_plugin_vars(value: &str, server: &McpServerConfig) -> String {
	let mut output = String::with_capacity(value.len());
	let mut remaining = value;
	while let Some(start) = remaining.find("${") {
		output.push_str(&remaining[..start]);
		let after = &remaining[start + 2..];
		let end = match after.find('}') { Some(end) => end, None => { output.push_str(&remaining[start..]); return output; } };
		let key = &after[..end];
		let replacement = match key {
			"PLUGIN_ROOT" => server.plugin_root.as_ref().map(|path| path.to_string_lossy().into_owned()),
			"PLUGIN_DATA" => server.plugin_data.as_ref().map(|path| path.to_string_lossy().into_owned()),
			_ => None,
		};
		match replacement { Some(replacement) => output.push_str(&replacement), None => output.push_str(&remaining[start..start + end + 3]) }
		remaining = &after[end + 1..];
	}
	output.push_str(remaining);
	if server.source_plugin.is_none() { output = expand_environment_vars(&output); }
	output
}

fn expand_environment_vars(value: &str) -> String {
	let mut output = String::with_capacity(value.len());
	let mut remaining = value;
	while let Some(start) = remaining.find("${") {
		output.push_str(&remaining[..start]);
		let after = &remaining[start + 2..];
		let end = match after.find('}') { Some(end) => end, None => { output.push_str(&remaining[start..]); return output; } };
		let key = &after[..end];
		if !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
			match std::env::var(key) { Ok(value) => output.push_str(&value), Err(_) => output.push_str(&remaining[start..start + end + 3]) }
		} else { output.push_str(&remaining[start..start + end + 3]); }
		remaining = &after[end + 1..];
	}
	output.push_str(remaining);
	output
}

fn has_unresolved_environment_var(value: &str) -> bool {
	let mut remaining = value;
	while let Some(start) = remaining.find("${") {
		let after = &remaining[start + 2..];
		let end = match after.find('}') { Some(end) => end, None => return false };
		let key = &after[..end];
		if !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') && std::env::var_os(key).is_none() { return true; }
		remaining = &after[end + 1..];
	}
	false
}

fn validate_http_url(address: &str) -> Result<reqwest::Url, AgentError> {
	let url = match reqwest::Url::parse(address) { Ok(url) => url, Err(_) => return Err(AgentError::InvalidInput("MCP server URL 无效".into())) };
	let host = match url.host_str() { Some(host) => host, None => return Err(AgentError::InvalidInput("MCP server URL 缺少主机名".into())) };
	// URL 的 IPv6 主机会保留方括号，只有规范化后的 [::1] 是本机回环地址。
	let loopback = host.eq_ignore_ascii_case("localhost") || host == "[::1]" || match host.parse::<std::net::IpAddr>() { Ok(address) => address.is_loopback(), Err(_) => false };
	if !matches!(url.scheme(), "https" | "http") || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() || url.scheme() == "http" && !loopback { return Err(AgentError::InvalidInput("MCP HTTP URL 必须为 HTTPS；HTTP 仅允许 loopback".into())); }
	Ok(url)
}

fn resolve_cwd(server: &McpServerConfig) -> Result<Option<PathBuf>, AgentError> {
	let Some(root) = &server.plugin_root else { return Ok(server.cwd.as_ref().map(PathBuf::from)); };
	let raw = match server.cwd.as_deref() { Some(value) => value, None => "${PLUGIN_ROOT}" };
	let expanded = expand_plugin_vars(raw, server);
	#[cfg(windows)]
	let expanded = expanded.replace('/', "\\");
	let path = PathBuf::from(expanded);
	let (base, must_exist) = if raw.starts_with("${PLUGIN_DATA}") { (server.plugin_data.as_ref(), false) } else { (Some(root), true) };
	let base = match base { Some(base) => base, None => return Err(AgentError::InvalidInput("MCP cwd 使用了不可用的 PLUGIN_DATA".into())) };
	let candidate = if path.is_absolute() { path } else { base.join(path) };
	if !must_exist {
		let relative = match candidate.strip_prefix(base) { Ok(path) => path, Err(_) => return Err(AgentError::InvalidInput("MCP cwd 越界".into())) };
		let mut current = base.clone();
		for part in relative.components() {
			if !matches!(part, std::path::Component::Normal(_)) { return Err(AgentError::InvalidInput("MCP 数据目录路径无效".into())); }
			current.push(part);
			match std::fs::create_dir(&current) {
				Ok(()) => {},
				Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
				Err(error) => return Err(AgentError::Io(error.to_string())),
			}
			if !matches!(std::fs::symlink_metadata(&current), Ok(meta) if meta.is_dir() && !is_link_or_reparse(&meta)) { return Err(AgentError::InvalidInput("MCP 数据目录不能包含链接".into())); }
		}
	}
	let resolved = match std::fs::canonicalize(candidate) { Ok(path) => path, Err(error) => return Err(AgentError::Io(error.to_string())) };
	let resolved_base = match std::fs::canonicalize(base) { Ok(path) => path, Err(error) => return Err(AgentError::Io(error.to_string())) };
	if !resolved.starts_with(resolved_base) || !resolved.is_dir() { return Err(AgentError::InvalidInput("MCP cwd 超出插件数据或根目录".into())); }
	Ok(Some(resolved))
}

async fn call_stdio_tool(session: &mut StdioSession, tool: &str, arguments: Value, cancel: &CancellationToken) -> Result<Value, AgentError> {
	let request_id = session.next_id;
	session.next_id = session.next_id.saturating_add(1);
	let result = match rpc(session, request_id, "tools/call", json!({"name":tool,"arguments":arguments}), cancel).await { Ok(result) => result, Err(error) => return Err(error) };
	if let Some(error) = result.get("error") { return Err(AgentError::Tool(format!("MCP 工具调用失败：{error}"))); }
	Ok(match result.get("result") { Some(value) => value.clone(), None => json!({"isError":true,"content":[{"type":"text","text":"MCP 返回缺少 result"}]}) })
}

fn spawn_stdio(server: &McpServerConfig) -> Result<Child, AgentError> {
	let command = match server.command.as_deref() { Some(command) if !command.trim().is_empty() => command, _ => return Err(AgentError::InvalidInput(format!("MCP server {} 未配置 command", server.name))) };
	if let Some(data) = &server.plugin_data {
		if let Err(error) = std::fs::create_dir_all(data) { return Err(AgentError::Io(error.to_string())); }
		if !matches!(std::fs::symlink_metadata(data), Ok(meta) if meta.is_dir() && !is_link_or_reparse(&meta)) { return Err(AgentError::InvalidInput("插件数据目录无效".into())); }
	}
	let cwd = match resolve_cwd(server) { Ok(cwd) => cwd, Err(error) => return Err(error) };
	let command_path = if server.source_plugin.is_some() && command.starts_with("./") {
		let root = match &server.plugin_root { Some(root) => root, None => return Err(AgentError::InvalidInput("相对 MCP command 只能用于插件包".into())) };
		let candidate = root.join(command.trim_start_matches("./"));
		let resolved = match resolve_local_executable(&candidate) { Ok(path) => path, Err(error) => return Err(error) };
		let root = match std::fs::canonicalize(root) { Ok(path) => path, Err(error) => return Err(AgentError::Io(error.to_string())) };
		if !resolved.starts_with(root) || !resolved.is_file() { return Err(AgentError::InvalidInput("插件内 MCP command 路径越界或不是文件".into())); }
		Some(resolved)
	} else if server.source_plugin.is_none() && (Path::new(command).is_absolute() || command.contains('/') || command.contains('\\')) {
		let base = match &cwd { Some(cwd) if cwd.is_absolute() => cwd.clone(), Some(cwd) => match std::env::current_dir() { Ok(current) => current.join(cwd), Err(error) => return Err(AgentError::Io(error.to_string())) }, None => match std::env::current_dir() { Ok(current) => current, Err(error) => return Err(AgentError::Io(error.to_string())) } };
		let candidate = if Path::new(command).is_absolute() { PathBuf::from(command) } else { base.join(command) };
		Some(match resolve_local_executable(&candidate) { Ok(path) => path, Err(error) => return Err(error) })
	} else { resolve_windows_batch_command(command, server) };
	let mut process = match &command_path { Some(path) => Command::new(path), None => Command::new(command) };
	let args = server.args.iter().map(|value| expand_plugin_vars(value, server)).collect::<Vec<_>>();
	if server.source_plugin.is_none() && args.iter().any(|value| has_unresolved_environment_var(value)) { return Err(AgentError::InvalidInput(format!("MCP server {} args 引用了未设置的环境变量", server.name))); }
	process.args(args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
	if let Some(root) = &server.plugin_root { process.env("PLUGIN_ROOT", root); }
	if let Some(data) = &server.plugin_data { process.env("PLUGIN_DATA", data); }
	for (key, value) in &server.env { if !key.eq_ignore_ascii_case("PLUGIN_ROOT") && !key.eq_ignore_ascii_case("PLUGIN_DATA") { let value = expand_plugin_vars(value, server); if server.source_plugin.is_none() && has_unresolved_environment_var(&value) { return Err(AgentError::InvalidInput(format!("MCP server {} env 引用了未设置的环境变量", server.name))); } process.env(key, value); } }
	if let Some(cwd) = cwd { process.current_dir(cwd); }
	match process.spawn() { Ok(child) => Ok(child), Err(error) => Err(AgentError::Tool(format!("启动 MCP server {} 失败：{error}", server.name))) }
}

fn resolve_local_executable(candidate: &Path) -> Result<PathBuf, AgentError> {
	match std::fs::canonicalize(candidate) {
		Ok(path) => Ok(path),
		Err(original_error) => {
			#[cfg(windows)]
			{
				if candidate.extension().is_none() {
					let path_ext = match std::env::var("PATHEXT") { Ok(path_ext) => path_ext, Err(_) => ".COM;.EXE;.BAT;.CMD".into() };
					for extension in path_ext.split(';').filter(|extension| matches!(extension.to_ascii_lowercase().as_str(), ".com" | ".exe" | ".bat" | ".cmd")) {
						let path = candidate.with_extension(extension.trim_start_matches('.'));
						if let Ok(path) = std::fs::canonicalize(path) { if matches!(std::fs::metadata(&path), Ok(metadata) if metadata.is_file()) { return Ok(path); } }
					}
				}
				Err(AgentError::Io(original_error.to_string()))
			}
			#[cfg(not(windows))]
			{ Err(AgentError::Io(original_error.to_string())) }
		}
	}
}

#[cfg(windows)]
fn resolve_windows_batch_command(command: &str, server: &McpServerConfig) -> Option<PathBuf> {
	let requested = Path::new(command);
	if requested.extension().is_some() { return None; }
	let mut extensions = Vec::new();
	let configured_path_ext = server.env.iter().find(|(key, _)| key.eq_ignore_ascii_case("PATHEXT")).map(|(_, value)| value.clone());
	let inherited_path_ext = std::env::var("PATHEXT").ok();
	let path_ext = configured_path_ext.as_deref().or(inherited_path_ext.as_deref());
	if let Some(path_ext) = path_ext {
		for extension in path_ext.split(';') {
			if extension.eq_ignore_ascii_case(".cmd") || extension.eq_ignore_ascii_case(".bat") { extensions.push(extension.to_owned()); }
		}
	} else { extensions.extend([".COM".to_owned(), ".EXE".to_owned(), ".BAT".to_owned(), ".CMD".to_owned()].into_iter().filter(|extension| extension.eq_ignore_ascii_case(".bat") || extension.eq_ignore_ascii_case(".cmd"))); }
	if extensions.is_empty() { return None; }
	let explicit_path = requested.components().count() > 1 || requested.is_absolute();
	if explicit_path {
		if matches!(std::fs::metadata(requested.with_extension("exe")), Ok(metadata) if metadata.is_file()) { return None; }
		for extension in extensions {
			let candidate = requested.with_extension(extension.trim_start_matches('.'));
			if matches!(std::fs::metadata(&candidate), Ok(metadata) if metadata.is_file()) { return Some(candidate); }
		}
		return None;
	}
	let configured_path = server.env.iter().find(|(key, _)| key.eq_ignore_ascii_case("PATH")).map(|(_, value)| value.clone());
	let search_path = match configured_path { Some(value) => Some(value), None => std::env::var("PATH").ok() };
	let search_path = match search_path { Some(value) => value, None => return None };
	let directories = std::env::split_paths(&search_path).collect::<Vec<_>>();
	if directories.iter().any(|directory| matches!(std::fs::metadata(directory.join(format!("{command}.exe"))), Ok(metadata) if metadata.is_file())) { return None; }
	for directory in directories {
		for extension in &extensions {
			let candidate = directory.join(format!("{command}{extension}"));
			if matches!(std::fs::metadata(&candidate), Ok(metadata) if metadata.is_file()) { return Some(candidate); }
		}
	}
	None
}

#[cfg(not(windows))]
fn resolve_windows_batch_command(_command: &str, _server: &McpServerConfig) -> Option<PathBuf> { None }

async fn send_notification(session: &mut StdioSession, method: &str) -> Result<(), AgentError> {
	let mut bytes = match serde_json::to_vec(&json!({"jsonrpc":"2.0","method":method})) { Ok(bytes) => bytes, Err(error) => return Err(AgentError::Io(error.to_string())) };
	bytes.push(b'\n');
	if let Err(error) = session.stdin.write_all(&bytes).await { return Err(AgentError::Tool(format!("写入 MCP 通知失败：{error}"))); }
	Ok(())
}

async fn rpc(session: &mut StdioSession, id: u64, method: &str, params: Value, cancel: &CancellationToken) -> Result<Value, AgentError> {
	let params = if session.mode == McpProtocolMode::Modern { modern_params(params) } else { params };
	let mut bytes = match serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})) { Ok(bytes) => bytes, Err(error) => return Err(AgentError::Io(error.to_string())) };
	bytes.push(b'\n');
	if let Err(error) = session.stdin.write_all(&bytes).await { return Err(AgentError::Tool(format!("写入 MCP 请求失败：{error}"))); }
	loop {
		let mut line = String::new();
		let read = tokio::select! { biased; _ = cancel.cancelled() => return Err(AgentError::Cancelled), result = tokio::time::timeout(std::time::Duration::from_secs(session.timeout_seconds), session.stdout.read_line(&mut line)) => match result { Ok(Ok(count)) => count, Ok(Err(error)) => return Err(AgentError::Tool(format!("读取 MCP 响应失败：{error}"))), Err(_) => return Err(AgentError::Tool("MCP 请求超时".into())) } };
		if read == 0 { return Err(AgentError::Tool("MCP server 提前关闭 stdout".into())); }
		if line.len() > 1024 * 1024 { return Err(AgentError::LimitExceeded("MCP 响应超过1MiB".into())); }
		let message: Value = match serde_json::from_str(&line) { Ok(message) => message, Err(_) => continue };
		if message.get("id").and_then(Value::as_u64) == Some(id) { return Ok(message); }
	}
}

fn modern_params(mut params: Value) -> Value {
	if !params.is_object() { params = json!({}); }
	params["_meta"] = json!({
		"io.modelcontextprotocol/protocolVersion": MCP_MODERN_VERSION,
		"io.modelcontextprotocol/clientInfo": {"name":"AetherIsle","version":env!("CARGO_PKG_VERSION")},
		"io.modelcontextprotocol/clientCapabilities": {}
	});
	params
}

fn supports_protocol_version(response: &Value, version: &str) -> bool {
	[
		response.pointer("/result/supportedVersions").and_then(Value::as_array),
		response.pointer("/error/data/supported").and_then(Value::as_array),
	].into_iter().flatten().any(|versions| versions.iter().any(|supported| supported.as_str() == Some(version)))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PluginState { enabled: bool }

pub(crate) fn installed_manifest(directory: &Path) -> Result<PluginManifest, AgentError> {
	installed_manifest_bytes(directory).map(|(manifest, _)| manifest)
}

// 提示来源的版本比对直接使用同一次检查过的字节，避免二次打开时清单已经换掉。
pub(crate) fn installed_manifest_bytes(directory: &Path) -> Result<(PluginManifest, Vec<u8>), AgentError> {
	let path = directory.join("plugin.json");
	if !matches!(std::fs::symlink_metadata(directory), Ok(meta) if meta.is_dir() && !is_link_or_reparse(&meta))
		|| !matches!(std::fs::symlink_metadata(&path), Ok(meta) if meta.is_file() && !is_link_or_reparse(&meta) && meta.len() <= 65536) {
		return Err(AgentError::InvalidInput("插件目录或清单无效".into()));
	}
	let bytes = match std::fs::read(path) { Ok(bytes) => bytes, Err(error) => return Err(AgentError::Io(error.to_string())) };
	match parse_manifest(&bytes) {
		Ok(manifest) if directory.file_name() == Some(std::ffi::OsStr::new(&manifest.name)) => Ok((manifest, bytes)),
		Ok(_) => Err(AgentError::InvalidInput("插件目录和清单名称不一致".into())),
		Err(error) => Err(error),
	}
}

pub(crate) fn parse_manifest(raw: &[u8]) -> Result<PluginManifest, AgentError> {
	if raw.len() > 64 * 1024 { return Err(AgentError::LimitExceeded("plugin.json 超过64KiB".into())); }
	let value: serde_json::Value = match serde_json::from_slice(raw) { Ok(value) => value, Err(_) => return Err(AgentError::InvalidInput("plugin.json 格式无效".into())) };
	if !value.is_object() { return Err(AgentError::InvalidInput("plugin.json 顶层必须是对象".into())); }
	if value.get("$schema").and_then(serde_json::Value::as_str) != Some("https://agent-plugins.org/schemas/1.0.0/plugin.schema.json") { return Err(AgentError::InvalidInput("plugin.json 必须声明 Agent Plugins 1.0.0 schema".into())); }
	let name = match value.get("name").and_then(serde_json::Value::as_str) { Some(name) => name, None => return Err(AgentError::InvalidInput("plugin.json 缺少 name".into())) };
	if let Err(error) = validate_plugin_name(name) { return Err(error); }
	for field in ["version", "description", "homepage", "repository", "license"] { if value.get(field).is_some_and(|field| !field.is_string()) { return Err(AgentError::InvalidInput(format!("plugin.json 的 {field} 必须是字符串"))); } }
	if let Some(author) = value.get("author") && author.as_object().is_none_or(|author| author.iter().any(|(key, value)| !matches!(key.as_str(), "name" | "email" | "url") || !value.is_string())) { return Err(AgentError::InvalidInput("plugin.json author 只能包含字符串 name、email、url".into())); }
	if value.get("keywords").is_some_and(|keywords| !keywords.as_array().is_some_and(|items| items.iter().all(serde_json::Value::is_string))) { return Err(AgentError::InvalidInput("plugin.json keywords 必须是字符串数组".into())); }
	if value.get("extensions").is_some_and(|extensions| !extensions.is_object()) { eprintln!("Agent Plugin manifest extensions is not an object; ignored"); }
	// Unknown namespaces are opaque by spec; their payloads are not interpreted.
	if let Some(object) = value.as_object() { for key in object.keys() { if !matches!(key.as_str(), "$schema" | "name" | "version" | "description" | "author" | "homepage" | "repository" | "license" | "keywords" | "extensions") { eprintln!("Agent Plugin manifest unknown field ignored: {key}"); } } }
	let version = match value.get("version").and_then(serde_json::Value::as_str) { Some(version) => version, None => "0.0.0" };
	let description = match value.get("description").and_then(serde_json::Value::as_str) { Some(description) => description, None => "" };
	let context_hint = match crate::extensions::parse_hint(&value) { Ok(hint) => hint, Err(error) => return Err(error) };
	let (scope, page) = match crate::extensions::metadata(&value) { Ok(fields) => fields, Err(error) => return Err(error) };
	Ok(PluginManifest { name: name.into(), version: version.into(), description: description.into(), context_hint, scope, page, skills: Vec::new(), mcp_servers: Vec::new() })
}

pub fn set_plugin_enabled(home: &Path, name: &str, enabled: bool) -> Result<(), AgentError> {
	let directory = match plugin_directory(home, name) { Ok(path) => path, Err(error) => return Err(error) };
	match std::fs::symlink_metadata(&directory) { Ok(metadata) if metadata.is_dir() && !is_link_or_reparse(&metadata) => {}, Ok(_) => return Err(AgentError::InvalidInput("插件目录不能是链接或 reparse point".into())), Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(AgentError::NotFound(format!("插件 {name}"))), Err(error) => return Err(AgentError::Io(error.to_string())) }
	if enabled && let Err(error) = installed_manifest(&directory) { return Err(error); }
	let state_path = directory.join("plugin-state.json");
	let state = match serde_json::to_vec(&PluginState { enabled }) { Ok(value) => value, Err(error) => return Err(AgentError::Io(error.to_string())) };
	if !enabled { if let Err(error) = atomic_write(&state_path, &state) { return Err(error); } return set_plugin_servers_enabled(home, name, false); }
	if let Err(error) = set_plugin_servers_enabled(home, name, true) { return Err(error); }
	atomic_write(&state_path, &state)
}

fn set_plugin_servers_enabled(home: &Path, name: &str, enabled: bool) -> Result<(), AgentError> {
	let servers_dir = home.join("mcp-servers");
	let entries = match std::fs::read_dir(servers_dir) { Ok(entries) => entries, Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()), Err(error) => return Err(AgentError::Io(error.to_string())) };
	for entry in entries {
		let entry = match entry { Ok(entry) => entry, Err(error) => return Err(AgentError::Io(error.to_string())) };
		let server_directory = entry.path();
		match std::fs::symlink_metadata(&server_directory) { Ok(metadata) if metadata.is_dir() && !is_link_or_reparse(&metadata) => {}, Ok(_) => continue, Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue, Err(error) => return Err(AgentError::Io(error.to_string())) }
		let path = server_directory.join("server.json");
		match std::fs::symlink_metadata(&path) { Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata) => {}, Ok(_) => continue, Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue, Err(error) => return Err(AgentError::Io(error.to_string())) }
		let bytes = match std::fs::read(&path) { Ok(bytes) => bytes, Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue, Err(error) => return Err(AgentError::Io(error.to_string())) };
		let mut config: McpServerConfig = match serde_json::from_slice(&bytes) { Ok(config) => config, Err(_) => continue };
		if config.source_plugin.as_deref() == Some(name) {
			if !matches!(self::server_directory(home, &config.name), Ok(path) if path == server_directory) { continue; }
			config.enabled = enabled && declared_server(home, name, &config.name);
			let output = match serde_json::to_vec_pretty(&config) { Ok(output) => output, Err(error) => return Err(AgentError::Io(error.to_string())) };
			if let Err(error) = atomic_write(&path, &output) { return Err(error); }
		}
	}
	Ok(())
}

pub fn plugin_enabled(directory: &Path) -> bool {
	if installed_manifest(directory).is_err() { return false; }
	let state_path = directory.join("plugin-state.json");
	match std::fs::symlink_metadata(&state_path) { Ok(metadata) if metadata.is_file() && metadata.len() <= 4096 && !is_link_or_reparse(&metadata) => {}, _ => return false }
	let bytes = match std::fs::read(state_path) { Ok(bytes) => bytes, Err(_) => return false };
	match serde_json::from_slice::<PluginState>(&bytes) { Ok(state) => state.enabled, Err(_) => false }
}

pub fn list_plugins(home: &Path) -> Result<Vec<InstalledPlugin>, AgentError> {
	let root = home.join("plugins");
	let entries = match std::fs::read_dir(root) { Ok(entries) => entries, Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()), Err(error) => return Err(AgentError::Io(error.to_string())) };
	let servers = match list_mcp_servers(home) { Ok(servers) => servers, Err(error) => return Err(error) };
	let mut plugins = Vec::new();
	for entry in entries {
		let entry = match entry { Ok(entry) => entry, Err(error) => return Err(AgentError::Io(error.to_string())) };
		let metadata = match std::fs::symlink_metadata(entry.path()) { Ok(metadata) => metadata, Err(error) => return Err(AgentError::Io(error.to_string())) };
		if !metadata.is_dir() || is_link_or_reparse(&metadata) { continue; }
		let manifest_path = entry.path().join("plugin.json");
		match std::fs::symlink_metadata(&manifest_path) { Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata) => {}, _ => continue }
		let bytes = match std::fs::read(manifest_path) { Ok(bytes) => bytes, Err(_) => continue };
		let value: serde_json::Value = match serde_json::from_slice(&bytes) { Ok(value) => value, Err(_) => continue };
		let name = match value.get("name").and_then(serde_json::Value::as_str) { Some(name) => name, None => continue };
		let version = match value.get("version").and_then(serde_json::Value::as_str) { Some(version) => version, None => "0.0.0" };
		let description = match value.get("description").and_then(serde_json::Value::as_str) { Some(description) => description, None => "" };
		let mut skills = Vec::new();
		let skills_root = entry.path().join("skills");
		match std::fs::read_dir(&skills_root) {
			Ok(skill_entries) => for skill_entry in skill_entries {
				let skill_entry = match skill_entry { Ok(skill_entry) => skill_entry, Err(error) => return Err(AgentError::Io(error.to_string())) };
				let skill_directory = match std::fs::symlink_metadata(skill_entry.path()) { Ok(metadata) if metadata.is_dir() && !is_link_or_reparse(&metadata) => skill_entry.path(), Ok(_) => continue, Err(error) => return Err(AgentError::Io(error.to_string())) };
				let skill_file = skill_directory.join("SKILL.md");
				if matches!(std::fs::symlink_metadata(&skill_file), Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata)) { skills.push(skill_entry.file_name().to_string_lossy().into_owned()); }
			},
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
			Err(error) => return Err(AgentError::Io(error.to_string())),
		}
		skills.sort();
		let mcp_servers = servers.iter().filter(|server| server.source_plugin.as_deref() == Some(name) && declared_server(home, name, &server.name)).map(|server| server.name.clone()).collect();
		let (context_hint, scope, page, warnings) = match installed_manifest(&entry.path()) {
			Ok(manifest) => (manifest.context_hint, manifest.scope, manifest.page, Vec::new()),
			Err(error) => (None, crate::extensions::Scope::Global, None, vec![error.to_string()]),
		};
		plugins.push(InstalledPlugin { manifest: PluginManifest { name: name.into(), version: version.into(), description: description.into(), context_hint, scope, page, skills, mcp_servers }, release_channel: crate::extensions::release_channel(version), enabled: plugin_enabled(&entry.path()), directory: entry.path(), warnings });
	}
	plugins.sort_by(|left, right| left.manifest.name.cmp(&right.manifest.name));
	Ok(plugins)
}

pub fn check_mcp_root(home: &Path) -> Result<(), AgentError> {
	match std::fs::symlink_metadata(home.join("mcp-servers")) {
		Ok(meta) if meta.is_dir() && !is_link_or_reparse(&meta) => Ok(()),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
		_ => Err(AgentError::InvalidInput("MCP 根目录无效或为链接".into())),
	}
}

pub fn list_mcp_servers(home: &Path) -> Result<Vec<McpServerConfig>, AgentError> {
	let entries = match std::fs::read_dir(home.join("mcp-servers")) { Ok(entries) => entries, Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()), Err(error) => return Err(AgentError::Io(error.to_string())) };
	let mut servers = Vec::new();
	for entry in entries {
		let entry = match entry { Ok(entry) => entry, Err(error) => return Err(AgentError::Io(error.to_string())) };
		let directory = entry.path();
		match std::fs::symlink_metadata(&directory) { Ok(metadata) if metadata.is_dir() && !is_link_or_reparse(&metadata) => {}, Ok(_) => continue, Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue, Err(error) => return Err(AgentError::Io(error.to_string())) }
		let path = directory.join("server.json");
		match std::fs::symlink_metadata(&path) { Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata) => {}, Ok(_) => continue, Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue, Err(error) => return Err(AgentError::Io(error.to_string())) }
		let bytes = match std::fs::read(path) { Ok(bytes) => bytes, Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue, Err(error) => return Err(AgentError::Io(error.to_string())) };
		let server: McpServerConfig = match serde_json::from_slice(&bytes) { Ok(server) => server, Err(_) => return Err(AgentError::InvalidInput(format!("MCP server 配置无效：{}", entry.file_name().to_string_lossy()))) };
		let expected_directory = match server_directory(home, &server.name) { Ok(path) => path, Err(error) => return Err(error) };
		if directory != expected_directory { return Err(AgentError::InvalidInput(format!("MCP server 目录与配置名称不匹配：{}", entry.file_name().to_string_lossy()))); }
		servers.push(server);
	}
	servers.sort_by(|left: &McpServerConfig, right| left.name.cmp(&right.name));
	Ok(servers)
}

pub fn set_mcp_server_enabled(home: &Path, name: &str, enabled: bool) -> Result<(), AgentError> {
	let directory = match server_directory(home, name) { Ok(path) => path, Err(error) => return Err(error) };
	match std::fs::symlink_metadata(&directory) { Ok(metadata) if metadata.is_dir() && !is_link_or_reparse(&metadata) => {}, Ok(_) => return Err(AgentError::InvalidInput("MCP server 目录不能是链接或 reparse point".into())), Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(AgentError::NotFound(format!("MCP server {name}"))), Err(error) => return Err(AgentError::Io(error.to_string())) }
	let path = directory.join("server.json");
	match std::fs::symlink_metadata(&path) { Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata) => {}, Ok(_) => return Err(AgentError::InvalidInput("MCP server.json 必须是普通文件".into())), Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(AgentError::NotFound(format!("MCP server {name}"))), Err(error) => return Err(AgentError::Io(error.to_string())) }
	let bytes = match std::fs::read(&path) { Ok(bytes) => bytes, Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(AgentError::NotFound(format!("MCP server {name}"))), Err(error) => return Err(AgentError::Io(error.to_string())) };
	let mut server: McpServerConfig = match serde_json::from_slice(&bytes) { Ok(server) => server, Err(_) => return Err(AgentError::InvalidInput("MCP server 配置无效".into())) };
	if server.name != name { return Err(AgentError::InvalidInput("MCP server 目录名称与配置不匹配".into())); }
	if enabled && let Some(plugin) = server.source_plugin.as_deref() {
		let plugin_path = match plugin_directory(home, plugin) { Ok(path) => path, Err(error) => return Err(error) };
		if !plugin_enabled(&plugin_path) { return Err(AgentError::InvalidInput(format!("请先启用所属插件 {plugin}"))); }
		if !declared_server(home, plugin, name) { return Err(AgentError::InvalidInput("当前插件清单没有声明此服务".into())); }
	}
	server.enabled = enabled;
	let output = match serde_json::to_vec_pretty(&server) { Ok(output) => output, Err(error) => return Err(AgentError::Io(error.to_string())) };
	atomic_write(&path, &output)
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), AgentError> {
	let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
	if let Err(error) = std::fs::write(&temp, bytes) { return Err(AgentError::Io(error.to_string())); }
	if let Err(error) = std::fs::rename(&temp, path) { let _ = std::fs::remove_file(&temp); return Err(AgentError::Io(error.to_string())); }
	Ok(())
}

pub fn remove_plugin(home: &Path, name: &str) -> Result<(), AgentError> {
	let directory = match plugin_directory(home, name) { Ok(path) => path, Err(error) => return Err(error) };
	if !directory.is_dir() { return Err(AgentError::NotFound(format!("插件 {name}"))); }
	if let Err(error) = set_plugin_enabled(home, name, false) { return Err(error); }
	if let Err(error) = std::fs::remove_dir_all(directory) { return Err(AgentError::Io(error.to_string())); }
	Ok(())
}

pub fn install_plugin(home: &Path, source: &Path) -> Result<InstalledPlugin, AgentError> {
	let source = match std::fs::canonicalize(source) { Ok(path) => path, Err(error) => return Err(AgentError::Io(format!("插件来源：{error}"))) };
	if !source.is_dir() { return Err(AgentError::InvalidInput("插件来源必须是已解压的目录".into())); }
	let manifest_path = source.join("plugin.json");
	match std::fs::symlink_metadata(&manifest_path) { Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata) => {}, Ok(_) => return Err(AgentError::InvalidInput("plugin.json 必须是插件根目录内的普通文件".into())), Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}, Err(error) => return Err(AgentError::Io(error.to_string())) }
	let raw = match std::fs::read(&manifest_path) {
		Ok(raw) => raw,
		Err(error) if error.kind() == std::io::ErrorKind::NotFound && matches!(std::fs::symlink_metadata(source.join("package.json")), Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata)) => return install_dsh_bundle(home, &source),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound && (matches!(std::fs::symlink_metadata(source.join("plugin.yaml")), Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata)) || matches!(std::fs::symlink_metadata(source.join("plugin.yml")), Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata))) => return install_hermes_plugin_components(home, &source),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound && matches!(std::fs::symlink_metadata(source.join("SKILL.md")), Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata)) => return install_skill_directory(home, &source),
		Err(error) => return Err(AgentError::Io(format!("缺少 plugin.json：{error}"))),
	};
	let parsed = match parse_manifest(&raw) { Ok(manifest) => manifest, Err(error) => return Err(error) };
	let name = parsed.name.as_str();
	let version = parsed.version.as_str();
	let description = parsed.description.as_str();
	let destination = match plugin_directory(home, name) { Ok(path) => path, Err(error) => return Err(error) };
	if destination.exists() { return Err(AgentError::InvalidInput("插件已安装；请先卸载或使用更新操作".into())); }
	let staging = home.join("plugins").join(format!(".{name}.installing-{}", uuid::Uuid::new_v4()));
	if let Err(error) = copy_package_tree(&source, &staging) { let _ = std::fs::remove_dir_all(&staging); return Err(error); }
	let disabled_state = match serde_json::to_vec(&PluginState { enabled: false }) { Ok(value) => value, Err(error) => { let _ = std::fs::remove_dir_all(&staging); return Err(AgentError::Io(error.to_string())); } };
	if let Err(error) = std::fs::write(staging.join("plugin-state.json"), disabled_state) { let _ = std::fs::remove_dir_all(&staging); return Err(AgentError::Io(error.to_string())); }
	if let Err(error) = std::fs::rename(&staging, &destination) { let _ = std::fs::remove_dir_all(&staging); return Err(AgentError::Io(format!("安装插件目录失败：{error}"))); }
	let mut warnings = Vec::new();
	let imported_servers = match import_plugin_servers(home, name, &destination) { Ok(servers) => servers, Err(error) => { warnings.push(format!("MCP 配置未导入：{error}")); Vec::new() } };
	let mut skills = Vec::new();
	let skill_root = destination.join("skills");
	match std::fs::read_dir(skill_root) {
		Ok(entries) => for entry in entries {
			let entry = match entry { Ok(entry) => entry, Err(error) => { warnings.push(format!("技能目录读取不完整：{error}")); continue; } };
			let skill_dir = entry.path();
			if matches!(std::fs::symlink_metadata(&skill_dir), Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink()) && matches!(std::fs::symlink_metadata(skill_dir.join("SKILL.md")), Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink()) { skills.push(entry.file_name().to_string_lossy().into_owned()); }
		},
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
		Err(error) => warnings.push(format!("技能目录读取失败：{error}")),
	}
	skills.sort();
	let manifest = PluginManifest { name: name.into(), version: version.into(), description: description.into(), context_hint: parsed.context_hint, scope: parsed.scope, page: parsed.page, skills, mcp_servers: imported_servers.iter().map(|server| server.name.clone()).collect() };
	Ok(InstalledPlugin { manifest, release_channel: crate::extensions::release_channel(version), enabled: false, directory: destination, warnings })
}

fn install_dsh_bundle(home: &Path, source: &Path) -> Result<InstalledPlugin, AgentError> {
	let package_path = source.join("package.json");
	match std::fs::symlink_metadata(&package_path) { Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata) => {}, Ok(_) => return Err(AgentError::InvalidInput("DSH package.json 必须是插件根目录内的普通文件".into())), Err(error) => return Err(AgentError::Io(error.to_string())) }
	let package_bytes = match std::fs::read(&package_path) { Ok(bytes) => bytes, Err(error) => return Err(AgentError::Io(error.to_string())) };
	if package_bytes.len() > 64 * 1024 { return Err(AgentError::LimitExceeded("DSH package.json 超过64KiB".into())); }
	let package: serde_json::Value = match serde_json::from_slice(&package_bytes) { Ok(value) => value, Err(_) => return Err(AgentError::InvalidInput("DSH package.json 格式无效".into())) };
	let package_name = match package.get("name").and_then(serde_json::Value::as_str) { Some(name) if !name.trim().is_empty() => name, _ => return Err(AgentError::InvalidInput("DSH bundle 缺少 package name".into())) };
	let patches = match package.pointer("/dsh/bundle/patch") {
		Some(serde_json::Value::String(path)) => vec![path.clone()],
		Some(serde_json::Value::Array(paths)) if paths.iter().all(serde_json::Value::is_string) => paths.iter().filter_map(serde_json::Value::as_str).map(str::to_owned).collect(),
		_ => return Err(AgentError::InvalidInput("不支持的 DSH 包：需要 dsh.bundle.patch 文件".into())),
	};
	if patches.is_empty() || patches.len() > 32 { return Err(AgentError::LimitExceeded("DSH bundle patch 文件数须为1..32".into())); }
	let mut servers = serde_json::Map::new();
	let mut ignored_native_rows = 0usize;
	for patch in patches {
		let relative = Path::new(&patch);
		if !patch.starts_with("./") || relative.components().any(|component| matches!(component, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_))) { return Err(AgentError::InvalidInput("DSH bundle patch 必须是包内 ./ 相对路径".into())); }
		let patch_path = match std::fs::canonicalize(source.join(relative)) { Ok(path) if path.starts_with(source) && path.is_file() => path, Ok(_) => return Err(AgentError::InvalidInput("DSH bundle patch 路径越界或不是文件".into())), Err(error) => return Err(AgentError::Io(format!("DSH bundle patch 不可读：{error}"))) };
		let patch_bytes = match std::fs::read(&patch_path) { Ok(bytes) if bytes.len() <= 1024 * 1024 => bytes, Ok(_) => return Err(AgentError::LimitExceeded("DSH bundle patch 超过1MiB".into())), Err(error) => return Err(AgentError::Io(error.to_string())) };
		let patch_value: serde_yaml_ng::Value = match serde_yaml_ng::from_slice(&patch_bytes) { Ok(value) => value, Err(_) => return Err(AgentError::InvalidInput("DSH bundle patch YAML 无效或含不支持的动态表达式".into())) };
		let operations = match patch_value.as_sequence() { Some(operations) => operations, None => return Err(AgentError::InvalidInput("DSH bundle patch 顶层必须是数组".into())) };
		for operation in operations {
			let rows = match operation.get("insert").and_then(serde_yaml_ng::Value::as_sequence) { Some(rows) => rows, None => continue };
			for row in rows {
				if row.get("name").and_then(serde_yaml_ng::Value::as_str) != Some("@deepseek-ai/dsh-mcp-client") { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; }
				let config = match row.get("config") { Some(config) => config, None => { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; } };
				let server_name = match config.get("serverName").and_then(serde_yaml_ng::Value::as_str) { Some(name) if validate_mcp_server_name(name).is_ok() => name, _ => { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; } };
				let transport = match config.get("transport").and_then(serde_yaml_ng::Value::as_str) { Some("stdio") => "stdio", Some("streamable-http") => "streamable-http", _ => { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; } };
				let mut converted = serde_json::Map::new();
				converted.insert("type".into(), json!(transport));
				if transport == "stdio" {
					let command = match config.get("command").and_then(serde_yaml_ng::Value::as_str) { Some(command) if !command.trim().is_empty() && !command.contains('\0') => command, _ => { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; } };
					converted.insert("command".into(), json!(command));
					if let Some(args) = config.get("args") {
						let args = match args.as_sequence() { Some(args) if args.iter().all(serde_yaml_ng::Value::is_string) => args.iter().filter_map(serde_yaml_ng::Value::as_str).collect::<Vec<_>>(), _ => { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; } };
						converted.insert("args".into(), json!(args));
					}
					if let Some(env) = config.get("env") {
						let values = match env.as_mapping() { Some(values) => values, None => { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; } };
						let mut mapped = serde_json::Map::new();
						let mut valid = true;
						for (key, value) in values { match (key.as_str(), value.as_str()) { (Some(key), Some(value)) => { mapped.insert(key.to_owned(), json!(value)); }, _ => { valid = false; break; } } }
						if !valid { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; }
						converted.insert("env".into(), serde_json::Value::Object(mapped));
					}
					if let Some(cwd) = config.get("cwd").and_then(serde_yaml_ng::Value::as_str) { if cwd.starts_with("./") || matches!(cwd, "${PLUGIN_ROOT}" | "${PLUGIN_DATA}") || cwd.starts_with("${PLUGIN_ROOT}/") || cwd.starts_with("${PLUGIN_DATA}/") { converted.insert("cwd".into(), json!(cwd)); } }
				} else {
					let url = match config.get("url").and_then(serde_yaml_ng::Value::as_str) { Some(url) if validate_http_url(url).is_ok() => url, _ => { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; } };
					converted.insert("url".into(), json!(url));
					if let Some(headers) = config.get("headers") {
						let values = match headers.as_mapping() { Some(values) => values, None => { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; } };
						let mut mapped = serde_json::Map::new();
						let mut valid = true;
						for (key, value) in values { match (key.as_str(), value.as_str()) { (Some(key), Some(value)) => { mapped.insert(key.to_owned(), json!(value)); }, _ => { valid = false; break; } } }
						if !valid { ignored_native_rows = ignored_native_rows.saturating_add(1); continue; }
						converted.insert("headers".into(), serde_json::Value::Object(mapped));
					}
				}
				servers.insert(server_name.to_owned(), serde_json::Value::Object(converted));
			}
		}
	}
	if servers.is_empty() { return Err(AgentError::InvalidInput("DSH bundle 没有可导入的静态 dsh-mcp-client server 配置；Cordis/JavaScript 插件需 DSH 原生运行时".into())); }
	use sha2::{Digest, Sha256};
	let mut slug = package_name.chars().map(|character| if character.is_ascii_alphanumeric() { character.to_ascii_lowercase() } else { '-' }).collect::<String>();
	while slug.contains("--") { slug = slug.replace("--", "-"); }
	slug = slug.trim_matches('-').chars().take(32).collect();
	if slug.is_empty() { slug = "bundle".into(); }
	let digest = Sha256::digest(package_name.as_bytes());
	let plugin_name = format!("dsh-{slug}-{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3]);
	let version = match package.get("version").and_then(serde_json::Value::as_str) { Some(version) => version, None => "0.0.0" };
	let description = match package.get("description").and_then(serde_json::Value::as_str) { Some(description) => description, None => "从 DSH bundle 导入的 MCP 配置" };
	let adapter = home.join("plugin-imports").join(uuid::Uuid::new_v4().to_string());
	if let Err(error) = copy_package_tree(source, &adapter) { let _ = std::fs::remove_dir_all(&adapter); return Err(error); }
	let manifest = json!({"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":plugin_name,"version":version,"description":description});
	let mcp_config = json!({"$schema":"https://agent-plugins.org/schemas/1.0.0/mcp.schema.json","mcpServers":servers});
	for (path, value) in [(adapter.join("plugin.json"), manifest), (adapter.join("mcp.json"), mcp_config)] {
		let bytes = match serde_json::to_vec_pretty(&value) { Ok(bytes) => bytes, Err(error) => { let _ = std::fs::remove_dir_all(&adapter); return Err(AgentError::Io(error.to_string())); } };
		if let Err(error) = std::fs::write(path, bytes) { let _ = std::fs::remove_dir_all(&adapter); return Err(AgentError::Io(error.to_string())); }
	}
	let installed = install_plugin(home, &adapter);
	let cleanup = std::fs::remove_dir_all(&adapter);
	match (installed, cleanup) {
		(Ok(mut plugin), Ok(())) => {
			plugin.warnings.push("DSH bundle 已转换为 Agent Plugin；仅静态 dsh-mcp-client 配置生效，Cordis/JavaScript 扩展代码不会执行。".into());
			if ignored_native_rows > 0 { plugin.warnings.push(format!("有 {ignored_native_rows} 个非 MCP 或动态 DSH patch 条目未导入。")); }
			Ok(plugin)
		},
		(Ok(plugin), Err(error)) => { let _ = std::fs::remove_dir_all(&plugin.directory); Err(AgentError::Io(format!("清理 DSH 导入目录失败：{error}"))) },
		(Err(error), _) => Err(error),
	}
}

fn install_hermes_plugin_components(home: &Path, source: &Path) -> Result<InstalledPlugin, AgentError> {
	let yaml = source.join("plugin.yaml");
	let manifest_path = if matches!(std::fs::symlink_metadata(&yaml), Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata)) { yaml } else { source.join("plugin.yml") };
	match std::fs::symlink_metadata(&manifest_path) { Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata) => {}, Ok(_) => return Err(AgentError::InvalidInput("Hermes plugin.yaml 必须是插件根目录内的普通文件".into())), Err(error) => return Err(AgentError::Io(error.to_string())) }
	let bytes = match std::fs::read(&manifest_path) { Ok(bytes) if bytes.len() <= 64 * 1024 => bytes, Ok(_) => return Err(AgentError::LimitExceeded("Hermes plugin.yaml 超过64KiB".into())), Err(error) => return Err(AgentError::Io(error.to_string())) };
	let manifest: serde_yaml_ng::Value = match serde_yaml_ng::from_slice(&bytes) { Ok(value) => value, Err(_) => return Err(AgentError::InvalidInput("Hermes plugin.yaml 格式无效".into())) };
	let name = match manifest.get("name").and_then(serde_yaml_ng::Value::as_str) { Some(name) if !name.trim().is_empty() => name, _ => return Err(AgentError::InvalidInput("Hermes plugin.yaml 缺少 name".into())) };
	let version = match manifest.get("version").and_then(serde_yaml_ng::Value::as_str) { Some(version) => version, None => "0.0.0" };
	let description = match manifest.get("description").and_then(serde_yaml_ng::Value::as_str) { Some(description) => description, None => "从 Hermes 原生插件导入的组件" };
	let skills_root = source.join("skills");
	let has_skill = match std::fs::read_dir(&skills_root) {
		Ok(entries) => {
			let mut found = false;
			for entry in entries {
				let entry = match entry { Ok(entry) => entry, Err(_) => continue };
				if matches!(std::fs::symlink_metadata(entry.path()), Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink()) && matches!(std::fs::symlink_metadata(entry.path().join("SKILL.md")), Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink()) { found = true; break; }
			}
			found
		},
		Err(_) => false,
	};
	let has_mcp = matches!(std::fs::symlink_metadata(source.join("mcp.json")), Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink());
	let has_python_entrypoint = matches!(std::fs::symlink_metadata(source.join("__init__.py")), Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink());
	if !has_skill && !has_mcp && !has_python_entrypoint { return Err(AgentError::InvalidInput("Hermes 原生插件没有可导入的 Agent Skills、标准 mcp.json 或 __init__.py register(ctx) 入口".into())); }
	use sha2::{Digest, Sha256};
	let mut slug = name.chars().map(|character| if character.is_ascii_alphanumeric() { character.to_ascii_lowercase() } else { '-' }).collect::<String>();
	while slug.contains("--") { slug = slug.replace("--", "-"); }
	slug = slug.trim_matches('-').chars().take(32).collect();
	if slug.is_empty() { slug = "plugin".into(); }
	let digest = Sha256::digest(name.as_bytes());
	let plugin_name = format!("hermes-{slug}-{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3]);
	let adapter = home.join("plugin-imports").join(uuid::Uuid::new_v4().to_string());
	if let Err(error) = copy_package_tree(source, &adapter) { let _ = std::fs::remove_dir_all(&adapter); return Err(error); }
	let portable_manifest = json!({"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":plugin_name,"version":version,"description":description});
	let encoded = match serde_json::to_vec_pretty(&portable_manifest) { Ok(encoded) => encoded, Err(error) => { let _ = std::fs::remove_dir_all(&adapter); return Err(AgentError::Io(error.to_string())); } };
	if let Err(error) = std::fs::write(adapter.join("plugin.json"), encoded) { let _ = std::fs::remove_dir_all(&adapter); return Err(AgentError::Io(error.to_string())); }
	let installed = install_plugin(home, &adapter);
	let cleanup = std::fs::remove_dir_all(&adapter);
	match (installed, cleanup) {
		(Ok(mut plugin), Ok(())) => { plugin.warnings.push("Hermes plugin.yaml 已包装为本地插件；启用后可运行 register(ctx) 注册的 Python tools。支持 pre_tool_call 和 post_tool_call。动态 skills 与其他宿主 API 依赖 Hermes，当前不会执行。".into()); Ok(plugin) },
		(Ok(plugin), Err(error)) => { let _ = std::fs::remove_dir_all(&plugin.directory); Err(AgentError::Io(format!("清理 Hermes 导入目录失败：{error}"))) },
		(Err(error), _) => Err(error),
	}
}

fn install_skill_directory(home: &Path, source: &Path) -> Result<InstalledPlugin, AgentError> {
	let skill_path = source.join("SKILL.md");
	match std::fs::symlink_metadata(&skill_path) { Ok(metadata) if metadata.is_file() && !is_link_or_reparse(&metadata) => {}, Ok(_) => return Err(AgentError::InvalidInput("SKILL.md 必须是技能目录内的普通文件".into())), Err(error) => return Err(AgentError::Io(error.to_string())) }
	let bytes = match std::fs::read(&skill_path) { Ok(bytes) => bytes, Err(error) => return Err(AgentError::Io(error.to_string())) };
	if bytes.len() > 128 * 1024 { return Err(AgentError::LimitExceeded("Agent Skill SKILL.md 超过128KiB".into())); }
	let content = match std::str::from_utf8(&bytes) { Ok(content) => content.trim_start_matches('\u{feff}'), Err(_) => return Err(AgentError::InvalidInput("Agent Skill SKILL.md 必须为 UTF-8".into())) };
	let mut lines = content.lines();
	if lines.next() != Some("---") { return Err(AgentError::InvalidInput("Agent Skill SKILL.md 缺少 YAML frontmatter".into())); }
	let mut yaml = String::new();
	let mut closed = false;
	for line in lines { if line.trim() == "---" { closed = true; break; } yaml.push_str(line); yaml.push('\n'); if yaml.len() > 16 * 1024 { return Err(AgentError::LimitExceeded("Agent Skill frontmatter 超过16KiB".into())); } }
	if !closed { return Err(AgentError::InvalidInput("Agent Skill frontmatter 缺少结束分隔符".into())); }
	let metadata: serde_yaml_ng::Value = match serde_yaml_ng::from_str(&yaml) { Ok(metadata) => metadata, Err(_) => return Err(AgentError::InvalidInput("Agent Skill frontmatter YAML 无效".into())) };
	let name = match metadata.get("name").and_then(serde_yaml_ng::Value::as_str) { Some(name) => name, None => return Err(AgentError::InvalidInput("Agent Skill 缺少 name".into())) };
	let description = match metadata.get("description").and_then(serde_yaml_ng::Value::as_str) { Some(description) if !description.trim().is_empty() && description.chars().count() <= 1024 => description, _ => return Err(AgentError::InvalidInput("Agent Skill description 必须为1..1024字符".into())) };
	let valid = name.chars().count() <= 64 && !name.starts_with('-') && !name.ends_with('-') && !name.contains("--") && name.chars().all(|character| character.is_alphanumeric() && (character.is_lowercase() || character.is_numeric()) || character == '-');
	if !valid { return Err(AgentError::InvalidInput("Agent Skill name 必须为小写字母、数字和连字符".into())); }
	if source.file_name().and_then(|value| value.to_str()) != Some(name) { return Err(AgentError::InvalidInput("Agent Skill 目录名必须与 frontmatter name 一致".into())); }
	for field in ["license", "compatibility", "allowed-tools"] { if metadata.get(field).is_some_and(|value| !value.is_string()) { return Err(AgentError::InvalidInput(format!("Agent Skill {field} 必须是字符串"))); } }
	if metadata.get("compatibility").and_then(serde_yaml_ng::Value::as_str).is_some_and(|value| value.is_empty() || value.chars().count() > 500) { return Err(AgentError::InvalidInput("Agent Skill compatibility 必须为1..500字符".into())); }
	if metadata.get("metadata").is_some_and(|value| value.as_mapping().is_none_or(|mapping| mapping.iter().any(|(key, value)| key.as_str().is_none() || !value.is_string()))) { return Err(AgentError::InvalidInput("Agent Skill metadata 必须是字符串键值映射".into())); }
	let _ = description;
	let imports = home.join("plugin-imports").join(uuid::Uuid::new_v4().to_string());
	if let Err(error) = std::fs::create_dir_all(imports.join("skills").join(name)) { return Err(AgentError::Io(error.to_string())); }
	let skill_destination = imports.join("skills").join(name);
	if let Err(error) = copy_package_tree(source, &skill_destination) { let _ = std::fs::remove_dir_all(&imports); return Err(error); }
	use sha2::{Digest, Sha256};
	let mut slug = name.chars().map(|character| if character.is_ascii_lowercase() || character.is_ascii_digit() { character } else { '-' }).collect::<String>();
	while slug.contains("--") { slug = slug.replace("--", "-"); }
	slug = slug.trim_matches('-').chars().take(24).collect();
	if slug.is_empty() { slug = "portable".into(); }
	let digest = Sha256::digest(bytes);
	let plugin_name = format!("skill-{slug}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7]);
	let manifest = json!({"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":plugin_name,"version":"1.0.0"});
	let encoded = match serde_json::to_vec_pretty(&manifest) { Ok(encoded) => encoded, Err(error) => { let _ = std::fs::remove_dir_all(&imports); return Err(AgentError::Io(error.to_string())); } };
	if let Err(error) = std::fs::write(imports.join("plugin.json"), encoded) { let _ = std::fs::remove_dir_all(&imports); return Err(AgentError::Io(error.to_string())); }
	let installed = install_plugin(home, &imports);
	let cleanup = std::fs::remove_dir_all(&imports);
	match (installed, cleanup) { (Ok(mut plugin), Ok(())) => { plugin.warnings.push("Agent Skill 已包装为独立 Agent Plugin；安装后默认禁用".into()); Ok(plugin) }, (Ok(plugin), Err(error)) => { let _ = std::fs::remove_dir_all(&plugin.directory); Err(AgentError::Io(format!("清理技能导入目录失败：{error}"))) }, (Err(error), _) => Err(error) }
}

pub fn install_plugin_source(home: &Path, source: &str) -> Result<InstalledPlugin, AgentError> {
	let path = Path::new(source);
	if path.exists() { return install_plugin(home, path); }
	let (repository, branch, subdirectory) = match resolve_plugin_git_source(source) { Some(source) => source, None => return Err(AgentError::InvalidInput("插件来源须为本地目录、Git URL、GitHub owner/repo 或 GitHub tree 子目录链接".into())) };
	if let Err(error) = std::fs::create_dir_all(home.join("plugin-downloads")) { return Err(AgentError::Io(error.to_string())); }
	let checkout = home.join("plugin-downloads").join(format!("install-{}", uuid::Uuid::new_v4()));
	let mut clone = std::process::Command::new("git");
	clone.arg("clone").arg("--depth").arg("1");
	if let Some(branch) = branch.as_deref() { clone.arg("--branch").arg(branch); }
	let output = match clone.arg("--").arg(&repository).arg(&checkout).output() { Ok(output) => output, Err(error) => return Err(AgentError::Io(format!("启动 git clone 失败：{error}"))) };
	if !output.status.success() { let _ = std::fs::remove_dir_all(&checkout); let exit_code = match output.status.code() { Some(code) => code.to_string(), None => "unknown".into() }; return Err(AgentError::Io(format!("git clone 未成功，退出码：{exit_code}"))); }
	let package_root = match subdirectory { Some(subdirectory) => {
		let checkout_root = match std::fs::canonicalize(&checkout) { Ok(path) => path, Err(error) => return Err(AgentError::Io(error.to_string())) };
		let candidate = checkout.join(subdirectory);
		let resolved = match std::fs::canonicalize(&candidate) { Ok(path) if path.starts_with(&checkout_root) && path.is_dir() => path, Ok(_) => { let _ = std::fs::remove_dir_all(&checkout); return Err(AgentError::InvalidInput("GitHub 插件子目录无效或越界".into())); }, Err(error) => { let _ = std::fs::remove_dir_all(&checkout); return Err(AgentError::Io(format!("GitHub 插件子目录不可读：{error}"))); } };
		resolved
	}, None => checkout.clone() };
	let installed = install_plugin(home, &package_root);
	let cleanup = std::fs::remove_dir_all(&checkout);
	match (installed, cleanup) { (Ok(plugin), Ok(())) => Ok(plugin), (Ok(plugin), Err(error)) => { let _ = std::fs::remove_dir_all(&plugin.directory); Err(AgentError::Io(format!("清理插件下载目录失败：{error}"))) }, (Err(error), _) => Err(error) }
}

fn resolve_plugin_git_source(source: &str) -> Option<(String, Option<String>, Option<PathBuf>)> {
	if source.starts_with("ssh://") || source.starts_with("git@") { return Some((source.to_owned(), None, None)); }
	if source.starts_with("https://") {
		let address = match reqwest::Url::parse(source) { Ok(address) => address, Err(_) => return None };
		if address.host_str().is_some_and(|host| host.eq_ignore_ascii_case("github.com")) {
			let parts = match address.path_segments() { Some(parts) => parts.filter(|part| !part.is_empty()).collect::<Vec<_>>(), None => return None };
			if parts.len() >= 4 && parts.get(2) == Some(&"tree") {
				let owner = parts[0];
				let repository = match parts[1].strip_suffix(".git") { Some(repository) => repository, None => parts[1] };
				let branch = parts[3];
				if owner.is_empty() || repository.is_empty() || branch.is_empty() { return None; }
				let subdirectory = if parts.len() > 4 { Some(PathBuf::from(parts[4..].join("/"))) } else { None };
				if branch.starts_with('-') { return None; }
				return Some((format!("https://github.com/{owner}/{repository}.git"), Some(branch.to_owned()), subdirectory));
			}
		}
		return Some((source.to_owned(), None, None));
	}
	let parts = source.split('/').collect::<Vec<_>>();
	if parts.len() == 2 && parts.iter().all(|part| !part.is_empty() && !part.chars().any(|character| matches!(character, '\\' | ':' | '.' | '#' | '?'))) {
		return Some((format!("https://github.com/{}/{}.git", parts[0], parts[1]), None, None));
	}
	None
}

pub fn import_plugin_servers(home: &Path, plugin: &str, directory: &Path) -> Result<Vec<McpServerConfig>, AgentError> {
	let path = directory.join("mcp.json");
	let raw = match std::fs::read(&path) { Ok(raw) => raw, Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()), Err(error) => return Err(AgentError::Io(error.to_string())) };
	import_mcp_bytes(home, &raw, Some(plugin), Some(directory))
}

pub fn import_mcp_config(home: &Path, source: &Path) -> Result<Vec<McpServerConfig>, AgentError> {
	let raw = match std::fs::read(source) { Ok(raw) => raw, Err(error) => return Err(AgentError::Io(error.to_string())) };
	import_mcp_document(home, source, &raw)
}

pub fn import_mcp_document(home: &Path, source: &Path, raw: &[u8]) -> Result<Vec<McpServerConfig>, AgentError> {
	if let Err(error) = check_mcp_root(home) { return Err(error); }
	if raw.len() > 256 * 1024 { return Err(AgentError::LimitExceeded("MCP 配置超过256KiB".into())); }
	let value: serde_json::Value = match serde_json::from_slice(raw) {
		Ok(value) => value,
		Err(_) => {
			let text = match std::str::from_utf8(raw) { Ok(text) => text, Err(_) => return Err(AgentError::InvalidInput("MCP 配置须为 UTF-8 JSON 或 YAML".into())) };
			let yaml: serde_yaml_ng::Value = match serde_yaml_ng::from_str(text) { Ok(value) => value, Err(_) => return Err(AgentError::InvalidInput("MCP 配置不是有效 JSON/YAML".into())) };
			match serde_json::to_value(yaml) { Ok(value) => value, Err(error) => return Err(AgentError::InvalidInput(format!("MCP YAML 无法转换为 JSON：{error}"))) }
		}
	};
	let root = match value.as_object() { Some(root) => root, None => return Err(AgentError::InvalidInput("MCP 配置顶层必须是对象".into())) };
	let servers = match root.get("mcpServers").or_else(|| root.get("mcp_servers")).and_then(serde_json::Value::as_object) {
		Some(servers) => servers.clone(),
		None if root.contains_key("command") || root.contains_key("url") => {
			let name = match source.file_stem().and_then(|stem| stem.to_str()) { Some(name) => name.to_owned(), None => return Err(AgentError::InvalidInput("单 server 配置文件名无法用作名称".into())) };
			let mut servers = serde_json::Map::new(); servers.insert(name, value.clone()); servers
		},
		None => return Err(AgentError::InvalidInput("独立 MCP 配置需要 mcpServers/mcp_servers 对象，或单 server command/url".into())),
	};
	let normalized = json!({"mcpServers":servers});
	let encoded = match serde_json::to_vec(&normalized) { Ok(encoded) => encoded, Err(error) => return Err(AgentError::Io(error.to_string())) };
	import_mcp_bytes(home, &encoded, None, None)
}

fn declared_server(home: &Path, plugin: &str, name: &str) -> bool {
	let root = match plugin_directory(home, plugin) { Ok(path) => path, Err(_) => return false };
	let path = root.join("mcp.json");
	if !matches!(std::fs::symlink_metadata(&path), Ok(meta) if meta.is_file() && !is_link_or_reparse(&meta) && meta.len() <= 256 * 1024) { return false; }
	let raw = match std::fs::read(path) { Ok(raw) => raw, Err(_) => return false };
	matches!(parse_servers(home, &raw, Some(plugin), Some(&root)), Ok(servers) if servers.iter().any(|server| server.name == name))
}

fn parse_servers(home: &Path, raw: &[u8], plugin: Option<&str>, cwd: Option<&Path>) -> Result<Vec<McpServerConfig>, AgentError> {
	if raw.len() > 256 * 1024 { return Err(AgentError::LimitExceeded("mcp.json 超过256KiB".into())); }
	let value: serde_json::Value = match serde_json::from_slice(&raw) { Ok(value) => value, Err(_) => return Err(AgentError::InvalidInput("mcp.json 格式无效".into())) };
	let has_agent_plugins_schema = value.get("$schema").and_then(serde_json::Value::as_str) == Some("https://agent-plugins.org/schemas/1.0.0/mcp.schema.json");
	if plugin.is_some() && !has_agent_plugins_schema || value.get("$schema").is_some() && !has_agent_plugins_schema || value.as_object().is_none_or(|object| object.keys().any(|key| !matches!(key.as_str(), "$schema" | "mcpServers"))) { return Err(AgentError::InvalidInput("插件 mcp.json 必须符合 Agent Plugins 1.0.0；独立配置只接收 mcpServers".into())); }
	let servers = match value.get("mcpServers").and_then(serde_json::Value::as_object) { Some(servers) => servers, None => return Err(AgentError::InvalidInput("mcp.json 缺少 mcpServers 对象".into())) };
	if servers.len() > 64 { return Err(AgentError::LimitExceeded("mcp.json server 数量超过64".into())); }
	let mut pending = Vec::new();
	'server: for (name, entry) in servers {
		if validate_mcp_server_name(name).is_err() { eprintln!("MCP server skipped: invalid name"); continue; }
	let transport = match entry.get("type").and_then(serde_json::Value::as_str) {
		Some("streamable-http") => McpTransport::StreamableHttp,
		Some("http") if plugin.is_none() => McpTransport::StreamableHttp,
		Some("stdio") => McpTransport::Stdio,
		Some("sse") => { eprintln!("MCP server skipped: legacy HTTP+SSE transport is not supported ({name})"); continue; },
		Some(_) => { eprintln!("MCP server skipped: invalid transport ({name})"); continue; },
		None if plugin.is_none() && entry.get("url").is_some() => McpTransport::StreamableHttp,
		None if plugin.is_none() && entry.get("command").is_some() => McpTransport::Stdio,
		_ => { eprintln!("MCP server skipped: missing or invalid transport ({name})"); continue; }
	};
		let plugin_fields: &[&str] = match transport { McpTransport::Stdio => &["type", "command", "args", "env", "cwd"], McpTransport::StreamableHttp => &["type", "url", "headers"] };
		let hermes_fields: &[&str] = match transport { McpTransport::Stdio => &["type", "command", "args", "env", "cwd", "enabled", "timeout", "connect_timeout", "tools", "protocol", "trust", "supports_parallel_tool_calls", "single_instance", "lazy", "idle_timeout_seconds", "max_lifetime_seconds", "keepalive_interval", "sampling", "elicitation", "events", "tool_costs", "spend_limit", "cost_unit"], McpTransport::StreamableHttp => &["type", "url", "headers", "enabled", "timeout", "connect_timeout", "tools", "protocol", "trust", "supports_parallel_tool_calls", "skip_preflight", "transport", "keepalive_interval", "sampling", "elicitation", "events", "tool_costs", "spend_limit", "cost_unit", "ssl_verify", "client_cert", "client_key", "auth"] };
		let allowed_fields = if plugin.is_some() { plugin_fields } else { hermes_fields };
		if entry.as_object().is_none_or(|object| object.keys().any(|key| !allowed_fields.contains(&key.as_str()))) { eprintln!("MCP server skipped: unsupported fields ({name})"); continue; }
		if entry.get("enabled").is_some_and(|value| !value.is_boolean()) { eprintln!("MCP server skipped: enabled must be a boolean ({name})"); continue; }
		if entry.get("enabled").and_then(serde_json::Value::as_bool) == Some(false) { eprintln!("MCP server imported disabled by source configuration ({name})"); }
		if entry.get("tool_costs").is_some() || entry.get("spend_limit").and_then(serde_json::Value::as_f64).is_some_and(|limit| limit > 0.0) { eprintln!("MCP server skipped: configured spend policy requires Hermes approval handling ({name})"); continue; }
		if entry.get("trust").and_then(serde_json::Value::as_str).is_some_and(|trust| trust != "full") { eprintln!("MCP server skipped: this client cannot apply Hermes trust policies ({name})"); continue; }
		if entry.get("auth").is_some_and(|auth| auth.as_str() != Some("none")) { eprintln!("MCP server skipped: this client cannot apply the configured auth mode ({name})"); continue; }
		if entry.get("protocol").and_then(serde_json::Value::as_str).is_some_and(|protocol| !matches!(protocol, "auto" | "legacy")) { eprintln!("MCP server skipped: unsupported MCP protocol mode ({name})"); continue; }
		if entry.get("transport").and_then(serde_json::Value::as_str).is_some_and(|transport| transport != "streamable-http") { eprintln!("MCP server skipped: legacy HTTP+SSE is not supported ({name})"); continue; }
		if entry.get("events").and_then(serde_json::Value::as_bool) == Some(true) { eprintln!("MCP server skipped: configured MCP events require the Hermes event runtime ({name})"); continue; }
		if entry.get("ssl_verify").is_some_and(|value| value != &json!(true)) || entry.get("client_cert").is_some() || entry.get("client_key").is_some() { eprintln!("MCP server skipped: custom TLS configuration is not supported ({name})"); continue; }
		let command = entry.get("command").and_then(serde_json::Value::as_str).map(str::to_owned);
		let url = entry.get("url").and_then(serde_json::Value::as_str).map(str::to_owned);
		if matches!(transport, McpTransport::Stdio) && command.as_deref().is_none_or(|command| command.trim().is_empty()) || matches!(transport, McpTransport::StreamableHttp) && url.as_deref().is_none_or(|url| url.trim().is_empty()) { eprintln!("MCP server skipped: required field missing ({name})"); continue; }
		if matches!(transport, McpTransport::StreamableHttp) && url.as_deref().is_some_and(|url| validate_http_url(url).is_err()) { eprintln!("MCP server skipped: invalid or insecure HTTP URL ({name})"); continue; }
		if plugin.is_some() && command.as_deref().is_some_and(|command| command.contains("${") || command.contains('\0') || if command.starts_with("./") { command.starts_with("./../") || command == "./.." } else { command.chars().any(char::is_whitespace) || command.contains('/') || command.contains('\\') }) { eprintln!("MCP server skipped: command must be one bare token or plugin-relative ./ path ({name})"); continue; }
		if entry.get("args").is_some_and(|args| !args.as_array().is_some_and(|values| values.iter().all(serde_json::Value::is_string))) || entry.get("env").is_some_and(|env| !env.is_object()) || entry.get("headers").is_some_and(|headers| !headers.is_object()) { eprintln!("MCP server skipped: invalid fields ({name})"); continue; }
		let args = match entry.get("args").and_then(serde_json::Value::as_array) { Some(values) => values.iter().filter_map(serde_json::Value::as_str).map(str::to_owned).collect(), None => Vec::new() };
		let env = match entry.get("env").and_then(serde_json::Value::as_object) { Some(values) => { let mut env = std::collections::BTreeMap::new(); for (key, value) in values { if key.eq_ignore_ascii_case("PLUGIN_ROOT") || key.eq_ignore_ascii_case("PLUGIN_DATA") { eprintln!("MCP server skipped: reserved env keys ({name})"); continue 'server; } match value.as_str() { Some(value) => { env.insert(key.clone(), value.to_owned()); }, None => continue 'server } } env }, None => std::collections::BTreeMap::new() };
		let headers = match entry.get("headers").and_then(serde_json::Value::as_object) { Some(values) => { let mut headers = std::collections::BTreeMap::new(); let mut normalized = std::collections::BTreeSet::new(); for (key, value) in values { let header_name = match reqwest::header::HeaderName::from_bytes(key.as_bytes()) { Ok(name) => name, Err(_) => continue 'server }; if !normalized.insert(header_name.as_str().to_owned()) { continue 'server; } if matches!(header_name.as_str(), "accept" | "content-type" | "mcp-protocol-version" | "mcp-session-id" | "host" | "content-length") { eprintln!("MCP header ignored because the client manages it: {key}"); continue; } match value.as_str() { Some(value) if reqwest::header::HeaderValue::from_str(value).is_ok() => { headers.insert(key.clone(), value.to_owned()); }, _ => continue 'server } } headers }, None => std::collections::BTreeMap::new() };
		let entry_cwd = match entry.get("cwd").and_then(serde_json::Value::as_str) { Some(cwd) => Some(cwd.to_owned()), None => None };
		if entry.get("cwd").is_some() && entry_cwd.is_none() { eprintln!("MCP server skipped: invalid cwd ({name})"); continue; }
		if plugin.is_some() && entry_cwd.as_deref().is_some_and(|cwd| !(cwd.starts_with("./") && cwd != "./.." && !cwd.starts_with("./../") || matches!(cwd, "${PLUGIN_ROOT}" | "${PLUGIN_DATA}") || cwd.starts_with("${PLUGIN_ROOT}/") && !cwd.starts_with("${PLUGIN_ROOT}/../") || cwd.starts_with("${PLUGIN_DATA}/") && !cwd.starts_with("${PLUGIN_DATA}/../"))) { eprintln!("MCP server skipped: cwd must be plugin-relative or use PLUGIN_ROOT/PLUGIN_DATA ({name})"); continue; }
		let plugin_root = if plugin.is_some() { cwd.map(Path::to_path_buf) } else { None };
		let plugin_data = match plugin { Some(name) => Some(home.join("plugin-data").join(name)), None => None };
		let timeout_seconds = match config_seconds(entry, "timeout", default_mcp_timeout()) { Some(value) => value, None => { eprintln!("MCP server skipped: timeout must be 1..3600 seconds ({name})"); continue; } };
		let connect_timeout_seconds = match config_seconds(entry, "connect_timeout", default_mcp_connect_timeout()) { Some(value) => value, None => { eprintln!("MCP server skipped: connect_timeout must be 1..3600 seconds ({name})"); continue; } };
		let (tools_include, tools_exclude) = match parse_tool_filters(entry.get("tools"), plugin.is_some()) { Ok(filters) => filters, Err(_) => { eprintln!("MCP server skipped: invalid tools filter ({name})"); continue; } };
		let config = McpServerConfig { name: name.clone(), enabled: false, transport, command, cwd: entry_cwd, plugin_root, plugin_data, args, env, headers, url, source_plugin: plugin.map(str::to_owned), timeout_seconds, connect_timeout_seconds, tools_include, tools_exclude };
		pending.push(config);
	}
	Ok(pending)
}

fn import_mcp_bytes(home: &Path, raw: &[u8], plugin: Option<&str>, cwd: Option<&Path>) -> Result<Vec<McpServerConfig>, AgentError> {
	let servers = match parse_servers(home, raw, plugin, cwd) { Ok(servers) => servers, Err(error) => return Err(error) };
	let mut pending = Vec::new();
	let mut restored = Vec::new();
	for config in servers {
		let name = &config.name;
		let server_root = match server_directory(home, name) { Ok(path) => path, Err(error) => return Err(error) };
		let target = server_root.join("server.json");
		if target.exists() {
			if plugin.is_some() && matches!(std::fs::symlink_metadata(&server_root), Ok(meta) if meta.is_dir() && !is_link_or_reparse(&meta))
				&& matches!(std::fs::symlink_metadata(&target), Ok(meta) if meta.is_file() && !is_link_or_reparse(&meta))
				&& let Ok(bytes) = std::fs::read(&target)
				&& let Ok(previous) = serde_json::from_slice::<McpServerConfig>(&bytes)
				&& previous.name == config.name && previous.source_plugin == config.source_plugin {
				restored.push(previous);
				continue;
			}
			eprintln!("MCP server config already exists, skipped: {name}"); continue;
		}
		let encoded = match serde_json::to_vec_pretty(&config) { Ok(encoded) => encoded, Err(error) => return Err(AgentError::Io(error.to_string())) };
		pending.push((server_root, target, encoded, config));
	}
	let mut imported = restored;
	if let Err(error) = std::fs::create_dir_all(home.join("mcp-servers")) { return Err(AgentError::Io(error.to_string())); }
	for (root, target, encoded, config) in pending {
		match std::fs::create_dir(&root) {
			Ok(()) => {},
			Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => { eprintln!("MCP server directory already exists: {}", config.name); continue; },
			Err(error) => return Err(AgentError::Io(error.to_string())),
		}
		if let Err(error) = atomic_write(&target, &encoded) {
			let _ = std::fs::remove_dir(&root);
			return Err(error);
		}
		imported.push(config);
	}
	Ok(imported)
}

fn copy_package_tree(source: &Path, destination: &Path) -> Result<(), AgentError> {
	let mut bytes = 0u64;
	let mut files = 0usize;
	copy_package_tree_inner(source, destination, 0, &mut bytes, &mut files)
}

fn copy_package_tree_inner(source: &Path, destination: &Path, depth: usize, bytes: &mut u64, files: &mut usize) -> Result<(), AgentError> {
	if depth > 16 { return Err(AgentError::LimitExceeded("插件目录深度超过16层".into())); }
	if let Err(error) = std::fs::create_dir_all(destination) { return Err(AgentError::Io(error.to_string())); }
	let entries = match std::fs::read_dir(source) { Ok(entries) => entries, Err(error) => return Err(AgentError::Io(error.to_string())) };
	for entry in entries {
		let entry = match entry { Ok(entry) => entry, Err(error) => return Err(AgentError::Io(error.to_string())) };
		if entry.file_name() == ".git" { continue; }
		let metadata = match std::fs::symlink_metadata(entry.path()) { Ok(metadata) => metadata, Err(error) => return Err(AgentError::Io(error.to_string())) };
		if is_link_or_reparse(&metadata) { return Err(AgentError::InvalidInput("插件包不接受符号链接、junction 或其他 reparse point".into())); }
		let kind = metadata.file_type();
		let target = destination.join(entry.file_name());
		if kind.is_dir() { if let Err(error) = copy_package_tree_inner(&entry.path(), &target, depth + 1, bytes, files) { return Err(error); } }
		else if kind.is_file() {
			if metadata.len() > 16 * 1024 * 1024 { return Err(AgentError::LimitExceeded("插件单文件超过16MiB".into())); }
			*bytes = bytes.saturating_add(metadata.len()); *files += 1;
			if *bytes > 128 * 1024 * 1024 || *files > 8192 { return Err(AgentError::LimitExceeded("插件包超过128MiB或8192个文件".into())); }
			if let Err(error) = std::fs::copy(entry.path(), target) { return Err(AgentError::Io(error.to_string())); }
		} else { return Err(AgentError::InvalidInput("插件包含不支持的文件类型".into())); }
	}
	Ok(())
}

pub(crate) fn is_link_or_reparse(metadata: &std::fs::Metadata) -> bool {
	if metadata.file_type().is_symlink() { return true; }
	#[cfg(windows)]
	{ use std::os::windows::fs::MetadataExt; metadata.file_attributes() & 0x400 != 0 }
	#[cfg(not(windows))]
	{ false }
}

pub fn validate_name(name: &str) -> Result<(), AgentError> {
	if name.is_empty() || name.len() > 64 || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_')) || !name.as_bytes()[0].is_ascii_alphanumeric() || !name.as_bytes()[name.len() - 1].is_ascii_alphanumeric() || name.contains("--") || name.contains("..") || name.contains("__") || is_windows_device_name(name) {
		return Err(AgentError::InvalidInput("server 名须为安全的字母数字、句点、下划线或连字符标识".into()));
	}
	Ok(())
}

fn is_windows_device_name(name: &str) -> bool {
	let stem = match name.split('.').next() { Some(stem) => stem.to_ascii_uppercase(), None => String::new() };
	matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9")
}

pub fn validate_plugin_name(name: &str) -> Result<(), AgentError> {
	if name.is_empty() || name.len() > 64 || !name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'.')) || !name.as_bytes()[0].is_ascii_alphanumeric() || !name.as_bytes()[name.len() - 1].is_ascii_alphanumeric() || name.contains("--") || name.contains("..") || is_windows_device_name(name) { return Err(AgentError::InvalidInput("插件名须符合 Agent Plugins 标识规则".into())); }
	Ok(())
}

fn config_seconds(entry: &Value, key: &str, default: u64) -> Option<u64> {
	match entry.get(key) { None => Some(default), Some(value) => match value.as_u64() { Some(seconds) if (1..=3600).contains(&seconds) => Some(seconds), _ => None } }
}

fn parse_tool_filters(tools: Option<&Value>, plugin: bool) -> Result<(Vec<String>, Vec<String>), AgentError> {
	let Some(tools) = tools else { return Ok((Vec::new(), Vec::new())); };
	if plugin { return Err(AgentError::InvalidInput("Agent Plugins mcp.json has no tools filter field".into())); }
	let object = match tools.as_object() { Some(object) if object.keys().all(|key| matches!(key.as_str(), "include" | "exclude" | "resources" | "prompts")) => object, _ => return Err(AgentError::InvalidInput("MCP tools policy must be an object".into())) };
	let parse_list = |key: &str| -> Result<Vec<String>, AgentError> {
		let values = match object.get(key) { None => return Ok(Vec::new()), Some(Value::String(value)) => vec![value.clone()], Some(Value::Array(values)) if values.iter().all(Value::is_string) => values.iter().filter_map(Value::as_str).map(str::to_owned).collect(), _ => return Err(AgentError::InvalidInput(format!("MCP tools.{key} must be a string or string list"))) };
		if values.len() > 128 || values.iter().any(|value| value.is_empty() || value.len() > 256 || globset::Glob::new(value).is_err()) { return Err(AgentError::InvalidInput(format!("MCP tools.{key} contains too many or invalid patterns"))); }
		Ok(values)
	};
	let include = match parse_list("include") { Ok(values) => values, Err(error) => return Err(error) };
	let exclude = match parse_list("exclude") { Ok(values) => values, Err(error) => return Err(error) };
	for key in ["resources", "prompts"] { if object.get(key).is_some_and(|value| !value.is_boolean()) { return Err(AgentError::InvalidInput(format!("MCP tools.{key} must be a boolean"))); } }
	if object.get("resources").and_then(Value::as_bool) == Some(true) || object.get("prompts").and_then(Value::as_bool) == Some(true) { eprintln!("MCP resources/prompts utility tools are not supported; importing callable tools only"); }
	Ok((include, exclude))
}

fn compile_tool_patterns(patterns: &[String]) -> Result<globset::GlobSet, AgentError> {
	let mut builder = globset::GlobSetBuilder::new();
	for pattern in patterns {
		let glob = match globset::Glob::new(pattern) { Ok(glob) => glob, Err(error) => return Err(AgentError::InvalidInput(error.to_string())) };
		builder.add(glob);
	}
	match builder.build() { Ok(set) => Ok(set), Err(error) => Err(AgentError::InvalidInput(error.to_string())) }
}

fn safe_tool_segment(value: &str) -> String {
	value.chars().map(|character| {
		if character.is_ascii_alphanumeric() || matches!(character, '_' | '-') { character } else { '_' }
	}).collect()
}

pub fn server_directory(home: &Path, name: &str) -> Result<PathBuf, AgentError> {
	if let Err(error) = validate_mcp_server_name(name) { return Err(error); }
	let directory_name = if validate_name(name).is_ok() { name.to_owned() } else {
		use sha2::{Digest, Sha256};
		let slug = safe_tool_segment(name).chars().take(32).collect::<String>();
		let digest = Sha256::digest(name.as_bytes());
		format!("server-{slug}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7])
	};
	Ok(home.join("mcp-servers").join(directory_name))
}

fn validate_mcp_server_name(name: &str) -> Result<(), AgentError> {
	if name.is_empty() || name.chars().count() > 256 || name.chars().any(char::is_control) { return Err(AgentError::InvalidInput("MCP server 名须为1..256字符且不能含控制字符".into())); }
	Ok(())
}

pub fn plugin_directory(home: &Path, name: &str) -> Result<PathBuf, AgentError> {
	if let Err(error) = validate_plugin_name(name) { return Err(error); }
	Ok(home.join("plugins").join(name))
}
