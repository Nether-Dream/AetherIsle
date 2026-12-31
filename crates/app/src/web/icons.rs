//! ::  Project Path  ->  AetherIsle :: crates/app/src/web/icons.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-30
//! 图标由应用自带。本机可单独替换 PNG，不允许自定义脚本、CSS 或远程地址。
use super::{ Arc, ChatState, State, header, IntoResponse, Response };
use base64::{ Engine as _, engine::general_purpose::STANDARD };
use tokio::{ fs, io::AsyncReadExt };

const DEFAULTS: &str = include_str!( concat!( env!( "OUT_DIR" ), "/icons.css" ) );
const LIMIT: usize = 128 * 1024;

pub(super) fn plain( meta: &std::fs::Metadata ) -> bool {
	if meta.is_symlink() { return false; }
	#[ cfg( windows ) ] {
		use std::os::windows::fs::MetadataExt;
		if meta.file_attributes() & 0x400 != 0 { return false; }
	}
	true
}

fn small_png( bytes: &[u8] ) -> bool {
	if bytes.len() < 45 || bytes.len() > LIMIT || !bytes.starts_with( b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" )
		|| !bytes.ends_with( b"\0\0\0\0IEND\xaeB\x60\x82" ) { return false; }
	bytes[16..24].chunks_exact( 4 ).all( |v| ( 1..=512 ).contains( &u32::from_be_bytes( [v[0], v[1], v[2], v[3]] ) ) )
}

async fn stylesheet( config: &std::path::Path ) -> String {
	let mut css = DEFAULTS.to_owned();
	let dir = config.join( "icons" );
	for path in [ config, dir.as_path() ] {
		if !matches!( fs::symlink_metadata( path ).await, Ok( meta ) if meta.is_dir() && plain( &meta ) ) { return css; }
	}
	// 空目录只读一次。图标名仅允许内置标识，不能把任意文件名拼进样式表。
	let Ok( mut entries ) = fs::read_dir( dir ).await else { return css; };
	let mut budget = 1024 * 1024;
	while let Ok( Some( entry ) ) = entries.next_entry().await {
		let path = entry.path();
		let Some( name ) = path.file_name().and_then( |s| s.to_str() ).and_then( |s| s.strip_suffix( ".png" ) ) else { continue; };
		if !name.bytes().all( |b| b.is_ascii_lowercase() || b == b'-' ) || !DEFAULTS.contains( &format!( "[data-icon=\"{name}\"]" ) ) { continue; }
		if !matches!( fs::symlink_metadata( &path ).await, Ok( meta ) if meta.is_file() && plain( &meta ) && meta.len() <= LIMIT as u64 ) { continue; }
		let Ok( file ) = fs::File::open( &path ).await else { continue; };
		let mut bytes = Vec::new();
		if file.take( LIMIT as u64 + 1 ).read_to_end( &mut bytes ).await.is_err() || bytes.len() > budget || !small_png( &bytes ) { continue; }
		budget -= bytes.len();
		let data = STANDARD.encode( bytes );
		css.push_str( &format!( "\n[data-icon=\"{name}\"]::before {{ --icon-mask: none; --icon-image: url(data:image/png;base64,{data}); }}" ) );
	}
	css
}

pub(super) async fn get_icons( State( state ): State< Arc< ChatState > > ) -> Response {
	let headers = [ ( header::CONTENT_TYPE, "text/css; charset=utf-8" ), ( header::CACHE_CONTROL, "no-store" ) ];
	let Some( personal ) = &state.personal else { return ( headers, DEFAULTS ).into_response(); };
	let config = personal.lock().await.visual_assets();
	( headers, stylesheet( &config ).await ).into_response()
}
