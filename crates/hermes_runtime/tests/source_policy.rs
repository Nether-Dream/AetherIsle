//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/tests/source_policy.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:20:00 Sun

use std::path::{ Path, PathBuf };
use syn::visit::Visit;

#[ derive( Default ) ]
struct Policy {
	violations: Vec< String >,
}

fn prohibited_name( name: &str ) -> bool { name.starts_with( "unwrap" ) || name.starts_with( "expect" ) }

impl< 'ast > Visit< 'ast > for Policy {
	fn visit_expr_try( &mut self, expression: &'ast syn::ExprTry ) {
		self.violations.push( "禁止使用 ? 传播运算符".into() );
		syn::visit::visit_expr_try( self, expression );
	}

	fn visit_expr_unsafe( &mut self, expression: &'ast syn::ExprUnsafe ) {
		self.violations.push( "禁止自有 unsafe 块".into() );
		syn::visit::visit_expr_unsafe( self, expression );
	}

	fn visit_expr_method_call( &mut self, expression: &'ast syn::ExprMethodCall ) {
		let name = expression.method.to_string();
		if prohibited_name( &name ) { self.violations.push( format!( "禁止方法调用 {name}" ) ); }
		syn::visit::visit_expr_method_call( self, expression );
	}

	fn visit_expr_call( &mut self, expression: &'ast syn::ExprCall ) {
		if let syn::Expr::Path( path ) = expression.func.as_ref() && let Some( segment ) = path.path.segments.last() {
			let name = segment.ident.to_string();
			if prohibited_name( &name ) { self.violations.push( format!( "禁止函数/关联调用 {name}" ) ); }
		}
		syn::visit::visit_expr_call( self, expression );
	}

	fn visit_macro( &mut self, expression: &'ast syn::Macro ) {
		let buffer = syn::buffer::TokenBuffer::new2( expression.tokens.clone() );
		scan_macro( buffer.begin(), &mut self.violations );
		syn::visit::visit_macro( self, expression );
	}
}

fn scan_macro( mut cursor: syn::buffer::Cursor< '_ >, violations: &mut Vec< String > ) {
	let mut previous_dollar = false;
	let mut repetition_group = false;
	while !cursor.eof() {
		if let Some( ( group, _delimiter, _span, next ) ) = cursor.any_group() {
			scan_macro( group, violations );
			repetition_group = previous_dollar;
			previous_dollar = false;
			cursor = next;
			continue;
		}
		if let Some( ( identifier, next ) ) = cursor.ident() {
			let name = identifier.to_string();
			if prohibited_name( &name ) && call_follows( next ) { violations.push( format!( "宏中禁止调用 {name}" ) ); }
			if name == "unsafe" && next.any_group().is_some() { violations.push( "宏中禁止 unsafe 块".into() ); }
			previous_dollar = false;
			repetition_group = false;
			cursor = next;
			continue;
		}
		if let Some( ( punctuation, next ) ) = cursor.punct() {
			let character = punctuation.as_char();
			if character == '?' && !repetition_group { violations.push( "宏中禁止 ? 传播运算符".into() ); }
			previous_dollar = character == '$';
			repetition_group = false;
			cursor = next;
			continue;
		}
		if let Some( ( _literal, next ) ) = cursor.literal() {
			previous_dollar = false;
			repetition_group = false;
			cursor = next;
			continue;
		}
		violations.push( "宏 token 无法检查".into() );
		break;
	}
}

fn call_follows( mut cursor: syn::buffer::Cursor< '_ > ) -> bool {
	if cursor.any_group().is_some() { return true; }
	for required in [ ':', ':', '<' ] {
		match cursor.punct() {
			Some( ( punctuation, next ) ) if punctuation.as_char() == required => { cursor = next; }
			_ => return false,
		}
	}
	let mut depth = 1;
	while !cursor.eof() {
		if let Some( ( _group, _delimiter, _span, next ) ) = cursor.any_group() { cursor = next; continue; }
		if let Some( ( punctuation, next ) ) = cursor.punct() {
			match punctuation.as_char() {
				'<' => { depth += 1; }
				'>' => { depth -= 1; }
				_ => {}
			}
			if depth == 0 { return next.any_group().is_some(); }
			cursor = next;
			continue;
		}
		if let Some( ( _identifier, next ) ) = cursor.ident() { cursor = next; continue; }
		if let Some( ( _literal, next ) ) = cursor.literal() { cursor = next; continue; }
		break;
	}
	false
}

#[ derive( Clone, Copy ) ]
enum LexicalState { Code, String, Raw( usize ), BlockComment( usize ) }

fn character_end( line: &str, start: usize ) -> Option< usize > {
	let remaining = &line[ start + 1.. ];
	for ( offset, character ) in remaining.char_indices() {
		if character == '\'' {
			let end = start + offset + 2;
			if syn::parse_str::< syn::LitChar >( &line[ start..end ] ).is_ok() { return Some( end ); }
		}
		if offset > 16 { break; }
	}
	None
}

fn indentation_violations( source: &str ) -> Vec< usize > {
	let mut state = LexicalState::Code;
	let mut violations = Vec::new();
	for ( line_number, line ) in source.lines().enumerate() {
		if matches!( state, LexicalState::Code ) && line.starts_with( ' ' ) && !line.trim().is_empty() { violations.push( line_number + 1 ); }
		let bytes = line.as_bytes();
		let mut index = 0;
		while index < bytes.len() {
			match state {
				LexicalState::Code => {
					if bytes[ index.. ].starts_with( b"//" ) { break; }
					if bytes[ index.. ].starts_with( b"/*" ) { state = LexicalState::BlockComment( 1 ); index += 2; continue; }
					if bytes[ index ] == b'\'' && let Some( end ) = character_end( line, index ) { index = end; continue; }
					if bytes[ index ] == b'r' {
						let mut end = index + 1;
						while end < bytes.len() && bytes[ end ] == b'#' { end += 1; }
						if end < bytes.len() && bytes[ end ] == b'"' { state = LexicalState::Raw( end - index - 1 ); index = end + 1; continue; }
					}
					if bytes[ index ] == b'"' { state = LexicalState::String; }
					index += 1;
				}
				LexicalState::String => {
					if bytes[ index ] == b'\\' { index = ( index + 2 ).min( bytes.len() ); continue; }
					if bytes[ index ] == b'"' { state = LexicalState::Code; }
					index += 1;
				}
				LexicalState::Raw( hashes ) => {
					if bytes[ index ] == b'"' && index + hashes < bytes.len() && bytes[ index + 1..index + hashes + 1 ].iter().all( |byte| *byte == b'#' ) {
						index += hashes + 1;
						state = LexicalState::Code;
					} else { index += 1; }
				}
				LexicalState::BlockComment( depth ) => {
					if bytes[ index.. ].starts_with( b"/*" ) { state = LexicalState::BlockComment( depth + 1 ); index += 2; }
					else if bytes[ index.. ].starts_with( b"*/" ) { state = if depth == 1 { LexicalState::Code } else { LexicalState::BlockComment( depth - 1 ) }; index += 2; }
					else { index += 1; }
				}
			}
		}
	}
	violations
}

fn inspect( source: &str, require_header: bool ) -> Vec< String > {
	let mut policy = Policy::default();
	match syn::parse_file( source ) {
		Ok( parsed ) => policy.visit_file( &parsed ),
		Err( error ) => policy.violations.push( format!( "Rust 语法无法解析：{error}" ) ),
	}
	if require_header {
		let lines: Vec< &str > = source.lines().take( 3 ).collect();
		// 新文件采用 ND-Astralan 署名，保留迁移源码原有的项目名与署名。
		let prefixes = if matches!( lines.first(), Some( line ) if line.starts_with( "//! ::  Project Path  ->  AetherIsle :: " ) ) {
			[ "//! ::  Project Path  ->  AetherIsle :: crates/", "//! ::  Created User  ->  ND-Astralan", "//! ::  Created Time  ->  " ]
		} else {
			[ "//! ::  Project Path  ->  HermesAgent :: ", "//! ::  Created User  ->  Studio :: ", "//! ::  Created Time  ->  " ]
		};
		for ( index, prefix ) in prefixes.into_iter().enumerate() {
			match lines.get( index ) {
				Some( line ) if line.starts_with( prefix ) => {}
				_ => policy.violations.push( format!( "缺少第 {} 行文件头", index + 1 ) ),
			}
		}
	}
	for line in indentation_violations( source ) { policy.violations.push( format!( "第 {line} 行使用空格缩进" ) ); }
	policy.violations
}

fn rust_files( directory: &Path, output: &mut Vec< PathBuf > ) {
	let entries = match std::fs::read_dir( directory ) { Ok( entries ) => entries, Err( error ) => panic!( "{}：{error}", directory.display() ) };
	for entry in entries {
		let entry = match entry { Ok( entry ) => entry, Err( error ) => panic!( "{error}" ) };
		let kind = match entry.file_type() { Ok( kind ) => kind, Err( error ) => panic!( "{error}" ) };
		let path = entry.path();
		if kind.is_symlink() { continue; }
		if kind.is_dir() { rust_files( &path, output ); }
		else if kind.is_file() && path.extension().is_some_and( |extension| extension == "rs" ) { output.push( path ); }
	}
}

#[ test ]
fn all_workspace_rust_sources_follow_explicit_matching_policy() {
	let manifest = Path::new( env!( "CARGO_MANIFEST_DIR" ) );
	let crates = match manifest.parent() { Some( crates ) => crates, None => panic!( "crate 目录无效" ) };
	let mut files = Vec::new();
	rust_files( crates, &mut files );
	files.sort();
	assert!( files.len() >= 10, "扫描范围异常" );
	let mut violations = Vec::new();
	for file in &files {
		let source = match std::fs::read_to_string( file ) { Ok( source ) => source, Err( error ) => panic!( "{}：{error}", file.display() ) };
		for violation in inspect( &source, true ) { violations.push( format!( "{}：{violation}", file.display() ) ); }
	}
	assert!( violations.is_empty(), "源码规则违规：\n{}", violations.join( "\n" ) );
	println!( "已检查 {} 个 Rust 源文件，包含测试与 build.rs。", files.len() );
}

#[ test ]
fn checker_rejects_forbidden_expressions_in_normal_code_and_macro_tokens() {
	for source in [
		"fn main() { let _ = value.unwrap_or_default(); }",
		"fn main() { let _ = Option::expect(value, \"message\"); }",
		"fn main() -> Result<(), ()> { action()?; Ok(()) }",
		"fn main() { unsafe { action(); } }",
		"fn main() { assert!(value.expect(\"text\")); }",
		"fn main() { assert!(value.unwrap_or_else::<_>(fallback)); }",
		"fn main() { tokio::select! { value = action() => { value?; } } }",
		"fn main() { example!(unsafe { action(); }); }",
	] {
		assert!( !inspect( source, false ).is_empty(), "未检出违规：{source}" );
	}
}

#[ test ]
fn checker_ignores_strings_sql_parameters_and_macro_optional_repetition() {
	let source = r####"fn main() {
	let value = "question? unwrap() expect() unsafe {}";
	let sql = r#"SELECT * FROM messages WHERE id = ?1
    AND body = 'unwrap()'
"#;
	assert!(value.contains("?"));
	println!("{}", sql);
}
macro_rules! optional { ($($value:expr)?) => {}; }
"####;
	assert!( inspect( source, false ).is_empty(), "{:?}", inspect( source, false ) );
}

#[ test ]
fn indentation_checker_distinguishes_code_from_multiline_literals() {
	let source = "fn main() {\n  let wrong = 1;\n\tlet text = \"first\n    literal body\n\";\n}\n";
	assert_eq!( indentation_violations( source ), vec![ 2 ] );
}
