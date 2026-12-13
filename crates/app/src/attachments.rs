//! ::  Project Path  ->  HermesAgent :: crates/app/src/attachments.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:14:00 Mon

use std::path::PathBuf;
use base64::{ Engine, engine::general_purpose::STANDARD };
use hermes_core::{ AgentError, InputAttachment };
use tokio::io::AsyncReadExt;

pub fn validate_size( attachments: &[ InputAttachment ] ) -> Result< (), AgentError > {
	let bytes = attachments.iter().fold( 0usize, |total, attachment| total.saturating_add( match attachment { InputAttachment::Image { data, .. } | InputAttachment::Audio { data, .. } | InputAttachment::Document { data, .. } => data.len() } ) );
	if attachments.len() > 8 || bytes > 3 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "最多 8 个附件，编码后合计不超过 3 MiB（原文件约 2.25 MiB）".into() ) ); }
	Ok( () )
}

pub async fn load( paths: &[ PathBuf ] ) -> Result< Vec< InputAttachment >, AgentError > {
	if paths.len() > 8 { return Err( AgentError::LimitExceeded( "最多 8 个附件".into() ) ); }
	let mut attachments = Vec::new();
	for path in paths {
		let extension = match path.extension().and_then( |extension| extension.to_str() ) { Some( extension ) => extension.to_ascii_lowercase(), None => return Err( AgentError::InvalidInput( "附件缺少扩展名".into() ) ) };
		let file = match tokio::fs::File::open( path ).await { Ok( file ) => file, Err( error ) => return Err( AgentError::Io( format!( "打开附件 {}：{error}", path.display() ) ) ) };
		let metadata = match file.metadata().await { Ok( metadata ) => metadata, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
		if !metadata.is_file() || metadata.len() > 2304 * 1024 { return Err( AgentError::LimitExceeded( "附件必须为不超过 2.25 MiB 的普通文件".into() ) ); }
		let mut bytes = Vec::new();
		if let Err( error ) = file.take( 2304 * 1024 + 1 ).read_to_end( &mut bytes ).await { return Err( AgentError::Io( error.to_string() ) ); }
		if bytes.is_empty() || bytes.len() > 2304 * 1024 { return Err( AgentError::InvalidInput( "附件为空或读取期间超出大小限制".into() ) ); }
		let data = STANDARD.encode( bytes );
		let attachment = match extension.as_str() {
			"png" | "jpg" | "jpeg" | "webp" | "gif" => InputAttachment::Image { mime_type: format!( "image/{}", if matches!( extension.as_str(), "jpg" | "jpeg" ) { "jpeg" } else { extension.as_str() } ), data },
			"wav" | "mp3" => InputAttachment::Audio { format: extension, data },
			"pdf" => InputAttachment::Document { mime_type: "application/pdf".into(), name: match path.file_name() { Some( name ) => name.to_string_lossy().into_owned(), None => "document.pdf".into() }, data },
			_ => return Err( AgentError::InvalidInput( "附件支持 PNG/JPEG/WebP/GIF、WAV/MP3、PDF；其他文档可由 read_document 工具读取".into() ) ),
		};
		attachments.push( attachment );
		if let Err( error ) = validate_size( &attachments ) { return Err( error ); }
	}
	Ok( attachments )
}
