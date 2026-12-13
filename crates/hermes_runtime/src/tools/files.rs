//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/files.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:04:00 Sun

use std::path::{ Path, PathBuf };
use hermes_core::{ AgentError, ToolOutput };
use tokio::io::{ AsyncReadExt, AsyncWriteExt };
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(super) const MAX_FILE: u64 = 1024 * 1024;
static WRITE_LOCK: tokio::sync::Mutex< () > = tokio::sync::Mutex::const_new( () );

pub(super) fn validate_change( path: &str, before: Option< &str >, after: &str ) -> Result< (), AgentError > {
	let extension = match Path::new( path ).extension().and_then( |value| value.to_str() ) { Some( value ) => value.to_ascii_lowercase(), None => return Ok( () ) };
	let parse = |text: &str| -> Result< (), String > { match extension.as_str() { "json" => match serde_json::from_str::< serde_json::Value >( text ) { Ok( _ ) => Ok( () ), Err( error ) => Err( error.to_string() ) }, "toml" => match toml::from_str::< toml::Value >( text ) { Ok( _ ) => Ok( () ), Err( error ) => Err( error.to_string() ) }, "yaml" | "yml" => match serde_yaml_ng::from_str::< serde_yaml_ng::Value >( text ) { Ok( _ ) => Ok( () ), Err( error ) => Err( error.to_string() ) }, _ => Ok( () ) } };
	if let Some( before ) = before && parse( before ).is_err() { return Ok( () ); }
	match parse( after ) { Ok( () ) => Ok( () ), Err( error ) => Err( AgentError::Tool( format!( "修改引入新的{extension}语法错误，未提交：{error}" ) ) ) }
}

pub(super) fn joined( workspace: &Path, path: &str ) -> Result< PathBuf, AgentError > {
	if path.trim().is_empty() { return Err( AgentError::Tool( "路径不能为空".into() ) ); }
	#[ cfg( windows ) ]
	{
		let supplied = Path::new( path );
		for component in supplied.components() {
			if let std::path::Component::Normal( value ) = component {
				let text = value.to_string_lossy();
				if text.contains( ":" ) || text.ends_with( [ '.', ' ' ] ) { return Err( AgentError::Tool( "不支持备用数据流或有歧义的 Windows 文件名".into() ) ); }
			}
		}
	}
	Ok( workspace.join( path ) )
}

pub(super) fn plain_metadata( metadata: &std::fs::Metadata ) -> bool {
	if metadata.file_type().is_symlink() { return false; }
	#[ cfg( windows ) ]
	{
		use std::os::windows::fs::MetadataExt;
		if metadata.file_attributes() & 0x400 != 0 { return false; }
	}
	true
}

pub(crate) fn check_plain_components( path: &Path ) -> Result< (), AgentError > {
	for ancestor in path.ancestors() {
		if ancestor.as_os_str().is_empty() { continue; }
		let metadata = match std::fs::symlink_metadata( ancestor ) { Ok( metadata ) => metadata, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		if !plain_metadata( &metadata ) { return Err( AgentError::Tool( "文件工具不跟随符号链接或 Windows 重解析点".into() ) ); }
	}
	Ok( () )
}

pub(super) async fn existing( workspace: &Path, path: &str ) -> Result< PathBuf, AgentError > {
	let joined = match joined( workspace, path ) { Ok( joined ) => joined, Err( error ) => return Err( error ) };
	if let Err( error ) = check_plain_components( &joined ) { return Err( error ); }
	let resolved = match tokio::fs::canonicalize( joined ).await {
		Ok( resolved ) => resolved,
		Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
	};
	if !resolved.starts_with( workspace ) { return Err( AgentError::Tool( "路径超出当前工作区".into() ) ); }
	Ok( resolved )
}

pub async fn read( workspace: &Path, path: &str, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	let resolved = match existing( workspace, path ).await { Ok( resolved ) => resolved, Err( error ) => return Err( error ) };
	let file = match tokio::fs::File::open( &resolved ).await {
		Ok( file ) => file,
		Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
	};
	match file.metadata().await { Ok( metadata ) if metadata.is_file() => {}, Ok( _ ) => return Err( AgentError::Tool( "路径不是普通文件".into() ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }
	let mut bytes = Vec::new();
	let mut reader = file.take( MAX_FILE + 1 );
	let result = tokio::select! {
		biased;
		_ = cancel.cancelled() => return Err( AgentError::Cancelled ),
		result = reader.read_to_end( &mut bytes ) => result,
	};
	if let Err( error ) = result { return Err( AgentError::Tool( error.to_string() ) ); }
	if bytes.len() as u64 > MAX_FILE { return Err( AgentError::Tool( "文件超过 1 MiB".into() ) ); }
	match String::from_utf8( bytes ) {
		Ok( content ) => Ok( ToolOutput { content, is_error: false } ),
		Err( _ ) => Err( AgentError::Tool( "当前仅支持 UTF-8 文本文件".into() ) ),
	}
}

pub async fn write( workspace: &Path, path: &str, content: &str, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	write_checked( workspace, path, content, None, cancel ).await
}

pub(super) async fn write_if_unchanged( workspace: &Path, path: &str, content: &str, original: &str, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	write_checked( workspace, path, content, Some( original ), cancel ).await
}

pub(super) async fn ensure_parent( workspace: &Path, path: &str ) -> Result< PathBuf, AgentError > {
	let target = match joined( workspace, path ) { Ok( target ) => target, Err( error ) => return Err( error ) };
	let parent = match target.parent() { Some( parent ) => parent, None => return Err( AgentError::Tool( "文件父目录无效".into() ) ) };
	if parent.components().any( |part| matches!( part, std::path::Component::ParentDir ) ) { return Err( AgentError::Tool( "创建目录不接受父目录跳转".into() ) ); }
	let mut ancestor = parent.to_path_buf();
	let mut missing = Vec::new();
	loop {
		match tokio::fs::symlink_metadata( &ancestor ).await { Ok( _ ) => break, Err( error ) if error.kind() == std::io::ErrorKind::NotFound => {}, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }
		let name = match ancestor.file_name() { Some( name ) => name.to_os_string(), None => return Err( AgentError::Tool( "父目录无有效根路径".into() ) ) };
		missing.push( name );
		if !ancestor.pop() { return Err( AgentError::Tool( "父目录无有效根路径".into() ) ); }
	}
	if let Err( error ) = check_plain_components( &ancestor ) { return Err( error ); }
	let mut current = match tokio::fs::canonicalize( ancestor ).await { Ok( path ) => path, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	if !current.starts_with( workspace ) { return Err( AgentError::Tool( "路径超出当前工作区".into() ) ); }
	for part in missing.into_iter().rev() {
		current.push( part );
		match tokio::fs::create_dir( &current ).await { Ok( () ) => {}, Err( error ) if error.kind() == std::io::ErrorKind::AlreadyExists => {}, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }
		if let Err( error ) = check_plain_components( &current ) { return Err( error ); }
	}
	let parent = match tokio::fs::canonicalize( parent ).await { Ok( parent ) => parent, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	if !parent.starts_with( workspace ) { return Err( AgentError::Tool( "路径超出当前工作区".into() ) ); }
	match target.file_name() { Some( name ) => Ok( parent.join( name ) ), None => Err( AgentError::Tool( "文件名无效".into() ) ) }
}

pub(super) async fn create_file( workspace: &Path, path: &str, content: &str, cancel: &CancellationToken ) -> Result< (), AgentError > {
	let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), guard = WRITE_LOCK.lock() => guard };
	if content.len() as u64 > MAX_FILE { return Err( AgentError::LimitExceeded( "文件内容超过1 MiB".into() ) ); }
	if let Err( error ) = validate_change( path, None, content ) { return Err( error ); }
	let target = match ensure_parent( workspace, path ).await { Ok( target ) => target, Err( error ) => return Err( error ) };
	let temporary = target.with_file_name( format!( ".hermes-{}.tmp", Uuid::new_v4() ) );
	let mut file = match tokio::fs::OpenOptions::new().write( true ).create_new( true ).open( &temporary ).await { Ok( file ) => file, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	let result = async {
		if let Err( error ) = file.write_all( content.as_bytes() ).await { return Err( AgentError::Tool( error.to_string() ) ); }
		if let Err( error ) = file.sync_all().await { return Err( AgentError::Tool( error.to_string() ) ); }
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		if let Err( error ) = check_plain_components( &temporary ) { return Err( error ); }
		match tokio::fs::hard_link( &temporary, &target ).await { Ok( () ) => Ok( () ), Err( error ) => Err( AgentError::Tool( format!( "原子创建失败（已有文件不会覆盖）：{error}" ) ) ) }
	}.await;
	drop( file );
	if let Err( error ) = tokio::fs::remove_file( &temporary ).await { return Err( AgentError::Tool( format!( "临时文件清理失败：{error}" ) ) ); }
	result
}

pub(super) async fn remove_if_unchanged( workspace: &Path, path: &str, original: &str, cancel: &CancellationToken ) -> Result< (), AgentError > {
	let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), guard = WRITE_LOCK.lock() => guard };
	let current = match read( workspace, path, cancel ).await { Ok( current ) => current.content, Err( error ) => return Err( error ) };
	if current != original { return Err( AgentError::Tool( "文件已变化，拒绝删除".into() ) ); }
	let path = match existing( workspace, path ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	match tokio::fs::remove_file( path ).await { Ok( () ) => Ok( () ), Err( error ) => Err( AgentError::Tool( error.to_string() ) ) }
}

async fn write_checked( workspace: &Path, path: &str, content: &str, original: Option< &str >, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	let _guard = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), guard = WRITE_LOCK.lock() => guard };
	if content.len() as u64 > MAX_FILE { return Err( AgentError::Tool( "文件内容超过 1 MiB".into() ) ); }
	if let Err( error ) = validate_change( path, original, content ) { return Err( error ); }
	let target = match joined( workspace, path ) { Ok( target ) => target, Err( error ) => return Err( error ) };
	let parent = match target.parent() { Some( parent ) => parent, None => return Err( AgentError::Tool( "文件父目录无效".into() ) ) };
	if let Err( error ) = check_plain_components( parent ) { return Err( error ); }
	let parent = match tokio::fs::canonicalize( parent ).await { Ok( parent ) => parent, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	if !parent.starts_with( workspace ) { return Err( AgentError::Tool( "路径超出当前工作区".into() ) ); }
	match tokio::fs::try_exists( &target ).await {
		Ok( true ) => { if let Err( error ) = existing( workspace, path ).await { return Err( error ); } }
		Ok( false ) => {}
		Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
	}
	let name = match target.file_name() { Some( name ) => name, None => return Err( AgentError::Tool( "文件名无效".into() ) ) };
	let target = parent.join( name );
	let temporary = parent.join( format!( ".hermes-{}.tmp", Uuid::new_v4() ) );
	let mut file = match tokio::fs::OpenOptions::new().write( true ).create_new( true ).open( &temporary ).await {
		Ok( file ) => file,
		Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
	};
	let write_result = async {
		if let Err( error ) = file.write_all( content.as_bytes() ).await { return Err( AgentError::Tool( error.to_string() ) ); }
		if let Err( error ) = file.sync_all().await { return Err( AgentError::Tool( error.to_string() ) ); }
		if let Err( error ) = check_plain_components( &parent ) { return Err( error ); }
		if let Some( original ) = original {
			let current = match read( workspace, path, cancel ).await { Ok( output ) => output.content, Err( error ) => return Err( error ) };
			if current != original { return Err( AgentError::Tool( "编辑期间文件内容发生变化，未写入".into() ) ); }
		}
		Ok( () )
	}.await;
	drop( file );
	let result = match write_result {
		Ok( () ) if cancel.is_cancelled() => Err( AgentError::Cancelled ),
		Ok( () ) => match tokio::fs::rename( &temporary, &target ).await {
			Ok( () ) => Ok( ToolOutput { content: format!( "已写入 {} 字节：{}", content.len(), path ), is_error: false } ),
			Err( error ) => Err( AgentError::Tool( error.to_string() ) ),
		},
		Err( error ) => Err( error ),
	};
	if result.is_err() && let Err( cleanup ) = tokio::fs::remove_file( &temporary ).await {
		return Err( AgentError::Tool( format!( "写入未完成，临时文件清理失败：{cleanup}；{}", temporary.display() ) ) );
	}
	result
}

pub async fn list( workspace: &Path, path: &str, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	let resolved = match existing( workspace, path ).await { Ok( resolved ) => resolved, Err( error ) => return Err( error ) };
	let mut entries = match tokio::fs::read_dir( resolved ).await { Ok( entries ) => entries, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	let mut names = Vec::new();
	loop {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		let entry = match entries.next_entry().await {
			Ok( Some( entry ) ) => entry,
			Ok( None ) => break,
			Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
		};
		if names.len() >= 500 { names.push( "[其余条目已截断]".into() ); break; }
		let kind = match entry.file_type().await {
			Ok( kind ) if kind.is_dir() => "/",
			Ok( kind ) if kind.is_symlink() => " [link]",
			Ok( _ ) => "",
			Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
		};
		names.push( format!( "{}{kind}", entry.file_name().to_string_lossy() ) );
	}
	names.sort();
	Ok( ToolOutput { content: names.join( "\n" ), is_error: false } )
}
