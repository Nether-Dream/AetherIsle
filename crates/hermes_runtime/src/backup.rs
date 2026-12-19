//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/backup.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 14:24:31 Mon

use std::{ collections::{ BTreeMap, HashSet }, fs::{ File, OpenOptions }, io::{ Read, Write }, path::{ Path, PathBuf } };
use hermes_core::AgentError;
use hermes_store::SqliteStore;
use serde::{ Deserialize, Serialize };
use serde_json::{ Value, json };
use sha2::{ Digest, Sha256 };
use zip::{ ZipArchive, ZipWriter, write::SimpleFileOptions };

const LEGACY_FORMAT: &str = "hermes-profile-backup-v1";
const FORMAT: &str = "hermes-profile-backup-v2";
const RECOVERY: &str = "recovery.json";
const DATABASE: &str = "rust-state-v1.db";
const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const DATABASE_LIMIT: u64 = 1024 * 1024 * 1024;
const TOTAL_LIMIT: u64 = DATABASE_LIMIT + 256 * 1024 * 1024;
#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Manifest { format: String, credentials: bool, files: BTreeMap< String, Entry > }
#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Entry { bytes: u64, sha256: String }
// ND-Astralan：插件目录只记名字。备份不复制可执行代码、启动命令或 MCP 环境变量。
#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Recovery {
	identity: Option< crate::profiles::BackupIdentity >,
	plugins: Vec< String >,
	mcp_servers: Vec< String >,
}

fn extension_names( root: &Path ) -> Result< Vec< String >, AgentError > {
	if matches!( std::fs::symlink_metadata( root ), Err( error ) if error.kind() == std::io::ErrorKind::NotFound ) { return Ok( Vec::new() ); }
	if let Err( error ) = plain( root, true ) { return Err( error ); }
	let entries = match std::fs::read_dir( root ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
	let mut names = Vec::new();
	for entry in entries {
		let entry = match entry { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		let kind = match entry.file_type() { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		if !kind.is_dir() { continue; }
		let name = match entry.file_name().into_string() { Ok( value ) => value, Err( _ ) => return Err( invalid( "扩展目录名无效" ) ) };
		if name.starts_with( '.' ) { continue; }
		if !relative( &name ) || names.len() >= 4096 { return Err( invalid( "扩展目录名无效或数量超限" ) ); }
		names.push( name );
	}
	names.sort();
	Ok( names )
}

fn recovery_bytes( home: &Path ) -> Result< Vec< u8 >, AgentError > {
	let identity = match crate::profiles::BackupIdentity::read( home ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let plugins = match extension_names( &home.join( "plugins" ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let mcp_servers = match extension_names( &home.join( "mcp-servers" ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	match serde_json::to_vec( &Recovery { identity, plugins, mcp_servers } ) {
		Ok( bytes ) if bytes.len() <= 1024 * 1024 => Ok( bytes ),
		_ => Err( invalid( "恢复清单超过 1 MiB 或无法序列化" ) ),
	}
}

fn invalid( text: &str ) -> AgentError { AgentError::InvalidInput( text.into() ) }
fn io( error: impl std::fmt::Display ) -> AgentError { AgentError::Io( error.to_string() ) }
fn limit( path: &str ) -> u64 { if path == DATABASE { DATABASE_LIMIT } else if path == RECOVERY { 1024 * 1024 } else { FILE_LIMIT } }
fn plain( path: &Path, directory: bool ) -> Result< (), AgentError > {
	if let Err( error ) = crate::tools::files::check_plain_components( path ) { return Err( error ); }
	match std::fs::metadata( path ) { Ok( value ) if if directory { value.is_dir() } else { value.is_file() } => Ok( () ), _ => Err( invalid( "备份只接受普通文件和目录" ) ) }
}
fn relative( value: &str ) -> bool {
	if value.len() > 2048 || value.split( '/' ).count() > 16 || value.chars().any( |ch| ch.is_control() || matches!( ch, '\\' | ':' | '<' | '>' | '|' | '?' | '*' | '"' ) ) { return false; }
	value.split( '/' ).all( |part| { let stem = match part.split( '.' ).next() { Some( value ) => value.to_ascii_uppercase(), None => return false }; !part.is_empty() && part.len() <= 240 && part != "." && part != ".." && !part.ends_with( [ '.', ' ' ] ) && !matches!( stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" ) && !( stem.len() == 4 && ( stem.starts_with( "COM" ) || stem.starts_with( "LPT" ) ) && stem.as_bytes()[ 3 ].is_ascii_digit() ) } )
}
fn allowed( value: &str, credentials: bool ) -> bool {
	if !relative( value ) || [ ".lock", ".tmp", "-wal", "-shm" ].iter().any( |suffix| value.ends_with( suffix ) ) { return false; }
	let root = match value.split( '/' ).next() { Some( value ) => value, None => return false };
	matches!( root, "rust-state-v1.db" | "rust-config.toml" | "rust-memory-lifecycle.json" | "SOUL.md" | "USER.md" | "MEMORY.md" | "AGENTS.md" | "HERMES.md" | "CLAUDE.md" | "memories" | "skills" | "file-checkpoints" | "todos" ) || credentials && matches!( root, "auth" | ".env" | "rust-vault-v1.json" )
}
fn transfer( reader: &mut impl Read, writer: &mut impl Write, maximum: u64 ) -> Result< Entry, AgentError > {
	let mut buffer = [ 0u8; 64 * 1024 ]; let mut size = 0u64; let mut hash = Sha256::new();
	loop { let count = match reader.read( &mut buffer ) { Ok( 0 ) => break, Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; size += count as u64; if size > maximum { return Err( AgentError::LimitExceeded( "备份文件超过大小限制".into() ) ); } hash.update( &buffer[ ..count ] ); if let Err( error ) = writer.write_all( &buffer[ ..count ] ) { return Err( io( error ) ); } }
	Ok( Entry { bytes: size, sha256: format!( "{:x}", hash.finalize() ) } )
}
struct Temporary { path: PathBuf, parent: PathBuf }
impl Temporary {
	fn new( parent: &Path ) -> Result< Self, AgentError > {
		let parent = match std::fs::canonicalize( parent ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; if let Err( error ) = plain( &parent, true ) { return Err( error ); }
		let path = parent.join( format!( ".hermes-backup-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &path ) { return Err( io( error ) ); } let value = Self { path, parent }; if let Err( error ) = protect( &value.path ) { return Err( error ); } Ok( value )
	}
}
impl Drop for Temporary { fn drop( &mut self ) { if let Ok( path ) = std::fs::canonicalize( &self.path ) && path.parent() == Some( self.parent.as_path() ) && path == self.path { let _ = std::fs::remove_dir_all( path ); } } }
fn protect( path: &Path ) -> Result< (), AgentError > {
	#[ cfg( windows ) ] {
		use std::os::windows::process::CommandExt;
		let output = match std::process::Command::new( "whoami" ).args( [ "/user", "/fo", "csv", "/nh" ] ).creation_flags( 0x08000000 ).output() { Ok( value ) if value.status.success() => value, _ => return Err( invalid( "无法读取当前Windows用户用于保护备份目录" ) ) };
		let text = String::from_utf8_lossy( &output.stdout ); let sid = match text.split( '"' ).find( |part| part.starts_with( "S-1-" ) && part.bytes().all( |byte| byte.is_ascii_digit() || matches!( byte, b'S' | b'-' ) ) ) { Some( value ) => value, None => return Err( invalid( "无法解析当前Windows用户标识" ) ) };
		let status = std::process::Command::new( "icacls" ).arg( path ).args( [ "/inheritance:r", "/grant:r", &format!( "*{sid}:(OI)(CI)F" ) ] ).stdin( std::process::Stdio::null() ).stdout( std::process::Stdio::null() ).stderr( std::process::Stdio::null() ).creation_flags( 0x08000000 ).status();
		match status { Ok( value ) if value.success() => Ok( () ), _ => Err( invalid( "无法保护备份目录，操作已停止" ) ) }
	}
	#[ cfg( unix ) ] { use std::os::unix::fs::PermissionsExt; match std::fs::set_permissions( path, std::fs::Permissions::from_mode( 0o700 ) ) { Ok( () ) => Ok( () ), Err( error ) => Err( io( error ) ) } }
	#[ cfg( not( any( windows, unix ) ) ) ] { let _ = path; Err( invalid( "此平台没有实现私有备份目录权限" ) ) }
}
fn collect( home: &Path, credentials: bool ) -> Result< Vec< ( String, PathBuf ) >, AgentError > {
	let mut stack = vec![ home.to_owned() ]; let mut result = Vec::new(); let mut visited = 0; let mut size = 0u64;
	while let Some( directory ) = stack.pop() {
		if let Err( error ) = plain( &directory, true ) { return Err( error ); } visited += 1; if visited > 4096 { return Err( AgentError::LimitExceeded( "备份目录超过4096个".into() ) ); }
		let entries = match std::fs::read_dir( directory ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		for entry in entries { let entry = match entry { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let path = entry.path(); let relative = match path.strip_prefix( home ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "备份路径越界" ) ) }; let name = match relative.to_str() { Some( value ) => value.replace( '\\', "/" ), None => return Err( invalid( "备份路径无效" ) ) }; if !allowed( &name, credentials ) || name == DATABASE { continue; }
			if let Err( error ) = crate::tools::files::check_plain_components( &path ) { return Err( error ); } let metadata = match entry.metadata() { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
			if metadata.is_dir() { stack.push( path ); } else if metadata.is_file() { size += metadata.len(); if metadata.len() > FILE_LIMIT || size > TOTAL_LIMIT - DATABASE_LIMIT || result.len() >= 4095 { return Err( AgentError::LimitExceeded( "资料备份限4095个文件、单文件64MiB、总计256MiB；数据库另计".into() ) ); } result.push( ( name, path ) ); } else { return Err( invalid( "备份中出现非常规文件" ) ); }
		}
	}
	result.sort_by( |a, b| a.0.cmp( &b.0 ) ); Ok( result )
}
pub async fn create_profile_backup( home: &Path, store: &SqliteStore, output: &Path, credentials: bool ) -> Result< Value, AgentError > {
	let output = match std::path::absolute( output ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; if output.exists() { return Err( invalid( "备份目标已存在，不覆盖" ) ); }
	let parent = match output.parent() { Some( value ) => value, None => return Err( invalid( "备份目标目录无效" ) ) }; let home = match std::fs::canonicalize( home ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let parent = match std::fs::canonicalize( parent ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
	if let Ok( inside ) = parent.strip_prefix( &home ) && allowed( &inside.to_string_lossy().replace( '\\', "/" ), true ) { return Err( invalid( "备份目标不能位于待备份的技能、记忆、认证或检查点目录内" ) ); }
	let temporary = match Temporary::new( &parent ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let database = temporary.path.join( DATABASE );
	if let Err( error ) = store.create_snapshot( &database ).await { return Err( error ); }
	let result = tokio::task::spawn_blocking( move || {
		let mut sources = match collect( &home, credentials ) { Ok( value ) => value, Err( error ) => return Err( error ) }; sources.push( ( DATABASE.into(), database ) );
		let staged = temporary.path.join( "archive.zip" ); let file = match OpenOptions::new().write( true ).create_new( true ).open( &staged ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let mut zip = ZipWriter::new( file ); let options = SimpleFileOptions::default().compression_method( zip::CompressionMethod::Deflated ).unix_permissions( 0o600 ); let mut manifest = Manifest { format: FORMAT.into(), credentials, files: BTreeMap::new() }; let mut total = 0;
		let recovery = match recovery_bytes( &home ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Err( error ) = zip.start_file( RECOVERY, options ) { return Err( io( error ) ); }
		let entry = match transfer( &mut recovery.as_slice(), &mut zip, 1024 * 1024 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		total += entry.bytes;
		manifest.files.insert( RECOVERY.into(), entry );
		for ( name, path ) in sources {
			if let Err( error ) = plain( &path, false ) { return Err( error ); } let mut source = match File::open( &path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
			let mut validated = None;
			if name == "rust-config.toml" && !credentials {
				let mut text = String::new(); if let Err( error ) = ( &mut source ).take( 1024 * 1024 + 1 ).read_to_string( &mut text ) { return Err( io( error ) ); }
				if text.len() > 1024 * 1024 { return Err( invalid( "配置超过1MiB" ) ); } let config: toml::Value = match toml::from_str( &text ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "配置格式无效" ) ) }; let config = match serde_json::to_value( config ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; if crate::settings::contains_secret( &config ) { return Err( invalid( "配置含凭据字段；请先改用环境变量，或明确选择包含凭据的本地备份" ) ); }
				validated = Some( text.into_bytes() );
			}
			if let Err( error ) = zip.start_file( &name, options ) { return Err( io( error ) ); } let copied = match validated { Some( bytes ) => transfer( &mut bytes.as_slice(), &mut zip, limit( &name ) ), None => transfer( &mut source, &mut zip, limit( &name ) ) }; let entry = match copied { Ok( value ) => value, Err( error ) => return Err( error ) }; total += entry.bytes; if total > TOTAL_LIMIT { return Err( AgentError::LimitExceeded( "备份资料总量超过1280MiB".into() ) ); } manifest.files.insert( name, entry );
		}
		if let Err( error ) = zip.start_file( "manifest.json", options ) { return Err( io( error ) ); }
		let bytes = match serde_json::to_vec( &manifest ) {
			Ok( value ) if value.len() <= 1024 * 1024 => value,
			_ => return Err( invalid( "备份文件清单超过 1 MiB 或无法序列化" ) ),
		};
		if let Err( error ) = zip.write_all( &bytes ) { return Err( io( error ) ); }
		let file = match zip.finish() { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; if let Err( error ) = file.sync_all() { return Err( io( error ) ); } drop( file );
		if let Err( error ) = std::fs::hard_link( &staged, &output ) { return Err( io( error ) ); } Ok( json!( { "path": output, "format": FORMAT, "files": manifest.files.len(), "bytes": total, "credentials_included": credentials, "encrypted": false, "scope": "档案身份、扩展目录名、当前配置的SQLite快照、配置、技能完整文件、记忆候选和文件检查点；不含工作区、其他配置、模型权重、缓存和运行锁。环境变量引用及外部凭据路径不展开。", "consistency": "数据库为事务快照，其他文件分别读取；跨文件并发写入不是全局事务" } ) )
	} ).await;
	match result { Ok( value ) => value, Err( error ) => Err( io( error ) ) }
}
fn unpack( source: &Path, directory: &Path ) -> Result< ( Manifest, Value ), AgentError > {
	if let Err( error ) = plain( source, false ) { return Err( error ); } match std::fs::metadata( source ) { Ok( value ) if value.len() <= TOTAL_LIMIT + 16 * 1024 * 1024 => {}, _ => return Err( invalid( "备份文件超过限制" ) ) }
	let file = match File::open( source ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let mut zip = match ZipArchive::new( file ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
	if zip.len() > 4098 { return Err( invalid( "备份条目过多" ) ); } let mut manifest_file = match zip.by_name( "manifest.json" ) { Ok( value ) if value.size() <= 1024 * 1024 => value, _ => return Err( invalid( "缺少有效的备份清单" ) ) }; let mut bytes = Vec::new(); if let Err( error ) = ( &mut manifest_file ).take( 1024 * 1024 + 1 ).read_to_end( &mut bytes ) { return Err( io( error ) ); } drop( manifest_file ); if bytes.len() > 1024 * 1024 { return Err( invalid( "备份清单过大" ) ); }
	let manifest: Manifest = match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "备份清单格式无效" ) ) }; if !matches!( manifest.format.as_str(), FORMAT | LEGACY_FORMAT ) || ( manifest.format == FORMAT ) != manifest.files.contains_key( RECOVERY ) || !manifest.files.contains_key( DATABASE ) || zip.len() != manifest.files.len() + 1 { return Err( invalid( "备份版本或文件清单不匹配" ) ); }
	let mut names = HashSet::new(); let mut total = 0u64;
	for index in 0..zip.len() {
		let mut file = match zip.by_index( index ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let name = match file.name() { Ok( value ) => value.into_owned(), Err( error ) => return Err( io( error ) ) }; if !names.insert( name.to_lowercase() ) || file.is_dir() || file.unix_mode().is_some_and( |mode| mode & 0o170000 != 0 && mode & 0o170000 != 0o100000 ) { return Err( invalid( "备份包含重复路径、目录条目或链接" ) ); }
		if name == "manifest.json" { continue; }
		if name != RECOVERY && !allowed( &name, manifest.credentials ) { return Err( invalid( "备份路径超出允许的数据范围" ) ); } let entry = match manifest.files.get( &name ) { Some( value ) => value, None => return Err( invalid( "备份出现清单外文件" ) ) }; total = total.saturating_add( entry.bytes ); if entry.bytes != file.size() || entry.bytes > limit( &name ) || total > TOTAL_LIMIT { return Err( invalid( "备份文件大小不匹配或超限" ) ); }
		let path = directory.join( &name ); if let Some( parent ) = path.parent() && let Err( error ) = std::fs::create_dir_all( parent ) { return Err( io( error ) ); } let mut output = match OpenOptions::new().create_new( true ).write( true ).open( path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let actual = match transfer( &mut file, &mut output, entry.bytes ) { Ok( value ) => value, Err( error ) => return Err( error ) }; if actual.bytes != entry.bytes || actual.sha256 != entry.sha256 { return Err( invalid( "备份文件校验失败" ) ); }
		if let Err( error ) = output.sync_all() { return Err( io( error ) ); }
	}
	let snapshot = match SqliteStore::inspect_snapshot( &directory.join( DATABASE ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let recovery = if manifest.format == FORMAT {
		let bytes = match std::fs::read( directory.join( RECOVERY ) ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		let data = match serde_json::from_slice::< Recovery >( &bytes ) {
			Ok( value ) => value, Err( _ ) => return Err( invalid( "恢复清单无效" ) ),
		};
		for names in [ &data.plugins, &data.mcp_servers ] {
			if names.len() > 4096 || names.iter().any( |item| !relative( item ) || item.contains( '/' ) || item.starts_with( '.' ) ) {
				return Err( invalid( "恢复清单中的扩展名称无效" ) );
			}
		}
		if let Some( identity ) = &data.identity && let Err( error ) = identity.stage( directory ) { return Err( error ); }
		Some( data )
	} else { None };
	let report = json!( {
		"counts": snapshot["counts"], "database_sha256": snapshot["sha256"],
		"soul_sha256": manifest.files.get( "SOUL.md" ).map( |entry| &entry.sha256 ),
		"preserves_identity": recovery.as_ref().is_some_and( |item| item.identity.is_some() ),
		"inventory": recovery, "next_steps": "重新绑定工作区；按需重新安装插件和配置 MCP。旧备份没有扩展清单，缺少身份时首次选择会生成新 ID。"
	} );
	Ok( ( manifest, report ) )
}
pub fn inspect_profile_backup( source: &Path ) -> Result< Value, AgentError > {
	let temporary = match Temporary::new( &std::env::temp_dir() ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let ( manifest, report ) = match unpack( source, &temporary.path ) { Ok( value ) => value, Err( error ) => return Err( error ) }; Ok( json!( { "format": manifest.format, "recovery": report, "files": manifest.files.keys().collect::< Vec< _ > >(), "bytes": manifest.files.values().map( |entry| entry.bytes ).sum::< u64 >(), "credentials_included": manifest.credentials, "verified": true } ) )
}
pub fn restore_profile_backup( source: &Path, output: &Path ) -> Result< Value, AgentError > {
	let output = match std::path::absolute( output ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; if output.exists() { return Err( invalid( "恢复目标必须为尚不存在的资料目录，不替换现有配置" ) ); } let parent = match output.parent() { Some( value ) => value, None => return Err( invalid( "恢复目标目录无效" ) ) }; let temporary = match Temporary::new( parent ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let ( manifest, report ) = match unpack( source, &temporary.path ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if let Err( error ) = std::fs::create_dir( &output ) { return Err( io( error ) ); }
	if let Err( error ) = protect( &output ) { return Err( error ); }
	let marker = output.join( ".restore-incomplete" ); if let Err( error ) = std::fs::write( &marker, "Restore did not finish. Do not start this home until verified.\n" ) { return Err( io( error ) ); }
	for name in manifest.files.keys() {
		// 恢复说明只用于报告，旧路径和扩展配置都不落入运行目录。
		let name = if name == RECOVERY {
			if !temporary.path.join( "profile.json" ).exists() { continue; }
			"profile.json"
		} else { name.as_str() };
		let destination = output.join( name ); if let Some( parent ) = destination.parent() && let Err( error ) = std::fs::create_dir_all( parent ) { return Err( io( error ) ); }
	if let Err( error ) = std::fs::hard_link( temporary.path.join( name ), destination ) { return Err( AgentError::Io( format!( "恢复未完成，资料保留在{}，标记文件仍在：{error}", output.display() ) ) ); } }
	if let Err( error ) = std::fs::remove_file( marker ) { return Err( io( error ) ); } Ok( json!( { "restored_home": output, "recovery": report, "files": manifest.files.len(), "credentials_included": manifest.credentials, "running_home_changed": false, "restart_required": true, "start_with": "--home 恢复目录 --workspace 你的工作目录" } ) )
}

#[ cfg( test ) ]
#[ path = "backup_tests.rs" ]
mod tests;
