//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/speech_models.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:03:00 Mon

use std::path::Path;
use hermes_core::AgentError;

pub fn convert_neucodec( source: &Path, output: &Path ) -> Result< (), AgentError > {
	let source = match std::fs::canonicalize( source ) { Ok( path ) => path, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	match std::fs::metadata( &source ) { Ok( meta ) if meta.is_file() && meta.len() > 0 && meta.len() <= 2 * 1024 * 1024 * 1024 => {}, Ok( _ ) => return Err( AgentError::InvalidInput( "NeuCodec源文件须为不超过2GiB的本地模型文件".into() ) ), Err( error ) => return Err( AgentError::Io( error.to_string() ) ) }
	if output.exists() { return Err( AgentError::InvalidInput( "转换目标已存在，不覆盖已有权重".into() ) ); }
	let parent = match output.parent() { Some( path ) if !path.as_os_str().is_empty() => path, _ => Path::new( "." ) };
	let temporary = parent.join( format!( ".hermes-neucodec-{}.safetensors", uuid::Uuid::new_v4() ) );
	let result = neutts::download::convert_neucodec_checkpoint( &source, &temporary, 16, "neuphonic/neucodec" );
	if let Err( error ) = result { let _cleanup = std::fs::remove_file( &temporary ); return Err( AgentError::Tool( format!( "Rust原生NeuCodec转换失败：{error}" ) ) ); }
	let file = match std::fs::File::open( &temporary ) { Ok( file ) => file, Err( error ) => { let _cleanup = std::fs::remove_file( &temporary ); return Err( AgentError::Io( error.to_string() ) ); } };
	if let Err( error ) = file.sync_all() { let _cleanup = std::fs::remove_file( &temporary ); return Err( AgentError::Io( error.to_string() ) ); }
	if let Err( error ) = std::fs::hard_link( &temporary, output ) { let _cleanup = std::fs::remove_file( &temporary ); return Err( AgentError::Io( format!( "转换结果未提交；目标须不存在且文件系统支持硬链接：{error}" ) ) ); }
	if let Err( error ) = std::fs::remove_file( &temporary ) { return Err( AgentError::Io( format!( "转换已完成，但临时硬链接清理失败：{error}" ) ) ); }
	Ok( () )
}
