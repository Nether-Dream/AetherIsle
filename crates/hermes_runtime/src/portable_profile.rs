//! ::  Project Path  ->  AiWS :: crates/hermes_runtime/src/portable_profile.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-16
//! 便携版只管理一份档案。目录名负责显示，agent-id 随目录移动，不用同步改写多份名称。

use super::{ bounded, invalid, io, lock, regular, write_new };
use std::{ fs::{ self, File }, path::{ Path, PathBuf } };
use hermes_core::AgentError;
use uuid::Uuid;

pub struct PortableProfile {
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
	pub fn open( root: &Path ) -> Result< Self, AgentError > { Self::locate( root, false ) }

	fn locate( root: &Path, exclusive: bool ) -> Result< Self, AgentError > {
		let profiles = root.join( "profiles" );
		if let Err( error ) = fs::create_dir_all( &profiles ) { return Err( io( error ) ); }
		if let Err( error ) = regular( &profiles, true ) { return Err( error ); }
		let lease = match lock( &profiles.join( ".portable.lock" ), exclusive ) { Ok( file ) => file, Err( error ) => return Err( error ) };
		let entries = match fs::read_dir( &profiles ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		let mut selected = None;
		for entry in entries {
			let entry = match entry { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
			let dir = entry.path();
			let marker = dir.join( "agent-id" );
			if entry.file_name() != "default" {
				let kind = match entry.file_type() { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
				if !kind.is_dir() { continue; }
				if let Err( error ) = regular( &dir, true ) { return Err( error ); }
				match marker.try_exists() {
					Ok( false ) => continue, Ok( true ) => {}, Err( error ) => return Err( io( error ) ),
				}
			}
			if selected.is_some() { return Err( invalid( "发现多份便携档案，无法确定当前身份，请将各份档案分开保管" ) ); }
			let Ok( name ) = entry.file_name().into_string() else { return Err( invalid( "档案目录名编码无效" ) ); };
			selected = Some( name );
		}
		let name = match selected {
			Some( value ) => value,
			None if root.join( "config/personal.json" ).exists() => return Err( invalid( "找不到原便携档案，已停止创建空档案，请检查 profiles 目录" ) ),
			None => "default".into(),
		};
		if let Err( error ) = validate( &name ) { return Err( error ); }
		let home = profiles.join( &name );
		if let Err( error ) = fs::create_dir_all( &home ) { return Err( io( error ) ); }
		if let Err( error ) = regular( &home, true ) { return Err( error ); }
		let marker = home.join( "agent-id" );
		// 兼容尚无 ID 的 AiWS-02。独占创建，原有但损坏的 ID 绝不自动替换。
		if !marker.exists() && let Err( error ) = write_new( &marker, Uuid::new_v4().to_string().as_bytes() ) { return Err( error ); }
		let id = match bounded( &marker, 64 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let agent_id = match Uuid::parse_str( id.trim() ) {
			Ok( value ) if !value.is_nil() => value,
			_ => return Err( invalid( "档案 agent-id 无效，请从备份核对，未修改原档案" ) ),
		};
		Ok( Self { name, home, agent_id, _lease: lease } )
	}

	pub fn rename( root: &Path, old: &str, new: &str ) -> Result< Self, AgentError > {
		if let Err( error ) = validate( new ) { return Err( error ); }
		let mut current = match Self::locate( root, true ) { Ok( value ) => value, Err( error ) => return Err( error ) };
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
