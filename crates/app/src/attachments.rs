//! ::  Project Path  ->  AetherIsle :: crates/app/src/attachments.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:14:00 Mon

use std::path::{ Path, PathBuf };
use base64::{ Engine, engine::general_purpose::STANDARD };
use aetherisle_core::{ AgentError, InputAttachment };
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

fn extension( path: &Path ) -> String {
	match path.extension().and_then( |value| value.to_str() ) { Some( value ) => value.to_ascii_lowercase(), None => String::new() }
}

// ND-Astralan · 桌面、Web、CLI 和队列共用同一入口。先解析，再接收这条消息。
// 传入的 text 不可信，始终用本次提供的文件字节生成，绝不按 name 查找服务器文件。
pub async fn prepare( mut attachments: Vec< InputAttachment >, engine: &aetherisle_core::Engine, cancel: CancellationToken ) -> Result< Vec< InputAttachment >, AgentError > {
	if let Err( error ) = InputAttachment::check_size( &attachments ) { return Err( error ); }
	let mut needs_text = false;
	for part in &mut attachments {
		let name = match part {
			InputAttachment::Text { name, .. } | InputAttachment::Video { name, .. } | InputAttachment::Document { name, .. } => name,
			_ => continue,
		};
		if name.trim().is_empty() || name.len() > 1024 || name.contains( [ '/', '\\', ':' ] ) || name.chars().any( char::is_control ) {
			return Err( AgentError::InvalidInput( "附件需要普通文件名，不能包含路径或控制字符".into() ) );
		}
		// 保留原生 PDF 的读取能力。纯文本协议仅提取文字层，不会把图片误称为正文。
		if matches!( part, InputAttachment::Document { mime_type, .. } if mime_type == "application/pdf" )
			&& engine.validate_input( "", std::slice::from_ref( part ) ).is_err()
			&& let InputAttachment::Document { name, data, .. } = part {
			*part = InputAttachment::Text { name: std::mem::take( name ), data: std::mem::take( data ), text: String::new() };
		}
		if matches!( part, InputAttachment::Text { .. } ) { needs_text = true; }
	}
	if !needs_text { return Ok( attachments ); }
	match tokio::task::spawn_blocking( move || extract_files( attachments, &cancel ) ).await {
		Ok( result ) => result,
		Err( _ ) => Err( AgentError::InvalidInput( "文档解析未完成，请检查文件或转换为文本后重试".into() ) ),
	}
}

fn extract_files( mut attachments: Vec< InputAttachment >, cancel: &CancellationToken ) -> Result< Vec< InputAttachment >, AgentError > {
	let mut total = 0usize;
	for part in &mut attachments {
		let InputAttachment::Text { name, data, text } = part else { continue; };
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		let bytes = match STANDARD.decode( &*data ) {
			Ok( bytes ) => bytes,
			Err( _ ) => return Err( AgentError::InvalidInput( format!( "「{name}」编码无效，请重新添加" ) ) ),
		};
		let kind = extension( Path::new( name ) );
		*text = match aetherisle_runtime::document_text( &kind, bytes, cancel ) {
			Ok( value ) if value.trim().is_empty() => return Err( AgentError::InvalidInput( format!( "「{name}」没有可读取的文字，扫描件可转为图片再发送" ) ) ),
			Ok( value ) => value,
			Err( AgentError::Cancelled ) => return Err( AgentError::Cancelled ),
			Err( error ) => return Err( AgentError::InvalidInput( format!( "无法提取「{name}」的文字。{error}" ) ) ),
		};
		total = total.saturating_add( text.len() );
		if total > 2 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "附件提取文字合计超过 2 MiB，请分次发送".into() ) ); }
	}
	Ok( attachments )
}

pub async fn load( paths: &[ PathBuf ], engine: &aetherisle_core::Engine ) -> Result< Vec< InputAttachment >, AgentError > {
	if paths.len() > 8 { return Err( AgentError::LimitExceeded( "最多 8 个附件".into() ) ); }
	let mut attachments = Vec::new();
	for path in paths {
		let name = match path.file_name() { Some( name ) => name.to_string_lossy().into_owned(), None => return Err( AgentError::InvalidInput( "附件缺少文件名".into() ) ) };
		let extension = extension( path );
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
			"mp4" | "webm" | "mov" => InputAttachment::Video { mime_type: format!( "video/{}", if extension == "mov" { "quicktime" } else { extension.as_str() } ), name, data },
			"pdf" => InputAttachment::Document { mime_type: "application/pdf".into(), name, data },
			_ => InputAttachment::Text { name, data, text: String::new() },
		};
		attachments.push( attachment );
		if let Err( error ) = InputAttachment::check_size( &attachments ) { return Err( error ); }
	}
	prepare( attachments, engine, CancellationToken::new() ).await
}
