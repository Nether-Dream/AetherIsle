//! ::  Project Path  ->  AetherIsle :: crates/hermes_runtime/src/hermes_native_plugins.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-14

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use hermes_core::{AgentError, SessionId, ToolCall, ToolOutput, ToolSpec};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

const HOST_SCRIPT: &str = include_str!("hermes_plugin_host.py");
const HANDSHAKE_LIMIT: usize = 256 * 1024;
const MESSAGE_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct NativeTool {
	name: String,
	#[serde(default)]
	description: String,
	parameters: Value,
}

#[derive(Deserialize)]
struct HostReady {
	kind: String,
	#[serde(default)]
	tools: Vec<NativeTool>,
	#[serde(default)]
	hooks: Vec<String>,
	#[serde(default)]
	warnings: Vec<String>,
}

struct RunningPlugin {
	child: Child,
	stdin: ChildStdin,
	stdout: BufReader<ChildStdout>,
	closed: bool,
}

#[derive(Clone)]
struct Route {
	directory: PathBuf,
	raw_name: String,
}

pub struct HermesNativePlugins {
	specifications: Vec<ToolSpec>,
	routes: HashMap<String, Route>,
	hooks: BTreeMap<PathBuf, Vec<String>>,
	running: Mutex<HashMap<PathBuf, Arc<Mutex<RunningPlugin>>>>,
}

impl HermesNativePlugins {
	pub async fn load(home: &Path) -> Self {
		let mut specifications = Vec::new();
		let mut routes = HashMap::new();
		let mut hooks = BTreeMap::new();
		let mut running = HashMap::new();
		let entries = match std::fs::read_dir(home.join("plugins")) { Ok(entries) => entries, Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self { specifications, routes, hooks, running: Mutex::new(running) }, Err(error) => { eprintln!("Hermes plugin directory unreadable: {error}"); return Self { specifications, routes, hooks, running: Mutex::new(running) }; } };
		let mut entries = entries.filter_map(|entry| match entry { Ok(entry) => Some(entry), Err(error) => { eprintln!("Hermes plugin entry unreadable: {error}"); None } }).collect::<Vec<_>>();
		entries.sort_by_key(|entry| entry.file_name());
		for entry in entries {
			let directory = entry.path();
			match std::fs::symlink_metadata(&directory) { Ok(metadata) if metadata.is_dir() && !crate::mcp::is_link_or_reparse(&metadata) => {}, Ok(_) => continue, Err(error) => { eprintln!("Hermes plugin metadata unreadable: {error}"); continue; } }
			if !crate::mcp::plugin_enabled(&directory) { continue; }
			let yaml_path = directory.join("plugin.yaml");
			let manifest_path = match std::fs::symlink_metadata(&yaml_path) { Ok(metadata) if metadata.is_file() && !crate::mcp::is_link_or_reparse(&metadata) => yaml_path, _ => directory.join("plugin.yml") };
			let manifest_valid = matches!(std::fs::symlink_metadata(&manifest_path), Ok(metadata) if metadata.is_file() && !crate::mcp::is_link_or_reparse(&metadata));
			let entrypoint_valid = matches!(std::fs::symlink_metadata(directory.join("__init__.py")), Ok(metadata) if metadata.is_file() && !crate::mcp::is_link_or_reparse(&metadata));
			if !manifest_valid || !entrypoint_valid { continue; }
			let manifest_bytes = match std::fs::read(&manifest_path) { Ok(bytes) if bytes.len() <= 64 * 1024 => bytes, Ok(_) => { eprintln!("Hermes plugin manifest too large: {}", directory.display()); continue; }, Err(error) => { eprintln!("Hermes plugin manifest unreadable: {error}"); continue; } };
			let manifest: serde_yaml_ng::Value = match serde_yaml_ng::from_slice(&manifest_bytes) { Ok(manifest) => manifest, Err(error) => { eprintln!("Hermes plugin manifest invalid at {}: {error}", directory.display()); continue; } };
			let plugin_name = match manifest.get("name").and_then(serde_yaml_ng::Value::as_str) { Some(name) if !name.trim().is_empty() => name.to_owned(), _ => { eprintln!("Hermes plugin manifest has no name: {}", directory.display()); continue; } };
			if let Some(required) = manifest.get("requires_env") {
				let required = match required.as_sequence() { Some(required) if required.iter().all(serde_yaml_ng::Value::is_string) => required, _ => { eprintln!("Hermes plugin {plugin_name} has invalid requires_env; skipped"); continue; } };
				let mut missing = Vec::new();
				for item in required { match item.as_str() { Some(name) if std::env::var_os(name).is_none() => missing.push(name), Some(_) => {}, None => continue } }
				if !missing.is_empty() { eprintln!("Hermes plugin {plugin_name} needs environment variables: {}", missing.join(", ")); continue; }
			}
			match start_plugin(&directory, &plugin_name).await {
				Ok((plugin, tools)) => {
					for warning in &tools.warnings { eprintln!("Hermes plugin {plugin_name}: {warning}"); }
					let supported_hooks = tools.hooks.into_iter().filter(|name| matches!(name.as_str(), "pre_tool_call" | "post_tool_call")).collect::<Vec<_>>();
					if !supported_hooks.is_empty() { hooks.insert(directory.clone(), supported_hooks); }
					let before = specifications.len();
					for tool in tools.tools {
						if tool.name.is_empty() || tool.name.len() > 128 || !tool.parameters.is_object() { eprintln!("Hermes plugin {plugin_name}: skipped invalid tool registration"); continue; }
						let exposed = exposed_tool_name(&plugin_name, &tool.name);
						if routes.contains_key(&exposed) { eprintln!("Hermes plugin {plugin_name}: duplicate exposed tool name skipped: {}", tool.name); continue; }
						specifications.push(ToolSpec { name: exposed.clone(), description: if tool.description.is_empty() { format!("Hermes plugin {plugin_name} tool {}", tool.name) } else { tool.description }, parameters: tool.parameters });
						routes.insert(exposed, Route { directory: directory.clone(), raw_name: tool.name });
					}
					if specifications.len() > before || hooks.contains_key(&directory) { running.insert(directory.clone(), Arc::new(Mutex::new(plugin))); }
					else { let mut plugin = plugin; let _ = plugin.child.kill().await; }
				},
				Err(error) => eprintln!("Hermes plugin {plugin_name} failed to load: {error}"),
			}
		}
		Self { specifications, routes, hooks, running: Mutex::new(running) }
	}

	pub fn specifications(&self) -> &[ToolSpec] { &self.specifications }

	pub fn supports(&self, name: &str) -> bool { self.routes.contains_key(name) }

	pub async fn pre_tool_call(&self, call: &mut ToolCall, session: SessionId, cancel: &CancellationToken) -> Result<Option<String>, AgentError> {
		let payload = json!({"tool_name":call.name,"args":call.arguments,"task_id":session.to_string(),"session_id":session.to_string(),"tool_call_id":call.id});
		let responses = self.invoke_hooks("pre_tool_call", payload, cancel).await;
		if cancel.is_cancelled() { return Err(AgentError::Cancelled); }
		let mut arguments = call.arguments.clone();
		for response in responses {
			if response.get("action").and_then(Value::as_str) == Some("block") {
				let message = match response.get("message").and_then(Value::as_str).filter(|message| !message.is_empty()) { Some(message) => message, None => "工具调用被 Hermes 插件阻止" };
				return Ok(Some(message.to_owned()));
			}
			if response.get("action").and_then(Value::as_str) == Some("modify") {
				if let Some(modified) = response.get("args").and_then(Value::as_object) {
					if let Some(current) = arguments.as_object_mut() { for (key, value) in modified { current.insert(key.clone(), value.clone()); } }
				}
			}
		}
		call.arguments = arguments;
		Ok(None)
	}

	pub async fn post_tool_call(&self, call: &ToolCall, session: SessionId, result: &Result<ToolOutput, AgentError>, started: std::time::Instant, blocked: bool) {
		let (status, output, error_type, error_message) = if blocked { ("blocked", Value::Null, Some("blocked"), Some(match result { Err(error) => error.to_string(), _ => "blocked by plugin".to_owned() })) } else { match result {
			Ok(output) if output.is_error => ("error", Value::String(output.content.clone()), Some("tool_error"), Some(output.content.clone())),
			Ok(output) => ("ok", Value::String(output.content.clone()), None, None),
			Err(AgentError::Cancelled) => ("cancelled", Value::Null, Some("cancelled"), Some("tool call cancelled".to_owned())),
			Err(error) => ("error", Value::Null, Some("tool_error"), Some(error.to_string())),
		} };
		let duration_ms = match u64::try_from(started.elapsed().as_millis()) { Ok(value) => value, Err(_) => u64::MAX };
		let payload = json!({"tool_name":call.name,"args":call.arguments,"task_id":session.to_string(),"session_id":session.to_string(),"tool_call_id":call.id,"result":output,"duration_ms":duration_ms,"status":status,"error_type":error_type,"error_message":error_message});
		let _ = self.invoke_hooks("post_tool_call", payload, &CancellationToken::new()).await;
	}

	async fn invoke_hooks(&self, hook_name: &str, payload: Value, cancel: &CancellationToken) -> Vec<Value> {
		let mut results = Vec::new();
		for (directory, names) in &self.hooks {
			if !names.iter().any(|name| name == hook_name) { continue; }
			let handle = match self.running.lock().await.get(directory).cloned() {
				Some(handle) => handle,
				None => { if hook_name == "pre_tool_call" { results.push(hook_block(directory, "插件 hook 宿主不可用")); } continue; }
			};
			let mut plugin = handle.lock().await;
			if plugin.closed {
				if hook_name == "pre_tool_call" { results.push(hook_block(directory, "插件 hook 宿主不可用")); }
				continue;
			}
			let request = json!({"kind":"hook","name":hook_name,"payload":payload});
			let mut bytes = match serde_json::to_vec(&request) { Ok(bytes) => bytes, Err(error) => { eprintln!("Hermes plugin hook serialization failed: {error}"); if hook_name == "pre_tool_call" { results.push(hook_block(directory, "插件 hook 请求无法序列化")); } continue; } };
			bytes.push(b'\n');
			if let Err(error) = plugin.stdin.write_all(&bytes).await { plugin.closed = true; eprintln!("Hermes plugin hook write failed: {error}"); if hook_name == "pre_tool_call" { results.push(hook_block(directory, "插件 hook 请求发送失败")); } continue; }
			let mut line = String::new();
			let read = tokio::select! {
				biased;
				_ = cancel.cancelled() => { plugin.closed = true; let _ = plugin.child.kill().await; break; },
				result = tokio::time::timeout(std::time::Duration::from_secs(30), plugin.stdout.read_line(&mut line)) => result
			};
			match read {
				Ok(Ok(count)) if count > 0 && line.len() <= HANDSHAKE_LIMIT => match serde_json::from_str::<Value>(&line) { Ok(response) => { if let Some(values) = response.get("results").and_then(Value::as_array) { results.extend(values.iter().cloned()); } }, Err(error) => { plugin.closed = true; eprintln!("Hermes plugin hook response invalid: {error}"); if hook_name == "pre_tool_call" { results.push(hook_block(directory, "插件 hook 返回无效响应")); } } },
				Ok(Ok(_)) => { plugin.closed = true; eprintln!("Hermes plugin hook response empty or too large"); if hook_name == "pre_tool_call" { results.push(hook_block(directory, "插件 hook 返回空响应或超出大小限制")); } },
				Ok(Err(error)) => { plugin.closed = true; eprintln!("Hermes plugin hook read failed: {error}"); if hook_name == "pre_tool_call" { results.push(hook_block(directory, "插件 hook 响应读取失败")); } },
				Err(_) => { plugin.closed = true; let _ = plugin.child.kill().await; eprintln!("Hermes plugin hook timed out; host stopped"); if hook_name == "pre_tool_call" { results.push(hook_block(directory, "pre_tool_call 插件回调超时，已阻止工具调用")); } },
			}
		}
		results
	}

	pub async fn execute(&self, session: SessionId, call: &ToolCall, cancel: &CancellationToken) -> Result<ToolOutput, AgentError> {
		let route = match self.routes.get(&call.name) { Some(route) => route, None => return Err(AgentError::NotFound(format!("Hermes plugin tool {}", call.name))) };
		let handle = match self.running.lock().await.get(&route.directory).cloned() { Some(handle) => handle, None => return Err(AgentError::NotFound("Hermes plugin host".into())) };
		let mut plugin = handle.lock().await;
		if plugin.closed { return Err(AgentError::Tool("Hermes plugin host 已关闭，请重启应用重新加载插件".into())); }
		let request = json!({"kind":"call","tool":route.raw_name,"arguments":call.arguments,"session_id":session.to_string()});
		let mut bytes = match serde_json::to_vec(&request) { Ok(bytes) => bytes, Err(error) => return Err(AgentError::Io(error.to_string())) };
		bytes.push(b'\n');
		if let Err(error) = plugin.stdin.write_all(&bytes).await { plugin.closed = true; return Err(AgentError::Tool(format!("写入 Hermes 插件请求失败：{error}"))); }
		let mut line = String::new();
		let read = tokio::select! {
			biased;
			_ = cancel.cancelled() => { plugin.closed = true; let _ = plugin.child.kill().await; return Err(AgentError::Cancelled); },
			result = tokio::time::timeout(std::time::Duration::from_secs(120), plugin.stdout.read_line(&mut line)) => match result {
				Ok(Ok(count)) => count,
				Ok(Err(error)) => { plugin.closed = true; return Err(AgentError::Tool(format!("读取 Hermes 插件结果失败：{error}"))); },
				Err(_) => { plugin.closed = true; let _ = plugin.child.kill().await; return Err(AgentError::Tool("Hermes 插件工具调用超时，插件宿主已停止".into())); },
			}
		};
		if read == 0 { plugin.closed = true; return Err(AgentError::Tool("Hermes 插件宿主已退出".into())); }
		if line.len() > MESSAGE_LIMIT { plugin.closed = true; let _ = plugin.child.kill().await; return Err(AgentError::LimitExceeded("Hermes 插件结果超过4MiB".into())); }
		let response: Value = match serde_json::from_str(&line) { Ok(response) => response, Err(error) => { plugin.closed = true; let _ = plugin.child.kill().await; return Err(AgentError::Tool(format!("Hermes 插件结果不是有效 JSON：{error}"))); } };
		if let Some(error) = response.get("error").and_then(Value::as_str) { return Ok(ToolOutput { content: error.to_owned(), is_error: true }); }
		let result = match response.get("result") { Some(result) => result, None => return Err(AgentError::Tool("Hermes 插件宿主缺少 result".into())) };
		let content = match result.as_str() { Some(text) => text.to_owned(), None => match serde_json::to_string(result) { Ok(text) => text, Err(error) => return Err(AgentError::Io(error.to_string())) } };
		let is_error = match response.get("is_error").and_then(Value::as_bool) { Some(value) => value, None => false };
		Ok(ToolOutput { content, is_error })
	}

	pub async fn shutdown(&self) -> Result<(), AgentError> {
		let plugins = self.running.lock().await.values().cloned().collect::<Vec<_>>();
		let mut errors = Vec::new();
		for handle in plugins {
			let mut plugin = handle.lock().await;
			if plugin.closed { continue; }
			match plugin.child.try_wait() {
				Ok(Some(_)) => plugin.closed = true,
				Ok(None) => { if let Err(error) = plugin.child.kill().await { errors.push(error.to_string()); } plugin.closed = true; },
				Err(error) => { errors.push(error.to_string()); plugin.closed = true; },
			}
		}
		if errors.is_empty() { Ok(()) } else { Err(AgentError::Tool(errors.join("; "))) }
	}
}

fn hook_block(directory: &Path, reason: &str) -> Value {
	let name = match directory.file_name().and_then(|name| name.to_str()) { Some(name) => name, None => "unknown" };
	json!({"action":"block","message":format!("Hermes plugin {name} pre_tool_call failed: {reason}")})
}

async fn start_plugin(directory: &Path, plugin_name: &str) -> Result<(RunningPlugin, HostReady), AgentError> {
	// 优先使用新变量。未填写时保留原有插件宿主配置。
	let python = match std::env::var_os("AETHERISLE_PYTHON") {
		Some(python) if !python.is_empty() => python,
		_ => match std::env::var_os("AIWS_PYTHON") {
			Some(python) if !python.is_empty() => python,
			_ => "python".into(),
		},
	};
	let mut command = Command::new(python);
	command.arg("-u").arg("-c").arg(HOST_SCRIPT).arg(directory).arg(plugin_name).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
	let mut child = match command.spawn() { Ok(child) => child, Err(error) => return Err(AgentError::Tool(format!("启动 Python 插件宿主失败：{error}"))) };
	let stdin = match child.stdin.take() { Some(stdin) => stdin, None => { let _ = child.kill().await; return Err(AgentError::Tool("Python 插件宿主 stdin 不可用".into())); } };
	let stdout = match child.stdout.take() { Some(stdout) => BufReader::new(stdout), None => { let _ = child.kill().await; return Err(AgentError::Tool("Python 插件宿主 stdout 不可用".into())); } };
	let mut plugin = RunningPlugin { child, stdin, stdout, closed: false };
	let mut line = String::new();
	let count = match tokio::time::timeout(std::time::Duration::from_secs(20), plugin.stdout.read_line(&mut line)).await { Ok(Ok(count)) => count, Ok(Err(error)) => { let _ = plugin.child.kill().await; return Err(AgentError::Tool(format!("读取 Python 插件注册信息失败：{error}"))); }, Err(_) => { let _ = plugin.child.kill().await; return Err(AgentError::Tool("Python 插件注册超时".into())); } };
	if count == 0 || line.len() > HANDSHAKE_LIMIT { let _ = plugin.child.kill().await; return Err(AgentError::LimitExceeded("Python 插件注册信息为空或超过256KiB".into())); }
	let ready: HostReady = match serde_json::from_str(&line) { Ok(ready) => ready, Err(error) => { let _ = plugin.child.kill().await; return Err(AgentError::Tool(format!("Python 插件注册信息无效：{error}"))); } };
	if ready.kind != "ready" { let message = ready.warnings.join("; "); let _ = plugin.child.kill().await; return Err(AgentError::Tool(if message.is_empty() { format!("Python 插件 {plugin_name} 未能注册") } else { message })); }
	Ok((plugin, ready))
}

fn exposed_tool_name(plugin: &str, tool: &str) -> String {
	let normalize = |value: &str| value.chars().map(|character| if character.is_ascii_alphanumeric() { character.to_ascii_lowercase() } else { '_' }).collect::<String>();
	let mut name = format!("hermes_plugin_{}_{}", normalize(plugin), normalize(tool));
	use sha2::{Digest, Sha256};
	let digest = Sha256::digest(format!("{plugin}:{tool}").as_bytes());
	let suffix = format!("_{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3]);
	name.truncate(64usize.saturating_sub(suffix.len()));
	name.push_str(&suffix);
	name
}

