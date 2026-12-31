//! ::  Project Path  ->  AetherIsle :: crates/app/src/composer.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:57:33 Mon

use std::{ path::Path, process::Stdio };
use aetherisle_core::AgentError;
use tokio::io::{ AsyncReadExt, AsyncWriteExt };

pub fn initial( line: &str ) -> Option< &str > { match line.trim_end().split_once( char::is_whitespace ) { Some( ( "/prompt" | "/compose", text ) ) => Some( text.trim_start() ), _ if matches!( line.trim(), "/prompt" | "/compose" ) => Some( "" ), _ => None } }

fn arguments( text: &str ) -> Result< Vec< String >, AgentError > {
	if Path::new( text ).is_file() { return Ok( vec![ text.into() ] ); }
	let mut args = Vec::new(); let mut part = String::new(); let mut quote = None; let mut started = false;
	for character in text.chars() {
		match quote {
			Some( delimiter ) if character == delimiter => quote = None,
			Some( _ ) => part.push( character ),
			None if matches!( character, '\'' | '"' ) => { quote = Some( character ); started = true; },
			None if character.is_whitespace() => { if started { args.push( std::mem::take( &mut part ) ); started = false; } },
			None => { part.push( character ); started = true; },
		}
	}
	if quote.is_some() { return Err( AgentError::InvalidInput( "EDITOR的引号不匹配".into() ) ); }
	if started { args.push( part ); }
	if args.is_empty() || args.len() > 32 || text.len() > 8192 { return Err( AgentError::InvalidInput( "EDITOR须为可执行文件及不超过31个参数；不会经过shell解释".into() ) ); } Ok( args )
}

pub async fn edit( home: &Path, workspace: &Path, initial: &str ) -> Result< Option< String >, AgentError > {
	if initial.len() > 1024 * 1024 { return Err( AgentError::LimitExceeded( "输入草稿最多1MiB".into() ) ); }
	let editor = [ "HERMES_EDITOR", "VISUAL", "EDITOR" ].into_iter().find_map( |name| match std::env::var( name ) { Ok( value ) if !value.trim().is_empty() => Some( value ), _ => None } );
	let args = match arguments( match &editor { Some( value ) => value, None => if cfg!( windows ) { "notepad.exe" } else { "vi" } } ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let directory = home.join( "drafts" ); if let Err( error ) = tokio::fs::create_dir_all( &directory ).await { return Err( AgentError::Io( error.to_string() ) ); }
	let path = directory.join( format!( "prompt-{}.md", uuid::Uuid::new_v4() ) );
	let mut file = match tokio::fs::OpenOptions::new().write( true ).create_new( true ).open( &path ).await { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	if let Err( error ) = file.write_all( initial.as_bytes() ).await { return Err( AgentError::Io( error.to_string() ) ); } drop( file );
	let mut command = tokio::process::Command::new( &args[ 0 ] ); command.args( &args[ 1.. ] ).arg( &path ).current_dir( workspace ).stdin( Stdio::inherit() ).stdout( Stdio::inherit() ).stderr( Stdio::inherit() ).kill_on_drop( true );
	let mut child = match command.spawn() { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( format!( "启动编辑器失败：{error}；草稿保留在{}", path.display() ) ) ) };
	let status = tokio::select! { result = child.wait() => result, result = tokio::signal::ctrl_c() => { let _ = child.kill().await; let _ = child.wait().await; return Err( AgentError::Io( format!( "编辑已中断，草稿保留在{}；信号结果：{result:?}", path.display() ) ) ); } };
	match status { Ok( value ) if value.success() => {}, _ => return Err( AgentError::Io( format!( "编辑器未成功退出，草稿保留在{}", path.display() ) ) ) }
	let metadata = match tokio::fs::symlink_metadata( &path ).await { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > 1024 * 1024 { return Err( AgentError::InvalidInput( "编辑后的草稿须为最多1MiB的普通UTF-8文件，未发送".into() ) ); }
	#[ cfg( windows ) ] { use std::os::windows::fs::MetadataExt; if metadata.file_attributes() & 0x400 != 0 { return Err( AgentError::InvalidInput( "编辑后的草稿不能是重解析点，未发送".into() ) ); } }
	let file = match tokio::fs::File::open( &path ).await { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) }; let mut text = String::new();
	if let Err( error ) = file.take( 1024 * 1024 + 1 ).read_to_string( &mut text ).await { return Err( AgentError::Io( error.to_string() ) ); }
	if text.len() > 1024 * 1024 { return Err( AgentError::LimitExceeded( "编辑后的草稿超过1MiB，未发送".into() ) ); }
	if let Err( error ) = tokio::fs::remove_file( &path ).await { return Err( AgentError::Io( format!( "草稿已读，但清理失败：{error}；未发送" ) ) ); }
	if text.trim().is_empty() { Ok( None ) } else { Ok( Some( text ) ) }
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn editor_arguments_keep_windows_paths_and_shell_metacharacters_literal() {
		let value = match arguments( "\"C:\\Program Files\\editor.exe\" --wait '中文 文件' $(literal)" ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( value, [ "C:\\Program Files\\editor.exe", "--wait", "中文 文件", "$(literal)" ] ); assert!( arguments( "\"unclosed" ).is_err() ); assert_eq!( initial( "/compose 中文" ), Some( "中文" ) ); assert_eq!( initial( "/prompt\n" ), Some( "" ) );
	}
}
