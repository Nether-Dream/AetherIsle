//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/portable_profile.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-16
//! 默认显示目录名，改名后读独立的显示名，agent-id 决定档案身份。旧版配置留给首份档案，新增档案单独保存。

use super::{ bounded, invalid, io, lock, regular, write_new };
use std::{ fs::{ self, File }, path::{ Path, PathBuf } };
use aetherisle_core::AgentError;
use uuid::Uuid;

#[ path = "profile_import.rs" ]
mod importing;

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

	// 正在使用的 SQLite、插件和 MCP 都持有真实路径。界面改名只更新显示名，不移动目录。
	pub fn display_name( home: &Path, fallback: &str ) -> Result< String, AgentError > {
		let file = home.join( "display-name.json" );
		match fs::symlink_metadata( &file ) {
			Err( error ) if error.kind() == std::io::ErrorKind::NotFound => return Ok( fallback.into() ),
			Err( error ) => return Err( io( error ) ),
			Ok( _ ) => (),
		}
		let raw = match bounded( &file, 512 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let Ok( name ) = serde_json::from_str::< String >( &raw ) else { return Err( invalid( "档案显示名文件格式无效" ) ); };
		if let Err( error ) = validate( &name ) { return Err( error ); }
		Ok( name )
	}

	fn entries( profiles: &Path, dirs: &[( String, Uuid )] ) -> Result< Vec< ( String, Uuid, PathBuf ) >, AgentError > {
		let mut items = Vec::new();
		for ( folder, id ) in dirs {
			let home = profiles.join( folder );
			let name = match Self::display_name( &home, folder ) { Ok( name ) => name, Err( error ) => return Err( error ) };
			items.push( ( name, *id, home ) );
		}
		items.sort();
		Ok( items )
	}

	pub fn directories( root: &Path ) -> Result< Vec< ( String, Uuid, PathBuf ) >, AgentError > {
		let dir = root.join( "profiles" );
		if let Err( error ) = regular( &dir, true ) { return Err( error ); }
		let dirs = match Self::scan( &dir ) { Ok( dirs ) => dirs, Err( error ) => return Err( error ) };
		Self::entries( &dir, &dirs )
	}

	pub fn list( root: &Path ) -> Result< Vec< ( String, Uuid ) >, AgentError > {
		Self::directories( root ).map( |items| items.into_iter().map( |( name, id, _ )| ( name, id ) ).collect() )
	}

	fn check_name( root: &Path, name: &str, except: Option< Uuid > ) -> Result< (), AgentError > {
		if let Err( error ) = validate( name ) { return Err( error ); }
		let list = match Self::list( root ) { Ok( list ) => list, Err( error ) => return Err( error ) };
		let key = |name: &str| if name.eq_ignore_ascii_case( "default" ) { "默认档案".to_owned() } else { name.to_lowercase() };
		if list.iter().any( |( label, id )| Some( *id ) != except && key( label ) == key( name ) ) {
			return Err( invalid( "档案名已存在，请换一个名称" ) );
		}
		Ok( () )
	}

	// 旧档案没有此文件时默认启用。停用只改变选择器可用性，不移动会话或删除配置。
	pub fn enabled( home: &Path ) -> Result< bool, AgentError > {
		let file = home.join( "enabled.json" );
		match fs::symlink_metadata( &file ) {
			Err( error ) if error.kind() == std::io::ErrorKind::NotFound => return Ok( true ),
			Err( error ) => return Err( io( error ) ),
			Ok( _ ) => (),
		}
		let raw = match bounded( &file, 32 ) { Ok( raw ) => raw, Err( error ) => return Err( error ) };
		serde_json::from_str::< bool >( &raw ).map_err( |_| invalid( "档案开关格式无效，未改变启用状态" ) )
	}

	pub fn set_enabled( root: &Path, id: Uuid, name: &str, enabled: bool ) -> Result< (), AgentError > {
		let profile = match Self::named( root, name ) { Ok( profile ) => profile, Err( error ) => return Err( error ) };
		let profiles = root.join( "profiles" );
		let _change = match lock( &profiles.join( ".selection.lock" ), true ) { Ok( lock ) => lock, Err( error ) => return Err( error ) };
		let dirs = match Self::scan( &profiles ) { Ok( dirs ) => dirs, Err( error ) => return Err( error ) };
		let selection = match Self::selection( &profiles, &dirs ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if id != profile.agent_id || !matches!( Self::named( root, name ), Ok( latest ) if latest.agent_id == id ) {
			return Err( AgentError::Busy( "档案已变化，请刷新后再试".into() ) );
		}
		if !enabled && selection.active == id { return Err( invalid( "请先切换到其他档案，再停用此档案" ) ); }
		super::write_json( &profile.home.join( "enabled.json" ), &enabled )
	}

	pub fn require_enabled( &self ) -> Result< (), AgentError > {
		match Self::enabled( &self.home ) {
			Ok( true ) => Ok( () ),
			Ok( false ) => Err( invalid( "档案已停用，请在档案管理中重新启用" ) ),
			Err( error ) => Err( error ),
		}
	}

	pub fn rename_display( root: &Path, id: Uuid, old: &str, new: &str ) -> Result< (), AgentError > {
		let profile = match Self::named( root, old ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let _change = match lock( &root.join( "profiles/.selection.lock" ), true ) { Ok( file ) => file, Err( error ) => return Err( error ) };
		let list = match Self::list( root ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if profile.agent_id != id || !list.iter().any( |entry| entry.0 == old && entry.1 == id ) {
			return Err( AgentError::Busy( "档案已变化，请刷新列表后重试".into() ) );
		}
		if let Err( error ) = Self::check_name( root, new, Some( id ) ) { return Err( error ); }
		if old == new { return Ok( () ); }
		super::write_json( &profile.home.join( "display-name.json" ), &new )
	}

	fn selection( profiles: &Path, entries: &[( String, Uuid )] ) -> Result< Selection, AgentError > {
		let path = profiles.join( "selection.json" );
		if !path.exists() {
			return match entries {
				[ ( _, id ) ] => Ok( Selection { primary: *id, active: *id } ),
				_ => Err( invalid( "无法确认档案归属，请核对 profiles/selection.json" ) ),
			};
		}
		let raw = match bounded( &path, 512 ) { Ok( raw ) => raw, Err( error ) => return Err( error ) };
		let Ok( selection ) = serde_json::from_str::< Selection >( &raw ) else { return Err( invalid( "档案选择记录损坏，未修改原档案" ) ); };
		if [ selection.primary, selection.active ].iter().any( |id| !entries.iter().any( |entry| entry.1 == *id ) ) {
			return Err( invalid( "找不到原档案，已停止切换" ) );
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
				return Err( invalid( "找不到原档案，停止创建空档案" ) );
			}
			if let Err( error ) = fs::create_dir_all( &home ) { return Err( io( error ) ); }
			if let Err( error ) = regular( &home, true ) { return Err( error ); }
			let id = Uuid::new_v4();
			if let Err( error ) = write_new( &home.join( "agent-id" ), id.to_string().as_bytes() ) { return Err( error ); }
			entries.push( ( "default".into(), id ) );
		}
		let record = match Self::selection( &profiles, &entries ) { Ok( record ) => record, Err( error ) => return Err( error ) };
		let entries = match Self::entries( &profiles, &entries ) { Ok( entries ) => entries, Err( error ) => return Err( error ) };
		let found = entries.into_iter().find( |( name, id, _ )| match target { Some( target ) => name == target, None => *id == record.active } );
		let Some( ( name, agent_id, home ) ) = found else { return Err( invalid( "未找到指定的档案" ) ); };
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
		match Self::publish( root, name, Uuid::new_v4(), |_| Ok( () ) ) {
			Ok( () ) => Self::named( root, name ),
			Err( error ) => Err( error ),
		}
	}

	// 先在列表以外准备完整目录，最后才取得选择锁。复制期间可继续读写当前会话。
	fn publish< T >( root: &Path, name: &str, id: Uuid, prepare: impl FnOnce( &Path ) -> Result< T, AgentError > ) -> Result< T, AgentError > {
		if let Err( error ) = validate( name ) { return Err( error ); }
		let current = match Self::open( root ) { Ok( current ) => current, Err( error ) => return Err( error ) };
		let profiles = root.join( "profiles" );
		let stage = root.join( format!( ".new-profile-{}", Uuid::new_v4() ) );
		if let Err( error ) = fs::create_dir( &stage ) { return Err( io( error ) ); }
		let result = ( || {
			let data = match prepare( &stage ) { Ok( data ) => data, Err( error ) => return Err( error ) };
			let _change = match lock( &profiles.join( ".selection.lock" ), true ) { Ok( file ) => file, Err( error ) => return Err( error ) };
			if let Err( error ) = Self::check_name( root, name, None ) { return Err( error ); }
			let entries = match Self::directories( root ) { Ok( entries ) => entries, Err( error ) => return Err( error ) };
			if entries.iter().any( |entry| entry.1 == id ) { return Err( invalid( "此档案 ID 已存在，未覆盖原档案" ) ); }
			let mut home = profiles.join( name );
			// 旧目录名可能已被改名释放。允许复用这个显示名，原目录保持不变。
			if entries.iter().any( |entry| entry.2 == home ) {
				home = profiles.join( format!( "profile-{id}" ) );
				if let Err( error ) = super::write_json( &stage.join( "display-name.json" ), &name ) { return Err( error ); }
			}
			match fs::symlink_metadata( &home ) {
				Ok( _ ) => return Err( invalid( "目标目录已存在，不会覆盖" ) ),
				Err( error ) if error.kind() == std::io::ErrorKind::NotFound => (),
				Err( error ) => return Err( io( error ) ),
			}
			if let Err( error ) = write_new( &stage.join( "agent-id" ), id.to_string().as_bytes() ) { return Err( error ); }
			let path = profiles.join( "selection.json" );
			if !path.exists() {
				let record = Selection { primary: current.agent_id, active: current.agent_id };
				if let Err( error ) = super::write_json( &path, &record ) { return Err( error ); }
			}
			if let Err( error ) = fs::rename( &stage, &home ) { return Err( io( error ) ); }
			Ok( data )
		} )();
		// 仅回收本次由 create_dir 独占创建且未发布的临时目录。
		if result.is_err() && regular( &stage, true ).is_ok() && let Err( error ) = fs::remove_dir_all( &stage ) {
			return Err( AgentError::Io( format!( "准备档案失败，临时目录未清除 {}：{error}", stage.display() ) ) );
		}
		result
	}

	pub fn activate( &self ) -> Result< (), AgentError > {
		let Some( profiles ) = self.home.parent() else { return Err( invalid( "无效档案位置" ) ); };
		let _change = match lock( &profiles.join( ".selection.lock" ), true ) { Ok( file ) => file, Err( error ) => return Err( error ) };
		let entries = match Self::scan( profiles ) { Ok( entries ) => entries, Err( error ) => return Err( error ) };
		let mut record = match Self::selection( profiles, &entries ) { Ok( record ) => record, Err( error ) => return Err( error ) };
		if !entries.iter().any( |entry| entry.1 == self.agent_id && profiles.join( &entry.0 ) == self.home ) { return Err( invalid( "档案已改变，请刷新" ) ); }
		if let Err( error ) = self.require_enabled() { return Err( error ); }
		record.active = self.agent_id;
		super::write_json( &profiles.join( "selection.json" ), &record )
	}

	pub fn rename( root: &Path, old: &str, new: &str ) -> Result< Self, AgentError > {
		if let Err( error ) = validate( new ) { return Err( error ); }
		let mut current = match Self::locate( root, true, Some( old ) ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if current.name != old { return Err( invalid( "原档案名不匹配，请先用 profile list 查看" ) ); }
		if old == new { return Ok( current ); }
		if let Err( error ) = Self::check_name( root, new, Some( current.agent_id ) ) { return Err( error ); }
		// 已通过界面设置过显示名时，命令行与界面沿用同一种改名方式。
		let label = current.home.join( "display-name.json" );
		if label.exists() {
			if let Err( error ) = super::write_json( &label, &new ) { return Err( error ); }
			current.name = new.into();
			return Ok( current );
		}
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
