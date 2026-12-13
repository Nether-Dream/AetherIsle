//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/execution.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:41:17 Mon

use std::{ collections::{ HashMap, VecDeque }, io::{ Read, Write }, path::{ Path, PathBuf }, process::Stdio, sync::{ Arc, Mutex, mpsc }, time::{ Duration, Instant } };
use hermes_core::{ AgentError, SessionId, ToolCall, ToolOutput, ToolSpec };
use portable_pty::{ CommandBuilder, PtySize };
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use super::{ arguments, files, output, spec };

#[ path = "execution_managed.rs" ]
mod managed;
pub use managed::{ ManagedModalConfig, NativeModalConfig, CloudBackend };

const OUTPUT_LIMIT: usize = 1024 * 1024;

#[ derive( Clone, Default, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct ExecutionConfig {
	#[ serde( default ) ]
	pub environment: ExecutionEnvironment,
	#[ serde( default ) ]
	pub interpreters: HashMap< String, PathBuf >,
	#[ serde( alias = "remote" ) ]
	pub managed_modal: Option< ManagedModalConfig >,
}

#[ derive( Clone, Default, Deserialize ) ]
#[ serde( tag = "kind", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum ExecutionEnvironment {
	#[ default ]
	Local,
	Docker { executable: PathBuf, container: String, workdir: String },
	Singularity { executable: PathBuf, image: PathBuf, workdir: String },
	Ssh { executable: PathBuf, host: String, workdir: String },
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct TerminalArgs {
	command: String,
	#[ serde( alias = "timeout_seconds" ) ]
	timeout: Option< u64 >,
	workdir: Option< String >,
	#[ serde( default ) ]
	background: bool,
	#[ serde( default ) ]
	pty: bool,
	notify: Option< Value >,
	#[ serde( default ) ]
	heartbeat: u64,
	#[ serde( default ) ]
	persist_on_release: bool,
	#[ serde( default ) ]
	notify_on_complete: bool,
	watch_patterns: Option< Vec< String > >,
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct ProcessArgs { action: String, session_id: Option< String >, data: Option< String >, timeout: Option< u64 >, offset: Option< usize >, limit: Option< usize >, rows: Option< u16 >, cols: Option< u16 > }

struct ProcessState { output: VecDeque< u8 >, discarded: usize, cursor: usize, started: bool, finished: bool, exit_code: Option< u32 >, error: Option< String >, notices: VecDeque< Value >, command: String }
struct ProcessEntry { owner: SessionId, state: Arc< Mutex< ProcessState > >, control: mpsc::SyncSender< Control >, cancel: CancellationToken, pty: bool, persist: bool }
type OwnedProcess = ( String, Arc< Mutex< ProcessState > >, mpsc::SyncSender< Control >, CancellationToken, bool );
enum Control { Write( Vec< u8 > ), Close, Resize( u16, u16 ) }
enum Child { Pipe( std::process::Child ), Pty( Box< dyn portable_pty::Child + Send + Sync > ) }
enum Input { Pipe( Option< std::process::ChildStdin > ), Pty( Option< Box< dyn Write + Send > > ) }
pub struct ExecutionTools { workspace: PathBuf, config: ExecutionConfig, entries: Mutex< HashMap< String, ProcessEntry > >, managed: Option< managed::ManagedModal > }

impl ExecutionTools {
	pub fn new( workspace: PathBuf, config: ExecutionConfig ) -> Self { Self { workspace, config, entries: Mutex::new( HashMap::new() ), managed: None } }
	pub fn configured( workspace: PathBuf, config: ExecutionConfig ) -> Result< Self, AgentError > {
		let managed = if let Some( managed ) = &config.managed_modal {
			if !matches!( config.environment, ExecutionEnvironment::Local ) { return Err( AgentError::InvalidInput( "managed_modal不能同时配置另一执行环境".into() ) ); }
			Some( match managed::ManagedModal::new( managed.clone() ) { Ok( value ) => value, Err( error ) => return Err( error ) } )
		} else { None };
		Ok( Self { workspace, config, entries: Mutex::new( HashMap::new() ), managed } )
	}
	pub fn specifications() -> Vec< ToolSpec > {
		vec![
			spec( "terminal", "执行命令。后台返回 session_id；pty=true 启用原生伪终端，使用 process_manage 交互。工作目录限当前工作区；输出保留最近1 MiB。后台进程归属会话，宿主退出全部终止。", json!( { "command": { "type": "string" }, "timeout": { "type": "integer", "minimum": 1, "maximum": 86400 }, "timeout_seconds": { "type": "integer" }, "workdir": { "type": "string" }, "background": { "type": "boolean" }, "pty": { "type": "boolean" }, "notify": { "anyOf": [ { "type": "boolean" }, { "type": "array", "items": { "type": "string" } } ] }, "heartbeat": { "type": "integer", "minimum": 0 }, "persist_on_release": { "type": "boolean" }, "notify_on_complete": { "type": "boolean" }, "watch_patterns": { "type": "array", "items": { "type": "string" } } } ), &[ "command" ] ),
			spec( "process_manage", "管理当前会话创建的后台进程：list/poll/log/wait/kill/write/submit/close/resize。submit补充Enter，write不补换行，close关闭输入；poll返回新增输出。", json!( { "action": { "type": "string", "enum": [ "list", "poll", "log", "wait", "kill", "write", "submit", "close", "resize" ] }, "session_id": { "type": "string" }, "data": { "type": "string" }, "timeout": { "type": "integer", "minimum": 1, "maximum": 60 }, "offset": { "type": "integer", "minimum": 0 }, "limit": { "type": "integer", "minimum": 1, "maximum": 2000 }, "rows": { "type": "integer" }, "cols": { "type": "integer" } } ), &[ "action" ] ),
			spec( "execute_code", "通过显式配置的解释器执行任务代码，Rust管理进程、超时、输入和取消；默认language=python，必须配置对应解释器。不会启动旧Python代理或RPC宿主。", json!( { "code": { "type": "string" }, "language": { "type": "string" }, "timeout": { "type": "integer", "minimum": 1, "maximum": 300 } } ), &[ "code" ] ),
		]
	}
	pub async fn execute( &self, owner: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		match call.name.as_str() {
			"terminal" => {
				let args = match arguments::< TerminalArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				self.terminal( owner, args, cancel ).await
			},
			"process_manage" => {
				let args = match arguments::< ProcessArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				self.manage( owner, args, cancel ).await
			},
			"execute_code" => self.code( owner, &call.arguments, cancel ).await,
			_ => Err( AgentError::Tool( "未知执行工具".into() ) ),
		}
	}
	async fn terminal( &self, owner: SessionId, args: TerminalArgs, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if let Some( managed ) = &self.managed { return managed.terminal( owner, args, cancel ).await; }
		let timeout = match args.timeout { Some( value ) => value, None => if args.background { 86400 } else { 180 } };
		if args.command.trim().is_empty() || args.command.len() > 128 * 1024 || !( 1..=86400 ).contains( &timeout ) { return Err( AgentError::Tool( "command须非空且不超过128 KiB，timeout为1..86400秒".into() ) ); }
		if !args.background && ( args.pty || args.notify.is_some() || args.heartbeat > 0 || args.persist_on_release || args.notify_on_complete || args.watch_patterns.is_some() ) { return Err( AgentError::Tool( "pty/notify/heartbeat/persist_on_release只适用于background=true".into() ) ); }
		let ( notify, patterns ) = match &args.notify {
			Some( Value::Bool( notify ) ) => ( *notify, Vec::new() ),
			Some( Value::Array( values ) ) => {
				let mut patterns = Vec::new();
				for value in values { match value.as_str() { Some( value ) if !value.is_empty() && value.len() <= 256 => patterns.push( value.to_string() ), _ => return Err( AgentError::Tool( "notify模式须为非空且不超过256字节的字符串".into() ) ) } }
				if patterns.len() > 16 { return Err( AgentError::Tool( "notify最多16个模式".into() ) ); }
				( false, patterns )
			},
			None => ( args.notify_on_complete, match &args.watch_patterns { Some( patterns ) => patterns.clone(), None => Vec::new() } ),
			_ => return Err( AgentError::Tool( "notify须为布尔或字符串数组".into() ) ),
		};
		let workdir = match &args.workdir { Some( path ) => match files::existing( &self.workspace, path ).await { Ok( path ) => path, Err( error ) => return Err( error ) }, None => self.workspace.clone() };
		if !workdir.is_dir() { return Err( AgentError::Tool( "workdir不是目录".into() ) ); }
		let command = match self.command( &args.command, &workdir ) { Ok( command ) => command, Err( error ) => return Err( error ) };
		let id = match self.start( owner, command, workdir, args.command, args.pty, args.persist_on_release, timeout, notify || args.heartbeat > 0, patterns, args.heartbeat, cancel ).await { Ok( id ) => id, Err( error ) => return Err( error ) };
		if let Err( error ) = self.wait_started( owner, &id, cancel ).await { return Err( error ); }
		if args.background { return output( &json!( { "session_id": id, "status": "running", "pty": args.pty, "timeout_seconds": timeout } ) ); }
		self.wait( owner, &id, Duration::from_secs( timeout + 10 ), cancel, true ).await
	}
	fn command( &self, script: &str, workdir: &Path ) -> Result< Vec< String >, AgentError > {
		match &self.config.environment {
			ExecutionEnvironment::Local => {
				#[ cfg( windows ) ]
				{ Ok( vec![ "powershell.exe".into(), "-NoLogo".into(), "-NoProfile".into(), "-Command".into(), format!( "[Console]::InputEncoding = [System.Text.UTF8Encoding]::new(); [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new(); $OutputEncoding = [System.Text.UTF8Encoding]::new(); {script}" ) ] ) }
				#[ cfg( not( windows ) ) ]
				{ let _workdir = workdir; Ok( vec![ "sh".into(), "-c".into(), script.into() ] ) }
			},
			ExecutionEnvironment::Docker { executable, container, workdir: remote } => Ok( vec![ executable.to_string_lossy().into_owned(), "exec".into(), "-i".into(), "-w".into(), remote.clone(), container.clone(), "sh".into(), "-lc".into(), script.into() ] ),
			ExecutionEnvironment::Singularity { executable, image, workdir: remote } => Ok( vec![ executable.to_string_lossy().into_owned(), "exec".into(), "--bind".into(), format!( "{}:{remote}", workdir.display() ), "--pwd".into(), remote.clone(), image.to_string_lossy().into_owned(), "sh".into(), "-lc".into(), script.into() ] ),
			ExecutionEnvironment::Ssh { executable, host, workdir: remote } => {
				if host.starts_with( '-' ) || host.contains( [ '\r', '\n' ] ) { return Err( AgentError::Tool( "SSH host无效".into() ) ); }
				Ok( vec![ executable.to_string_lossy().into_owned(), "-o".into(), "BatchMode=yes".into(), host.clone(), format!( "cd -- {} && sh -lc {}", quote_shell( remote ), quote_shell( script ) ) ] )
			},
		}
	}
	#[ allow( clippy::too_many_arguments ) ]
	async fn start( &self, owner: SessionId, command: Vec< String >, workdir: PathBuf, label: String, pty: bool, persist: bool, timeout: u64, notify: bool, patterns: Vec< String >, heartbeat: u64, caller_cancel: &CancellationToken ) -> Result< String, AgentError > {
		if caller_cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		let mut entries = match self.entries.lock() { Ok( entries ) => entries, Err( _ ) => return Err( AgentError::Tool( "进程登记锁损坏".into() ) ) };
		let mut active = 0;
		for entry in entries.values() { let state = match entry.state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Tool( "进程状态锁损坏".into() ) ) }; if !state.finished { active += 1; } }
		if active >= 8 { return Err( AgentError::LimitExceeded( "最多8个活动进程，请先结束现有任务".into() ) ); }
		if entries.len() >= 64 {
			let completed = entries.iter().find_map( |( id, entry )| match entry.state.lock() { Ok( state ) if state.finished => Some( id.clone() ), _ => None } );
			if let Some( id ) = completed { entries.remove( &id ); }
		}
		let id = format!( "proc_{}", Uuid::new_v4().simple() );
		let state = Arc::new( Mutex::new( ProcessState { output: VecDeque::new(), discarded: 0, cursor: 0, started: false, finished: false, exit_code: None, error: None, notices: VecDeque::new(), command: label } ) );
		let ( tx, rx ) = mpsc::sync_channel( 16 );
		let cancel = CancellationToken::new();
		let worker_state = state.clone();
		let worker_cancel = cancel.clone();
		let worker_id = id.clone();
		let spawn = std::thread::Builder::new().name( format!( "hermes-{id}" ) ).spawn( move || run_worker( command, workdir, pty, timeout, notify, patterns, heartbeat, worker_id, worker_state, worker_cancel, rx ) );
		if let Err( error ) = spawn { return Err( AgentError::Tool( error.to_string() ) ); }
		entries.insert( id.clone(), ProcessEntry { owner, state, control: tx, cancel, pty, persist } );
		Ok( id )
	}
	async fn wait_started( &self, owner: SessionId, id: &str, cancel: &CancellationToken ) -> Result< (), AgentError > {
		let ( _, state, _, process_cancel, _ ) = match self.find( owner, id ) { Ok( found ) => found, Err( error ) => return Err( error ) };
		let start = Instant::now();
		loop {
			{
				let state = match state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Tool( "进程状态锁损坏".into() ) ) };
				if state.started { return Ok( () ); }
				if state.finished { return Err( AgentError::Tool( match &state.error { Some( error ) => error.clone(), None => "进程未启动".into() } ) ); }
			}
			if start.elapsed() > Duration::from_secs( 15 ) { process_cancel.cancel(); return Err( AgentError::Tool( "进程初始化超过15秒，已请求终止，未报告运行成功".into() ) ); }
			tokio::select! { biased; _ = cancel.cancelled() => { process_cancel.cancel(); return Err( AgentError::Cancelled ); }, _ = tokio::time::sleep( Duration::from_millis( 10 ) ) => {} }
		}
	}
	fn find( &self, owner: SessionId, prefix: &str ) -> Result< OwnedProcess, AgentError > {
		let entries = match self.entries.lock() { Ok( entries ) => entries, Err( _ ) => return Err( AgentError::Tool( "进程登记锁损坏".into() ) ) };
		let found: Vec< _ > = entries.iter().filter( |( id, entry )| entry.owner == owner && ( id.starts_with( prefix ) || id.trim_start_matches( "proc_" ).starts_with( prefix ) ) ).collect();
		match found.as_slice() {
			[ ( id, entry ) ] => Ok( ( ( *id ).clone(), entry.state.clone(), entry.control.clone(), entry.cancel.clone(), entry.pty ) ),
			[] => Err( AgentError::NotFound( "当前会话不存在该进程".into() ) ),
			_ => Err( AgentError::Tool( "进程前缀不唯一".into() ) ),
		}
	}
	async fn manage( &self, owner: SessionId, args: ProcessArgs, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if let Some( managed ) = &self.managed { return managed.manage( owner, args, cancel ).await; }
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		if args.action == "list" {
			let entries = match self.entries.lock() { Ok( entries ) => entries, Err( _ ) => return Err( AgentError::Tool( "进程登记锁损坏".into() ) ) };
			let mut results = Vec::new();
			for ( id, entry ) in entries.iter().filter( |( _, entry )| entry.owner == owner ) { let state = match entry.state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Tool( "进程状态锁损坏".into() ) ) }; results.push( json!( { "session_id": id, "started": state.started, "finished": state.finished, "exit_code": state.exit_code, "pty": entry.pty, "command": state.command } ) ); }
			return output( &results );
		}
		let prefix = match &args.session_id { Some( id ) if !id.is_empty() => id, _ => return Err( AgentError::Tool( "此操作需要session_id".into() ) ) };
		let ( id, state, control, process_cancel, pty ) = match self.find( owner, prefix ) { Ok( found ) => found, Err( error ) => return Err( error ) };
		match args.action.as_str() {
			"wait" => { let timeout = match args.timeout { Some( timeout ) => timeout, None => 30 }; if !( 1..=60 ).contains( &timeout ) { return Err( AgentError::Tool( "wait timeout为1..60秒".into() ) ); } return self.wait( owner, &id, Duration::from_secs( timeout ), cancel, false ).await; },
			"kill" => { process_cancel.cancel(); return self.wait( owner, &id, Duration::from_secs( 10 ), cancel, false ).await; },
			"write" | "submit" => {
				let mut data = match args.data { Some( data ) if data.len() <= 64 * 1024 => data.into_bytes(), _ => return Err( AgentError::Tool( "data必填且不超过64 KiB".into() ) ) };
				if args.action == "submit" { data.extend_from_slice( if pty { b"\r" } else { b"\n" } ); }
				if let Err( error ) = control.try_send( Control::Write( data ) ) { return Err( AgentError::Tool( format!( "进程输入队列已满或关闭：{error}" ) ) ); }
			},
			"close" => { if let Err( error ) = control.try_send( Control::Close ) { return Err( AgentError::Tool( error.to_string() ) ); } },
			"resize" => {
				let ( rows, cols ) = match ( args.rows, args.cols ) { ( Some( rows ), Some( cols ) ) if ( 1..=500 ).contains( &rows ) && ( 1..=500 ).contains( &cols ) => ( rows, cols ), _ => return Err( AgentError::Tool( "rows/cols为1..500".into() ) ) };
				if !pty { return Err( AgentError::Tool( "只有PTY可调整尺寸".into() ) ); }
				if let Err( error ) = control.try_send( Control::Resize( rows, cols ) ) { return Err( AgentError::Tool( error.to_string() ) ); }
			},
			"poll" | "log" => {},
			_ => return Err( AgentError::Tool( "不支持该进程操作；handoff需要第7类代理调度的父子身份".into() ) ),
		}
		let mut state = match state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Tool( "进程状态锁损坏".into() ) ) };
		let text = if args.action == "log" {
			let limit = match args.limit { Some( limit ) if ( 1..=2000 ).contains( &limit ) => limit, None => 200, _ => return Err( AgentError::Tool( "limit为1..2000".into() ) ) };
			let bytes: Vec< u8 > = state.output.iter().copied().collect();
			let content = String::from_utf8_lossy( &bytes );
			let lines: Vec< &str > = content.lines().collect();
			let offset = match args.offset { Some( offset ) => offset, None => lines.len().saturating_sub( limit ) };
			lines.into_iter().skip( offset ).take( limit ).collect::< Vec< _ > >().join( "\n" )
		} else { drain_output( &mut state ) };
		output( &json!( { "session_id": id, "finished": state.finished, "exit_code": state.exit_code, "error": state.error, "output": text, "discarded_bytes": state.discarded, "input_queued": matches!( args.action.as_str(), "write" | "submit" | "close" | "resize" ) } ) )
	}
	async fn wait( &self, owner: SessionId, id: &str, timeout: Duration, cancel: &CancellationToken, kill_on_cancel: bool ) -> Result< ToolOutput, AgentError > {
		let ( id, state, _, process_cancel, _ ) = match self.find( owner, id ) { Ok( found ) => found, Err( error ) => return Err( error ) };
		let start = Instant::now();
		loop {
			{
				let mut state = match state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Tool( "进程状态锁损坏".into() ) ) };
				if state.finished || start.elapsed() >= timeout {
					let text = drain_output( &mut state );
					let mut result = match output( &json!( { "session_id": id, "finished": state.finished, "exit_code": state.exit_code, "error": state.error, "output": text, "discarded_bytes": state.discarded } ) ) { Ok( result ) => result, Err( error ) => return Err( error ) };
					result.is_error = state.finished && ( state.error.is_some() || state.exit_code != Some( 0 ) );
					return Ok( result );
				}
			}
			tokio::select! { biased; _ = cancel.cancelled() => {
				if kill_on_cancel {
					process_cancel.cancel();
					let cleanup = Instant::now();
					loop {
						let finished = match state.lock() { Ok( state ) => state.finished, Err( _ ) => return Err( AgentError::Tool( "取消时进程状态锁损坏".into() ) ) };
						if finished { break; }
						if cleanup.elapsed() > Duration::from_secs( 10 ) { return Err( AgentError::Tool( "取消后进程退出未确认".into() ) ); }
						tokio::time::sleep( Duration::from_millis( 20 ) ).await;
					}
				}
				return Err( AgentError::Cancelled );
			}, _ = tokio::time::sleep( Duration::from_millis( 20 ) ) => {} }
		}
	}
	async fn code( &self, owner: SessionId, value: &Value, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		#[ derive( Deserialize ) ]
		#[ serde( deny_unknown_fields ) ]
		struct Args { code: String, language: Option< String >, timeout: Option< u64 > }
		let args = match arguments::< Args >( value ) { Ok( args ) => args, Err( error ) => return Err( error ) };
		let language = match args.language.as_deref() { Some( value ) => value, None => "python" };
		let executable = match self.config.interpreters.get( language ) { Some( path ) => path, None => return Err( AgentError::Tool( format!( "未显式配置execution.interpreters.{language}，未执行任务代码" ) ) ) };
		if args.code.len() > 128 * 1024 { return Err( AgentError::LimitExceeded( "代码超过128 KiB".into() ) ); }
		let timeout = match args.timeout { Some( value ) if ( 1..=300 ).contains( &value ) => value, None => 60, _ => return Err( AgentError::Tool( "timeout为1..300秒".into() ) ) };
		let switch = match language { "python" => "-c", "javascript" | "node" => "-e", "powershell" => "-Command", "shell" | "bash" => "-c", _ => return Err( AgentError::Tool( "配置的解释语言不支持内联任务参数".into() ) ) };
		let command = vec![ executable.to_string_lossy().into_owned(), switch.into(), args.code ];
		if let Some( managed ) = &self.managed {
			let script = command.iter().map( |value| quote_shell( value ) ).collect::< Vec< _ > >().join( " " );
			return managed.terminal( owner, TerminalArgs { command: script, timeout: Some( timeout ), workdir: None, background: false, pty: false, notify: None, heartbeat: 0, persist_on_release: false, notify_on_complete: false, watch_patterns: None }, cancel ).await;
		}
		let id = match self.start( owner, command, self.workspace.clone(), format!( "execute_code:{language}" ), false, false, timeout, false, Vec::new(), 0, cancel ).await { Ok( id ) => id, Err( error ) => return Err( error ) };
		self.wait( owner, &id, Duration::from_secs( timeout + 10 ), cancel, true ).await
	}
	pub async fn take_notifications( &self, owner: SessionId ) -> Result< Vec< Value >, AgentError > {
		if let Some( managed ) = &self.managed { return managed.notifications( owner ).await; }
		let entries = match self.entries.lock() { Ok( entries ) => entries, Err( _ ) => return Err( AgentError::Tool( "进程登记锁损坏".into() ) ) };
		let mut notices = Vec::new();
		for entry in entries.values().filter( |entry| entry.owner == owner ) { let mut state = match entry.state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Tool( "进程状态锁损坏".into() ) ) }; notices.extend( state.notices.drain( .. ) ); }
		Ok( notices )
	}
	pub async fn release( &self, owner: SessionId ) -> Result< (), AgentError > {
		if let Some( managed ) = &self.managed { return managed.release( Some( owner ) ).await; }
		let entries = match self.entries.lock() { Ok( entries ) => entries, Err( _ ) => return Err( AgentError::Tool( "进程登记锁损坏".into() ) ) };
		for entry in entries.values().filter( |entry| entry.owner == owner && !entry.persist ) { entry.cancel.cancel(); }
		Ok( () )
	}
	pub async fn shutdown( &self ) -> Result< (), AgentError > {
		if let Some( managed ) = &self.managed { return managed.release( None ).await; }
		let states = {
			let entries = match self.entries.lock() { Ok( entries ) => entries, Err( _ ) => return Err( AgentError::Tool( "进程登记锁损坏".into() ) ) };
			entries.values().map( |entry| { entry.cancel.cancel(); entry.state.clone() } ).collect::< Vec< _ > >()
		};
		let start = Instant::now();
		loop {
			let mut complete = true;
			for state in &states { let state = match state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Tool( "进程状态锁损坏".into() ) ) }; complete &= state.finished; }
			if complete { return Ok( () ); }
			if start.elapsed() > Duration::from_secs( 10 ) { return Err( AgentError::Tool( "进程未在宿主退出期限内结束".into() ) ); }
			tokio::time::sleep( Duration::from_millis( 20 ) ).await;
		}
	}
}

impl Drop for ExecutionTools { fn drop( &mut self ) { if let Ok( entries ) = self.entries.lock() { for entry in entries.values() { entry.cancel.cancel(); } } } }

fn quote_shell( value: &str ) -> String { format!( "'{}'", value.replace( '\'', "'\"'\"'" ) ) }
fn drain_output( state: &mut ProcessState ) -> String {
	let offset = state.cursor.saturating_sub( state.discarded ).min( state.output.len() );
	let bytes: Vec< u8 > = state.output.iter().skip( offset ).copied().collect();
	state.cursor = state.discarded + state.output.len();
	String::from_utf8_lossy( &bytes ).into_owned()
}

fn reader( mut pipe: Box< dyn Read + Send >, state: Arc< Mutex< ProcessState > > ) {
	let mut buffer = [ 0u8; 4096 ];
	loop {
		let count = match pipe.read( &mut buffer ) { Ok( 0 ) => break, Ok( count ) => count, Err( _ ) => break };
		let mut state = match state.lock() { Ok( state ) => state, Err( _ ) => break };
		state.output.extend( buffer[ ..count ].iter().copied() );
		let excess = state.output.len().saturating_sub( OUTPUT_LIMIT );
		state.output.drain( ..excess );
		state.discarded += excess;
	}
}

#[ allow( clippy::too_many_arguments ) ]
fn run_worker( command: Vec< String >, workdir: PathBuf, pty: bool, timeout: u64, notify: bool, patterns: Vec< String >, heartbeat: u64, id: String, state: Arc< Mutex< ProcessState > >, cancel: CancellationToken, controls: mpsc::Receiver< Control > ) {
	let result = run_child( command, workdir, pty, timeout, &id, state.clone(), cancel, controls, patterns, heartbeat );
	if let Ok( mut state ) = state.lock() {
		match result { Ok( code ) => state.exit_code = Some( code ), Err( error ) => state.error = Some( error ) }
		state.finished = true;
		if notify { let message = json!( { "kind": "process_complete", "session_id": id, "exit_code": state.exit_code, "error": state.error, "output": String::from_utf8_lossy( &state.output.iter().copied().collect::< Vec< _ > >() ).chars().rev().take( 4000 ).collect::< String >().chars().rev().collect::< String >() } ); state.notices.push_back( message ); }
	}
}

#[ allow( clippy::too_many_arguments ) ]
fn run_child( command: Vec< String >, workdir: PathBuf, pty: bool, timeout: u64, id: &str, state: Arc< Mutex< ProcessState > >, cancel: CancellationToken, controls: mpsc::Receiver< Control >, mut patterns: Vec< String >, heartbeat: u64 ) -> Result< u32, String > {
	let executable = match command.first() { Some( value ) => value, None => return Err( "没有进程命令".into() ) };
	let mut master = None;
	let ( mut child, input, readers ) = if pty {
		let pair = match portable_pty::native_pty_system().openpty( PtySize { rows: 30, cols: 120, pixel_width: 0, pixel_height: 0 } ) { Ok( pair ) => pair, Err( error ) => return Err( error.to_string() ) };
		let mut builder = CommandBuilder::new( executable );
		builder.args( command.iter().skip( 1 ) );
		builder.cwd( &workdir );
		let reader = match pair.master.try_clone_reader() { Ok( reader ) => reader, Err( error ) => return Err( error.to_string() ) };
		let mut writer = match pair.master.take_writer() { Ok( writer ) => writer, Err( error ) => return Err( error.to_string() ) };
		#[ cfg( windows ) ]
		if let Err( error ) = writer.write_all( b"\x1b[1;1R" ) { return Err( error.to_string() ); }
		let child = match pair.slave.spawn_command( builder ) { Ok( child ) => child, Err( error ) => return Err( error.to_string() ) };
		drop( pair.slave );
		master = Some( pair.master );
		( Child::Pty( child ), Input::Pty( Some( writer ) ), vec![ reader ] )
	} else {
		let mut command_builder = std::process::Command::new( executable );
		command_builder.args( command.iter().skip( 1 ) ).current_dir( workdir ).stdin( Stdio::piped() ).stdout( Stdio::piped() ).stderr( Stdio::piped() );
		#[ cfg( windows ) ]
		{ use std::os::windows::process::CommandExt; command_builder.creation_flags( 0x08000000 ); }
		let mut child = match command_builder.spawn() { Ok( child ) => child, Err( error ) => return Err( error.to_string() ) };
		let input = child.stdin.take();
		let mut readers: Vec< Box< dyn Read + Send > > = Vec::new();
		if let Some( stdout ) = child.stdout.take() { readers.push( Box::new( stdout ) ); }
		if let Some( stderr ) = child.stderr.take() { readers.push( Box::new( stderr ) ); }
		( Child::Pipe( child ), Input::Pipe( input ), readers )
	};
	let mut reader_threads = Vec::new();
	if let Ok( mut state ) = state.lock() { state.started = true; }
	for pipe in readers { let state = state.clone(); reader_threads.push( std::thread::spawn( move || reader( pipe, state ) ) ); }
	let ( input_tx, input_rx ) = mpsc::sync_channel::< Option< Vec< u8 > > >( 8 );
	let input_state = state.clone();
	let input_thread = std::thread::spawn( move || {
		let mut input = input;
		while let Ok( request ) = input_rx.recv() {
			let data = match request { Some( data ) => data, None => break };
			let result = match &mut input { Input::Pipe( Some( input ) ) => match input.write_all( &data ) { Ok( () ) => input.flush(), Err( error ) => Err( error ) }, Input::Pty( Some( input ) ) => match input.write_all( &data ) { Ok( () ) => input.flush(), Err( error ) => Err( error ) }, _ => Err( std::io::Error::new( std::io::ErrorKind::BrokenPipe, "输入已关闭" ) ) };
			if let Err( error ) = result { if let Ok( mut state ) = input_state.lock() { state.error = Some( format!( "输入写入失败：{error}" ) ); } break; }
		}
	} );
	let start = Instant::now();
	let mut heartbeat_at = Instant::now();
	let mut notice_cursor = 0usize;
	let result = loop {
		if cancel.is_cancelled() || start.elapsed() >= Duration::from_secs( timeout ) {
			let killed = kill_child( &mut child );
			break match killed { Ok( () ) => Err( if cancel.is_cancelled() { "进程已取消".into() } else { format!( "进程超过{timeout}秒，已终止" ) } ), Err( error ) => Err( error ) };
		}
		let status = match &mut child { Child::Pipe( child ) => match child.try_wait() { Ok( Some( status ) ) => Some( Ok( match status.code() { Some( code ) => code as u32, None => 1 } ) ), Ok( None ) => None, Err( error ) => Some( Err( error.to_string() ) ) }, Child::Pty( child ) => match child.try_wait() { Ok( Some( status ) ) => Some( Ok( status.exit_code() ) ), Ok( None ) => None, Err( error ) => Some( Err( error.to_string() ) ) } };
		if let Some( status ) = status { break status; }
		while let Ok( control ) = controls.try_recv() {
			let result = match control {
				Control::Write( data ) => match input_tx.try_send( Some( data ) ) { Ok( () ) => Ok( () ), Err( error ) => Err( std::io::Error::other( error.to_string() ) ) },
				Control::Close => match input_tx.try_send( None ) { Ok( () ) => Ok( () ), Err( error ) => Err( std::io::Error::other( error.to_string() ) ) },
				Control::Resize( rows, cols ) => match &master { Some( master ) => match master.resize( PtySize { rows, cols, pixel_width: 0, pixel_height: 0 } ) { Ok( () ) => Ok( () ), Err( error ) => Err( std::io::Error::other( error.to_string() ) ) }, None => Err( std::io::Error::other( "不是PTY" ) ) },
			};
			if let Err( error ) = result && let Ok( mut state ) = state.lock() { state.error = Some( format!( "输入操作失败：{error}" ) ); }
		}
		if let Ok( mut state ) = state.lock() {
			let end = state.discarded + state.output.len();
			if end > notice_cursor && ( !patterns.is_empty() || heartbeat > 0 && heartbeat_at.elapsed() >= Duration::from_secs( heartbeat.max( 60 ) ) ) {
				let text = String::from_utf8_lossy( &state.output.iter().skip( notice_cursor.saturating_sub( state.discarded ) ).copied().collect::< Vec< _ > >() ).into_owned();
				let matched: Vec< String > = patterns.iter().filter( |pattern| text.contains( pattern.as_str() ) ).cloned().collect();
				patterns.retain( |pattern| !matched.contains( pattern ) );
				if !matched.is_empty() || heartbeat > 0 && heartbeat_at.elapsed() >= Duration::from_secs( heartbeat.max( 60 ) ) { if state.notices.len() < 32 { state.notices.push_back( json!( { "kind": "process_progress", "session_id": id, "patterns": matched, "output": text.chars().take( 4000 ).collect::< String >() } ) ); } heartbeat_at = Instant::now(); notice_cursor = end; }
			}
		}
		std::thread::sleep( Duration::from_millis( 10 ) );
	};
	drop( input_tx );
	drop( master );
	let settle = Instant::now();
	while ( reader_threads.iter().any( |thread| !thread.is_finished() ) || !input_thread.is_finished() ) && settle.elapsed() < Duration::from_secs( 2 ) { std::thread::sleep( Duration::from_millis( 10 ) ); }
	result
}

fn kill_child( child: &mut Child ) -> Result< (), String > {
	#[ cfg( windows ) ]
	{
		let pid = match child { Child::Pipe( child ) => Some( child.id() ), Child::Pty( child ) => child.process_id() };
		if let Some( pid ) = pid {
			use std::os::windows::process::CommandExt;
			let mut killer = std::process::Command::new( "taskkill.exe" );
			killer.args( [ "/PID", &pid.to_string(), "/T", "/F" ] ).creation_flags( 0x08000000 ).stdout( Stdio::null() ).stderr( Stdio::null() );
			let mut killer = match killer.spawn() { Ok( killer ) => killer, Err( error ) => return Err( error.to_string() ) };
			let start = Instant::now();
			loop { match killer.try_wait() { Ok( Some( status ) ) if status.success() => break, Ok( Some( status ) ) => return Err( format!( "进程树终止返回{status}" ) ), Ok( None ) if start.elapsed() < Duration::from_secs( 5 ) => std::thread::sleep( Duration::from_millis( 20 ) ), Ok( None ) => { if let Err( error ) = killer.kill() { return Err( error.to_string() ); } return Err( "进程树终止超时".into() ); }, Err( error ) => return Err( error.to_string() ) } }
			return Ok( () );
		}
	}
	match child { Child::Pipe( child ) => match child.kill() { Ok( () ) => Ok( () ), Err( error ) => Err( error.to_string() ) }, Child::Pty( child ) => match child.kill() { Ok( () ) => Ok( () ), Err( error ) => Err( error.to_string() ) } }
}
