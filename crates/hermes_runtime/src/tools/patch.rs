//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/patch.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:41:17 Mon

use std::path::Path;
use hermes_core::{ AgentError, ToolOutput, ToolSpec };
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;
use super::{ arguments, files, output, spec };

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct PatchArgs { mode: Option< String >, path: Option< String >, old_string: Option< String >, new_string: Option< String >, #[ serde( default ) ] replace_all: bool, patch: Option< String > }
struct Change { path: String, before: Option< String >, after: Option< String > }

pub fn specification() -> ToolSpec { spec( "patch", "兼容旧replace参数与V4A多文件patch。依次尝试精确、逐行空白、规范化、缩进、转义、边界、Unicode、块锚点及上下文匹配；相似候选必须唯一。先验证全部文件再提交，每文件原子替换，失败尽力回滚并报告。", json!( { "mode": { "type": "string", "enum": [ "replace", "patch" ] }, "path": { "type": "string" }, "old_string": { "type": "string" }, "new_string": { "type": "string" }, "replace_all": { "type": "boolean" }, "patch": { "type": "string" } } ), &[] ) }

pub async fn execute( workspace: &Path, value: &Value, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
	let args = match arguments::< PatchArgs >( value ) { Ok( args ) => args, Err( error ) => return Err( error ) };
	let changes = match args.mode.as_deref() {
		None | Some( "replace" ) => {
			let ( path, old, new ) = match ( args.path, args.old_string, args.new_string ) { ( Some( path ), Some( old ), Some( new ) ) if !old.is_empty() && old != new => ( path, old, new ), _ => return Err( AgentError::Tool( "replace需要path、非空old_string、与旧内容不同的new_string".into() ) ) };
			let before = match files::read( workspace, &path, cancel ).await { Ok( result ) => result.content, Err( error ) => return Err( error ) };
			let after = match replace_async( before.clone(), old, new, args.replace_all, cancel ).await { Ok( after ) => after, Err( error ) => return Err( error ) };
			vec![ Change { path, before: Some( before ), after: Some( after ) } ]
		},
		Some( "patch" ) => {
			let patch = match args.patch { Some( patch ) if patch.len() <= 2 * 1024 * 1024 => patch, _ => return Err( AgentError::Tool( "patch必填且不超过2 MiB".into() ) ) };
			match parse_patch( workspace, &patch, cancel ).await { Ok( changes ) => changes, Err( error ) => return Err( error ) }
		},
		_ => return Err( AgentError::Tool( "mode必须为replace或patch".into() ) ),
	};
	let mut paths = std::collections::HashSet::new();
	for change in &changes {
		if let Some( after ) = &change.after && after.len() as u64 > files::MAX_FILE { return Err( AgentError::LimitExceeded( "patch结果文件超过1 MiB".into() ) ); }
		let path = match files::joined( workspace, &change.path ) { Ok( path ) => path, Err( error ) => return Err( error ) };
		let key = path.to_string_lossy().replace( '/', "\\" ).to_lowercase();
		if !paths.insert( key ) { return Err( AgentError::Tool( "同一patch多次修改同一路径，未提交".into() ) ); }
		if let Some( after ) = &change.after && let Err( error ) = files::validate_change( &change.path, change.before.as_deref(), after ) { return Err( error ); }
	}
	let mut committed = Vec::new();
	for ( index, change ) in changes.iter().enumerate() {
		if let Err( error ) = apply( workspace, change, false, cancel ).await {
			let mut rollback_errors = Vec::new();
			for index in committed.iter().rev() { if let Err( error ) = apply( workspace, &changes[ *index ], true, &CancellationToken::new() ).await { rollback_errors.push( error.to_string() ); } }
			return Err( AgentError::Tool( format!( "patch提交失败：{error}；已提交{}项，回滚错误：{}", committed.len(), rollback_errors.join( "; " ) ) ) );
		}
		committed.push( index );
	}
	let results: Vec< Value > = changes.into_iter().map( |change| json!( { "path": change.path, "before_lines": change.before.as_ref().map( |value| value.lines().count() ), "after_lines": change.after.as_ref().map( |value| value.lines().count() ), "diff": diff( &change.path, &change.before, &change.after ) } ) ).collect();
	output( &json!( { "verified": true, "files": results, "atomicity": "per_file_with_conflict_checked_rollback" } ) )
}

fn replace( text: &str, old: &str, new: &str, all: bool ) -> Result< String, AgentError > { super::fuzzy::replace( text, old, new, all ) }

async fn replace_async( text: String, old: String, new: String, all: bool, cancel: &CancellationToken ) -> Result< String, AgentError > {
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	let result = tokio::task::spawn_blocking( move || replace( &text, &old, &new, all ) ).await;
	if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
	match result { Ok( result ) => result, Err( error ) => Err( AgentError::Tool( format!( "补丁匹配任务失败：{error}" ) ) ) }
}

async fn parse_patch( workspace: &Path, patch: &str, cancel: &CancellationToken ) -> Result< Vec< Change >, AgentError > {
	let lines: Vec< &str > = patch.lines().collect();
	if lines.first() != Some( &"*** Begin Patch" ) || lines.last() != Some( &"*** End Patch" ) { return Err( AgentError::Tool( "缺少Begin/End Patch边界".into() ) ); }
	let mut index = 1usize;
	let mut changes: Vec< Change > = Vec::new();
	while index + 1 < lines.len() {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		let header = lines[ index ];
		index += 1;
		let ( action, path ) = if let Some( path ) = header.strip_prefix( "*** Add File: " ) { ( "add", path ) } else if let Some( path ) = header.strip_prefix( "*** Delete File: " ) { ( "delete", path ) } else if let Some( path ) = header.strip_prefix( "*** Update File: " ) { ( "update", path ) } else { return Err( AgentError::Tool( format!( "不认识的patch文件头：{header}" ) ) ); };
		if path.trim().is_empty() || changes.iter().any( |change| change.path == path ) || changes.len() >= 32 { return Err( AgentError::Tool( "patch路径为空、重复或超过32项".into() ) ); }
		let target = match files::joined( workspace, path ) { Ok( path ) => path, Err( error ) => return Err( error ) };
		let before = if action == "add" { match tokio::fs::try_exists( &target ).await { Ok( false ) => None, Ok( true ) => return Err( AgentError::Tool( format!( "新增文件已存在：{path}" ) ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) } } else { match files::read( workspace, path, cancel ).await { Ok( result ) => Some( result.content ), Err( error ) => return Err( error ) } };
		if action == "delete" { changes.push( Change { path: path.into(), before, after: None } ); continue; }
		let mut destination = None;
		if let Some( line ) = lines.get( index ) && let Some( path ) = line.strip_prefix( "*** Move to: " ) { destination = Some( path.to_string() ); index += 1; }
		let mut after = match &before { Some( value ) => value.clone(), None => String::new() };
		if action == "add" {
			while index + 1 < lines.len() && !lines[ index ].starts_with( "*** " ) { let line = match lines[ index ].strip_prefix( '+' ) { Some( line ) => line, None => return Err( AgentError::Tool( "新增文件的每行必须以+开头".into() ) ) }; after.push_str( line ); after.push( '\n' ); index += 1; }
		} else {
			let mut hunks = 0;
			while index + 1 < lines.len() && ( lines[ index ].starts_with( "@@" ) || lines[ index ].starts_with( [ ' ', '+', '-' ] ) ) {
				let anchor = if let Some( anchor ) = lines[ index ].strip_prefix( "@@" ) { index += 1; anchor.trim() } else { "" };
				let mut old = String::new();
				let mut new = String::new();
				while index + 1 < lines.len() && !lines[ index ].starts_with( "@@" ) && !lines[ index ].starts_with( "*** " ) {
					let line = lines[ index ];
					if let Some( value ) = line.strip_prefix( ' ' ) { old.push_str( value ); old.push( '\n' ); new.push_str( value ); new.push( '\n' ); } else if let Some( value ) = line.strip_prefix( '-' ) { old.push_str( value ); old.push( '\n' ); } else if let Some( value ) = line.strip_prefix( '+' ) { new.push_str( value ); new.push( '\n' ); } else { return Err( AgentError::Tool( "patch块行必须以空格、+或-开头".into() ) ); }
					index += 1;
				}
				if old.is_empty() { return Err( AgentError::Tool( "Update块必须带旧内容上下文，空文件请用write_file".into() ) ); }
				let eof = lines.get( index ) == Some( &"*** End of File" );
				if eof { index += 1; }
				if eof || !after.ends_with( '\n' ) && after.ends_with( old.trim_end_matches( '\n' ) ) { old.pop(); new.pop(); }
				let offset = if anchor.is_empty() { 0 } else { match after.match_indices( anchor ).collect::< Vec< _ > >().as_slice() { [ ( start, _ ) ] => *start, _ => return Err( AgentError::Tool( "@@定位上下文缺失或不唯一，未提交".into() ) ) } };
				let prefix = after[ ..offset ].to_string();
				let suffix = after[ offset.. ].to_string();
				if eof && !suffix.ends_with( &old ) { return Err( AgentError::Tool( "End of File块没有匹配文件结尾，未提交".into() ) ); }
				let changed = match replace_async( suffix, old, new, false, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
				after = prefix + &changed;
				hunks += 1;
			}
			if hunks == 0 { return Err( AgentError::Tool( "Update缺少修改块".into() ) ); }
		}
		if let Some( destination ) = destination {
			let target = match files::joined( workspace, &destination ) { Ok( target ) => target, Err( error ) => return Err( error ) };
			match tokio::fs::try_exists( target ).await { Ok( false ) => {}, Ok( true ) => return Err( AgentError::Tool( "Move目标已存在".into() ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }
			changes.push( Change { path: destination, before: None, after: Some( after ) } );
			changes.push( Change { path: path.into(), before, after: None } );
		} else { changes.push( Change { path: path.into(), before, after: Some( after ) } ); }
	}
	if changes.is_empty() { return Err( AgentError::Tool( "patch没有修改".into() ) ); }
	Ok( changes )
}

async fn apply( workspace: &Path, change: &Change, reverse: bool, cancel: &CancellationToken ) -> Result< (), AgentError > {
	let ( before, after ) = if reverse { ( &change.after, &change.before ) } else { ( &change.before, &change.after ) };
	if before == after { return Ok( () ); }
	let result = match ( before, after ) {
		( Some( before ), Some( after ) ) => match files::write_if_unchanged( workspace, &change.path, after, before, cancel ).await { Ok( _ ) => Ok( () ), Err( error ) => Err( error ) },
		( None, Some( after ) ) => files::create_file( workspace, &change.path, after, cancel ).await,
		( Some( before ), None ) => files::remove_if_unchanged( workspace, &change.path, before, cancel ).await,
		( None, None ) => Err( AgentError::Tool( "patch内容缺失".into() ) ),
	};
	if let Err( error ) = result { return Err( error ); }
	if let Some( expected ) = after { match files::read( workspace, &change.path, &CancellationToken::new() ).await { Ok( value ) if &value.content == expected => {}, _ => return Err( AgentError::Tool( "补丁写入后复读失败或内容已被其他进程修改".into() ) ) } }
	Ok( () )
}

fn diff( path: &str, before: &Option< String >, after: &Option< String > ) -> String {
	let mut result = format!( "--- {path}\n+++ {path}\n" );
	let before: Vec< &str > = match before { Some( text ) => text.lines().collect(), None => Vec::new() };
	let after: Vec< &str > = match after { Some( text ) => text.lines().collect(), None => Vec::new() };
	let prefix = before.iter().zip( &after ).take_while( |( left, right )| left == right ).count();
	let suffix = before[ prefix.. ].iter().rev().zip( after[ prefix.. ].iter().rev() ).take_while( |( left, right )| left == right ).count();
	let start = prefix.saturating_sub( 3 ); let old_end = ( before.len() - suffix + 3 ).min( before.len() ); let new_end = ( after.len() - suffix + 3 ).min( after.len() );
	result.push_str( &format!( "@@ -{},{} +{},{} @@\n", start + 1, old_end - start, start + 1, new_end - start ) );
	for line in &before[ start..prefix ] { result.push( ' ' ); result.push_str( line ); result.push( '\n' ); }
	for line in &before[ prefix..before.len() - suffix ] { result.push( '-' ); result.push_str( line ); result.push( '\n' ); }
	for line in &after[ prefix..after.len() - suffix ] { result.push( '+' ); result.push_str( line ); result.push( '\n' ); }
	for line in &after[ after.len() - suffix..new_end ] { result.push( ' ' ); result.push_str( line ); result.push( '\n' ); }
	result.chars().take( 20_000 ).collect()
}
