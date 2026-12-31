//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/profile_import.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-31
//! 从关闭的旧版本复制一份档案。来源只读，临时副本通过验证后才出现在档案列表中。
use super::{ PortableProfile, validate, invalid, io, regular, bounded };
use super::super::link;
use aetherisle_core::AgentError;
use aetherisle_store::SqliteStore;
use serde_json::{ Value, json };
use sha2::{ Sha256, Digest };
use std::{ fs::{ self, File, OpenOptions }, io::{ Read, Write }, path::{ Path, PathBuf } };
use uuid::Uuid;

const DB: &str = "rust-state-v1.db";
const SETTINGS_LIMIT: usize = 32 * 1024 * 1024;

struct Source {
	root: PathBuf,
	home: PathBuf,
	name: String,
	id: Uuid,
	primary: bool,
}

fn optional( path: &Path, directory: bool ) -> Result< bool, AgentError > {
	match fs::symlink_metadata( path ) {
		Ok( _ ) => regular( path, directory ).map( |()| true ),
		Err( error ) if error.kind() == std::io::ErrorKind::NotFound => Ok( false ),
		Err( error ) => Err( io( error ) ),
	}
}

fn source_paths( root: &Path, input: &Path ) -> Result< Vec< Source >, AgentError > {
	// 路径只由用户选定的本地目录产生。拒绝网络地址、设备、链接和重解析点。
	if !input.is_absolute() || input.components().any( |part| matches!( part, std::path::Component::ParentDir ) ) {
		return Err( invalid( "请填写旧版本的完整本机目录" ) );
	}
	#[ cfg( windows ) ] {
		use std::path::{ Component, Prefix };
		if !matches!( input.components().next(), Some( Component::Prefix( prefix ) ) if matches!( prefix.kind(), Prefix::Disk( _ ) | Prefix::VerbatimDisk( _ ) ) ) {
			return Err( invalid( "请选择本机盘符下的旧版本目录" ) );
		}
	}
	for dir in input.ancestors() {
		if let Err( error ) = regular( dir, true ) { return Err( error ); }
	}
	let source = match fs::canonicalize( input ) { Ok( path ) => path, Err( error ) => return Err( io( error ) ) };
	let current = match fs::canonicalize( root ) { Ok( path ) => path, Err( error ) => return Err( io( error ) ) };
	let profiles_dir = |path: &Path| path.file_name().is_some_and( |name| name.eq_ignore_ascii_case( "profiles" ) );
	let ( base, filter ) = match source.parent() {
		Some( parent ) if profiles_dir( parent ) => ( parent.parent(), Some( &source ) ),
		Some( parent ) if profiles_dir( &source ) => ( Some( parent ), None ),
		_ => ( Some( source.as_path() ), None ),
	};
	let Some( base ) = base else { return Err( invalid( "未找到旧程序目录" ) ); };
	if current.starts_with( base ) || base.starts_with( &current ) {
		return Err( invalid( "请选择独立的旧版本目录，不能从当前目录导入自身" ) );
	}
	let dir = base.join( "profiles" );
	if regular( &dir, true ).is_err() { return Err( invalid( "未找到 profiles，请选择旧版本程序所在目录" ) ); }
	let dirs = match PortableProfile::scan( &dir ) { Ok( rows ) => rows, Err( error ) => return Err( error ) };
	if dirs.is_empty() { return Err( invalid( "没有找到带 agent-id 的旧档案，未分配新身份" ) ); }
	let selection = match PortableProfile::selection( &dir, &dirs ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let entries = match PortableProfile::entries( &dir, &dirs ) { Ok( entries ) => entries, Err( error ) => return Err( error ) };
	let mut sources = Vec::new();
	for ( name, id, home ) in entries {
		if filter.is_some_and( |path| path != &home ) { continue; }
		sources.push( Source { root: base.to_owned(), home, name, id, primary: selection.primary == id } );
	}
	if sources.is_empty() { return Err( invalid( "该目录没有可识别的档案" ) ); }
	Ok( sources )
}

impl Source {
	fn settings( &self ) -> Result< Option< PathBuf >, AgentError > {
		// 首份档案的配置在根目录，不能用当前选中项判断归属。
		let dir = if self.primary { &self.root } else { &self.home }.join( "config" );
		match optional( &dir, true ) {
			Ok( false ) => return Ok( None ), Ok( true ) => (), Err( error ) => return Err( error ),
		}
		let file = dir.join( "personal.json" );
		optional( &file, false ).map( |found| found.then_some( file ) )
	}

	fn guard( &self ) -> Result< Vec< File >, AgentError > {
		let mut guards = Vec::new();
		for path in [ self.root.join( "profiles/.portable.lock" ), self.home.join( "rust-state-v1.db.lock" ) ] {
			match optional( &path, false ) { Ok( false ) => continue, Ok( true ) => (), Err( error ) => return Err( error ) }
			let file = match File::open( path ) { Ok( file ) => file, Err( error ) => return Err( io( error ) ) };
			if fs2::FileExt::try_lock_exclusive( &file ).is_err() {
				return Err( AgentError::Busy( "旧档案正在使用，请先关闭旧版应用再导入".into() ) );
			}
			guards.push( file );
		}
		for suffix in [ "-wal", "-journal" ] {
			let file = self.home.join( format!( "{DB}{suffix}" ) );
			match fs::symlink_metadata( &file ) {
				Ok( info ) if !link( &info ) && info.is_file() && info.len() == 0 => (),
				Ok( _ ) => return Err( invalid( "旧库有未合并的日志，请先用旧版正常打开并关闭，勿删除日志" ) ),
				Err( error ) if error.kind() == std::io::ErrorKind::NotFound => (),
				Err( error ) => return Err( io( error ) ),
			}
		}
		Ok( guards )
	}
}

// 文件始终新建，写入后关闭句柄并重新读回，既不覆盖同名文件，也不借用来源的硬链接。
fn copy_file( from: &Path, to: &Path ) -> Result< u64, AgentError > {
	if let Err( error ) = regular( from, false ) { return Err( error ); }
	let mut src = match File::open( from ) { Ok( file ) => file, Err( error ) => return Err( io( error ) ) };
	let mut dst = match OpenOptions::new().create_new( true ).write( true ).open( to ) {
		Ok( file ) => file, Err( error ) => return Err( io( error ) ),
	};
	let mut hash = Sha256::new();
	let mut total = 0_u64;
	let mut buffer = vec![ 0_u8; 128 * 1024 ];
	loop {
		let size = match src.read( &mut buffer ) { Ok( 0 ) => break, Ok( n ) => n, Err( error ) => return Err( io( error ) ) };
		if let Err( error ) = dst.write_all( &buffer[..size] ) { return Err( io( error ) ); }
		hash.update( &buffer[..size] );
		total += size as u64;
	}
	if let Err( error ) = dst.sync_all() { return Err( io( error ) ); }
	drop( dst );
	let mut check = match File::open( to ) { Ok( file ) => file, Err( error ) => return Err( io( error ) ) };
	let mut saved = Sha256::new();
	match std::io::copy( &mut check, &mut saved ) {
		Ok( size ) if size == total && saved.finalize() == hash.finalize() => Ok( total ),
		Ok( _ ) => Err( AgentError::Storage( "导入副本读回校验失败".into() ) ),
		Err( error ) => Err( io( error ) ),
	}
}

fn copy_settings( source: &Source, stage: &Path, validate_settings: fn( &str, Uuid ) -> Result< (), AgentError > ) -> Result< (), AgentError > {
	let personal = match source.settings() { Ok( file ) => file, Err( error ) => return Err( error ) };
	if let Some( file ) = personal {
		let target = stage.join( "config" );
		if let Err( error ) = fs::create_dir( &target ) { return Err( io( error ) ); }
		let to = target.join( "personal.json" );
		if let Err( error ) = copy_file( &file, &to ) { return Err( error ); }
		let raw = match bounded( &to, SETTINGS_LIMIT ) { Ok( raw ) => raw, Err( error ) => return Err( error ) };
		if let Err( error ) = validate_settings( &raw, source.id ) { return Err( error ); }
	}
	// 只复制档案持有的设置，不打包程序、插件代码、全局授权和模型缓存。
	for ( folder, file ) in [ ( "mcp-servers", "server.json" ), ( "plugins", "plugin-state.json" ) ] {
		let dir = source.home.join( folder );
		match optional( &dir, true ) { Ok( false ) => continue, Ok( true ) => (), Err( error ) => return Err( error ) }
		let entries = match fs::read_dir( dir ) { Ok( entries ) => entries, Err( error ) => return Err( io( error ) ) };
		for entry in entries {
			let entry = match entry { Ok( entry ) => entry, Err( error ) => return Err( io( error ) ) };
			let path = entry.path();
			if !path.is_dir() { continue; }
			if let Err( error ) = regular( &path, true ) { return Err( error ); }
			let from = path.join( file );
			match optional( &from, false ) { Ok( false ) => continue, Ok( true ) => (), Err( error ) => return Err( error ) }
			let target = stage.join( folder ).join( entry.file_name() );
			if let Err( error ) = fs::create_dir_all( &target ) { return Err( io( error ) ); }
			if let Err( error ) = copy_file( &from, &target.join( file ) ) { return Err( error ); }
		}
	}
	Ok( () )
}

impl PortableProfile {
	// 只在用户打开“导入旧档案”时查看同级成品，不扫描整台电脑。
	pub fn previous_installs( root: &Path ) -> Vec< String > {
		let Some( parent ) = root.parent() else { return Vec::new(); };
		let Ok( dirs ) = fs::read_dir( parent ) else { return Vec::new(); };
		let mut options = Vec::new();
		for entry in dirs {
			let Ok( entry ) = entry else { continue; };
			let path = entry.path();
			let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
			if path == root || !( name.starts_with( "aiws" ) || name.starts_with( "aetherisle" ) ) { continue; }
			if regular( &path, true ).is_ok() && regular( &path.join( "profiles" ), true ).is_ok()
				&& ( path.join( "profiles/selection.json" ).is_file() || path.join( "profiles/default/agent-id" ).is_file() || path.join( "config/personal.json" ).is_file() ) {
				options.push( path.display().to_string() );
			}
		}
		options.sort();
		options
	}

	pub fn preview_import( root: &Path, source: &Path ) -> Result< Value, AgentError > {
		let sources = match source_paths( root, source ) { Ok( items ) => items, Err( error ) => return Err( error ) };
		let local = match Self::list( root ) { Ok( entries ) => entries, Err( error ) => return Err( error ) };
		let mut profiles = Vec::new();
		for item in sources {
			let file = item.home.join( DB );
			let exists = match optional( &file, false ) { Ok( found ) => found, Err( error ) => return Err( error ) };
			let size = if exists {
				match fs::metadata( file ) { Ok( info ) => info.len(), Err( error ) => return Err( io( error ) ) }
			} else { 0 };
			let has_settings = match item.settings() { Ok( value ) => value.is_some(), Err( error ) => return Err( error ) };
			let imported = local.iter().any( |entry| entry.1 == item.id );
			let label = if item.name == "default" { "默认档案" } else { &item.name };
			let mut proposed = label.to_owned();
			let mut index = 1;
			while local.iter().any( |entry| entry.0.to_lowercase() == proposed.to_lowercase() || ( entry.0 == "default" && proposed == "默认档案" ) ) {
				index += 1;
				proposed = format!( "{}-{index}", label.chars().take( 55 ).collect::< String >() );
			}
			profiles.push( json!( { "name": item.name, "id": item.id, "bytes": size, "settings": has_settings,
				"imported": imported, "suggestion": proposed } ) );
		}
		Ok( json!( { "profiles": profiles } ) )
	}

	pub fn import_profile( root: &Path, source: &Path, id: Uuid, old: &str, name: &str,
		validate_settings: fn( &str, Uuid ) -> Result< (), AgentError > ) -> Result< Value, AgentError > {
		if let Err( error ) = validate( name ) { return Err( error ); }
		let entries = match Self::list( root ) { Ok( entries ) => entries, Err( error ) => return Err( error ) };
		if entries.iter().any( |entry| entry.1 == id ) { return Err( invalid( "此档案 ID 已在当前应用中，未重复导入" ) ); }
		if let Err( error ) = Self::check_name( root, name, None ) { return Err( error ); }
		let select = || match source_paths( root, source ) {
			Ok( items ) => match items.into_iter().find( |item| item.id == id && item.name == old ) {
				Some( item ) => Ok( item ), None => Err( invalid( "来源档案已变化，请重新读取列表" ) ),
			},
			Err( error ) => Err( error ),
		};
		let first = match select() { Ok( item ) => item, Err( error ) => return Err( error ) };
		let _guards = match first.guard() { Ok( locks ) => locks, Err( error ) => return Err( error ) };
		let item = match select() { Ok( item ) => item, Err( error ) => return Err( error ) };
		if first.home != item.home || first.primary != item.primary { return Err( invalid( "档案位置发生变化，请重新选择" ) ); }
		Self::publish( root, name, id, |stage| {
			if let Err( error ) = copy_settings( &item, stage, validate_settings ) { return Err( error ); }
			let database = stage.join( DB );
			if let Err( error ) = copy_file( &item.home.join( DB ), &database ) { return Err( error ); }
			let ( sessions, messages ) = match SqliteStore::prepare_profile_copy( &database, &item.home ) {
				Ok( counts ) => counts, Err( error ) => return Err( error ),
			};
			Ok( json!( { "id": id, "name": name, "sessions": sessions, "messages": messages } ) )
		} )
	}
}
