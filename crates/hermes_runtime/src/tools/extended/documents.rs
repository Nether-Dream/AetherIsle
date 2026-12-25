//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/extended/documents.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:23:30 Mon

use std::{ io::{ Cursor, Read }, path::{ Path, PathBuf } };
use hermes_core::{ AgentError, ToolOutput };
use quick_xml::{ Reader, events::Event };
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;
use super::super::{ files, output };

const MAX_INPUT: usize = 16 * 1024 * 1024;
const MAX_EXTRACTED: usize = 2 * 1024 * 1024;

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(crate) struct ReadArgs { pub(crate) path: String, pub(crate) offset: Option< usize >, pub(crate) limit: Option< usize > }

pub(crate) async fn read( workspace: &Path, args: ReadArgs, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	let path = match files::existing( workspace, &args.path ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
	let cancel = cancel.clone();
	match tokio::task::spawn_blocking( move || extract( path, args, cancel ) ).await {
		Ok( result ) => result,
		Err( error ) => Err( AgentError::Tool( format!( "文档提取任务失败：{error}" ) ) ),
	}
}

fn extract( path: PathBuf, args: ReadArgs, cancel: CancellationToken ) -> Result< ToolOutput, AgentError > {
	let offset = match args.offset { Some( offset ) => offset, None => 1 };
	let limit = match args.limit { Some( limit ) => limit, None => 200 };
	if offset == 0 || !( 1..=2000 ).contains( &limit ) { return Err( AgentError::Tool( "offset 从1开始，limit须为1..2000".into() ) ); }
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	let metadata = match std::fs::metadata( &path ) { Ok( metadata ) => metadata, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	if !metadata.is_file() || metadata.len() > MAX_INPUT as u64 { return Err( AgentError::LimitExceeded( "文档必须为不超过16 MiB的普通文件".into() ) ); }
	let file = match std::fs::File::open( &path ) { Ok( file ) => file, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	let mut bytes = Vec::new();
	if let Err( error ) = file.take( MAX_INPUT as u64 + 1 ).read_to_end( &mut bytes ) { return Err( AgentError::Tool( error.to_string() ) ); }
	if bytes.len() > MAX_INPUT { return Err( AgentError::LimitExceeded( "读取期间文档增长超过16 MiB".into() ) ); }
	let extension = match path.extension().and_then( |value| value.to_str() ) { Some( value ) => value.to_ascii_lowercase(), None => String::new() };
	let mut warnings = Vec::new();
	if extension == "pdf" { warnings.push( "仅PDF文字层，未执行OCR或检查图像；提取顺序不等于视觉布局" ); }
	let parsed = match extension.as_str() {
		"db" | "sqlite" | "sqlite3" => sqlite_text( &path, &cancel ),
		_ => document_text( &extension, bytes, &cancel ),
	};
	let content = match parsed { Ok( text ) => text, Err( error ) => return Err( error ) };
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	if content.len() > MAX_EXTRACTED { return Err( AgentError::LimitExceeded( "提取文字超过2 MiB，请拆分文档后读取".into() ) ); }
	if content.trim().is_empty() { warnings.push( "未提取到文字；不代表文档没有可见内容，图像/扫描件需其他读取方式" ); }
	let total_lines = content.lines().count();
	let mut lines = Vec::new();
	let mut chars = 0usize;
	let mut next_offset = None;
	for ( index, line ) in content.lines().enumerate().skip( offset - 1 ) {
		if lines.len() >= limit || chars + line.chars().count() > 100_000 { next_offset = Some( index + 1 ); break; }
		chars += line.chars().count();
		lines.push( json!( { "line": index + 1, "text": line } ) );
	}
	if lines.is_empty() && next_offset.is_some() { return Err( AgentError::LimitExceeded( "单行超过100000字符，无法按完整行返回；请使用文件搜索定位片段".into() ) ); }
	output( &json!( { "path": args.path, "format": extension, "lines": lines, "total_lines": total_lines, "next_offset": next_offset, "truncated": next_offset.is_some(), "warnings": warnings } ) )
}

// ND-Astralan · 上传的文件与 read_document 共用纯字节解析。这里没有工作区路径权限，
// 文件名只用于选择解析方式，绝不按上传者给的路径打开本机文件。
pub fn document_text( extension: &str, bytes: Vec< u8 >, cancel: &CancellationToken ) -> Result< String, AgentError > {
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	if bytes.len() > MAX_INPUT { return Err( AgentError::LimitExceeded( "文档超过16 MiB".into() ) ); }
	let result = match extension {
		"pdf" => pdf_text( &bytes, cancel ),
		"docx" | "pptx" | "xlsx" | "odt" | "ods" | "epub" => office_text( bytes, extension, cancel ),
		"ipynb" => notebook_text( &bytes ),
		"html" | "htm" | "xhtml" => {
			let source = match decode_text( &bytes ) { Ok( source ) => source, Err( error ) => return Err( error ) };
			html_text( &source ).map( |( _, text, _ )| text )
		},
		"doc" | "xls" | "ppt" | "rtf" => Err( AgentError::Tool( "请先转换为 DOCX、XLSX、PPTX 或 UTF-8 文本".into() ) ),
		"db" | "sqlite" | "sqlite3" => Err( AgentError::Tool( "请先把需要的数据库内容导出为文本".into() ) ),
		_ => decode_text( &bytes ),
	};
	match result {
		Ok( text ) if text.len() > MAX_EXTRACTED => Err( AgentError::LimitExceeded( "提取文字超过2 MiB，请拆分文档后读取".into() ) ),
		other => other,
	}
}

pub(super) fn decode_text( bytes: &[ u8 ] ) -> Result< String, AgentError > {
	let ( source, little ) = if bytes.starts_with( &[ 0xff, 0xfe ] ) { ( &bytes[ 2.. ], Some( true ) ) } else if bytes.starts_with( &[ 0xfe, 0xff ] ) { ( &bytes[ 2.. ], Some( false ) ) } else { ( bytes, None ) };
	if let Some( little ) = little {
		if source.len() % 2 != 0 { return Err( AgentError::Tool( "UTF-16字节长度无效".into() ) ); }
		let units = source.chunks_exact( 2 ).map( |pair| if little { u16::from_le_bytes( [ pair[ 0 ], pair[ 1 ] ] ) } else { u16::from_be_bytes( [ pair[ 0 ], pair[ 1 ] ] ) } );
		let mut text = String::new();
		for value in char::decode_utf16( units ) { match value { Ok( value ) => text.push( value ), Err( _ ) => return Err( AgentError::Tool( "UTF-16包含无效代理项".into() ) ) } }
		return Ok( text );
	}
	if bytes.contains( &0 ) { return Err( AgentError::Tool( "文件包含二进制内容，不按文字解释".into() ) ); }
	match std::str::from_utf8( bytes ) { Ok( text ) => Ok( text.trim_start_matches( '\u{feff}' ).into() ), Err( _ ) => Err( AgentError::Tool( "文字必须使用UTF-8或带BOM的UTF-16编码".into() ) ) }
}

struct PdfSink< 'a > { bytes: Vec< u8 >, cancel: &'a CancellationToken, exceeded: bool }

impl std::io::Write for PdfSink< '_ > {
	fn write( &mut self, bytes: &[ u8 ] ) -> std::io::Result< usize > {
		if self.cancel.is_cancelled() { return Err( std::io::Error::other( "PDF提取已取消" ) ); }
		if self.bytes.len().saturating_add( bytes.len() ) > MAX_EXTRACTED { self.exceeded = true; return Err( std::io::Error::other( "PDF文字超过2 MiB" ) ); }
		self.bytes.extend_from_slice( bytes );
		Ok( bytes.len() )
	}
	fn flush( &mut self ) -> std::io::Result< () > { Ok( () ) }
}

pub(super) fn pdf_text( bytes: &[ u8 ], cancel: &CancellationToken ) -> Result< String, AgentError > {
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	let document = match pdf_extract::Document::load_mem( bytes ) { Ok( document ) => document, Err( error ) => return Err( AgentError::Tool( format!( "PDF解析失败：{error}" ) ) ) };
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	if document.objects.len() > 20_000 || document.get_pages().len() > 200 { return Err( AgentError::LimitExceeded( "PDF超过200页或20000个对象，请拆分后读取".into() ) ); }
	let mut sink = PdfSink { bytes: Vec::new(), cancel, exceeded: false };
	let result = {
		let writer: &mut dyn std::io::Write = &mut sink;
		let mut output = pdf_extract::PlainTextOutput::new( writer );
		pdf_extract::output_doc( &document, &mut output )
	};
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	if sink.exceeded { return Err( AgentError::LimitExceeded( "PDF文字超过2 MiB".into() ) ); }
	if let Err( error ) = result { return Err( AgentError::Tool( format!( "PDF文字层提取失败：{error}" ) ) ); }
	match String::from_utf8( sink.bytes ) { Ok( text ) => Ok( text ), Err( _ ) => Err( AgentError::Tool( "PDF提取产生了无效UTF-8".into() ) ) }
}

type HtmlText = ( String, String, Vec< ( String, String ) > );

pub(super) fn html_text( source: &str ) -> Result< HtmlText, AgentError > {
	let document = scraper::Html::parse_document( source );
	let title_selector = match scraper::Selector::parse( "title" ) { Ok( selector ) => selector, Err( _ ) => return Err( AgentError::Tool( "内部标题选择器无效".into() ) ) };
	let title = match document.select( &title_selector ).next() { Some( node ) => node.text().collect::< String >(), None => String::new() };
	let mut content = String::new();
	for node in document.tree.nodes() {
		let scraper::Node::Text( text ) = node.value() else { continue; };
		let hidden = node.ancestors().any( |ancestor| match ancestor.value() { scraper::Node::Element( element ) => matches!( element.name(), "script" | "style" | "noscript" | "template" | "head" ) || element.attr( "hidden" ).is_some() || element.attr( "aria-hidden" ) == Some( "true" ), _ => false } );
		if hidden { continue; }
		let text = text.text.split_whitespace().collect::< Vec< _ > >().join( " " );
		if !text.is_empty() { content.push_str( &text ); content.push( '\n' ); }
		if content.len() > MAX_EXTRACTED { return Err( AgentError::LimitExceeded( "HTML文字超过2 MiB".into() ) ); }
	}
	let link_selector = match scraper::Selector::parse( "a[href]" ) { Ok( selector ) => selector, Err( _ ) => return Err( AgentError::Tool( "内部链接选择器无效".into() ) ) };
	let mut links = Vec::new();
	for node in document.select( &link_selector ).take( 200 ) {
		if let Some( href ) = node.value().attr( "href" ) { links.push( ( node.text().collect::< String >().chars().take( 300 ).collect(), href.chars().take( 4096 ).collect() ) ); }
	}
	Ok( ( title, content, links ) )
}

fn notebook_text( bytes: &[ u8 ] ) -> Result< String, AgentError > {
	let document: Value = match serde_json::from_slice( bytes ) { Ok( document ) => document, Err( error ) => return Err( AgentError::Tool( format!( "Notebook JSON无效：{error}" ) ) ) };
	let cells = match document.get( "cells" ).and_then( Value::as_array ) { Some( cells ) => cells, None => return Err( AgentError::Tool( "Notebook缺少cells数组".into() ) ) };
	let mut text = String::new();
	for ( index, cell ) in cells.iter().enumerate() {
		let kind = match cell.get( "cell_type" ).and_then( Value::as_str ) { Some( kind ) => kind, None => "unknown" };
		text.push_str( &format!( "\n[cell {} {kind}]\n", index + 1 ) );
		match cell.get( "source" ) {
			Some( Value::String( source ) ) => text.push_str( source ),
			Some( Value::Array( lines ) ) => for line in lines { if let Some( source ) = line.as_str() { text.push_str( source ); } },
			_ => return Err( AgentError::Tool( "Notebook单元source格式无效".into() ) ),
		}
		if text.len() > MAX_EXTRACTED { return Err( AgentError::LimitExceeded( "Notebook提取文字超过2 MiB".into() ) ); }
	}
	text.push_str( "\n[仅单元源码，未执行Notebook，未提取图片或二进制输出]\n" );
	Ok( text )
}

fn archive_part( archive: &mut zip::ZipArchive< Cursor< Vec< u8 > > >, name: &str, budget: &mut usize ) -> Result< String, AgentError > {
	let file = match archive.by_name( name ) { Ok( file ) => file, Err( error ) => return Err( AgentError::Tool( format!( "文档部件 {name}：{error}" ) ) ) };
	if file.size() > *budget as u64 { return Err( AgentError::LimitExceeded( "文档解压文字预算超过16 MiB".into() ) ); }
	let mut bytes = Vec::new();
	if let Err( error ) = file.take( *budget as u64 + 1 ).read_to_end( &mut bytes ) { return Err( AgentError::Tool( format!( "读取文档部件失败：{error}" ) ) ); }
	if bytes.len() > *budget { return Err( AgentError::LimitExceeded( "文档解压预算超过16 MiB".into() ) ); }
	*budget -= bytes.len();
	decode_text( &bytes )
}

fn office_text( bytes: Vec< u8 >, extension: &str, cancel: &CancellationToken ) -> Result< String, AgentError > {
	let mut archive = match zip::ZipArchive::new( Cursor::new( bytes ) ) { Ok( archive ) => archive, Err( error ) => return Err( AgentError::Tool( format!( "文档ZIP无效：{error}" ) ) ) };
	if archive.len() > 2000 { return Err( AgentError::LimitExceeded( "文档ZIP部件超过2000个".into() ) ); }
	let mut budget = MAX_INPUT;
	let mut names = Vec::new();
	let mut has_shared_strings = false;
	for name in archive.file_names() {
		let name = match name { Ok( name ) => name, Err( error ) => return Err( AgentError::Tool( format!( "文档ZIP部件名称无效：{error}" ) ) ) };
		if name == "xl/sharedStrings.xml" { has_shared_strings = true; }
		let selected = match extension {
			"docx" => matches!( name.as_ref(), "word/document.xml" | "word/footnotes.xml" | "word/endnotes.xml" ),
			"pptx" => name.starts_with( "ppt/slides/slide" ) && name.ends_with( ".xml" ) && !name.contains( "/_rels/" ),
			"xlsx" => name.starts_with( "xl/worksheets/sheet" ) && name.ends_with( ".xml" ) && !name.contains( "/_rels/" ),
			"odt" | "ods" => name == "content.xml",
			"epub" => name.ends_with( ".xhtml" ) || name.ends_with( ".html" ) || name.ends_with( ".htm" ),
			_ => false,
		};
		if selected { names.push( name.into_owned() ); }
	}
	if names.is_empty() || names.len() > 500 { return Err( AgentError::Tool( "文档缺少可识别正文部件或部件超过500个".into() ) ); }
	names.sort_by_key( |name| {
		let suffix: String = name.chars().filter( char::is_ascii_digit ).collect();
		let number = match suffix.parse::< u64 >() { Ok( number ) => number, Err( _ ) => 0 };
		( number, name.clone() )
	} );
	let shared = if extension == "xlsx" && has_shared_strings {
		let source = match archive_part( &mut archive, "xl/sharedStrings.xml", &mut budget ) { Ok( source ) => source, Err( error ) => return Err( error ) };
		match shared_strings( &source ) { Ok( shared ) => shared, Err( error ) => return Err( error ) }
	} else { Vec::new() };
	let mut text = String::new();
	for name in names {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		let source = match archive_part( &mut archive, &name, &mut budget ) { Ok( source ) => source, Err( error ) => return Err( error ) };
		let part = if extension == "epub" { match html_text( &source ) { Ok( ( _, text, _ ) ) => text, Err( error ) => return Err( error ) } } else if extension == "xlsx" { match worksheet( &source, &shared ) { Ok( text ) => text, Err( error ) => return Err( error ) } } else { match xml_text( &source ) { Ok( text ) => text, Err( error ) => return Err( error ) } };
		// 只有插图的文档不应把压缩包内的路径当成正文交给模型。
		if part.trim().is_empty() { continue; }
		text.push_str( &format!( "\n[{name}]\n{part}\n" ) );
		if text.len() > MAX_EXTRACTED { return Err( AgentError::LimitExceeded( "文档提取文字超过2 MiB".into() ) ); }
	}
	if text.is_empty() { return Ok( text ); }
	if extension == "xlsx" { text.push_str( "\n[公式使用文件缓存值，不重新计算；未读取批注/图形，工作表按部件编号显示]\n" ); }
	if extension == "epub" { text.push_str( "\n[按正文部件名提取，未按阅读器排版或目录重排]\n" ); }
	Ok( text )
}

fn event_text( source: &str ) -> Result< String, AgentError > {
	match quick_xml::escape::unescape( source ) { Ok( text ) => Ok( text.into_owned() ), Err( error ) => Err( AgentError::Tool( format!( "XML转义无效：{error}" ) ) ) }
}

fn xml_text( source: &str ) -> Result< String, AgentError > {
	let mut reader = Reader::from_str( source );
	let mut text = String::new();
	loop {
		match reader.read_event() {
			Ok( Event::Text( value ) ) => { let value = match event_text( value.as_ref() ) { Ok( value ) => value, Err( error ) => return Err( error ) }; text.push_str( &value ); },
			Ok( Event::GeneralRef( value ) ) => { let entity = format!( "&{};", value.as_ref() ); let value = match event_text( &entity ) { Ok( value ) => value, Err( error ) => return Err( error ) }; text.push_str( &value ); },
			Ok( Event::CData( value ) ) => text.push_str( value.as_ref() ),
			Ok( Event::End( value ) ) if matches!( value.local_name().as_ref(), "p" | "tr" | "h" | "table-row" ) => text.push( '\n' ),
			Ok( Event::Empty( value ) ) if matches!( value.local_name().as_ref(), "br" | "line-break" ) => text.push( '\n' ),
			Ok( Event::Empty( value ) ) if value.local_name().as_ref() == "tab" => text.push( '\t' ),
			Ok( Event::DocType( _ ) ) => return Err( AgentError::Tool( "不解析含DOCTYPE的XML文档".into() ) ),
			Ok( Event::Eof ) => break,
			Err( error ) => return Err( AgentError::Tool( format!( "文档XML无效：{error}" ) ) ),
			_ => {},
		}
		if text.len() > MAX_EXTRACTED { return Err( AgentError::LimitExceeded( "XML文字超过2 MiB".into() ) ); }
	}
	Ok( text )
}

fn shared_strings( source: &str ) -> Result< Vec< String >, AgentError > {
	let mut reader = Reader::from_str( source );
	let mut values = Vec::new();
	loop {
		match reader.read_event() {
			Ok( Event::Start( tag ) ) if tag.local_name().as_ref() == "si" => {
				let raw = match reader.read_text( tag.name() ) { Ok( raw ) => raw, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
				let text = match xml_text( &format!( "<root>{}</root>", raw.as_ref() ) ) { Ok( text ) => text, Err( error ) => return Err( error ) };
				values.push( text );
				if values.len() > 100_000 { return Err( AgentError::LimitExceeded( "XLSX共享字符串超过100000条".into() ) ); }
			},
			Ok( Event::DocType( _ ) ) => return Err( AgentError::Tool( "不解析XML外部定义".into() ) ),
			Ok( Event::Eof ) => break,
			Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
			_ => {},
		}
	}
	Ok( values )
}

fn worksheet( source: &str, shared: &[ String ] ) -> Result< String, AgentError > {
	let mut reader = Reader::from_str( source );
	let mut text = String::new();
	loop {
		match reader.read_event() {
			Ok( Event::Start( tag ) ) if tag.local_name().as_ref() == "c" => {
				let mut address = String::new();
				let mut kind = String::new();
				for attribute in tag.attributes() {
					let attribute = match attribute { Ok( attribute ) => attribute, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
					let value = match event_text( attribute.value.as_ref() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
					match attribute.key.as_ref() { "r" => address = value, "t" => kind = value, _ => {} }
				}
				let raw = match reader.read_text( tag.name() ) { Ok( raw ) => raw, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
				let mut cell_reader = Reader::from_str( &raw );
				let mut value = String::new();
				let mut formula = String::new();
				loop {
					match cell_reader.read_event() {
						Ok( Event::Start( part ) ) if matches!( part.local_name().as_ref(), "v" | "t" | "f" ) => {
							let raw = match cell_reader.read_text( part.name() ) { Ok( raw ) => raw, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
							let decoded = match event_text( &raw ) { Ok( value ) => value, Err( error ) => return Err( error ) };
							if part.local_name().as_ref() == "f" { formula = decoded; } else { value.push_str( &decoded ); }
						},
						Ok( Event::Eof ) => break,
						Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
						_ => {},
					}
				}
				if kind == "s" {
					let index = match value.parse::< usize >() { Ok( index ) => index, Err( _ ) => return Err( AgentError::Tool( "XLSX共享字符串索引无效".into() ) ) };
					value = match shared.get( index ) { Some( value ) => value.clone(), None => return Err( AgentError::Tool( "XLSX共享字符串索引越界".into() ) ) };
				}
				if formula.is_empty() { text.push_str( &format!( "{address}\t{value}\n" ) ); } else { text.push_str( &format!( "{address}\t{value}\t[formula: {formula}]\n" ) ); }
			},
			Ok( Event::DocType( _ ) ) => return Err( AgentError::Tool( "不解析XML外部定义".into() ) ),
			Ok( Event::Eof ) => break,
			Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
			_ => {},
		}
		if text.len() > MAX_EXTRACTED { return Err( AgentError::LimitExceeded( "XLSX文字超过2 MiB".into() ) ); }
	}
	Ok( text )
}

fn sqlite_text( path: &Path, cancel: &CancellationToken ) -> Result< String, AgentError > {
	let connection = match rusqlite::Connection::open_with_flags( path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY ) { Ok( connection ) => connection, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	if let Err( error ) = connection.execute_batch( "PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;" ) { return Err( AgentError::Tool( error.to_string() ) ); }
	if let Err( error ) = connection.busy_timeout( std::time::Duration::from_millis( 500 ) ) { return Err( AgentError::Tool( error.to_string() ) ); }
	let mut schema = match connection.prepare( "SELECT name, sql FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT IN (SELECT name FROM pragma_table_list WHERE type IN ('virtual', 'shadow')) ORDER BY name LIMIT 51" ) { Ok( schema ) => schema, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	let mut rows = match schema.query( [] ) { Ok( rows ) => rows, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
	let mut text = String::new();
	let mut tables = 0;
	loop {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		tables += 1;
		if tables > 50 { text.push_str( "\n[其余表已截断]\n" ); break; }
		let name: String = match row.get( 0 ) { Ok( name ) => name, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let sql: String = match row.get( 1 ) { Ok( sql ) => sql, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		if sql.to_ascii_uppercase().contains( "CREATE VIRTUAL TABLE" ) { text.push_str( &format!( "\n[{name}]\n[虚拟表未执行读取]\n" ) ); continue; }
		text.push_str( &format!( "\n[{name}]\n{sql}\n" ) );
		let escaped = name.replace( '"', "\"\"" );
		let mut sample = match connection.prepare( &format!( "SELECT * FROM \"{escaped}\" LIMIT 11" ) ) { Ok( sample ) => sample, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let columns = sample.column_count();
		if columns > 100 { text.push_str( "[列数超过100，未读取样本]\n" ); continue; }
		text.push_str( &sample.column_names().collect::< Vec< _ > >().join( "\t" ) ); text.push( '\n' );
		let mut sample_rows = match sample.query( [] ) { Ok( rows ) => rows, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let mut count = 0;
		loop {
			if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
			let row = match sample_rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
			count += 1;
			if count > 10 { text.push_str( "[仅展示前10行，未执行全表COUNT]\n" ); break; }
			for column in 0..columns {
				let value = match row.get_ref( column ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
				let value = match value { rusqlite::types::ValueRef::Null => "NULL".into(), rusqlite::types::ValueRef::Integer( value ) => value.to_string(), rusqlite::types::ValueRef::Real( value ) => value.to_string(), rusqlite::types::ValueRef::Text( value ) => String::from_utf8_lossy( value ).chars().take( 300 ).collect(), rusqlite::types::ValueRef::Blob( value ) => format!( "[BLOB {} bytes]", value.len() ) };
				text.push_str( &value.replace( [ '\n', '\r', '\t' ], " " ) ); text.push( '\t' );
			}
			text.push( '\n' );
		}
		if text.len() > MAX_EXTRACTED { return Err( AgentError::LimitExceeded( "SQLite预览超过2 MiB".into() ) ); }
	}
	Ok( text )
}
