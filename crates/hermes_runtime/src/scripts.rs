//! ::  Project Path  ->  AetherIsle :: crates/hermes_runtime/src/scripts.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15
//! 可信脚本只由本地终端显式触发，不注册为模型工具。

use std::{ fs, io::Read, path::{ Path, PathBuf } };
use hermes_core::AgentError;
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;

pub struct Scripts { root: PathBuf }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Manifest {
	#[ serde( default ) ] enabled: bool,
	interpreter: PathBuf,
	#[ serde( default ) ] interpreter_args: Vec< String >,
	entry: String,
	#[ serde( default ) ] events: Vec< String >,
	#[ serde( default = "default_timeout" ) ] timeout_seconds: u64,
}

fn default_timeout() -> u64 { 60 }
fn invalid( message: &str ) -> AgentError { AgentError::InvalidInput( message.into() ) }
fn io( error: std::io::Error ) -> AgentError { AgentError::Io( error.to_string() ) }

// 名称只用于标识脚本和事件，不能借目录名跳出当前资料目录。
fn valid_name( name: &str ) -> bool {
	( 1..=128 ).contains( &name.len() ) && !name.starts_with( '.' ) && !name.ends_with( '.' )
		&& name.bytes().all( |b| b.is_ascii_alphanumeric() || matches!( b, b'.' | b'_' | b'-' ) )
}

fn child( parent: &Path, name: &str ) -> Result< PathBuf, AgentError > {
	if !valid_name( name ) { return Err( invalid( "脚本名或文件名无效，请使用英文、数字、点、下划线或短横线" ) ); }
	match parent.join( name ).canonicalize() {
		Ok( path ) if path.parent() == Some( parent ) => Ok( path ),
		Ok( _ ) => Err( invalid( "脚本路径越过了所属目录" ) ),
		Err( error ) => Err( io( error ) ),
	}
}

struct Script { dir: PathBuf, name: String, manifest: Manifest }

impl Scripts {
	pub fn open( home: PathBuf, advanced: bool ) -> Result< Self, AgentError > {
		if !advanced { return Err( invalid( "脚本仅限高级模式。确认目录中的脚本可信后使用 scripts --advanced" ) ); }
		let home = match home.canonicalize() { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		let root = home.join( "scripts" );
		match root.canonicalize() {
			Ok( real ) if real == root => Ok( Self { root } ),
			Err( error ) if error.kind() == std::io::ErrorKind::NotFound => Ok( Self { root } ),
			Ok( _ ) => Err( invalid( "脚本根目录不能重定向至其他位置" ) ),
			Err( error ) => Err( io( error ) ),
		}
	}

	fn load( &self, name: &str ) -> Result< Script, AgentError > {
		let dir = match child( &self.root, name ) { Ok( path ) => path, Err( error ) => return Err( error ) };
		let path = match child( &dir, "script.toml" ) { Ok( path ) => path, Err( error ) => return Err( error ) };
		if !path.is_file() { return Err( invalid( "script.toml 必须是文件" ) ); }
		let file = match fs::File::open( path ) { Ok( file ) => file, Err( error ) => return Err( io( error ) ) };
		let mut text = String::new();
		if let Err( error ) = file.take( 65537 ).read_to_string( &mut text ) { return Err( io( error ) ); }
		if text.len() > 65536 { return Err( invalid( "脚本配置不能超过 64 KiB" ) ); }
		let manifest: Manifest = match toml::from_str( &text ) {
			Ok( value ) => value,
			Err( _ ) => return Err( invalid( &format!( "{name}/script.toml 格式或字段错误" ) ) ),
		};
		if !manifest.interpreter.is_absolute() || !valid_name( &manifest.entry ) || !( 1..=3600 ).contains( &manifest.timeout_seconds )
			|| manifest.events.iter().any( |event| !valid_name( event ) ) {
			return Err( invalid( &format!( "{name} 的解释器绝对路径、入口、事件名或超时配置无效" ) ) );
		}
		Ok( Script { name: name.into(), dir, manifest } )
	}

	fn discover( &self ) -> Result< Vec< Script >, AgentError > {
		let entries = match fs::read_dir( &self.root ) {
			Ok( values ) => values,
			Err( error ) if error.kind() == std::io::ErrorKind::NotFound => return Ok( Vec::new() ),
			Err( error ) => return Err( io( error ) ),
		};
		let mut scripts = Vec::new();
		for entry in entries {
			let entry = match entry { Ok( item ) => item, Err( error ) => return Err( io( error ) ) };
			if !entry.path().join( "script.toml" ).is_file() { continue; }
			let name = entry.file_name().to_string_lossy().into_owned();
			match self.load( &name ) { Ok( item ) => scripts.push( item ), Err( error ) => return Err( error ) }
		}
		scripts.sort_by( |a, b| a.name.cmp( &b.name ) );
		Ok( scripts )
	}

	pub fn list( &self ) -> Result< Value, AgentError > {
		let scripts = match self.discover() { Ok( items ) => items, Err( error ) => return Err( error ) };
		let items: Vec< Value > = scripts.iter().map( |s| json!( {
			"name": s.name, "enabled": s.manifest.enabled, "entry": s.manifest.entry,
			"events": s.manifest.events, "timeout_seconds": s.manifest.timeout_seconds
		} ) ).collect();
		Ok( json!( { "scripts": items } ) )
	}

	pub async fn run( &self, name: &str, data: &str ) -> Result< Value, AgentError > {
		let script = match self.load( name ) { Ok( item ) => item, Err( error ) => return Err( error ) };
		script.execute( "manual", data ).await
	}

	pub async fn trigger( &self, event: &str, data: &str ) -> Result< Value, AgentError > {
		if !valid_name( event ) { return Err( invalid( "事件名无效" ) ); }
		let scripts = match self.discover() { Ok( items ) => items, Err( error ) => return Err( error ) };
		let mut results = Vec::new();
		for script in scripts {
			if !script.manifest.enabled || !script.manifest.events.iter().any( |name| name == event ) { continue; }
			match script.execute( event, data ).await { Ok( result ) => results.push( result ), Err( error ) => return Err( error ) }
		}
		if results.is_empty() { return Err( invalid( "没有已启用的脚本订阅此事件" ) ); }
		Ok( json!( { "event": event, "results": results } ) )
	}
}

impl Script {
	async fn execute( &self, event: &str, data: &str ) -> Result< Value, AgentError > {
		let spec = &self.manifest;
		if !spec.enabled { return Err( invalid( "脚本未启用，请检查 script.toml" ) ); }
		if data.len() > 8192 || !matches!( serde_json::from_str::< Value >( data ), Ok( Value::Object( _ ) ) ) {
			return Err( invalid( "事件数据必须为不超过 8 KiB 的 JSON 对象" ) );
		}
		let entry = match child( &self.dir, &spec.entry ) { Ok( path ) => path, Err( error ) => return Err( error ) };
		if !entry.is_file() || !spec.interpreter.is_file() { return Err( invalid( "解释器或入口文件不存在" ) ); }
		// 同一个脚本的手动运行和事件触发共用进程锁，避免上一次未结束时重复执行。
		let lock = match fs::OpenOptions::new().create( true ).truncate( false ).read( true ).write( true ).open( self.dir.join( ".run.lock" ) ) {
			Ok( file ) => file, Err( error ) => return Err( io( error ) ),
		};
		if let Err( error ) = fs2::FileExt::try_lock_exclusive( &lock ) {
			if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() { return Err( AgentError::Busy( format!( "脚本 {} 正在执行", self.name ) ) ); }
			return Err( io( error ) );
		}
		// 数据只通过环境变量传递，不拼接进命令。清空继承环境以免顺带传递服务密钥。
		let mut command = tokio::process::Command::new( &spec.interpreter );
		command.env_clear().args( &spec.interpreter_args ).arg( entry );
		for key in [ "PATH", "SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR", "LANG", "HOME", "USERPROFILE" ] {
			if let Some( value ) = std::env::var_os( key ) { command.env( key, value ); }
		}
		// 脚本运行在清空后的环境中。新旧变量只传同一份已校验的事件，不继承外部同名值。
		command.env( "AETHERISLE_EVENT", event ).env( "AETHERISLE_DATA", data )
			.env( "AIWS_EVENT", event ).env( "AIWS_DATA", data );
		#[ cfg( windows ) ]
		command.creation_flags( 0x08000000 );
		let cancel = CancellationToken::new();
		match crate::tools::process::run_command( &mut command, &self.dir, spec.timeout_seconds, &cancel ).await {
			Ok( result ) if result.is_error => Err( AgentError::Tool( format!( "{}: {}", self.name, result.content ) ) ),
			Ok( result ) => Ok( json!( { "script": self.name, "event": event, "stdout": result.content } ) ),
			Err( error ) => Err( error ),
		}
	}
}
