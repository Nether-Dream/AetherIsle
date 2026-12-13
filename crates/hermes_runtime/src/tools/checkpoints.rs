//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/checkpoints.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 14:04:17 Mon

use std::{ fs::{ File, OpenOptions }, io::{ Read, Write }, path::{ Path, PathBuf }, time::{ SystemTime, UNIX_EPOCH } };
use hermes_core::{ AgentError, SessionId, ToolCall };
use serde::{ Deserialize, Serialize };
use serde_json::{ Value, json };
use sha2::{ Digest, Sha256 };
use tokio_util::sync::CancellationToken;
use super::files;

const LIMIT: usize = 32 * 1024 * 1024;
pub struct FileCheckpoints { root: PathBuf, workspace: PathBuf }
pub(crate) struct Pending { path: PathBuf, record: Record, _lock: File }
#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Record { version: u32, workspace: PathBuf, session: SessionId, id: String, tool: String, call_id: String, created_at: u64, status: String, files: Vec< Change > }
#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Change { path: String, before: Option< String >, after: Option< String >, after_known: bool }
fn io( error: std::io::Error ) -> AgentError { AgentError::Io( error.to_string() ) }
fn invalid( message: &str ) -> AgentError { AgentError::InvalidInput( message.into() ) }
fn save( path: &Path, record: &Record ) -> Result< (), AgentError > {
	let bytes = match serde_json::to_vec( record ) { Ok( value ) if value.len() <= LIMIT => value, Ok( _ ) => return Err( AgentError::LimitExceeded( "文件检查点超过32MiB".into() ) ), Err( error ) => return Err( invalid( &error.to_string() ) ) };
	let temporary = path.with_extension( format!( "{}.tmp", uuid::Uuid::new_v4() ) );
	let mut file = match OpenOptions::new().create_new( true ).write( true ).open( &temporary ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let written = file.write_all( &bytes ).and_then( |()| file.sync_all() ); drop( file );
	let result = match written { Ok( () ) => std::fs::rename( &temporary, path ), Err( error ) => Err( error ) }; if let Err( error ) = result { let _ = std::fs::remove_file( &temporary ); return Err( io( error ) ); } Ok( () )
}

#[ cfg( test ) ]
#[ path = "checkpoints_tests.rs" ]
mod tests;
fn load( path: &Path ) -> Result< Record, AgentError > {
	if let Err( error ) = files::check_plain_components( path ) { return Err( error ); }
	match std::fs::metadata( path ) { Ok( value ) if value.is_file() && value.len() <= LIMIT as u64 => {}, _ => return Err( invalid( "检查点必须是最多32MiB的普通文件" ) ) }
	let file = match File::open( path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let mut bytes = Vec::new();
	if let Err( error ) = file.take( LIMIT as u64 + 1 ).read_to_end( &mut bytes ) { return Err( io( error ) ); }
	if bytes.len() > LIMIT { return Err( AgentError::LimitExceeded( "文件检查点超过32MiB".into() ) ); }
	match serde_json::from_slice::< Record >( &bytes ) { Ok( value ) if value.version == 1 && value.files.len() <= 64 => Ok( value ), _ => Err( invalid( "文件检查点无效" ) ) }
}

impl FileCheckpoints {
	pub fn open( home: &Path, workspace: &Path ) -> Result< Self, AgentError > {
		let workspace = match std::fs::canonicalize( workspace ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		let root = home.join( "file-checkpoints" ).join( format!( "{:x}", Sha256::digest( workspace.as_os_str().as_encoded_bytes() ) ) );
		if let Err( error ) = std::fs::create_dir_all( &root ) { return Err( io( error ) ); }
		if let Err( error ) = files::check_plain_components( &root ) { return Err( error ); } Ok( Self { root, workspace } )
	}
	fn lock( &self ) -> Result< File, AgentError > {
		let path = self.root.join( ".lock" ); if path.exists() && let Err( error ) = files::check_plain_components( &path ) { return Err( error ); }
		let file = match OpenOptions::new().create( true ).truncate( false ).read( true ).write( true ).open( path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		match fs2::FileExt::try_lock_exclusive( &file ) { Ok( () ) => Ok( file ), Err( _ ) => Err( AgentError::Busy( "文件检查点正在写入或回退，请稍后重试".into() ) ) }
	}
	fn directory( &self, session: SessionId ) -> Result< PathBuf, AgentError > {
		let path = self.root.join( session.to_string() ); if let Err( error ) = std::fs::create_dir_all( &path ) { return Err( io( error ) ); }
		if let Err( error ) = files::check_plain_components( &path ) { return Err( error ); } Ok( path )
	}
	async fn read( &self, path: &str ) -> Result< Option< String >, AgentError > {
		let joined = match files::joined( &self.workspace, path ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if !joined.starts_with( &self.workspace ) || joined.components().any( |part| matches!( part, std::path::Component::ParentDir ) ) { return Err( invalid( "检查点路径超出工作区" ) ); }
		match std::fs::symlink_metadata( &joined ) {
			Ok( _ ) => match files::read( &self.workspace, path, &CancellationToken::new() ).await { Ok( value ) => Ok( Some( value.content ) ), Err( error ) => Err( error ) },
			Err( error ) if error.kind() == std::io::ErrorKind::NotFound => { for parent in joined.ancestors().skip( 1 ) { if parent.exists() { if let Err( error ) = files::check_plain_components( parent ) { return Err( error ); } break; } } Ok( None ) },
			Err( error ) => Err( io( error ) ),
		}
	}
	async fn prepare( &self, session: SessionId, tool: &str, call_id: &str, paths: Vec< String > ) -> Result< Pending, AgentError > {
		let lock = match self.lock() { Ok( value ) => value, Err( error ) => return Err( error ) }; let directory = match self.directory( session ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let entries = match std::fs::read_dir( &directory ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let mut count = 0; let mut size = 0u64;
		for entry in entries { let entry = match entry { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let meta = match entry.metadata() { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; count += 1; size = size.saturating_add( meta.len() ); }
		if count >= 128 || size >= 256 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "本会话检查点达到128份或256MiB；请先备份并清理旧检查点，再修改文件".into() ) ); }
		let id = uuid::Uuid::new_v4().to_string(); let path = directory.join( format!( "{id}.json" ) ); let mut changes = Vec::new(); let mut total = 0;
		for path in paths {
			let before = match self.read( &path ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; total += match &before { Some( value ) => value.len(), None => 0 }; if total > 8 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "单次文件检查点原文超过8MiB".into() ) ); }
			changes.push( Change { path, before, after: None, after_known: false } );
		}
		let created_at = match SystemTime::now().duration_since( UNIX_EPOCH ) { Ok( value ) => value.as_millis().min( u64::MAX as u128 ) as u64, Err( _ ) => 0 };
		let record = Record { version: 1, workspace: self.workspace.clone(), session, id, tool: tool.into(), call_id: call_id.into(), created_at, status: "prepared".into(), files: changes };
		if let Err( error ) = save( &path, &record ) { return Err( error ); } Ok( Pending { path, record, _lock: lock } )
	}
	pub(crate) async fn capture( &self, session: SessionId, call: &ToolCall ) -> Result< Option< Pending >, AgentError > {
		if !matches!( call.name.as_str(), "write_file" | "edit_file" | "patch" ) { return Ok( None ); }
		let mut paths = Vec::new(); if let Some( path ) = call.arguments[ "path" ].as_str() { paths.push( path.to_owned() ); }
		if call.name == "patch" && let Some( patch ) = call.arguments[ "patch" ].as_str() { for line in patch.lines() { for prefix in [ "*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: " ] { if let Some( path ) = line.strip_prefix( prefix ) { paths.push( path.into() ); } } } }
		paths.sort(); paths.dedup(); if paths.is_empty() { return Ok( None ); }
		if paths.len() > 64 { return Err( AgentError::LimitExceeded( "文件检查点最多64条路径".into() ) ); }
		match self.prepare( session, &call.name, &call.id, paths ).await { Ok( value ) => Ok( Some( value ) ), Err( error ) => Err( error ) }
	}
	pub(crate) async fn finish( &self, mut pending: Pending, succeeded: bool ) -> Result< (), AgentError > {
		let mut errors = Vec::new(); for change in &mut pending.record.files { match self.read( &change.path ).await { Ok( value ) => { change.after = value; change.after_known = true; }, Err( error ) => errors.push( error.to_string() ) } }
		pending.record.status = if errors.is_empty() { if succeeded { "completed" } else { "failed" } } else { "unknown" }.into();
		if let Err( error ) = save( &pending.path, &pending.record ) { return Err( error ); }
		if errors.is_empty() { Ok( () ) } else { Err( AgentError::Io( format!( "文件动作后状态未完全读回，原文检查点保留：{}", errors.join( "; " ) ) ) ) }
	}
	pub fn list( &self, session: SessionId ) -> Result< Value, AgentError > {
		self.list_area( session, false )
	}
	fn archive_directory( &self, session: SessionId ) -> Result< PathBuf, AgentError > {
		let directory = self.root.join( "archived" ).join( session.to_string() ); if let Err( error ) = std::fs::create_dir_all( &directory ) { return Err( io( error ) ); }
		if let Err( error ) = files::check_plain_components( &directory ) { return Err( error ); } Ok( directory )
	}
	pub fn list_area( &self, session: SessionId, archived: bool ) -> Result< Value, AgentError > {
		let _lock = match self.lock() { Ok( value ) => value, Err( error ) => return Err( error ) }; let directory = match if archived { self.archive_directory( session ) } else { self.directory( session ) } { Ok( value ) => value, Err( error ) => return Err( error ) }; let entries = match std::fs::read_dir( directory ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let mut records = Vec::new();
		for entry in entries { let entry = match entry { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; if entry.path().extension().and_then( |value| value.to_str() ) != Some( "json" ) { continue; } let record = match load( &entry.path() ) { Ok( value ) => value, Err( error ) => return Err( error ) }; if record.session != session || record.workspace != self.workspace { return Err( invalid( "检查点归属不匹配" ) ); } records.push( json!( { "id": record.id, "created_at": record.created_at, "status": record.status, "tool": record.tool, "files": record.files.iter().map( |file| json!( { "path": file.path, "after_known": file.after_known, "changed": file.before != file.after } ) ).collect::< Vec< _ > >() } ) ); if records.len() > 128 { return Err( AgentError::LimitExceeded( "检查点超过128份".into() ) ); } }
		records.sort_by_key( |value| value[ "created_at" ].as_u64() ); records.reverse(); Ok( json!( { "checkpoints": records, "archived": archived, "scope": "当前工作区和会话的Rust文件工具；终端、浏览器及外部进程写入不在自动检查点内" } ) )
	}
	pub fn set_archived( &self, session: SessionId, id: &str, archived: bool ) -> Result< Value, AgentError > {
		if uuid::Uuid::parse_str( id ).is_err() { return Err( invalid( "检查点ID无效" ) ); }
		let _lock = match self.lock() { Ok( value ) => value, Err( error ) => return Err( error ) }; let active = match self.directory( session ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let archive = match self.archive_directory( session ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let ( source, destination ) = if archived { ( active, archive ) } else { ( archive, active ) }; let source = source.join( format!( "{id}.json" ) ); let record = match load( &source ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if record.session != session || record.workspace != self.workspace || record.id != id { return Err( invalid( "检查点归属不匹配" ) ); }
		let entries = match std::fs::read_dir( &destination ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let mut count = 0; let mut size = 0u64;
		for entry in entries { let entry = match entry { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let metadata = match entry.metadata() { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; count += 1; size = size.saturating_add( metadata.len() ); }
		let source_size = match std::fs::metadata( &source ) { Ok( value ) => value.len(), Err( error ) => return Err( io( error ) ) };
		if count >= 128 || size.saturating_add( source_size ) > 256 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "目标检查点区达到128份或256MiB，请先备份".into() ) ); }
		let destination = destination.join( format!( "{id}.json" ) ); if destination.exists() { return Err( invalid( "目标检查点已存在，不覆盖" ) ); }
		match std::fs::rename( &source, &destination ) { Ok( () ) => Ok( json!( { "checkpoint": id, "archived": archived, "files_changed": false } ) ), Err( error ) => Err( io( error ) ) }
	}
	pub async fn restore( &self, session: SessionId, id: &str, force: bool ) -> Result< Value, AgentError > {
		if uuid::Uuid::parse_str( id ).is_err() { return Err( invalid( "检查点ID无效" ) ); }
		let directory = match self.directory( session ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let record = match load( &directory.join( format!( "{id}.json" ) ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if record.session != session || record.workspace != self.workspace || record.id != id { return Err( invalid( "检查点归属不匹配" ) ); }
		let pending = match self.prepare( session, "rollback", id, record.files.iter().map( |file| file.path.clone() ).collect() ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; let recovery = pending.record.id.clone(); let mut results = Vec::new(); let mut complete = true;
		for change in &record.files {
			let current = match self.read( &change.path ).await { Ok( value ) => value, Err( error ) => { complete = false; results.push( json!( { "path": change.path, "status": "error", "message": error.to_string() } ) ); continue; } };
			if current == change.before { results.push( json!( { "path": change.path, "status": "already_restored" } ) ); continue; }
			if !force && ( !change.after_known || current != change.after ) { complete = false; results.push( json!( { "path": change.path, "status": "preserved_manual_change" } ) ); continue; }
			let cancel = CancellationToken::new(); let applied = match ( &current, &change.before ) { ( Some( current ), Some( before ) ) => files::write_if_unchanged( &self.workspace, &change.path, before, current, &cancel ).await.map( |_| () ), ( None, Some( before ) ) => files::create_file( &self.workspace, &change.path, before, &cancel ).await, ( Some( current ), None ) => files::remove_if_unchanged( &self.workspace, &change.path, current, &cancel ).await, ( None, None ) => Ok( () ) };
			match applied { Ok( () ) => results.push( json!( { "path": change.path, "status": "restored" } ) ), Err( error ) => { complete = false; results.push( json!( { "path": change.path, "status": "error", "message": error.to_string() } ) ); } }
		}
		if let Err( error ) = self.finish( pending, complete ).await { return Err( error ); } Ok( json!( { "checkpoint": id, "recovery_checkpoint": recovery, "complete": complete, "files": results } ) )
	}
}
