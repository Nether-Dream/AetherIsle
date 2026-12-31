//! ::  Project Path  ->  AetherIsle :: crates/app/src/git_workspace.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 14:00:10 Mon

use std::{ path::{ Path, PathBuf }, process::Stdio, time::Duration };
use aetherisle_core::AgentError;
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio::io::AsyncReadExt;

#[ derive( clap::Subcommand, Deserialize ) ]
#[ serde( tag = "action", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum Action { List, New { name: Option< String > }, Prune { #[ arg( long ) ] #[ serde( default ) ] dry_run: bool } }

fn git_path( path: &Path ) -> Result< PathBuf, AgentError > {
	#[ cfg( windows ) ] {
		let text = match path.to_str() { Some( value ) => value, None => return Err( AgentError::InvalidInput( "Git路径不能包含无效Unicode".into() ) ) };
		if let Some( rest ) = text.strip_prefix( "\\\\?\\UNC\\" ) { return Ok( PathBuf::from( format!( "\\\\{rest}" ) ) ); }
		if let Some( rest ) = text.strip_prefix( "\\\\?\\" ) { return Ok( PathBuf::from( rest ) ); }
	}
	Ok( path.to_owned() )
}

async fn git( workspace: &Path, args: &[ &std::ffi::OsStr ] ) -> Result< String, AgentError > {
	let workspace = match git_path( workspace ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let mut command = tokio::process::Command::new( "git" ); command.args( [ "-c", "core.longpaths=true", "-C" ] ).arg( workspace ).args( args ).stdin( Stdio::null() ).stdout( Stdio::piped() ).stderr( Stdio::piped() ).kill_on_drop( true );
	#[ cfg( windows ) ] command.creation_flags( 0x08000000 );
	let mut child = match command.spawn() { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( format!( "无法启动本机Git：{error}" ) ) ) };
	let stdout = match child.stdout.take() { Some( value ) => value, None => return Err( AgentError::Io( "Git缺少输出管道".into() ) ) }; let stderr = match child.stderr.take() { Some( value ) => value, None => return Err( AgentError::Io( "Git缺少错误管道".into() ) ) };
	let operation = async { let mut output = Vec::new(); let mut errors = Vec::new(); let mut stdout = stdout.take( 1024 * 1024 + 1 ); let mut stderr = stderr.take( 64 * 1024 + 1 ); let ( read, error_read ) = tokio::join!( stdout.read_to_end( &mut output ), stderr.read_to_end( &mut errors ) ); if read.is_err() || error_read.is_err() { return Err( AgentError::Io( "读取Git输出失败".into() ) ); }
		if output.len() > 1024 * 1024 || errors.len() > 64 * 1024 { return Err( AgentError::LimitExceeded( "Git输出超过限额".into() ) ); } let status = match child.wait().await { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) }; if !status.success() { return Err( AgentError::Io( format!( "Git操作失败：{}", String::from_utf8_lossy( &errors ) ) ) ); }
		if output.is_empty() { output = errors; } match String::from_utf8( output ) { Ok( value ) => Ok( value ), Err( _ ) => Err( AgentError::Io( "Git输出不是UTF-8".into() ) ) } };
	let result = match tokio::time::timeout( Duration::from_secs( 60 ), operation ).await { Ok( value ) => value, Err( _ ) => Err( AgentError::Io( "Git操作超过60秒；请核对worktree list，未自动重试".into() ) ) };
	if result.is_err() { let _ = child.kill().await; let _ = child.wait().await; } result
}
fn plain_directory( path: &Path ) -> Result< (), AgentError > {
	let metadata = match std::fs::symlink_metadata( path ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	if !metadata.is_dir() || metadata.file_type().is_symlink() { return Err( AgentError::InvalidInput( "工作树目录不能是链接".into() ) ); }
	#[ cfg( windows ) ] { use std::os::windows::fs::MetadataExt; if metadata.file_attributes() & 0x400 != 0 { return Err( AgentError::InvalidInput( "工作树目录不能是重解析点".into() ) ); } } Ok( () )
}

pub async fn run( home: &Path, workspace: &Path, action: &Action ) -> Result< Value, AgentError > {
	let repository = match git( workspace, &[ "rev-parse".as_ref(), "--show-toplevel".as_ref() ] ).await { Ok( value ) => PathBuf::from( value.trim() ), Err( error ) => return Err( error ) };
	match action {
		Action::List => match git( &repository, &[ "worktree".as_ref(), "list".as_ref(), "--porcelain".as_ref(), "-z".as_ref() ] ).await {
			Ok( text ) => { let mut entries = Vec::new(); let mut entry = serde_json::Map::new(); for line in text.split( '\0' ) { if line.is_empty() { if !entry.is_empty() { entries.push( Value::Object( std::mem::take( &mut entry ) ) ); } continue; } let ( key, value ) = match line.split_once( ' ' ) { Some( value ) => value, None => ( line, "true" ) }; entry.insert( key.into(), json!( value ) ); } if !entry.is_empty() { entries.push( Value::Object( entry ) ); } Ok( json!( { "repository": repository, "worktrees": entries } ) ) }, Err( error ) => Err( error ),
		},
		Action::New { name } => {
			let name = match name { Some( value ) => value.clone(), None => format!( "task-{}", uuid::Uuid::new_v4() ) };
			if name.is_empty() || name.len() > 64 || !name.bytes().all( |byte| byte.is_ascii_alphanumeric() || matches!( byte, b'-' | b'_' ) ) || [ "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9" ].contains( &name.to_ascii_lowercase().as_str() ) { return Err( AgentError::InvalidInput( "工作树名称须为1..64位字母、数字、短横线或下划线，不能是Windows设备名".into() ) ); }
			let home = match std::fs::canonicalize( home ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) }; let parent = home.join( "worktrees" ); if let Err( error ) = std::fs::create_dir_all( &parent ) { return Err( AgentError::Io( error.to_string() ) ); }
			if let Err( error ) = plain_directory( &parent ) { return Err( error ); } let parent = match std::fs::canonicalize( parent ) { Ok( value ) if value.starts_with( &home ) => value, _ => return Err( AgentError::InvalidInput( "工作树目录越界".into() ) ) }; let path = parent.join( name );
			if path.exists() { return Err( AgentError::InvalidInput( "工作树目标已存在，不覆盖".into() ) ); }
			let path = match git_path( &path ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = git( &repository, &[ "worktree".as_ref(), "add".as_ref(), "--detach".as_ref(), path.as_os_str(), "HEAD".as_ref() ] ).await { return Err( error ); }
			Ok( json!( { "created": path, "repository": repository, "base": "HEAD", "uncommitted_changes_copied": false, "running_workspace": workspace, "restart_required": true } ) )
		},
		Action::Prune { dry_run } => { let mut args = vec![ "worktree".as_ref(), "prune".as_ref(), "--verbose".as_ref() ]; if *dry_run { args.push( "--dry-run".as_ref() ); } match git( &repository, &args ).await { Ok( value ) => Ok( json!( { "dry_run": dry_run, "report": value, "scope": "Git判定过期的工作树登记，不删除工作目录或强制清理锁" } ) ), Err( error ) => Err( error ) } },
	}
}
