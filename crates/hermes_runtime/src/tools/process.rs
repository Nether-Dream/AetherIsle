//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/process.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:04:00 Sun

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use hermes_core::{ AgentError, ToolOutput };
use tokio::io::{ AsyncRead, AsyncReadExt };
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

#[ cfg( test ) ]
pub async fn run( workspace: &Path, script: &str, timeout: u64, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	#[ cfg( windows ) ]
	let mut command = {
		let mut command = Command::new( "powershell.exe" );
		let encoded_script = format!( "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new(); $OutputEncoding = [System.Text.UTF8Encoding]::new(); {script}" );
		command.args( [ "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &encoded_script ] ).creation_flags( 0x08000000 );
		command
	};
	#[ cfg( not( windows ) ) ]
	let mut command = {
		let mut command = Command::new( "sh" );
		command.args( [ "-c", script ] );
		command
	};
	run_command( &mut command, workspace, timeout, cancel ).await
}

pub(super) async fn run_argv( executable: &Path, args: &[ String ], workspace: &Path, timeout: u64, cancel: &CancellationToken ) -> Result< String, AgentError > {
	let mut command = Command::new( executable );
	command.args( args );
	#[ cfg( windows ) ]
	command.creation_flags( 0x08000000 );
	match run_command( &mut command, workspace, timeout, cancel ).await { Ok( output ) if !output.is_error => Ok( output.content ), Ok( output ) => Err( AgentError::Tool( output.content ) ), Err( error ) => Err( error ) }
}

pub(crate) async fn run_command( command: &mut Command, workspace: &Path, timeout: u64, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	let mut child = match command.current_dir( workspace ).stdin( Stdio::null() ).stdout( Stdio::piped() ).stderr( Stdio::piped() ).kill_on_drop( true ).spawn() {
		Ok( child ) => child,
		Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
	};
	let pid = child.id();
	let stdout = match child.stdout.take() { Some( stdout ) => stdout, None => return Err( AgentError::Tool( "未取得标准输出管道".into() ) ) };
	let stderr = match child.stderr.take() { Some( stderr ) => stderr, None => return Err( AgentError::Tool( "未取得标准错误管道".into() ) ) };
	let out_task = tokio::spawn( read_output( stdout ) );
	let err_task = tokio::spawn( read_output( stderr ) );
	let mut cancelled = false;
	let mut timed_out = false;
	let status = tokio::select! {
		biased;
		_ = cancel.cancelled() => { cancelled = true; None }
		_ = tokio::time::sleep( Duration::from_secs( timeout ) ) => { timed_out = true; None }
		result = child.wait() => Some( result ),
	};
	if !matches!( &status, Some( Ok( _ ) ) ) && let Err( error ) = terminate( &mut child, pid ).await {
		out_task.abort();
		err_task.abort();
		return Err( error );
	}
	let output = match collect( out_task ).await { Ok( output ) => output, Err( error ) => { err_task.abort(); return Err( error ); } };
	let errors = match collect( err_task ).await { Ok( errors ) => errors, Err( error ) => return Err( error ) };
	if cancelled { return Err( AgentError::Cancelled ); }
	if timed_out { return Ok( ToolOutput { content: format!( "命令超过 {timeout} 秒，已终止。\n{output}\n{errors}" ), is_error: true } ); }
	match status {
		Some( Ok( status ) ) if status.success() => Ok( ToolOutput { content: output, is_error: false } ),
		Some( Ok( status ) ) => Ok( ToolOutput { content: format!( "exit: {status}\nstdout:\n{output}\nstderr:\n{errors}" ), is_error: true } ),
		Some( Err( error ) ) => Err( AgentError::Tool( error.to_string() ) ),
		None => Err( AgentError::Tool( "命令结束状态缺失".into() ) ),
	}
}

async fn read_output< R: AsyncRead + Unpin >( mut pipe: R ) -> Result< String, AgentError > {
	let mut retained = Vec::new();
	let mut buffer = [ 0u8; 4096 ];
	let mut truncated = false;
	loop {
		let count = match pipe.read( &mut buffer ).await {
			Ok( 0 ) => break,
			Ok( count ) => count,
			Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
		};
		let capacity = ( 2 * 1024 * 1024usize ).saturating_sub( retained.len() );
		let keep = capacity.min( count );
		retained.extend_from_slice( &buffer[ ..keep ] );
		if keep < count { truncated = true; }
	}
	let text = match String::from_utf8( retained ) {
		Ok( text ) => text,
		Err( error ) => format!( "{}\n[外部命令包含非 UTF-8 输出，部分字符使用替代符]", String::from_utf8_lossy( error.as_bytes() ) ),
	};
	if truncated { return Err( AgentError::LimitExceeded( "外部程序文字输出超过2 MiB，结果未作为完整输出返回".into() ) ); }
	Ok( text )
}

async fn collect( mut task: tokio::task::JoinHandle< Result< String, AgentError > > ) -> Result< String, AgentError > {
	match tokio::time::timeout( Duration::from_secs( 5 ), &mut task ).await {
		Ok( Ok( result ) ) => result,
		Ok( Err( error ) ) => Err( AgentError::Tool( format!( "输出读取任务：{error}" ) ) ),
		Err( _ ) => { task.abort(); Err( AgentError::Tool( "子进程仍持有输出管道，读取已停止".into() ) ) }
	}
}

async fn terminate( child: &mut tokio::process::Child, pid: Option< u32 > ) -> Result< (), AgentError > {
	let mut tree_error: Option< String > = None;
	#[ cfg( windows ) ]
	match pid {
		Some( id ) => {
			let mut killer = Command::new( "taskkill.exe" );
			killer.args( [ "/PID", &id.to_string(), "/T", "/F" ] ).creation_flags( 0x08000000 ).stdout( Stdio::null() ).stderr( Stdio::null() ).kill_on_drop( true );
			match tokio::time::timeout( Duration::from_secs( 5 ), killer.status() ).await {
				Ok( Ok( status ) ) if status.success() => {}
				Ok( Ok( status ) ) => tree_error = Some( format!( "终止进程树返回 {status}" ) ),
				Ok( Err( error ) ) => tree_error = Some( format!( "终止进程树失败：{error}" ) ),
				Err( _ ) => tree_error = Some( "终止进程树超时".into() ),
			}
		}
		None => tree_error = Some( "无法取得需终止的进程 ID".into() ),
	}
	#[ cfg( not( windows ) ) ]
	{
		let _pid = pid;
		tree_error = Some( "当前非 Windows 平台只支持终止直接子进程，无法确认其后代退出".into() );
	}
	if let Err( error ) = child.start_kill() { tree_error = Some( format!( "终止直接子进程失败：{error}；进程树状态：{tree_error:?}" ) ); }
	match tokio::time::timeout( Duration::from_secs( 5 ), child.wait() ).await {
		Ok( Ok( _ ) ) => {}
		Ok( Err( error ) ) => return Err( AgentError::Tool( format!( "等待子进程退出失败：{error}" ) ) ),
		Err( _ ) => return Err( AgentError::Tool( "命令未能在取消后退出".into() ) ),
	}
	match tree_error {
		Some( error ) => Err( AgentError::Tool( format!( "{error}；无法确认全部子进程已终止" ) ) ),
		None => Ok( () ),
	}
}

#[ cfg( all( test, windows ) ) ]
mod tests {
	use super::*;

	#[ tokio::test ]
	async fn powershell_preserves_chinese_output() {
		let result = run( &std::env::temp_dir(), "Write-Output \"中国 中文验证\"", 10, &CancellationToken::new() ).await;
		let output = match result { Ok( output ) => output, Err( error ) => panic!( "{error}" ) };
		assert!( !output.is_error );
		assert!( output.content.contains( "中国 中文验证" ) );
	}

	#[ tokio::test ]
	async fn timeout_terminates_shell_before_returning() {
		let start = std::time::Instant::now();
		let output = match run( &std::env::temp_dir(), "Start-Sleep -Seconds 30", 1, &CancellationToken::new() ).await {
			Ok( output ) => output,
			Err( error ) => panic!( "{error}" ),
		};
		assert!( output.is_error );
		assert!( output.content.contains( "已终止" ) );
		assert!( start.elapsed() < Duration::from_secs( 12 ) );
	}
}
