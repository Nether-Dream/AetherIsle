//! ::  Project Path  ->  AetherIsle :: crates/app/src/web/workspaces.rs :: main
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2027-01-01

use super::{ AgentError, ApiError, Arc, ChatState, Deserialize, Json, Path, SessionId, State, Uuid, json };
use serde_json::Value;
use std::{ fs, io::Read, path::{ Component, Path as FsPath, PathBuf } };

#[ derive( Deserialize ) ]
#[ serde( tag = "action", rename_all = "snake_case", deny_unknown_fields ) ]
pub(super) enum Change {
	Add { path: String, name: String },
	Assign { task: SessionId, workspace_id: Uuid },
	Link { session: SessionId, workspace_id: String },
	Unlink { session: SessionId, link_id: Uuid },
	Update { id: Uuid, revision: Uuid, name: String, archived: bool },
}

fn invalid( message: &str ) -> AgentError { AgentError::InvalidInput( message.into() ) }

fn linked( metadata: &fs::Metadata ) -> bool {
	#[ cfg( windows ) ]
	{
		use std::os::windows::fs::MetadataExt;
		// Windows 的目录联接和挂载点也可以跳出原目录。
		metadata.file_attributes() & 0x400 != 0
	}
	#[ cfg( not( windows ) ) ]
	{ metadata.file_type().is_symlink() }
}

// 只登记用户明确指定的本机项目文件夹。目录列表和轮询不会访问磁盘上的项目。
fn root( raw: &str ) -> Result< PathBuf, AgentError > {
	let path = FsPath::new( raw );
	if !path.is_absolute() || path.file_name().is_none() || raw.chars().any( char::is_control )
		|| path.components().any( |part| matches!( part, Component::ParentDir ) ) {
		return Err( invalid( "请选择已有的项目文件夹，或输入它的完整路径" ) );
	}
	#[ cfg( windows ) ]
	if !matches!( path.components().next(), Some( Component::Prefix( p ) ) if matches!( p.kind(), std::path::Prefix::Disk( _ ) | std::path::Prefix::VerbatimDisk( _ ) ) ) {
		return Err( invalid( "请选择本机盘符下的项目文件夹" ) );
	}
	let Ok( info ) = fs::symlink_metadata( path ) else { return Err( invalid( "工作区目录不可用，请检查路径或访问权限" ) ); };
	if !info.is_dir() || linked( &info ) { return Err( invalid( "请选择实际文件夹，不支持链接或目录联接" ) ); }
	let Ok( resolved ) = fs::canonicalize( path ) else { return Err( invalid( "无法确认工作区目录" ) ); };
	#[ cfg( windows ) ]
	if !matches!( resolved.components().next(), Some( Component::Prefix( p ) ) if matches!( p.kind(), std::path::Prefix::VerbatimDisk( _ ) | std::path::Prefix::Disk( _ ) ) ) {
		return Err( invalid( "工作区必须位于本机磁盘" ) );
	}
	if resolved.file_name().is_none() { return Err( invalid( "请指定项目文件夹，不要选择整个磁盘" ) ); }
	Ok( resolved )
}

async fn disk<T: Send + 'static>( op: impl FnOnce() -> Result< T, AgentError > + Send + 'static ) -> Result< T, ApiError > {
	match tokio::task::spawn_blocking( op ).await {
		Ok( Ok( value ) ) => Ok( value ),
		Ok( Err( error ) ) => Err( ApiError( error ) ),
		Err( _ ) => Err( ApiError( AgentError::Io( "工作区读取被中断".into() ) ) ),
	}
}

pub(super) async fn change( State( state ): State< Arc< ChatState > >, Json( change ): Json< Change > ) -> Result< Json< Value >, ApiError > {
	if state.shutdown.is_cancelled() { return Err( ApiError( AgentError::Busy( "服务正在关闭".into() ) ) ); }
	let id = match change {
		Change::Add { path, name } => {
			let resolved = match disk( move || root( path.trim() ) ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let ( Some( folder ), Some( path ) ) = ( resolved.file_name().and_then( |name| name.to_str() ), resolved.to_str() ) else {
				return Err( ApiError( invalid( "目录名需要支持 UTF-8" ) ) );
			};
			let label = if name.trim().is_empty() { folder } else { &name };
			match state.store.add_workspace( label, path.to_owned() ).await {
				Ok( id ) => id, Err( error ) => return Err( ApiError( error ) ),
			}
		},
		Change::Link { session, workspace_id } => {
			// 默认工作区没有目录。请求必须明确选择它，不能把缺失或错误的编号当成默认值。
			let destination = match workspace_id.as_str() {
				"default" => None,
				value => match Uuid::parse_str( value ) {
					Ok( id ) => Some( id ), Err( _ ) => return Err( ApiError( invalid( "请选择工作区" ) ) ),
				},
			};
			match state.store.link_social( session, destination ).await {
				Ok( link ) => link, Err( error ) => return Err( ApiError( error ) ),
			}
		},
		Change::Unlink { session, link_id } => {
			if let Err( error ) = state.store.unlink_social( session, link_id ).await { return Err( ApiError( error ) ); }
			link_id
		},
		Change::Assign { task, workspace_id } => {
			let active = state.active.lock().await;
			if active.contains_key( &task ) { return Err( ApiError( AgentError::Busy( "请等待本轮结束再关联工作区".into() ) ) ); }
			if let Err( error ) = state.store.assign_workspace( task, workspace_id ).await { return Err( ApiError( error ) ); }
			workspace_id
		},
		Change::Update { id, revision, name, archived } => {
			// 与接入工具共用 active 锁，避免在服务启动到一半时归档工作区。
			let active = state.active.lock().await;
			if archived && let Some( settings ) = &state.personal {
				let tasks = match state.store.work_items().await { Ok( rows ) => rows, Err( error ) => return Err( ApiError( error ) ) };
				let key = id.to_string();
				let tools = settings.lock().await.tools.clone();
				for row in tasks.iter().filter( |item| item.workspace_id.as_ref() == Some( &key ) ) {
					let Ok( task ) = row.id.parse::< SessionId >() else { return Err( ApiError( AgentError::Storage( "任务编号损坏".into() ) ) ); };
					if active.contains_key( &task ) || !tools.names( task ).is_empty() {
						return Err( ApiError( AgentError::Busy( "请先结束这个工作区的运行任务并断开相关会话工具".into() ) ) );
					}
				}
			}
			if let Err( error ) = state.store.update_workspace( id, revision, &name, archived ).await { return Err( ApiError( error ) ); }
			id
		},
	};
	Ok( Json( json!( { "id": id } ) ) )
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(super) struct Browse {
	parts: Vec< String >,
}

// 传递逐段名称，不接受客户端提供的绝对路径、父目录、备用数据流或路径分隔符。
fn visible( name: &str ) -> bool {
	let lower = name.to_ascii_lowercase();
	!name.is_empty() && !name.contains( [ '/', '\\', ':' ] ) && !name.ends_with( [ '.', ' ' ] )
		&& !name.chars().any( char::is_control ) && !matches!( lower.as_str(), ".git" | ".ssh" | ".aws" | ".gnupg" | ".env" )
		&& !lower.starts_with( ".env." )
}

fn checked( saved: String ) -> Result< PathBuf, AgentError > {
	let base = match root( &saved ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if base != FsPath::new( &saved ) { return Err( invalid( "工作区位置已改变，请检查原目录" ) ); }
	Ok( base )
}

async fn task_path( state: &ChatState, id: SessionId ) -> Result< String, ApiError > {
	match state.store.task_workspace( id ).await {
		Ok( Some( value ) ) => Ok( value ),
		Ok( None ) => Err( ApiError( invalid( "此任务没有关联工作区" ) ) ),
		Err( error ) => Err( ApiError( error ) ),
	}
}

pub(super) async fn task_root( state: &ChatState, id: SessionId ) -> Result< PathBuf, ApiError > {
	let saved = match task_path( state, id ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	disk( move || checked( saved ) ).await
}

fn browse( saved: String, parts: Vec< String > ) -> Result< Value, AgentError > {
	const PREVIEW: u64 = 128 * 1024;
	const LIMIT: usize = 500;
	let base = match checked( saved ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if parts.len() > 64 { return Err( invalid( "目录层级太深" ) ); }
	let mut path = base.clone();
	for part in &parts {
		if !visible( part ) { return Err( invalid( "此路径不可浏览" ) ); }
		path.push( part );
		let Ok( info ) = fs::symlink_metadata( &path ) else { return Err( invalid( "文件已移动或无法访问，请刷新目录" ) ); };
		if linked( &info ) { return Err( invalid( "不跟随链接或目录联接" ) ); }
	}
	if !matches!( fs::canonicalize( &path ), Ok( resolved ) if resolved.starts_with( &base ) ) {
		return Err( invalid( "文件不在当前工作区内" ) );
	}
	let Ok( info ) = fs::symlink_metadata( &path ) else { return Err( invalid( "无法访问文件或目录" ) ); };
	if linked( &info ) { return Err( invalid( "文件位置已改变" ) ); }
	if info.is_dir() {
		let Ok( entries ) = fs::read_dir( &path ) else { return Err( invalid( "无法读取此目录" ) ); };
		let mut rows = Vec::new();
		let mut skipped = 0_usize;
		let mut limited = false;
		for entry in entries {
			let Ok( entry ) = entry else { skipped += 1; continue; };
			let Ok( name ) = entry.file_name().into_string() else { skipped += 1; continue; };
			if !visible( &name ) { continue; }
			let Ok( info ) = entry.metadata() else { skipped += 1; continue; };
			if linked( &info ) || ( !info.is_dir() && !info.is_file() ) { skipped += 1; continue; }
			if rows.len() == LIMIT { limited = true; break; }
			rows.push( ( !info.is_dir(), name, info.len() ) );
		}
		rows.sort();
		let items: Vec< _ > = rows.into_iter().map( |( file, name, size )| json!( { "name": name, "directory": !file, "size": size } ) ).collect();
		return Ok( json!( { "items": items, "limited": limited, "skipped": skipped } ) );
	}
	if !info.is_file() || info.len() > PREVIEW { return Err( invalid( "只预览不超过 128 KiB 的 UTF-8 文本文件" ) ); }
	let Ok( file ) = fs::File::open( &path ) else { return Err( invalid( "无法打开文件" ) ); };
	let mut text = String::new();
	if file.take( PREVIEW + 1 ).read_to_string( &mut text ).is_err() || text.contains( '\0' ) || text.len() as u64 > PREVIEW {
		return Err( invalid( "只预览不超过 128 KiB 的 UTF-8 文本文件" ) );
	}
	Ok( json!( { "text": text } ) )
}

// 文件内容仅响应任务窗口的显式浏览操作，不进入提示词、渠道回执或模型工具列表。
pub(super) async fn files( State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, Json( input ): Json< Browse > ) -> Result< Json< Value >, ApiError > {
	let path = match task_path( &state, id ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
	match disk( move || browse( path, input.parts ) ).await {
		Ok( data ) => Ok( Json( data ) ), Err( error ) => Err( error ),
	}
}

#[ cfg( test ) ]
mod tests {
	use super::*;

	#[ test ]
	fn task_directory_reads_only_normal_children() {
		// 只读本 crate 的公开清单，无需创建或删除任何用户目录。
		let Ok( base ) = root( env!( "CARGO_MANIFEST_DIR" ) ) else { panic!( "测试目录不可用" ); };
		let path = base.to_string_lossy().into_owned();
		let Ok( data ) = browse( path.clone(), vec![ "Cargo.toml".into() ] ) else { panic!( "清单预览失败" ); };
		assert!( data["text"].as_str().is_some_and( |text| text.contains( "package" ) ) );
		for part in [ "..", ".", ".GIT", ".env", ".env.local", ".ssh", "src/../Cargo.toml", "D:\\", "x:y", "a\\b" ] {
			assert!( browse( path.clone(), vec![ part.into() ] ).is_err() );
		}
		assert!( root( ".." ).is_err() );
	}
}
