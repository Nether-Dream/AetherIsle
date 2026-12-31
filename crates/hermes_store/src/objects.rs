//! ::  Project Path  ->  AetherIsle :: crates/hermes_store/src/objects.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-30
//! 只有档案内的消息使用对象引用。跨档案导出、快照和模型接口始终拿到完整消息。
use std::{ fs::{ self, File, OpenOptions }, io::{ Read, Write }, path::{ Path, PathBuf } };
use base64::{ Engine, engine::general_purpose::STANDARD };
use hermes_core::{ AgentError, InputAttachment, Message, ToolMedia };
use rusqlite::Connection;
use serde::{ Deserialize, Serialize };
use sha2::{ Digest, Sha256 };

const MAX_BYTES: usize = 12 * 1024 * 1024;
const MAX_OBJECTS: usize = 128;

#[ derive( Serialize, Deserialize ) ]
struct Object {
	// 用户附件记录序号。工具原文需要连空格、字段顺序一起还原，故记录替换后的字节位置。
	position: usize,
	sha256: String,
	bytes: usize,
}

#[ derive( Serialize, Deserialize ) ]
struct Record {
	_objects_v1: Vec< Object >,
	#[ serde( flatten ) ]
	message: Message,
}

fn invalid( error: impl std::fmt::Display ) -> AgentError {
	AgentError::Storage( format!( "会话附件读取或保存失败：{error}" ) )
}

fn ordinary( meta: &fs::Metadata ) -> bool {
	#[ cfg( windows ) ] {
		use std::os::windows::fs::MetadataExt;
		if meta.file_attributes() & 0x400 != 0 { return false; }
	}
	!meta.file_type().is_symlink()
}

fn object_path( db: &Connection, digest: &str, create: bool ) -> Result< PathBuf, AgentError > {
	let Some( parent ) = db.path().and_then( |name| Path::new( name ).parent() ) else { return Err( invalid( "未找到档案目录" ) ); };
	object_at( parent, digest, create )
}

fn object_at( parent: &Path, digest: &str, create: bool ) -> Result< PathBuf, AgentError > {
	if digest.len() != 64 || !digest.bytes().all( |b| b.is_ascii_digit() || ( b'a'..=b'f' ).contains( &b ) ) {
		return Err( invalid( "无效的附件摘要" ) );
	}
	let mut path = parent.to_owned();
	for part in [ "attachments", "objects", &digest[..2] ] {
		path.push( part );
		if create && let Err( error ) = fs::create_dir( &path ) && error.kind() != std::io::ErrorKind::AlreadyExists {
			return Err( invalid( error ) );
		}
		match fs::symlink_metadata( &path ) {
			Ok( meta ) if ordinary( &meta ) && meta.is_dir() => (),
			Ok( _ ) => return Err( invalid( "附件目录不能是链接或重解析点" ) ),
			Err( error ) => return Err( invalid( error ) ),
		}
	}
	Ok( path.join( digest ) )
}

fn digest( bytes: &[u8] ) -> String { format!( "{:x}", Sha256::digest( bytes ) ) }

// 历史列表只读取占位符，图片详情则从实际内容计算同一个标记。
pub fn preview_tag( data: &str ) -> String {
	if let Some( hash ) = data.strip_prefix( "sha256:" ) && hash.len() == 64 && hash.bytes().all( |b| b.is_ascii_hexdigit() ) {
		return hash[..16].to_owned();
	}
	let hash = match STANDARD.decode( data ) { Ok( bytes ) => digest( &bytes ), Err( _ ) => digest( data.as_bytes() ) };
	hash[..16].to_owned()
}

fn verified( path: &Path, object: &Object ) -> Result< Vec< u8 >, AgentError > {
	match fs::symlink_metadata( path ) {
		Ok( meta ) if ordinary( &meta ) && meta.is_file() && meta.len() == object.bytes as u64 => (),
		Ok( _ ) => return Err( invalid( "附件不是普通文件或大小不匹配" ) ),
		Err( error ) => return Err( invalid( error ) ),
	}
	let file = match File::open( path ) { Ok( file ) => file, Err( error ) => return Err( invalid( error ) ) };
	let mut bytes = Vec::with_capacity( object.bytes );
	if let Err( error ) = file.take( object.bytes as u64 + 1 ).read_to_end( &mut bytes ) { return Err( invalid( error ) ); }
	if bytes.len() != object.bytes || digest( &bytes ) != object.sha256 { return Err( invalid( "附件 SHA-256 校验失败" ) ); }
	Ok( bytes )
}

fn save( db: &Connection, object: &Object, bytes: &[u8] ) -> Result< (), AgentError > {
	let path = match object_path( db, &object.sha256, true ) { Ok( path ) => path, Err( error ) => return Err( error ) };
	// 同目录写完并刷盘再发布。已存在的对象也要读回核对，绝不覆盖损坏或冲突的文件。
	match fs::symlink_metadata( &path ) {
		Ok( _ ) => return verified( &path, object ).map( |_| () ),
		Err( error ) if error.kind() == std::io::ErrorKind::NotFound => (),
		Err( error ) => return Err( invalid( error ) ),
	}
	let staged = path.with_file_name( format!( ".{}.tmp", uuid::Uuid::new_v4() ) );
	let mut file = match OpenOptions::new().create_new( true ).write( true ).open( &staged ) {
		Ok( file ) => file, Err( error ) => return Err( invalid( error ) ),
	};
	let result = file.write_all( bytes ).and_then( |()| file.sync_all() );
	drop( file );
	let result = result.and_then( |()| fs::hard_link( &staged, &path ) );
	let _ = fs::remove_file( &staged );
	if let Err( error ) = result && error.kind() != std::io::ErrorKind::AlreadyExists { return Err( invalid( error ) ); }
	verified( &path, object ).map( |_| () )
}

fn data_mut( file: &mut InputAttachment ) -> &mut String {
	match file {
		InputAttachment::Text { data, .. } | InputAttachment::Image { data, .. } | InputAttachment::Audio { data, .. } |
		InputAttachment::Video { data, .. } | InputAttachment::Document { data, .. } => data,
	}
}

// 对旧数据中的非标准编码不做规范化，留在原位置，保证完整导出仍能逐字往返。
fn detach( db: &Connection, data: &str, position: usize, refs: &mut Vec< Object >, budget: &mut usize ) -> Result< Option< String >, AgentError > {
	if data.is_empty() || refs.len() >= MAX_OBJECTS || data.len() > 4 * budget.div_ceil( 3 ) { return Ok( None ); }
	let Ok( bytes ) = STANDARD.decode( data ) else { return Ok( None ); };
	if bytes.len() > *budget || STANDARD.encode( &bytes ) != data { return Ok( None ); }
	let object = Object { position, sha256: digest( &bytes ), bytes: bytes.len() };
	if let Err( error ) = save( db, &object, &bytes ) { return Err( error ); }
	let marker = format!( "sha256:{}", object.sha256 );
	*budget -= bytes.len();
	refs.push( object );
	Ok( Some( marker ) )
}

pub(crate) fn encode( db: &Connection, original: &Message ) -> Result< String, AgentError > {
	let mut message = match original {
		Message::UserRich { .. } | Message::Tool { .. } => original.clone(),
		_ => return serde_json::to_string( original ).map_err( invalid ),
	};
	let mut refs = Vec::new();
	let mut budget = MAX_BYTES;
	match &mut message {
		Message::UserRich { attachments, .. } => for ( index, file ) in attachments.iter_mut().enumerate() {
			match detach( db, file.data(), index, &mut refs, &mut budget ) {
				Ok( Some( marker ) ) => *data_mut( file ) = marker,
				Ok( None ) => (),
				Err( error ) => return Err( error ),
			}
		},
		Message::Tool { content, .. } => if let Some( media ) = ToolMedia::parse( content ) {
			let mut compact = String::new();
			let mut rest = content.as_str();
			for image in media.images() {
				// 只替换 data 的值，避免正文中碰巧出现的相同字符串被误当成图片。
				let quoted = format!( "\"{}\"", image.data() );
				let Some( start ) = rest.match_indices( &quoted ).find_map( |( i, _ )| {
					match rest[..i].trim_end().strip_suffix( ':' ) {
						Some( key ) if key.trim_end().ends_with( "\"data\"" ) => Some( i + 1 ),
						_ => None,
					}
				} ) else { continue; };
				compact.push_str( &rest[..start] );
				match detach( db, image.data(), compact.len(), &mut refs, &mut budget ) {
					Ok( Some( marker ) ) => compact.push_str( &marker ),
					Ok( None ) => compact.push_str( image.data() ),
					Err( error ) => return Err( error ),
				}
				rest = &rest[start + image.data().len()..];
			}
			compact.push_str( rest );
			*content = compact;
		},
		_ => (),
	}
	if refs.is_empty() { return serde_json::to_string( original ).map_err( invalid ); }
	serde_json::to_string( &Record { _objects_v1: refs, message } ).map_err( invalid )
}

pub(crate) fn decode( db: &Connection, body: &str ) -> Result< Message, AgentError > {
	decode_from( db, body, None )
}

// 普通读取和迁移共用同一次解析及位置检查。仅迁移时从原档案复制字节，再从副本读回校验。
pub(crate) fn decode_from( db: &Connection, body: &str, source: Option< &Path > ) -> Result< Message, AgentError > {
	if !body.contains( "\"_objects_v1\"" ) { return serde_json::from_str( body ).map_err( invalid ); }
	let Record { _objects_v1: refs, mut message } = match serde_json::from_str( body ) {
		Ok( record ) => record,
		// 老消息的正文或工具名也可能恰好为 _objects_v1，仍按普通消息校验。
		Err( _ ) => return serde_json::from_str( body ).map_err( invalid ),
	};
	if refs.is_empty() || refs.len() > MAX_OBJECTS || refs.windows( 2 ).any( |w| w[0].position >= w[1].position ) {
		return Err( invalid( "附件位置不正确" ) );
	}
	let mut budget = MAX_BYTES;
	// 从最后一个位置往前还原工具原文，不会改变尚未处理的字节位置。
	for object in refs.iter().rev() {
		if object.bytes == 0 || object.bytes > budget { return Err( invalid( "附件大小超限" ) ); }
		budget -= object.bytes;
		if let Some( from ) = source {
			// object_at 只接受十六进制摘要，消息不可以指定本机文件路径。
			let path = match object_at( from, &object.sha256, false ) { Ok( path ) => path, Err( error ) => return Err( error ) };
			let bytes = match verified( &path, object ) { Ok( bytes ) => bytes, Err( error ) => return Err( error ) };
			if let Err( error ) = save( db, object, &bytes ) { return Err( error ); }
		}
		let path = match object_path( db, &object.sha256, false ) { Ok( path ) => path, Err( error ) => return Err( error ) };
		let data = match verified( &path, object ) { Ok( bytes ) => STANDARD.encode( bytes ), Err( error ) => return Err( error ) };
		let marker = format!( "sha256:{}", object.sha256 );
		let pos = object.position;
		match &mut message {
			Message::UserRich { attachments, .. } if attachments.get( pos ).is_some_and( |file| file.data() == marker ) => *data_mut( &mut attachments[pos] ) = data,
			Message::Tool { content, .. } if content.get( pos.. ).is_some_and( |tail| tail.starts_with( &marker ) ) => content.replace_range( pos..pos + marker.len(), &data ),
			_ => return Err( invalid( "消息与附件位置不一致" ) ),
		}
	}
	Ok( message )
}
