//! ::  Project Path  ->  AetherIsle :: crates/app/src/web/general.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-31
//! 通用界面设置归当前安装目录所有。档案导入、改名和切换均不改动图片库。
use super::*;
use base64::{ Engine as _, engine::general_purpose::STANDARD };
use sha2::{ Digest, Sha256 };
use std::{ fs, io::Write, path::Path as DiskPath };
use serde::Serialize;

const MAX_IMAGE: usize = 8 * 1024 * 1024;
const SETTINGS: &str = "interface.json";

#[ derive( Serialize, Deserialize ) ]
struct Picture { id: String, name: String, extension: String }

impl Picture {
	fn mime( &self ) -> Option< &'static str > {
		match self.extension.as_str() {
			"jpg" => Some( "image/jpeg" ), "png" => Some( "image/png" ), "webp" => Some( "image/webp" ), _ => None,
		}
	}

	fn path( &self, config: &DiskPath ) -> std::path::PathBuf {
		config.join( "backgrounds" ).join( format!( "{}.{}", self.id, self.extension ) )
	}
}

#[ derive( Serialize, Deserialize ) ]
pub(super) struct General {
	revision: Uuid,
	use_background: bool,
	ctrl_enter: bool,
	return_to_chat: bool,
	selected: Option< String >,
	images: Vec< Picture >,
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(super) struct Change {
	revision: Uuid,
	use_background: bool,
	ctrl_enter: bool,
	return_to_chat: bool,
	selected: Option< String >,
	upload: Option< Upload >,
	remove: Option< String >,
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Upload { name: String, data: String }

fn invalid( reason: &str ) -> AgentError { AgentError::InvalidInput( reason.into() ) }
fn io( error: std::io::Error ) -> AgentError { AgentError::Io( error.to_string() ) }

fn directory( path: &DiskPath ) -> Result< (), AgentError > {
	if let Err( error ) = fs::create_dir_all( path ) { return Err( io( error ) ); }
	match fs::symlink_metadata( path ) {
		Ok( meta ) if meta.is_dir() && icons::plain( &meta ) => Ok( () ),
		_ => Err( invalid( "通用设置目录必须为普通目录" ) ),
	}
}

fn ordinary( path: &DiskPath, limit: usize ) -> Result< bool, AgentError > {
	match fs::symlink_metadata( path ) {
		Ok( meta ) if icons::plain( &meta ) && meta.is_file() && meta.len() <= limit as u64 => Ok( true ),
		Err( error ) if error.kind() == std::io::ErrorKind::NotFound => Ok( false ),
		Err( error ) => Err( io( error ) ),
		_ => Err( invalid( "设置或图片文件过大，或路径不是普通文件" ) ),
	}
}

fn write_new( path: &DiskPath, data: &[u8] ) -> Result< (), AgentError > {
	let mut file = match fs::File::create_new( path ) { Ok( file ) => file, Err( error ) => return Err( io( error ) ) };
	if let Err( error ) = file.write_all( data ).and_then( |()| file.sync_all() ) {
		drop( file );
		let _ = fs::remove_file( path );
		return Err( io( error ) );
	}
	Ok( () )
}

impl General {
	fn read( root: &DiskPath ) -> Result< Option< Self >, AgentError > {
		let path = root.join( SETTINGS );
		match ordinary( &path, 512 * 1024 ) { Ok( false ) => return Ok( None ), Ok( true ) => (), Err( error ) => return Err( error ) }
		let raw = match fs::read( path ) { Ok( value ) => value, Err( error ) => return Err( io( error ) ) };
		let Ok( current ) = serde_json::from_slice::< Self >( &raw ) else { return Err( invalid( "通用设置无法读取，已保留原文件" ) ); };
		if current.images.iter().any( |p| p.id.len() != 64 || !p.id.bytes().all( |b| b.is_ascii_hexdigit() ) || p.mime().is_none() ) {
			return Err( invalid( "背景图片清单无效" ) );
		}
		Ok( Some( current ) )
	}

	fn save( &self, root: &DiskPath ) -> Result< (), AgentError > {
		let temp = root.join( format!( ".interface-{}.tmp", Uuid::new_v4() ) );
		let Ok( bytes ) = serde_json::to_vec_pretty( self ) else { return Err( invalid( "无法编码通用设置" ) ); };
		if bytes.len() > 512 * 1024 { return Err( invalid( "背景清单已满，请先移出不用的图片" ) ); }
		if let Err( error ) = write_new( &temp, &bytes ) { return Err( error ); }
		if let Err( error ) = fs::rename( &temp, root.join( SETTINGS ) ) {
			let _ = fs::remove_file( &temp );
			return Err( io( error ) );
		}
		Ok( () )
	}

	// 首次打开取当前档案原有偏好。之后只读全局值，保留档案旧字段以兼容旧版。
	pub(super) fn open( saved: &crate::personal::Personal ) -> Result< Self, AgentError > {
		let root = saved.visual_assets();
		if let Err( error ) = directory( &root ) { return Err( error ); }
		match Self::read( &root ) {
			Ok( Some( settings ) ) => return Ok( settings ), Err( error ) => return Err( error ), Ok( None ) => (),
		}
		let settings = Self { revision: Uuid::new_v4(), use_background: !saved.preferences.plain, ctrl_enter: saved.preferences.ctrl_enter,
			return_to_chat: false, selected: None, images: Vec::new() };
		settings.save( &root ).map( |()| settings )
	}

	fn add( &mut self, root: &DiskPath, upload: Upload ) -> Result< (), AgentError > {
		let name = upload.name.trim();
		if name.is_empty() || name.chars().count() > 255 || name.chars().any( char::is_control ) {
			return Err( invalid( "背景图片名称无效" ) );
		}
		let Ok( bytes ) = STANDARD.decode( upload.data ) else { return Err( invalid( "背景图片编码无效" ) ); };
		if bytes.len() > MAX_IMAGE { return Err( invalid( "背景图片不能超过 8 MiB" ) ); }
		let ( format, ext ) = match image::guess_format( &bytes ) {
			Ok( f @ image::ImageFormat::Jpeg ) => ( f, "jpg" ),
			Ok( f @ image::ImageFormat::Png ) => ( f, "png" ),
			Ok( f @ image::ImageFormat::WebP ) => ( f, "webp" ),
			_ => return Err( invalid( "请选择 JPG、PNG 或 WebP 图片" ) ),
		};
		let dimensions = image::ImageReader::with_format( std::io::Cursor::new( &bytes ), format ).into_dimensions();
		if !matches!( dimensions, Ok( ( w, h ) ) if w > 0 && h > 0 && w <= 8192 && h <= 8192 && w * h <= 16_777_216 ) {
			return Err( invalid( "图片尺寸无效或超过 1677 万像素" ) );
		}
		if image::load_from_memory_with_format( &bytes, format ).is_err() { return Err( invalid( "背景图片文件损坏" ) ); }
		let id = format!( "{:x}", Sha256::digest( &bytes ) );
		let picture = Picture { id: id.clone(), name: name.into(), extension: ext.into() };
		if let Err( error ) = directory( &root.join( "backgrounds" ) ) { return Err( error ); }
		let path = picture.path( root );
		match ordinary( &path, MAX_IMAGE ) {
			Ok( true ) => (),
			Ok( false ) => if let Err( error ) = write_new( &path, &bytes ) { return Err( error ); },
			Err( error ) => return Err( error ),
		}
		if !matches!( fs::read( path ), Ok( saved ) if saved == bytes ) { return Err( invalid( "图片副本校验失败，原设置未变" ) ); }
		if !self.images.iter().any( |p| p.id == id ) { self.images.push( picture ); }
		self.selected = Some( id );
		self.use_background = true;
		Ok( () )
	}
}

fn update( root: &DiskPath, request: Change ) -> Result< General, AgentError > {
	if let Err( error ) = directory( root ) { return Err( error ); }
	let mut current = match General::read( root ) {
		Ok( Some( settings ) ) if settings.revision == request.revision => settings,
		Err( error ) => return Err( error ),
		_ => return Err( AgentError::Busy( "其他窗口已更新通用设置，请刷新后重试".into() ) ),
	};
	if request.selected.as_ref().is_some_and( |id| !current.images.iter().any( |p| p.id == *id ) ) {
		return Err( invalid( "请选择列表中已有的背景图片" ) );
	}
	current.use_background = request.use_background;
	current.ctrl_enter = request.ctrl_enter;
	current.return_to_chat = request.return_to_chat;
	current.selected = request.selected;
	if let Some( upload ) = request.upload {
		if request.remove.is_some() { return Err( invalid( "请分开添加与移出图片" ) ); }
		if let Err( error ) = current.add( root, upload ) { return Err( error ); }
	}
	// 移出只改清单，不删除用户原图和程序目录中的本地副本。
	if let Some( remove ) = request.remove {
		current.images.retain( |image| image.id != remove );
		if current.selected.as_ref() == Some( &remove ) { current.selected = None; }
	}
	current.revision = Uuid::new_v4();
	current.save( root ).map( |()| current )
}

pub(super) async fn change( State( state ): State< Arc< ChatState > >, Json( request ): Json< Change > ) -> Result< Json< General >, ApiError > {
	let Some( settings ) = &state.personal else { return Err( ApiError( invalid( "仅限个人界面" ) ) ); };
	// 同一服务的读改写串行化。图片解码移到阻塞线程，不在异步执行器上做重活。
	let saved = settings.lock().await;
	let root = saved.visual_assets();
	match tokio::task::spawn_blocking( move || update( &root, request ) ).await {
		Ok( result ) => result.map( Json ).map_err( ApiError ),
		Err( _ ) => Err( ApiError( invalid( "通用设置保存失败" ) ) ),
	}
}

pub(super) async fn picture( State( state ): State< Arc< ChatState > >, Path( id ): Path< String > ) -> Response {
	let Some( settings ) = &state.personal else { return StatusCode::NOT_FOUND.into_response(); };
	let root = settings.lock().await.visual_assets();
	// URL 只接受清单里的内容摘要。用户文件名仅作显示，不能指定磁盘路径。
	for path in [ root.clone(), root.join( "backgrounds" ) ] {
		if !matches!( tokio::fs::symlink_metadata( path ).await, Ok( meta ) if meta.is_dir() && icons::plain( &meta ) ) {
			return StatusCode::NOT_FOUND.into_response();
		}
	}
	if let Ok( Some( menu ) ) = General::read( &root )
		&& let Some( image ) = menu.images.iter().find( |p| p.id == id )
		&& let Some( mime ) = image.mime()
		&& matches!( ordinary( &image.path( &root ), MAX_IMAGE ), Ok( true ) )
		&& let Ok( bytes ) = tokio::fs::read( image.path( &root ) ).await
		&& format!( "{:x}", Sha256::digest( &bytes ) ) == id {
		return ( [ ( header::CONTENT_TYPE, mime ) ], bytes ).into_response();
	}
	StatusCode::NOT_FOUND.into_response()
}
