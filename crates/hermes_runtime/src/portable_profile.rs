//! ::  Project Path  ->  AetherIsle :: crates/hermes_runtime/src/portable_profile.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-16
//! 目录名负责显示，agent-id 决定档案身份。旧版配置留给首份档案，新增档案单独保存。

use super::{ bounded, invalid, io, lock, regular, write_new };
use std::{ fs::{ self, File }, path::{ Path, PathBuf } };
use hermes_core::AgentError;
use uuid::Uuid;

#[ derive( serde::Serialize, serde::Deserialize ) ]
struct Selection { primary: Uuid, active: Uuid }

pub struct PortableProfile {
	pub primary: bool,
	pub name: String,
	pub home: PathBuf,
	pub agent_id: Uuid,
	// 会话持有共享锁。改名拿独占锁，避免启动和重命名之间出现空的新目录。
	_lease: File,
}

fn validate( name: &str ) -> Result< (), AgentError > {
	let upper = name.to_ascii_uppercase();
	if name.is_empty() || name.trim() != name || name.chars().count() > 64 || name.len() > 240
		|| !name.chars().all( |c| c.is_alphanumeric() || matches!( c, '-' | '_' | ' ' ) )
		|| matches!( upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" )
		|| ( matches!( upper.get( ..3 ), Some( "COM" | "LPT" ) )
			&& matches!( upper.get( 3.. ), Some( "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³" ) ) ) {
		return Err( invalid( "档案名限 1 至 64 个中英文字母、数字、短横线、下划线或内部空格，不能使用设备名" ) );
	}
	Ok( () )
}

impl PortableProfile {
	pub fn open( root: &Path ) -> Result< Self, AgentError > { Self::locate( root, false, None ) }

	pub fn named( root: &Path, name: &str ) -> Result< Self, AgentError > { Self::locate( root, false, Some( name ) ) }

	fn scan( profiles: &Path ) -> Result< Vec< ( String, Uuid ) >, AgentError > {
		let entries = match fs::read_dir( profiles ) { Ok( entries ) => entries, Err( error ) => return Err( io( error ) ) };
		let mut items = Vec::new();
		for entry in entries {
			let entry = match entry { Ok( entry ) => entry, Err( error ) => return Err( io( error ) ) };
			let path = entry.path();
			if !path.is_dir() { continue; }
			if let Err( error ) = regular( &path, true ) { return Err( error ); }
			let marker = path.join( "agent-id" );
			match marker.try_exists() {
				Ok( false ) => continue, Ok( true ) => {}, Err( error ) => return Err( io( error ) ),
			}
			let Ok( name ) = entry.file_name().into_string() else { return Err( invalid( "档案目录名编码无效" ) ); };
			if let Err( error ) = validate( &name ) { return Err( error ); }
			let text = match bounded( &marker, 64 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let Ok( id ) = Uuid::parse_str( text.trim() ) else { return Err( invalid( "档案 agent-id 无效，未修改原档案" ) ); };
			if id.is_nil() || items.iter().any( |( _, other )| *other == id ) { return Err( invalid( "档案 ID 为空或重复，已停止加载" ) ); }
			items.push( ( name, id ) );
		}
		items.sort();
		Ok( items )
	}

	pub fn list( root: &Path ) -> Result< Vec< ( String, Uuid ) >, AgentError > {
		let dir = root.join( "profiles" );
		if let Err( error ) = regular( &dir, true ) { return Err( error ); }
		Self::scan( &dir )
	}

	fn selection( profiles: &Path, entries: &[( String, Uuid )] ) -> Result< Selection, AgentError > {
		let path = profiles.join( "selection.json" );
		if !path.exists() {
			return match entries {
				[ ( _, id ) ] => Ok( Selection { primary: *id, active: *id } ),
				_ => Err( invalid( "无法确认便携档案归属，请核对 profiles/selection.json" ) ),
			};
		}
		let raw = match bounded( &path, 512 ) { Ok( raw ) => raw, Err( error ) => return Err( error ) };
		let Ok( selection ) = serde_json::from_str::< Selection >( &raw ) else { return Err( invalid( "档案选择记录损坏，未修改原档案" ) ); };
		if [ selection.primary, selection.active ].iter().any( |id| !entries.iter().any( |entry| entry.1 == *id ) ) {
			return Err( invalid( "找不到原便携档案，已停止切换" ) );
		}
		Ok( selection )
	}

	fn locate( root: &Path, exclusive: bool, target: Option< &str > ) -> Result< Self, AgentError > {
		let profiles = root.join( "profiles" );
		if let Err( error ) = fs::create_dir_all( &profiles ) { return Err( io( error ) ); }
		if let Err( error ) = regular( &profiles, true ) { return Err( error ); }
		let lease = match lock( &profiles.join( ".portable.lock" ), exclusive ) { Ok( file ) => file, Err( error ) => return Err( error ) };
		let mut entries = match Self::scan( &profiles ) { Ok( entries ) => entries, Err( error ) => return Err( error ) };
		if entries.is_empty() && !profiles.join( "selection.json" ).exists() {
			let home = profiles.join( "default" );
			// 旧版 default 可能还未分配 ID。已有绑定或配置不可读时绝不生成新身份。
			let settings = root.join( "config/personal.json" );
			let missing = if settings.exists() {
				!home.is_dir() || !matches!( bounded( &settings, 32 * 1024 * 1024 ), Ok( raw )
					if matches!( serde_json::from_str::< serde_json::Value >( &raw ), Ok( value ) if value.is_object() && value[ "agent_id" ].is_null() ) )
			} else { home.join( "rust-state-v1.db" ).exists() };
			if target.is_some() || missing {
				return Err( invalid( "找不到原便携档案，停止创建空档案" ) );
			}
			if let Err( error ) = fs::create_dir_all( &home ) { return Err( io( error ) ); }
			if let Err( error ) = regular( &home, true ) { return Err( error ); }
			let id = Uuid::new_v4();
			if let Err( error ) = write_new( &home.join( "agent-id" ), id.to_string().as_bytes() ) { return Err( error ); }
			entries.push( ( "default".into(), id ) );
		}
		let record = match Self::selection( &profiles, &entries ) { Ok( record ) => record, Err( error ) => return Err( error ) };
		let found = entries.into_iter().find( |( name, id )| match target { Some( target ) => name == target, None => *id == record.active } );
		let Some( ( name, agent_id ) ) = found else { return Err( invalid( "未找到指定的便携档案" ) ); };
		let home = profiles.join( &name );
		let primary = agent_id == record.primary;
		let config = if primary { root.join( "config" ) } else { home.join( "config" ) };
		for ( path, directory ) in [ ( &config, true ), ( &config.join( "personal.json" ), false ) ] {
			match fs::symlink_metadata( path ) {
				Ok( _ ) => if let Err( error ) = regular( path, directory ) { return Err( error ); },
				Err( error ) if error.kind() == std::io::ErrorKind::NotFound => {},
				Err( error ) => return Err( io( error ) ),
			}
		}
		Ok( Self { home, name, agent_id, primary, _lease: lease } )
	}

	pub fn create( root: &Path, name: &str ) -> Result< Self, AgentError > {
		if let Err( error ) = validate( name ) { return Err( error ); }
		let current = match Self::open( root ) { Ok( current ) => current, Err( error ) => return Err( error ) };
		let profiles = root.join( "profiles" );
		let _change = match lock( &profiles.join( ".selection.lock" ), true ) { Ok( file ) => file, Err( error ) => return Err( error ) };
		let path = profiles.join( "selection.json" );
		if !path.exists() {
			let record = Selection { primary: current.agent_id, active: current.agent_id };
			if let Err( error ) = super::write_json( &path, &record ) { return Err( error ); }
		}
		let home = profiles.join( name );
		if let Err( error ) = fs::create_dir( &home ) {
			if error.kind() == std::io::ErrorKind::AlreadyExists { return Err( invalid( "档案名已存在，不会覆盖" ) ); }
			return Err( io( error ) );
		}
		let id = Uuid::new_v4();
		if let Err( error ) = write_new( &home.join( "agent-id" ), id.to_string().as_bytes() ) { return Err( error ); }
		Self::named( root, name )
	}

	pub fn activate( &self ) -> Result< (), AgentError > {
		let Some( profiles ) = self.home.parent() else { return Err( invalid( "无效档案位置" ) ); };
		let _change = match lock( &profiles.join( ".selection.lock" ), true ) { Ok( file ) => file, Err( error ) => return Err( error ) };
		let entries = match Self::scan( profiles ) { Ok( entries ) => entries, Err( error ) => return Err( error ) };
		let mut record = match Self::selection( profiles, &entries ) { Ok( record ) => record, Err( error ) => return Err( error ) };
		if !entries.iter().any( |entry| entry.1 == self.agent_id && entry.0 == self.name ) { return Err( invalid( "档案已改变，请刷新" ) ); }
		record.active = self.agent_id;
		super::write_json( &profiles.join( "selection.json" ), &record )
	}

	pub fn rename( root: &Path, old: &str, new: &str ) -> Result< Self, AgentError > {
		if let Err( error ) = validate( new ) { return Err( error ); }
		let mut current = match Self::locate( root, true, Some( old ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if current.name != old { return Err( invalid( "原档案名不匹配，请先用 profile list 查看" ) ); }
		if old == new { return Ok( current ); }
		let destination = root.join( "profiles" ).join( new );
		match fs::symlink_metadata( &destination ) {
			Ok( _ ) => return Err( invalid( "目标档案名已存在，不会覆盖" ) ),
			Err( error ) if error.kind() == std::io::ErrorKind::NotFound => {},
			Err( error ) => return Err( io( error ) ),
		}
		// 旧版没有档案锁，仍需检查旧进程使用的会话库锁。
		let database = match lock( &current.home.join( "rust-state-v1.db.lock" ), true ) { Ok( file ) => file, Err( error ) => return Err( error ) };
		drop( database );
		if let Err( error ) = fs::rename( &current.home, &destination ) { return Err( io( error ) ); }
		current.name = new.into();
		current.home = destination;
		Ok( current )
	}
}
