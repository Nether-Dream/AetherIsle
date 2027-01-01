//! ::  Project Path  ->  AetherIsle :: crates/app/src/web/task_link.rs :: main
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2027-01-01

use super::*;
use std::{ fs, io::Write, path::Path as DiskPath, sync::OnceLock };

const PROTOCOL: &str = "AetherIsle.tasks.v1";

// 进程标识仅用于识别过期端口，既不是远程认证，也不授予执行权限。
fn process_id() -> Uuid {
	static ID: OnceLock< Uuid > = OnceLock::new();
	*ID.get_or_init( Uuid::new_v4 )
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(super) struct Switch { enabled: bool }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Descriptor { protocol: String, port: Option< u16 >, process: Uuid }

fn link_file( root: &DiskPath ) -> std::path::PathBuf { root.join( "config" ).join( "task-port.json" ) }
fn io( error: std::io::Error ) -> AgentError { AgentError::Io( format!( "任务端口配置：{error}" ) ) }

fn read( path: &DiskPath ) -> Result< Option< Descriptor >, AgentError > {
	let meta = match fs::symlink_metadata( path ) {
		Ok( value ) => value,
		Err( error ) if error.kind() == std::io::ErrorKind::NotFound => return Ok( None ),
		Err( error ) => return Err( io( error ) ),
	};
	if meta.is_file() && meta.len() <= 1024 {
		let bytes = match fs::read( path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		if let Ok( info ) = serde_json::from_slice::< Descriptor >( &bytes ) && info.protocol == PROTOCOL {
			return Ok( Some( info ) );
		}
	}
	Err( AgentError::InvalidInput( "无法识别 config/task-port.json，已保留原文件".into() ) )
}

fn write( path: &DiskPath, port: Option< u16 > ) -> Result< (), AgentError > {
	let temp = path.with_file_name( format!( ".task-port-{}.tmp", Uuid::new_v4() ) );
	let data = json!( { "protocol": PROTOCOL, "port": port, "process": process_id() } ).to_string();
	let mut file = match fs::File::create_new( &temp ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
	if let Err( error ) = file.write_all( data.as_bytes() ).and_then( |()| file.sync_all() ) { return Err( io( error ) ); }
	drop( file );
	match fs::rename( temp, path ) { Ok( () ) => Ok( () ), Err( error ) => Err( io( error ) ) }
}

pub(super) fn refresh( root: &DiskPath, port: u16 ) -> Result< (), AgentError > {
	let path = link_file( root );
	match read( &path ) {
		Ok( Some( descriptor ) ) if descriptor.port.is_some() => write( &path, Some( port ) ),
		Ok( _ ) => Ok( () ), Err( error ) => Err( error ),
	}
}

pub(super) async fn inspect( State( state ): State< Arc< ChatState > > ) -> Result< Json< serde_json::Value >, ApiError > {
	let Some( personal ) = &state.personal else { return Err( ApiError( AgentError::NotFound( "档案不可用".into() ) ) ); };
	let saved = personal.lock().await;
	let path = link_file( &saved.root );
	let info = match read( &path ) { Ok( info ) => info, Err( error ) => return Err( ApiError( error ) ) };
	let enabled = matches!( info, Some( entry ) if entry.port.is_some() && entry.process == process_id() );
	Ok( Json( json!( { "protocol": PROTOCOL, "profile": saved.agent_id, "process": process_id(), "file": path, "enabled": enabled } ) ) )
}

pub(super) async fn change( State( state ): State< Arc< ChatState > >, headers: HeaderMap, Json( change ): Json< Switch > ) -> Result< StatusCode, ApiError > {
	// 请求已通过 Host/Origin 校验；不接受从 JSON 指定的目标地址或路径。
	let port = match header_text( &headers, "host" ).and_then( |host| host.rsplit_once( ':' ) ) {
		Some( ( "127.0.0.1" | "localhost", raw ) ) => match raw.parse::< u16 >() {
			Ok( port ) if port != 0 => port, _ => return Err( ApiError( AgentError::InvalidInput( "端口无效".into() ) ) ),
		},
		_ => return Err( ApiError( AgentError::InvalidInput( "仅支持本机 IPv4 连接".into() ) ) ),
	};
	let Some( personal ) = &state.personal else { return Err( ApiError( AgentError::NotFound( "档案不可用".into() ) ) ); };
	let saved = personal.lock().await;
	if saved.agent_id.is_none() { return Err( ApiError( AgentError::InvalidInput( "需要独立档案编号".into() ) ) ); }
	let path = link_file( &saved.root );
	if let Err( error ) = read( &path ) { return Err( ApiError( error ) ); }
	match write( &path, change.enabled.then_some( port ) ) {
		Ok( () ) => Ok( StatusCode::NO_CONTENT ), Err( error ) => Err( ApiError( error ) ),
	}
}
