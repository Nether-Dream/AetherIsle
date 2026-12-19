//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/profiles.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:22:35 Mon
//! ::  Agent Profiles  ->  ND-Astralan

use std::{ collections::BTreeMap, fs::{ File, OpenOptions }, io::{ Read, Write }, path::{ Path, PathBuf } };
use hermes_core::AgentError;
use uuid::Uuid;
use serde::{ Deserialize, Serialize };
use serde_json::{ Value, json };
use sha2::{ Digest, Sha256 };

const FORMAT: &str = "hermes-rust-profile-v1";
// 独立版本号避免新档案丢失 ID 时被当成未升级的旧档案。导出模板仍使用原格式。
const IDENTIFIED: &str = "hermes-rust-profile-v2";
const LIMIT: usize = 32 * 1024 * 1024;

pub struct ProfileService { root: PathBuf }
pub struct ProfileSelection { pub agent_id: Uuid, pub root: PathBuf, pub home: PathBuf, pub name: String, pub workspace: Option< PathBuf >, _lease: File }

#[ path = "portable_profile.rs" ]
mod portable;
pub use portable::PortableProfile;
#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Manifest {
	#[ serde( default, skip_serializing_if = "Option::is_none" ) ]
	agent_id: Option< Uuid >,
	#[ serde( default, skip_serializing_if = "Option::is_none" ) ]
	cloned_from: Option< Uuid >,
	format: String,
	name: String,
	workspace: Option< PathBuf >,
}
#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Bundle { format: String, files: BTreeMap< String, String > }

// ND-Astralan：旧档案没有 ID。仅在持有档案管理锁并实际使用时升级，列出档案不会改写文件。
impl Manifest {
	fn fresh( name: &str, workspace: Option< PathBuf >, cloned_from: Option< Uuid > ) -> Self {
		Self { format: IDENTIFIED.into(), name: name.into(), workspace, agent_id: Some( Uuid::new_v4() ), cloned_from }
	}
	fn valid( &self ) -> bool {
		if name( &self.name ).is_err() { return false; }
		match ( self.format.as_str(), self.agent_id ) {
			( FORMAT, None ) => self.cloned_from.is_none(),
			( IDENTIFIED, Some( id ) ) => !id.is_nil() && self.cloned_from.is_none_or( |parent| !parent.is_nil() && parent != id ),
			_ => false,
		}
	}
}

// 备份携带身份，不沿用旧机器的工作区路径。恢复为独立 home 时档案名为 default。
#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(crate) struct BackupIdentity {
	agent_id: Uuid,
	cloned_from: Option< Uuid >,
	source_profile: String,
	had_workspace: bool,
}

impl BackupIdentity {
	pub(crate) fn read( home: &Path ) -> Result< Option< Self >, AgentError > {
		let path = home.join( "profile.json" );
		if matches!( std::fs::symlink_metadata( &path ), Err( error ) if error.kind() == std::io::ErrorKind::NotFound ) { return Ok( None ); }
		let text = match bounded( &path, 16 * 1024 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let manifest = match serde_json::from_str::< Manifest >( &text ) {
			Ok( item ) if item.valid() => item,
			_ => return Err( invalid( "备份源档案身份无效" ) ),
		};
		let Some( agent_id ) = manifest.agent_id else { return Err( invalid( "请先选择旧档案以生成 ID，再创建备份" ) ); };
		Ok( Some( Self { agent_id, cloned_from: manifest.cloned_from, source_profile: manifest.name, had_workspace: manifest.workspace.is_some() } ) )
	}

	pub(crate) fn stage( &self, directory: &Path ) -> Result< (), AgentError > {
		let manifest = Manifest {
			format: IDENTIFIED.into(), name: "default".into(), workspace: None,
			agent_id: Some( self.agent_id ), cloned_from: self.cloned_from,
		};
		if !manifest.valid() || name( &self.source_profile ).is_err() { return Err( invalid( "备份中的档案身份无效" ) ); }
		write_json( &directory.join( "profile.json" ), &manifest )
	}
}

fn io( cause: std::io::Error ) -> AgentError { AgentError::Io( cause.to_string() ) }
fn invalid( text: &str ) -> AgentError { AgentError::InvalidInput( text.into() ) }
fn link( metadata: &std::fs::Metadata ) -> bool {
	#[ cfg( windows ) ] { use std::os::windows::fs::MetadataExt; metadata.file_type().is_symlink() || metadata.file_attributes() & 0x400 != 0 }
	#[ cfg( not( windows ) ) ] { metadata.file_type().is_symlink() }
}
fn name( value: &str ) -> Result< (), AgentError > {
	let upper = value.to_ascii_uppercase();
	if value.is_empty() || value.len() > 64 || !value.bytes().all( |byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!( byte, b'-' | b'_' ) ) || matches!( upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" ) || ( upper.len() == 4 && ( upper.starts_with( "COM" ) || upper.starts_with( "LPT" ) ) && upper.as_bytes()[ 3 ].is_ascii_digit() ) { return Err( invalid( "配置名称须为1..64位小写字母、数字、短横线或下划线，且不能是Windows设备名" ) ); } Ok( () )
}
fn regular( path: &Path, directory: bool ) -> Result< (), AgentError > {
	let metadata = match std::fs::symlink_metadata( path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
	if link( &metadata ) || ( directory && !metadata.is_dir() ) || ( !directory && !metadata.is_file() ) { return Err( invalid( "配置数据路径必须是普通目录或文件，不能是链接或重解析点" ) ); } Ok( () )
}
fn bounded( path: &Path, limit: usize ) -> Result< String, AgentError > {
	if let Err( error ) = regular( path, false ) { return Err( error ); }
	let file = match File::open( path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let mut text = String::new();
	if let Err( error ) = file.take( limit as u64 + 1 ).read_to_string( &mut text ) { return Err( io( error ) ); }
	if text.len() > limit { return Err( AgentError::LimitExceeded( "配置资料超过读取限额".into() ) ); } Ok( text )
}
fn lock( path: &Path, exclusive: bool ) -> Result< File, AgentError > {
	match std::fs::symlink_metadata( path ) { Ok( metadata ) if link( &metadata ) || !metadata.is_file() => return Err( invalid( "配置锁路径无效" ) ), Ok( _ ) => {}, Err( error ) if error.kind() == std::io::ErrorKind::NotFound => {}, Err( error ) => return Err( io( error ) ) }
	let file = match OpenOptions::new().create( true ).truncate( false ).read( true ).write( true ).open( path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
	let result = if exclusive { fs2::FileExt::try_lock_exclusive( &file ) } else { fs2::FileExt::try_lock_shared( &file ) };
	match result { Ok( () ) => Ok( file ), Err( _ ) => Err( AgentError::Busy( "配置正在使用或修改，请关闭对应实例后重试".into() ) ) }
}
fn lease( home: &Path, exclusive: bool ) -> Result< File, AgentError > {
	let parent = match home.parent() { Some( value ) => value, None => return Err( invalid( "配置数据目录不能是文件系统根目录" ) ) };
	let path = parent.join( format!( ".hermes-profile-{:x}.lock", Sha256::digest( home.as_os_str().as_encoded_bytes() ) ) ); lock( &path, exclusive )
}
fn write_new( path: &Path, bytes: &[ u8 ] ) -> Result< (), AgentError > {
	let mut file = match OpenOptions::new().write( true ).create_new( true ).open( path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
	match file.write_all( bytes ).and_then( |()| file.sync_all() ) { Ok( () ) => Ok( () ), Err( error ) => Err( io( error ) ) }
}
fn write_json( path: &Path, value: &impl Serialize ) -> Result< (), AgentError > {
	let bytes = match serde_json::to_vec_pretty( value ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "无法保存配置资料" ) ) }; let temporary = path.with_extension( format!( "{}.tmp", uuid::Uuid::new_v4() ) );
	if let Err( error ) = write_new( &temporary, &bytes ) { let _ = std::fs::remove_file( &temporary ); return Err( error ); }
	match std::fs::rename( &temporary, path ) { Ok( () ) => Ok( () ), Err( error ) => { let _ = std::fs::remove_file( &temporary ); Err( io( error ) ) } }
}
fn workspace( path: Option< &Path > ) -> Result< Option< PathBuf >, AgentError > {
	match path { Some( path ) => match std::fs::canonicalize( path ) { Ok( value ) if value.is_dir() => Ok( Some( value ) ), Ok( _ ) => Err( invalid( "工作区必须是现有目录" ) ), Err( error ) => Err( io( error ) ) }, None => Ok( None ) }
}

impl ProfileService {
	pub fn open( root: PathBuf ) -> Result< Self, AgentError > {
		if let Err( error ) = std::fs::create_dir_all( &root ) { return Err( io( error ) ); }
		let root = match std::fs::canonicalize( root ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		for child in [ "profiles", "profile-trash" ] {
			let path = root.join( child ); if let Err( error ) = std::fs::create_dir_all( &path ) { return Err( io( error ) ); }
			if let Err( error ) = regular( &path, true ) { return Err( error ); }
		}
		Ok( Self { root } )
	}
	fn guard( &self ) -> Result< File, AgentError > { lock( &self.root.join( ".profiles.lock" ), true ) }
	fn home( &self, value: &str ) -> Result< PathBuf, AgentError > {
		if let Err( error ) = name( value ) { return Err( error ); } let path = if value == "default" { self.root.clone() } else { self.root.join( "profiles" ).join( value ) };
		if let Err( error ) = regular( &path, true ) { return Err( error ); } Ok( path )
	}
	fn manifest( &self, value: &str ) -> Result< Manifest, AgentError > {
		let home = match self.home( value ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let path = home.join( "profile.json" );
		if value == "default" && matches!( std::fs::symlink_metadata( &path ), Err( error ) if error.kind() == std::io::ErrorKind::NotFound ) { return Ok( Manifest { format: FORMAT.into(), name: value.into(), workspace: None, agent_id: None, cloned_from: None } ); }
		let text = match bounded( &path, 16 * 1024 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match serde_json::from_str::< Manifest >( &text ) { Ok( item ) if item.valid() && item.name == value => Ok( item ), _ => Err( invalid( "配置身份文件无效" ) ) }
	}
	fn active( &self ) -> Result< String, AgentError > {
		let path = self.root.join( "active-profile.json" ); if !path.exists() { return Ok( "default".into() ); }
		let text = match bounded( &path, 1024 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let value: String = match serde_json::from_str( &text ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "默认配置记录无效" ) ) }; if let Err( error ) = name( &value ) { return Err( error ); } Ok( value )
	}
	fn identified( &self, selected: &str ) -> Result< ( Manifest, Uuid ), AgentError > {
		let mut manifest = match self.manifest( selected ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Some( id ) = manifest.agent_id { return Ok( ( manifest, id ) ); }
		let home = match self.home( selected ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let id = Uuid::new_v4();
		manifest.format = IDENTIFIED.into();
		manifest.agent_id = Some( id );
		if let Err( error ) = write_json( &home.join( "profile.json" ), &manifest ) { return Err( error ); }
		Ok( ( manifest, id ) )
	}
	pub fn select( &self, requested: Option< &str > ) -> Result< ProfileSelection, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let selected = match requested { Some( value ) => value.to_owned(), None => match self.active() { Ok( value ) => value, Err( error ) => return Err( error ) } };
		let ( manifest, agent_id ) = match self.identified( &selected ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let home = match self.home( &selected ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let lease = match lease( &home, false ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		Ok( ProfileSelection { agent_id, root: self.root.clone(), home, name: selected, workspace: manifest.workspace, _lease: lease } )
	}
	pub fn list( &self ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) }; let active = match self.active() { Ok( value ) => value, Err( error ) => return Err( error ) }; let mut names = vec![ "default".to_owned() ];
		let entries = match std::fs::read_dir( self.root.join( "profiles" ) ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		for entry in entries { let entry = match entry { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; if let Some( value ) = entry.file_name().to_str() && name( value ).is_ok() && value != "default" { names.push( value.into() ); } }
		names.sort(); let mut items = Vec::new(); for value in names { match self.manifest( &value ) { Ok( manifest ) => items.push( json!( { "name": value, "agent_id": manifest.agent_id, "cloned_from": manifest.cloned_from, "default": value == active, "workspace": manifest.workspace, "valid": true } ) ), Err( _ ) => items.push( json!( { "name": value, "valid": false } ) ) } } Ok( json!( { "root": self.root, "profiles": items } ) )
	}
	pub fn activate( &self, selected: &str ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) }; if let Err( error ) = self.manifest( selected ) { return Err( error ); }
		if let Err( error ) = write_json( &self.root.join( "active-profile.json" ), &selected ) { return Err( error ); } Ok( json!( { "next_profile": selected, "restart_required": true } ) )
	}
	pub fn set_workspace( &self, selected: &str, directory: &Path ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) }; let mut manifest = match self.manifest( selected ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		manifest.workspace = match workspace( Some( directory ) ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let home = match self.home( selected ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Err( error ) = write_json( &home.join( "profile.json" ), &manifest ) { return Err( error ); } Ok( json!( { "profile": selected, "workspace": manifest.workspace, "restart_required": true } ) )
	}
	pub fn create( &self, selected: &str, clone: Option< &str >, directory: Option< &Path > ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let ( files, cloned_from ) = match clone {
			Some( source ) => {
				let ( _, id ) = match self.identified( source ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let files = match self.collect( source ) { Ok( value ) => value.files, Err( error ) => return Err( error ) };
				( files, Some( id ) )
			},
			None => ( BTreeMap::new(), None ),
		};
		self.install( selected, files, directory, cloned_from )
	}
	pub fn create_agent( &self, selected: &str, display_name: &str, directory: Option< &Path > ) -> Result< Value, AgentError > {
		// 档案名决定目录，中文显示名只写进身份文件，重命名目录时不会改变身份。
		let display_name = display_name.trim();
		if display_name.is_empty() || display_name.chars().count() > 64
			|| display_name.chars().any( |ch| ch.is_control() || matches!( ch, '\u{2028}' | '\u{2029}' ) ) {
			return Err( invalid( "显示名须为 1 到 64 个字符，不能含换行或控制字符" ) );
		}
		// 空记忆不会占用模型上下文。复用已有的临时目录安装流程，避免写到一半留下残缺档案。
		let files = BTreeMap::from( [
			( "SOUL.md".into(), format!( "你的名字是「{display_name}」。\n" ) ),
			( "memories/USER.md".into(), String::new() ),
			( "memories/MEMORY.md".into(), String::new() ),
		] );
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) };
		self.install( selected, files, directory, None )
	}
	fn install( &self, selected: &str, files: BTreeMap< String, String >, directory: Option< &Path >, cloned_from: Option< Uuid > ) -> Result< Value, AgentError > {
		if let Err( error ) = name( selected ) { return Err( error ); }
		if selected == "default" { return Err( invalid( "default为保留配置" ) ); }
		let destination = self.root.join( "profiles" ).join( selected ); if destination.exists() { return Err( invalid( "配置已存在，不覆盖" ) ); }
		let workspace = match workspace( directory ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let manifest = Manifest::fresh( selected, workspace, cloned_from );
		if let Err( error ) = validate_bundle( &files ) { return Err( error ); }
		let temporary = self.root.join( "profiles" ).join( format!( ".create-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &temporary ) { return Err( io( error ) ); }
		let result = ( || {
			for ( relative, text ) in &files {
				let target = temporary.join( relative ); if let Some( parent ) = target.parent() && let Err( error ) = std::fs::create_dir_all( parent ) { return Err( io( error ) ); }
				if let Err( error ) = write_new( &target, text.as_bytes() ) { return Err( error ); }
			}
			if let Err( error ) = write_json( &temporary.join( "profile.json" ), &manifest ) { return Err( error ); } match std::fs::rename( &temporary, &destination ) { Ok( () ) => Ok( () ), Err( error ) => Err( io( error ) ) }
		} )();
		if let Err( error ) = result { let _ = std::fs::remove_dir_all( &temporary ); return Err( error ); } Ok( json!( { "created": selected, "agent_id": manifest.agent_id, "cloned_from": manifest.cloned_from, "home": destination, "files": files.len(), "credentials_files_copied": false, "history_copied": false } ) )
	}
	fn collect( &self, selected: &str ) -> Result< Bundle, AgentError > {
		if let Err( error ) = self.manifest( selected ) { return Err( error ); } let home = match self.home( selected ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let mut files = BTreeMap::new(); let mut stack = vec![ home.clone() ]; let mut total = 0;
		let mut visited = 0;
		while let Some( directory ) = stack.pop() {
			visited += 1; if visited > 2048 { return Err( AgentError::LimitExceeded( "配置目录最多2048个".into() ) ); }
			if let Err( error ) = regular( &directory, true ) { return Err( error ); } let entries = match std::fs::read_dir( &directory ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
			for entry in entries {
				let entry = match entry { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let path = entry.path(); let relative = match path.strip_prefix( &home ) { Ok( value ) => value.to_string_lossy().replace( '\\', "/" ), Err( _ ) => return Err( invalid( "配置路径越界" ) ) };
				if matches!( relative.as_str(), "skills" | "memories" ) || relative.starts_with( "skills/" ) { let metadata = match entry.metadata() { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; if metadata.is_dir() { if relative.split( '/' ).count() > 12 { return Err( invalid( "技能目录超过12层" ) ); } stack.push( path ); continue; } }
				if !allowed( &relative ) { continue; }
				if files.len() >= 2048 { return Err( AgentError::LimitExceeded( "配置包最多2048个文件".into() ) ); }
				let text = match bounded( &path, 1024 * 1024 ) { Ok( value ) => value, Err( error ) => return Err( error ) }; total += text.len(); if total > 16 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "配置资料最多16MiB".into() ) ); } files.insert( relative, text );
			}
		}
		if let Err( error ) = validate_bundle( &files ) { return Err( error ); } Ok( Bundle { format: FORMAT.into(), files } )
	}
	pub fn export( &self, selected: &str, output: &Path ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) }; let bundle = match self.collect( selected ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let bytes = match serde_json::to_vec_pretty( &bundle ) { Ok( value ) if value.len() <= LIMIT => value, _ => return Err( AgentError::LimitExceeded( "配置包最多32MiB".into() ) ) }; if let Err( error ) = write_new( output, &bytes ) { return Err( error ); } Ok( json!( { "exported": output, "files": bundle.files.len(), "credentials_files_included": false, "history_included": false } ) )
	}
	pub fn import( &self, selected: &str, source: &Path, directory: Option< &Path > ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) }; let text = match bounded( source, LIMIT ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let bundle: Bundle = match serde_json::from_str( &text ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "配置包格式无效，未输出正文" ) ) }; if bundle.format != FORMAT { return Err( invalid( "不支持此配置包格式" ) ); } self.install( selected, bundle.files, directory, None )
	}
	pub fn rename( &self, old: &str, new: &str ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) }; if let Err( error ) = name( new ) { return Err( error ); }
		if old == "default" || new == "default" { return Err( invalid( "不能重命名保留配置" ) ); }
		let mut manifest = match self.manifest( old ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let source = match self.home( old ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let destination = self.root.join( "profiles" ).join( new ); if destination.exists() { return Err( invalid( "目标配置已存在" ) ); }
		let _lease = match lease( &source, true ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let database = match lock( &source.join( "rust-state-v1.db.lock" ), true ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let active = match self.active() { Ok( value ) => value, Err( error ) => return Err( error ) }; if active == old { return Err( invalid( "请先选择其他默认配置，再重命名" ) ); }
		drop( database ); if let Err( error ) = std::fs::rename( &source, &destination ) { return Err( io( error ) ); } manifest.name = new.into();
		if let Err( error ) = write_json( &destination.join( "profile.json" ), &manifest ) { match std::fs::rename( &destination, &source ) { Ok( () ) => return Err( error ), Err( rollback ) => return Err( AgentError::Io( format!( "配置身份保存失败；资料保留在{}，移回失败：{rollback}", destination.display() ) ) ) } }
		Ok( json!( { "renamed": old, "name": new } ) )
	}
	pub fn archive( &self, selected: &str ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) }; if selected == "default" { return Err( invalid( "不能归档默认保留配置" ) ); }
		if let Err( error ) = self.manifest( selected ) { return Err( error ); } let source = match self.home( selected ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let _lease = match lease( &source, true ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let database = match lock( &source.join( "rust-state-v1.db.lock" ), true ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let active = match self.active() { Ok( value ) => value, Err( error ) => return Err( error ) }; if active == selected { return Err( invalid( "请先选择其他默认配置，再归档" ) ); }
		drop( database ); let destination = self.root.join( "profile-trash" ).join( format!( "{selected}-{}", uuid::Uuid::new_v4() ) ); match std::fs::rename( &source, &destination ) { Ok( () ) => Ok( json!( { "archived": selected, "recoverable_path": destination } ) ), Err( error ) => Err( io( error ) ) }
	}
	pub fn archives( &self ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) }; let mut items = Vec::new();
		let entries = match std::fs::read_dir( self.root.join( "profile-trash" ) ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		for entry in entries {
			let entry = match entry { Ok( value ) => value, Err( error ) => return Err( io( error ) ) }; let id = entry.file_name().to_string_lossy().into_owned();
			if archive_id( &id ).is_err() || regular( &entry.path(), true ).is_err() { continue; }
			let text = match bounded( &entry.path().join( "profile.json" ), 16 * 1024 ) { Ok( value ) => value, Err( _ ) => continue };
			if let Ok( manifest ) = serde_json::from_str::< Manifest >( &text ) && manifest.valid() { items.push( json!( { "id": id, "name": manifest.name, "workspace": manifest.workspace } ) ); }
			if items.len() >= 2048 { return Err( AgentError::LimitExceeded( "归档配置超过2048个".into() ) ); }
		}
		items.sort_by( |left, right| left[ "id" ].as_str().cmp( &right[ "id" ].as_str() ) ); Ok( json!( items ) )
	}
	pub fn restore( &self, id: &str, selected: &str ) -> Result< Value, AgentError > {
		let _guard = match self.guard() { Ok( value ) => value, Err( error ) => return Err( error ) }; if let Err( error ) = archive_id( id ) { return Err( error ); }
		if let Err( error ) = name( selected ) { return Err( error ); }
		if selected == "default" { return Err( invalid( "不能覆盖保留配置" ) ); }
		let source = self.root.join( "profile-trash" ).join( id ); let destination = self.root.join( "profiles" ).join( selected );
		if let Err( error ) = regular( &source, true ) { return Err( error ); }
		if destination.exists() { return Err( invalid( "目标配置已存在，不覆盖" ) ); }
		let text = match bounded( &source.join( "profile.json" ), 16 * 1024 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut manifest = match serde_json::from_str::< Manifest >( &text ) { Ok( value ) if value.valid() => value, _ => return Err( invalid( "归档配置身份无效" ) ) };
		let _lease = match lease( &source, true ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let database = match lock( &source.join( "rust-state-v1.db.lock" ), true ) { Ok( value ) => value, Err( error ) => return Err( error ) }; drop( database );
		if let Err( error ) = std::fs::rename( &source, &destination ) { return Err( io( error ) ); } manifest.name = selected.into();
		if let Err( error ) = write_json( &destination.join( "profile.json" ), &manifest ) { match std::fs::rename( &destination, &source ) { Ok( () ) => return Err( error ), Err( rollback ) => return Err( AgentError::Io( format!( "资料已移至{}，身份更新及回退失败：{error}; {rollback}", destination.display() ) ) ) } }
		Ok( json!( { "restored": selected, "home": destination, "default_changed": false } ) )
	}
}

fn archive_id( value: &str ) -> Result< (), AgentError > {
	if value.len() <= 37 || value.len() > 101 { return Err( invalid( "归档标识无效" ) ); }
	let split = value.len() - 37; let Some( original ) = value.get( ..split ) else { return Err( invalid( "归档标识无效" ) ); }; let Some( suffix ) = value.get( split.. ) else { return Err( invalid( "归档标识无效" ) ); };
	if let Err( error ) = name( original ) { return Err( error ); }
	match suffix.strip_prefix( '-' ) { Some( uuid ) if uuid::Uuid::parse_str( uuid ).is_ok() => Ok( () ), _ => Err( invalid( "归档标识无效" ) ) }
}

fn allowed( value: &str ) -> bool {
	if value.chars().any( |ch| ch.is_control() || matches!( ch, '\\' | ':' | '<' | '>' | '|' | '?' | '*' | '"' ) ) { return false; }
	for part in value.split( '/' ) {
		if part.is_empty() || part.len() > 240 || part == "." || part == ".." || part.ends_with( [ '.', ' ' ] ) { return false; }
		let stem = match part.split( '.' ).next() { Some( value ) => value.to_ascii_uppercase(), None => return false };
		if matches!( stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" ) || ( stem.len() == 4 && ( stem.starts_with( "COM" ) || stem.starts_with( "LPT" ) ) && stem.as_bytes()[ 3 ].is_ascii_digit() ) { return false; }
	}
	matches!( value, "rust-config.toml" | "SOUL.md" | "USER.md" | "MEMORY.md" | "memories/USER.md" | "memories/MEMORY.md" ) || ( value.starts_with( "skills/" ) && value.ends_with( ".md" ) && value.split( '/' ).count() <= 12 )
}
fn validate_bundle( files: &BTreeMap< String, String > ) -> Result< (), AgentError > {
	if files.len() > 2048 || files.values().map( String::len ).sum::< usize >() > 16 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "配置包最多2048个文件、16MiB正文".into() ) ); }
	for ( path, text ) in files {
		if !allowed( path ) || text.len() > 1024 * 1024 { return Err( invalid( "配置包包含不允许的路径或过大的文件" ) ); }
		if path == "rust-config.toml" {
			if let Err( error ) = crate::config::validate_file_text( text ) { return Err( error ); }
			let value: toml::Value = match toml::from_str( text ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "配置TOML无效" ) ) }; let value = match serde_json::to_value( value ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "配置TOML无效" ) ) };
			if crate::settings::contains_secret( &value ) { return Err( invalid( "配置含明文凭据字段，请先改用环境变量后复制或导出" ) ); }
		}
	} Ok( () )
}

#[ cfg( test ) ]
#[ path = "profiles_tests.rs" ]
mod tests;
