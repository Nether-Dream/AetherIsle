//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/local_models_gpu.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:15:46 Mon

use std::{ path::PathBuf, process::Stdio, time::{ Duration, SystemTime, UNIX_EPOCH } };
use serde::Serialize;
use tokio::{ io::AsyncReadExt, process::Command };

#[ derive( Debug, Serialize ) ]
pub(super) struct GpuSample { pub source: &'static str, pub sampled_at_ms: Option< u128 >, pub used_mb: Option< u64 >, pub free_mb: Option< u64 >, pub devices: usize, pub notice: String }

fn parse( text: &str ) -> Option< ( u64, u64, usize ) > {
	let mut used = 0_u64;
	let mut free = 0_u64;
	let mut devices = 0;
	for line in text.lines().filter( |line| !line.trim().is_empty() ) {
		let columns: Vec< _ > = line.split( ',' ).map( str::trim ).collect();
		if columns.len() != 2 || devices >= 128 { return None; }
		let ( Ok( current_used ), Ok( current_free ) ) = ( columns[ 0 ].parse::< u64 >(), columns[ 1 ].parse::< u64 >() ) else { return None; };
		let ( Some( next_used ), Some( next_free ) ) = ( used.checked_add( current_used ), free.checked_add( current_free ) ) else { return None; };
		used = next_used;
		free = next_free;
		devices += 1;
	}
	if devices == 0 { None } else { Some( ( used, free, devices ) ) }
}

fn executable() -> Option< PathBuf > {
	#[ cfg( windows ) ]
	let candidates = {
		let mut paths = Vec::new();
		if let Some( root ) = std::env::var_os( "SystemRoot" ) { paths.push( PathBuf::from( root ).join( "System32/nvidia-smi.exe" ) ); }
		if let Some( root ) = std::env::var_os( "ProgramFiles" ) { paths.push( PathBuf::from( root ).join( "NVIDIA Corporation/NVSMI/nvidia-smi.exe" ) ); }
		paths
	};
	#[ cfg( not( windows ) ) ]
	let candidates = vec![ PathBuf::from( "/usr/bin/nvidia-smi" ), PathBuf::from( "/usr/local/bin/nvidia-smi" ) ];
	candidates.into_iter().find( |path| path.is_absolute() && path.is_file() )
}

pub(super) async fn sample() -> GpuSample {
	let timestamp = match SystemTime::now().duration_since( UNIX_EPOCH ) { Ok( value ) => Some( value.as_millis() ), Err( _ ) => None };
	let mut result = GpuSample { source: "nvidia-smi", sampled_at_ms: timestamp, used_mb: None, free_mb: None, devices: 0, notice: "未发现系统安装的 NVIDIA 采样程序；AMD/Intel 显存未采样。".into() };
	let Some( executable ) = executable() else { return result; };
	let mut command = Command::new( executable );
	command.args( [ "--query-gpu=memory.used,memory.free", "--format=csv,noheader,nounits" ] ).stdin( Stdio::null() ).stdout( Stdio::piped() ).stderr( Stdio::null() ).kill_on_drop( true );
	#[ cfg( windows ) ]
	command.creation_flags( 0x08000000 );
	let mut child = match command.spawn() { Ok( child ) => child, Err( _ ) => { result.notice = "无法启动 GPU 只读采样程序。".into(); return result; } };
	let Some( stdout ) = child.stdout.take() else { result.notice = "GPU 采样未返回输出管道。".into(); return result; };
	let mut bytes = Vec::new();
	let outcome = tokio::time::timeout( Duration::from_secs( 3 ), async {
		if let Err( error ) = stdout.take( 65537 ).read_to_end( &mut bytes ).await { return Err( error ); }
		if bytes.len() > 65536 { return Err( std::io::Error::other( "GPU output exceeds limit" ) ); }
		child.wait().await
	} ).await;
	match outcome {
		Ok( Ok( status ) ) if status.success() => {
			if let Ok( text ) = std::str::from_utf8( &bytes ) && let Some( ( used, free, devices ) ) = parse( text ) {
				result.used_mb = Some( used ); result.free_mb = Some( free ); result.devices = devices;
				result.notice = "NVIDIA 设备瞬时采样总和，包含其他程序；多卡空闲量不能视为单卡连续预算。".into();
			} else { result.notice = "GPU 采样格式不支持或数值不可用；未用声明预算替代实际值。".into(); }
		},
		_ => { if let Err( _error ) = child.kill().await {} result.notice = "GPU 采样失败或超过 3 秒；实际值未知。".into(); },
	}
	result
}

#[ cfg( test ) ]
mod tests {
	use super::parse;
	#[ test ]
	fn validates_device_samples_without_inventing_missing_values() {
		assert_eq!( parse( "100, 900\r\n200, 800\n" ), Some( ( 300, 1700, 2 ) ) );
		assert_eq!( parse( "N/A, 100" ), None );
		assert_eq!( parse( "" ), None );
		assert_eq!( parse( "18446744073709551615, 1\n1, 0" ), None );
	}
}
