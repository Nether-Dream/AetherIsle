//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/extended/search.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:23:30 Mon

use std::{ collections::VecDeque, io::Read, path::{ Path, PathBuf } };
use globset::GlobBuilder;
use hermes_core::{ AgentError, ToolOutput };
use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;
use super::super::{ files, output };

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(super) struct SearchArgs { path: Option< String >, pattern: String, target: Option< String >, regex: Option< bool >, case_sensitive: Option< bool >, #[ serde( alias = "file_glob" ) ] glob: Option< String >, limit: Option< usize >, context: Option< usize >, include_hidden: Option< bool >, offset: Option< usize >, output_mode: Option< String >, order: Option< String > }

pub(super) async fn run( workspace: &Path, args: SearchArgs, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	let path = match &args.path { Some( path ) if !path.trim().is_empty() => path.as_str(), _ => "." };
	let root = match files::existing( workspace, path ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
	let workspace = workspace.to_path_buf();
	let cancel = cancel.clone();
	match tokio::task::spawn_blocking( move || search( workspace, root, args, cancel ) ).await {
		Ok( result ) => result,
		Err( error ) => Err( AgentError::Tool( format!( "文件搜索任务失败：{error}" ) ) ),
	}
}

fn search( workspace: PathBuf, root: PathBuf, args: SearchArgs, cancel: CancellationToken ) -> Result< ToolOutput, AgentError > {
	let limit = match args.limit { Some( limit ) => limit, None => 50 };
	let context = match args.context { Some( context ) => context, None => 0 };
	if args.pattern.is_empty() || args.pattern.len() > 4096 || !( 1..=200 ).contains( &limit ) || context > 5 { return Err( AgentError::Tool( "搜索模式须为1..4096字节，limit为1..200，context为0..5".into() ) ); }
	let filename = match args.target.as_deref() { None | Some( "content" | "grep" ) => false, Some( "filename" | "files" | "find" ) => true, _ => return Err( AgentError::Tool( "target 只支持 content/files/filename及grep/find别名".into() ) ) };
	let offset = match args.offset { Some( offset ) if offset <= 20_000 => offset, None => 0, _ => return Err( AgentError::Tool( "offset最多20000".into() ) ) };
	let mode = match args.output_mode.as_deref() { Some( "files_with_matches" | "files_only" ) => "files_only", Some( "count" ) => "count", Some( "content" ) | None => "content", _ => return Err( AgentError::Tool( "output_mode必须为content/files_only/files_with_matches/count".into() ) ) };
	let modified = match args.order.as_deref() { Some( "modified" ) => true, Some( "discovery" | "path" ) | None => false, _ => return Err( AgentError::Tool( "order必须为discovery/path/modified".into() ) ) };
	if filename && args.regex == Some( true ) { return Err( AgentError::Tool( "filename 搜索使用 glob，不接受 regex".into() ) ); }
	let case_sensitive = args.case_sensitive != Some( false );
	let pattern = if !filename && args.regex != Some( false ) { args.pattern.clone() } else { regex::escape( &args.pattern ) };
	let matcher = match RegexBuilder::new( &pattern ).case_insensitive( !case_sensitive ).size_limit( 1024 * 1024 ).build() { Ok( matcher ) => matcher, Err( error ) => return Err( AgentError::Tool( format!( "搜索表达式无效：{error}" ) ) ) };
	let filter_pattern = if filename { args.pattern.as_str() } else { match args.glob.as_deref() { Some( glob ) => glob, None => "**" } };
	let filter = match GlobBuilder::new( filter_pattern ).case_insensitive( !case_sensitive ).literal_separator( false ).build() { Ok( filter ) => filter.compile_matcher(), Err( error ) => return Err( AgentError::Tool( format!( "glob 无效：{error}" ) ) ) };
	let mut queue = VecDeque::from( [ root ] );
	let mut results: Vec< Value > = Vec::new();
	let mut files_scanned = 0usize;
	let mut entries_seen = 0usize;
	let mut bytes_scanned = 0usize;
	let mut skipped = 0usize;
	let mut skipped_directories = 0usize;
	let mut diagnostics = Vec::new();
	let mut limit_reason: Option< &str > = None;
	while let Some( path ) = queue.pop_front() {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		entries_seen += 1;
		if entries_seen > 20_000 { limit_reason = Some( "entries_limit" ); break; }
		let relative = match path.strip_prefix( &workspace ) { Ok( relative ) => relative.to_string_lossy().replace( '\\', "/" ), Err( _ ) => return Err( AgentError::Tool( "搜索路径超出工作区".into() ) ) };
		let metadata = match std::fs::symlink_metadata( &path ) { Ok( metadata ) => metadata, Err( error ) => { skipped += 1; if diagnostics.len() < 16 { diagnostics.push( format!( "{relative}：{error}" ) ); } continue; } };
		if !files::plain_metadata( &metadata ) { skipped += 1; continue; }
		if let Err( error ) = files::check_plain_components( &path ) { skipped += 1; if diagnostics.len() < 16 { diagnostics.push( format!( "{relative}：{error}" ) ); } continue; }
		if metadata.is_dir() {
			let entries = match std::fs::read_dir( &path ) { Ok( entries ) => entries, Err( error ) => { skipped_directories += 1; if diagnostics.len() < 16 { diagnostics.push( format!( "{relative}：{error}" ) ); } continue; } };
			let mut children = Vec::new();
			for entry in entries {
				if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
				let entry = match entry { Ok( entry ) => entry, Err( error ) => { skipped += 1; if diagnostics.len() < 16 { diagnostics.push( error.to_string() ); } continue; } };
				let name = entry.file_name().to_string_lossy().into_owned();
				if args.include_hidden != Some( true ) && ( name.starts_with( '.' ) || matches!( name.as_str(), "node_modules" | "target" ) ) { skipped += 1; continue; }
				if queue.len() + children.len() >= 20_000 { limit_reason = Some( "entries_limit" ); break; }
				children.push( entry.path() );
			}
			children.sort();
			queue.extend( children );
			if limit_reason.is_some() { break; }
			continue;
		}
		if !metadata.is_file() || !filter.is_match( &relative ) { continue; }
		files_scanned += 1;
		if files_scanned > 2000 { limit_reason = Some( "file_limit" ); break; }
		if filename { let changed = match metadata.modified() { Ok( time ) => match time.duration_since( std::time::UNIX_EPOCH ) { Ok( duration ) => duration.as_millis(), Err( _ ) => 0 }, Err( _ ) => 0 }; results.push( json!( { "path": relative, "modified_ms": changed } ) ); } else {
			if metadata.len() > 2 * 1024 * 1024 { skipped += 1; continue; }
			let file = match std::fs::File::open( &path ) { Ok( file ) => file, Err( error ) => { skipped += 1; if diagnostics.len() < 16 { diagnostics.push( format!( "{relative}：{error}" ) ); } continue; } };
			let mut bytes = Vec::new();
			if let Err( error ) = file.take( 2 * 1024 * 1024 + 1 ).read_to_end( &mut bytes ) { skipped += 1; if diagnostics.len() < 16 { diagnostics.push( format!( "{relative}：{error}" ) ); } continue; }
			bytes_scanned = bytes_scanned.saturating_add( bytes.len() );
			if bytes_scanned > 32 * 1024 * 1024 { limit_reason = Some( "scan_bytes_limit" ); break; }
			if bytes.len() > 2 * 1024 * 1024 || bytes.contains( &0 ) { skipped += 1; continue; }
			let text = match std::str::from_utf8( &bytes ) { Ok( text ) => text, Err( _ ) => { skipped += 1; continue; } };
			let lines: Vec< &str > = text.lines().collect();
			let mut matches = 0usize;
			for ( index, line ) in lines.iter().enumerate() {
				if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
				if !matcher.is_match( line ) { continue; }
				matches += 1;
				if mode == "count" { continue; }
				if mode == "files_only" { results.push( json!( { "path": relative } ) ); break; }
				let before = index.saturating_sub( context );
				let after = ( index + context + 1 ).min( lines.len() );
				let surrounding: Vec< Value > = ( before..after ).filter( |value| *value != index ).map( |value| json!( { "line": value + 1, "text": lines[ value ].chars().take( 1000 ).collect::< String >(), "truncated": lines[ value ].chars().count() > 1000 } ) ).collect();
				results.push( json!( { "path": relative, "line": index + 1, "text": line.chars().take( 2000 ).collect::< String >(), "truncated": line.chars().count() > 2000, "context": surrounding } ) );
				if results.len() >= offset + limit { limit_reason = Some( "result_limit" ); break; }
			}
			if mode == "count" && matches > 0 { results.push( json!( { "path": relative, "count": matches } ) ); }
		}
		if !( filename && modified ) && results.len() >= offset + limit { limit_reason = Some( "result_limit" ); break; }
	}
	if filename && modified { results.sort_by( |left, right| right[ "modified_ms" ].as_u64().cmp( &left[ "modified_ms" ].as_u64() ).then_with( || left[ "path" ].as_str().cmp( &right[ "path" ].as_str() ) ) ); }
	let more = results.len() > offset + limit;
	let results: Vec< Value > = results.into_iter().skip( offset ).take( limit ).collect();
	if more && limit_reason.is_none() { limit_reason = Some( "result_limit" ); }
	output( &json!( { "results": results, "files_scanned": files_scanned, "bytes_scanned": bytes_scanned, "skipped_entries": skipped, "skipped_directories": skipped_directories, "diagnostics": diagnostics, "incomplete": limit_reason.is_some() || skipped > 0 || skipped_directories > 0, "limit_reason": limit_reason, "line_oriented": !filename, "note": "截断或跳过时，零结果不代表整个工作区不存在匹配；默认跳过隐藏项、node_modules和target" } ) )
}
