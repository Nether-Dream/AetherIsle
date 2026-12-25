//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/extended/tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:23:30 Mon

use std::{ io::{ Cursor, Write }, path::PathBuf };
use super::*;

struct Fixture { root: PathBuf }

impl Fixture {
	fn new() -> Self {
		let root = std::env::temp_dir().join( format!( "hermes-extended-{}", uuid::Uuid::new_v4() ) );
		if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
		let root = match std::fs::canonicalize( root ) { Ok( root ) => root, Err( error ) => panic!( "{error}" ) };
		Self { root }
	}
	fn write( &self, path: &str, bytes: impl AsRef< [ u8 ] > ) { if let Err( error ) = std::fs::write( self.root.join( path ), bytes ) { panic!( "{error}" ); } }
	fn tools( &self ) -> ExtendedTools { match ExtendedTools::new( self.root.clone(), WebToolsConfig::default() ) { Ok( tools ) => tools, Err( error ) => panic!( "{error}" ) } }
}

impl Drop for Fixture {
	fn drop( &mut self ) { if let Err( error ) = std::fs::remove_dir_all( &self.root ) && !std::thread::panicking() { panic!( "{error}" ); } }
}

async fn execute( tools: &ExtendedTools, name: &str, args: serde_json::Value ) -> Result< serde_json::Value, AgentError > {
	let call = ToolCall { id: "test-call".into(), name: name.into(), arguments: args };
	let result = match tools.execute( &call, &CancellationToken::new() ).await { Ok( output ) => output, Err( error ) => return Err( error ) };
	match serde_json::from_str( &result.content ) { Ok( value ) => Ok( value ), Err( error ) => Err( AgentError::Tool( error.to_string() ) ) }
}

#[ tokio::test ]
async fn exact_edit_preserves_line_endings_checks_count_digest_and_cancellation() {
	let fixture = Fixture::new();
	fixture.write( "a.txt", "第一行\r\n重复\r\n重复\r\n" );
	let tools = fixture.tools();
	assert!( execute( &tools, "edit_file", json!( { "path": "a.txt", "old_text": "重复", "new_text": "修改" } ) ).await.is_err() );
	assert!( execute( &tools, "edit_file", json!( { "path": "a.txt", "old_text": "重复", "new_text": "修改", "expected_matches": 2, "expected_sha256": "0".repeat( 64 ) } ) ).await.is_err() );
	let output = match execute( &tools, "edit_file", json!( { "path": "a.txt", "old_text": "重复", "new_text": "修改", "expected_matches": 2 } ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( output[ "replacements" ], 2 );
	let text = match std::fs::read_to_string( fixture.root.join( "a.txt" ) ) { Ok( text ) => text, Err( error ) => panic!( "{error}" ) };
	assert_eq!( text, "第一行\r\n修改\r\n修改\r\n" );
	let cancel = CancellationToken::new(); cancel.cancel();
	let call = ToolCall { id: "cancel".into(), name: "edit_file".into(), arguments: json!( { "path": "a.txt", "old_text": "第一行", "new_text": "不应该出现" } ) };
	assert!( matches!( tools.execute( &call, &cancel ).await, Err( AgentError::Cancelled ) ) );
	assert!( execute( &tools, "edit_file", json!( { "path": "../outside.txt", "old_text": "a", "new_text": "b" } ) ).await.is_err() );
}

#[ tokio::test ]
async fn stale_edit_rejects_late_changes_and_cleans_staged_output() {
	let fixture = Fixture::new();
	fixture.write( "a.txt", "new content" );
	let result = files::write_if_unchanged( &fixture.root, "a.txt", "should not be written", "old content", &CancellationToken::new() ).await;
	assert!( result.is_err() );
	let result = match std::fs::read_to_string( fixture.root.join( "a.txt" ) ) { Ok( text ) => text, Err( error ) => panic!( "{error}" ) };
	assert_eq!( result, "new content" );
	let entries = match std::fs::read_dir( &fixture.root ) { Ok( entries ) => entries, Err( error ) => panic!( "{error}" ) };
	assert_eq!( entries.count(), 1 );
	let cancel = CancellationToken::new(); cancel.cancel();
	assert!( matches!( files::write( &fixture.root, "cancel.txt", "never", &cancel ).await, Err( AgentError::Cancelled ) ) );
	assert!( !fixture.root.join( "cancel.txt" ).exists() );
	fixture.write( "repeat.txt", "x".repeat( 1000 ) );
	let oversized = execute( &fixture.tools(), "edit_file", json!( { "path": "repeat.txt", "old_text": "x", "new_text": "a".repeat( 2000 ), "expected_matches": 1000 } ) ).await;
	assert!( matches!( oversized, Err( AgentError::LimitExceeded( _ ) ) ) );
	let original = match std::fs::read_to_string( fixture.root.join( "repeat.txt" ) ) { Ok( text ) => text, Err( error ) => panic!( "{error}" ) };
	assert_eq!( original, "x".repeat( 1000 ) );
}

#[ tokio::test ]
async fn native_search_handles_chinese_regex_glob_context_and_reports_skips() {
	let fixture = Fixture::new();
	fixture.write( "中文.rs", "before\nlet 测试 = 47;\nafter\nlet OTHER = 48;\n" );
	fixture.write( "binary.dat", [ 0u8, 1, 2 ] );
	fixture.write( "long.txt", vec![ b'x'; 2 * 1024 * 1024 + 1 ] );
	let tools = fixture.tools();
	let found = match execute( &tools, "search_files", json!( { "pattern": "测试\\s*=\\s*47", "regex": true, "glob": "*.rs", "context": 1 } ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( found[ "results" ][ 0 ][ "line" ], 2 );
	assert_eq!( found[ "results" ][ 0 ][ "context" ][ 0 ][ "text" ], "before" );
	let names = match execute( &tools, "search_files", json!( { "pattern": "*中文*", "target": "filename" } ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( names[ "results" ][ 0 ][ "path" ], "中文.rs" );
	let bounded = match execute( &tools, "search_files", json!( { "pattern": "missing" } ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( bounded[ "incomplete" ], true );
	assert_eq!( bounded[ "skipped_entries" ], 2 );
	assert!( execute( &tools, "search_files", json!( { "pattern": "[", "regex": true } ) ).await.is_err() );
	let limited = match execute( &tools, "search_files", json!( { "pattern": "let", "limit": 1 } ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( limited[ "limit_reason" ], "result_limit" );
}

fn archive( parts: &[ ( &str, &str ) ] ) -> Vec< u8 > {
	let mut writer = zip::ZipWriter::new( Cursor::new( Vec::new() ) );
	for ( name, text ) in parts {
		if let Err( error ) = writer.start_file( *name, zip::write::SimpleFileOptions::default() ) { panic!( "{error}" ); }
		if let Err( error ) = writer.write_all( text.as_bytes() ) { panic!( "{error}" ); }
	}
	match writer.finish() { Ok( cursor ) => cursor.into_inner(), Err( error ) => panic!( "{error}" ) }
}

#[ test ]
fn empty_document_parts_are_not_text() {
	for ( kind, name, body ) in [
		( "docx", "word/document.xml", r#"<w:document xmlns:w="x"><w:p><w:drawing/></w:p></w:document>"# ),
		( "xlsx", "xl/worksheets/sheet1.xml", "<worksheet><sheetData/></worksheet>" ),
		( "epub", "page.xhtml", "<html><body><img src='page.png'></body></html>" ),
	] {
		let result = documents::document_text( kind, archive( &[ ( name, body ) ] ), &CancellationToken::new() );
		assert!( matches!( result, Ok( text ) if text.trim().is_empty() ), "{kind}" );
	}
}

#[ tokio::test ]
async fn documents_extract_office_notebook_utf16_and_paginate_without_executing_content() {
	let fixture = Fixture::new();
	fixture.write( "test.docx", archive( &[ ( "word/document.xml", "<w:document xmlns:w=\"x\"><w:body><w:p><w:r><w:t>甲&amp;乙</w:t></w:r></w:p><w:p><w:r><w:t>第二段</w:t></w:r></w:p></w:body></w:document>" ) ] ) );
	fixture.write( "test.xlsx", archive( &[ ( "xl/sharedStrings.xml", "<sst><si><t>单元格中文</t></si></sst>" ), ( "xl/worksheets/sheet1.xml", "<worksheet><sheetData><row><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\"><f>1+1</f><v>2</v></c></row></sheetData></worksheet>" ) ] ) );
	fixture.write( "test.ipynb", r#"{"cells":[{"cell_type":"code","source":["print('never execute')\n"],"outputs":[{"data":{"image/png":"secret-base64"}}]}]}"# );
	let mut utf16 = vec![ 0xff, 0xfe ]; for unit in "甲\n乙\n丙".encode_utf16() { utf16.extend_from_slice( &unit.to_le_bytes() ); }
	fixture.write( "utf16.txt", utf16 );
	let tools = fixture.tools();
	let docx = match execute( &tools, "read_document", json!( { "path": "test.docx" } ) ).await { Ok( value ) => value.to_string(), Err( error ) => panic!( "{error}" ) };
	assert!( docx.contains( "甲&乙" ) && docx.contains( "第二段" ) );
	let xlsx = match execute( &tools, "read_document", json!( { "path": "test.xlsx" } ) ).await { Ok( value ) => value.to_string(), Err( error ) => panic!( "{error}" ) };
	assert!( xlsx.contains( "单元格中文" ) && xlsx.contains( "formula: 1+1" ) );
	let notebook = match execute( &tools, "read_document", json!( { "path": "test.ipynb" } ) ).await { Ok( value ) => value.to_string(), Err( error ) => panic!( "{error}" ) };
	assert!( notebook.contains( "never execute" ) && !notebook.contains( "secret-base64" ) );
	let page = match execute( &tools, "read_document", json!( { "path": "utf16.txt", "offset": 2, "limit": 1 } ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( page[ "lines" ][ 0 ][ "text" ], "乙" );
	assert_eq!( page[ "next_offset" ], 3 );
	fixture.write( "bad.docx", archive( &[ ( "word/document.xml", "<!DOCTYPE x [<!ENTITY x SYSTEM 'file:///secret'>]><x>&x;</x>" ) ] ) );
	assert!( execute( &tools, "read_document", json!( { "path": "bad.docx" } ) ).await.is_err() );
}

#[ tokio::test ]
async fn sqlite_preview_is_read_only_and_pdf_text_layer_is_real() {
	let fixture = Fixture::new();
	let database = fixture.root.join( "sample.sqlite" );
	let connection = match rusqlite::Connection::open( &database ) { Ok( connection ) => connection, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = connection.execute_batch( "CREATE TABLE sample (name TEXT); INSERT INTO sample VALUES ('资料只读');" ) { panic!( "{error}" ); }
	drop( connection );
	let before = match std::fs::read( &database ) { Ok( bytes ) => bytes, Err( error ) => panic!( "{error}" ) };
	let tools = fixture.tools();
	let preview = match execute( &tools, "read_document", json!( { "path": "sample.sqlite" } ) ).await { Ok( value ) => value.to_string(), Err( error ) => panic!( "{error}" ) };
	assert!( preview.contains( "资料只读" ) );
	assert_eq!( before, match std::fs::read( &database ) { Ok( bytes ) => bytes, Err( error ) => panic!( "{error}" ) } );
	let stream = "BT /F1 14 Tf 72 720 Td (Rust PDF extraction) Tj ET";
	let objects = [ "<< /Type /Catalog /Pages 2 0 R >>".to_owned(), "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(), "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".into(), format!( "<< /Length {} >>\nstream\n{stream}\nendstream", stream.len() ), "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into() ];
	let mut pdf = "%PDF-1.4\n".to_owned();
	let mut offsets = Vec::new();
	for ( index, object ) in objects.iter().enumerate() { offsets.push( pdf.len() ); pdf.push_str( &format!( "{} 0 obj\n{object}\nendobj\n", index + 1 ) ); }
	let xref = pdf.len();
	pdf.push_str( "xref\n0 6\n0000000000 65535 f \n" );
	for offset in offsets { pdf.push_str( &format!( "{offset:010} 00000 n \n" ) ); }
	pdf.push_str( &format!( "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n" ) );
	fixture.write( "sample.pdf", pdf );
	let result = match execute( &tools, "read_document", json!( { "path": "sample.pdf" } ) ).await { Ok( value ) => value.to_string(), Err( error ) => panic!( "{error}" ) };
	assert!( result.contains( "Rust PDF extraction" ) && result.contains( "OCR" ) );
}

#[ tokio::test ]
async fn html_extraction_excludes_scripts_and_network_is_not_implicitly_authorized() {
	let fixture = Fixture::new();
	fixture.write( "test.html", "<title>标题</title><script>secret()</script><style>secret-css</style><h1>正文</h1><p hidden>秘密</p><a href='/reference'>来源</a>" );
	let tools = fixture.tools();
	let html = match execute( &tools, "read_document", json!( { "path": "test.html" } ) ).await { Ok( value ) => value.to_string(), Err( error ) => panic!( "{error}" ) };
	assert!( html.contains( "正文" ) && !html.contains( "secret" ) && !html.contains( "秘密" ) );
	assert!( !tools.specifications().iter().any( |tool| tool.name == "web_search" ) );
	assert!( execute( &tools, "web_fetch", json!( { "url": "http://127.0.0.1:1234/" } ) ).await.is_err() );
	assert!( execute( &tools, "web_fetch", json!( { "url": "file:///C:/secret" } ) ).await.is_err() );
	assert!( execute( &tools, "read_document", json!( { "path": "../outside.txt" } ) ).await.is_err() );
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn junction_file_paths_are_rejected_before_read_write_edit_and_search() {
	let fixture = Fixture::new();
	let other = Fixture::new();
	other.write( "secret.txt", "outside-original" );
	let link = fixture.root.join( "link" );
	let mut command = std::process::Command::new( "powershell.exe" );
	use std::os::windows::process::CommandExt;
	command.creation_flags( 0x08000000 );
	let link_escaped = link.to_string_lossy().replace( '\'', "''" );
	let target_escaped = other.root.to_string_lossy().replace( '\'', "''" );
	let script = format!( "New-Item -ItemType Junction -Path '{link_escaped}' -Target '{target_escaped}' | Out-Null" );
	let status = match command.args( [ "-NoProfile", "-NonInteractive", "-Command", &script ] ).status() { Ok( status ) => status, Err( error ) => panic!( "{error}" ) };
	assert!( status.success() );
	let tools = fixture.tools();
	assert!( execute( &tools, "read_document", json!( { "path": "link/secret.txt" } ) ).await.is_err() );
	assert!( files::write( &fixture.root, "link/new.txt", "no", &CancellationToken::new() ).await.is_err() );
	assert!( execute( &tools, "edit_file", json!( { "path": "link/secret.txt", "old_text": "original", "new_text": "bad" } ) ).await.is_err() );
	let found = match execute( &tools, "search_files", json!( { "pattern": "outside-original" } ) ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert_eq!( found[ "results" ], json!( [] ) );
	assert_eq!( found[ "skipped_entries" ], 1 );
	if let Err( error ) = std::fs::remove_dir( link ) { panic!( "{error}" ); }
}
