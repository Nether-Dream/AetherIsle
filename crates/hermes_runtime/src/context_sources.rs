//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/context_sources.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 03:20:00 Mon

use std::{ path::{ Path, PathBuf }, io::Read };
use hermes_core::AgentError;
use serde::Serialize;

const FILE_LIMIT: usize = 64 * 1024;
const TOTAL_LIMIT: usize = 256 * 1024;

#[ derive( Debug, Clone, Copy, Serialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum ContextSourceStatus { Loaded, Truncated, Shadowed, Blocked, Empty, Unreadable, Suppressed }

#[ derive( Debug, Clone, Serialize ) ]
pub struct ContextSource {
	pub source: PathBuf,
	pub scope: String,
	pub status: ContextSourceStatus,
	pub content: Option< String >,
	pub detail: Option< String >,
}

fn link( metadata: &std::fs::Metadata ) -> bool {
	#[ cfg( windows ) ]
	{ use std::os::windows::fs::MetadataExt; metadata.file_type().is_symlink() || metadata.file_attributes() & 0x400 != 0 }
	#[ cfg( not( windows ) ) ]
	{ metadata.file_type().is_symlink() }
}

fn read_source( path: &Path, scope: &str, budget: &mut usize ) -> Option< ContextSource > {
	let mut item = ContextSource { source: path.into(), scope: scope.into(), status: ContextSourceStatus::Loaded, content: None, detail: None };
	let metadata = match std::fs::symlink_metadata( path ) {
		Ok( metadata ) => metadata,
		Err( error ) if error.kind() == std::io::ErrorKind::NotFound => return None,
		Err( error ) => { item.status = ContextSourceStatus::Unreadable; item.detail = Some( error.to_string() ); return Some( item ); },
	};
	if link( &metadata ) || !metadata.is_file() { item.status = ContextSourceStatus::Blocked; item.detail = Some( "指令来源必须是普通文件，不能是链接或重解析点".into() ); return Some( item ); }
	if *budget == 0 { item.status = ContextSourceStatus::Suppressed; item.detail = Some( "本地指令总量达到256KiB".into() ); return Some( item ); }
	let file = match std::fs::File::open( path ) { Ok( file ) => file, Err( error ) => { item.status = ContextSourceStatus::Unreadable; item.detail = Some( error.to_string() ); return Some( item ); } };
	let limit = FILE_LIMIT.min( *budget );
	let mut bytes = Vec::new();
	if let Err( error ) = file.take( limit as u64 + 1 ).read_to_end( &mut bytes ) { item.status = ContextSourceStatus::Unreadable; item.detail = Some( error.to_string() ); return Some( item ); }
	let truncated = bytes.len() > limit;
	if truncated { bytes.truncate( limit ); }
	let text = match std::str::from_utf8( &bytes ) {
		Ok( text ) => text,
		Err( error ) if truncated && error.error_len().is_none() => match std::str::from_utf8( &bytes[ ..error.valid_up_to() ] ) { Ok( text ) => text, Err( _ ) => { item.status = ContextSourceStatus::Unreadable; return Some( item ); } },
		Err( _ ) => { item.status = ContextSourceStatus::Unreadable; item.detail = Some( "指令文件不是UTF-8".into() ); return Some( item ); },
	};
	let mut text = text.trim_start_matches( '\u{feff}' ).trim();
	if path.file_name().is_some_and( |name| name.to_string_lossy().eq_ignore_ascii_case( ".hermes.md" ) || name.to_string_lossy().eq_ignore_ascii_case( "HERMES.md" ) ) && let Some( rest ) = text.strip_prefix( "---\n" ).or_else( || text.strip_prefix( "---\r\n" ) ) && let Some( end ) = rest.find( "\n---" ) {
		let after = &rest[ end + 4.. ]; if after.starts_with( '\n' ) || after.starts_with( "\r\n" ) || after.is_empty() { text = after.trim(); }
	}
	if text.is_empty() { item.status = ContextSourceStatus::Empty; return Some( item ); }
	*budget = budget.saturating_sub( bytes.len() );
	item.status = if truncated { ContextSourceStatus::Truncated } else { ContextSourceStatus::Loaded };
	item.content = Some( if truncated { format!( "{text}\n[来源已在{limit}字节处截断，后续内容未读]" ) } else { text.into() } );
	Some( item )
}

fn first( paths: &[ PathBuf ], scope: &str, budget: &mut usize, entries: &mut Vec< ContextSource > ) -> bool {
	let mut loaded = false;
	for path in paths {
		if loaded {
			if path.exists() { entries.push( ContextSource { source: path.clone(), scope: scope.into(), status: ContextSourceStatus::Shadowed, content: None, detail: Some( "同层优先级更高的指令文件已选中".into() ) } ); }
			continue;
		}
		if let Some( item ) = read_source( path, scope, budget ) { loaded = item.content.is_some(); entries.push( item ); }
	}
	loaded
}

fn discover( home: &Path, workspace: &Path ) -> Result< Vec< ContextSource >, AgentError > {
	let mut chain = vec![ workspace.to_path_buf() ];
	let mut found_root = workspace.join( ".git" ).exists();
	if !found_root { for parent in workspace.ancestors().skip( 1 ) { chain.push( parent.into() ); if parent.join( ".git" ).exists() { found_root = true; break; } } }
	if !found_root { chain.truncate( 1 ); }
	if chain.len() > 64 { return Err( AgentError::LimitExceeded( "项目规则祖先链超过64层".into() ) ); }
	let mut entries = Vec::new();
	let mut budget = TOTAL_LIMIT;
	if let Some( item ) = read_source( &home.join( "SOUL.md" ), "用户配置的身份与交流偏好", &mut budget ) { entries.push( item ); }
	let mut selected = false;
	for directory in &chain {
		if first( &[ directory.join( ".hermes.md" ), directory.join( "HERMES.md" ) ], "当前工作区项目约束（最近的Hermes规则）", &mut budget, &mut entries ) { selected = true; break; }
	}
	if !selected {
		for directory in chain.iter().rev() { selected |= first( &[ directory.join( "AGENTS.override.md" ), directory.join( "AGENTS.md" ), directory.join( "agents.md" ) ], "当前工作区项目约束（从仓库根目录到当前目录，较近者优先）", &mut budget, &mut entries ); }
	}
	if !selected { selected = first( &[ workspace.join( "CLAUDE.md" ), workspace.join( "claude.md" ) ], "当前工作区项目约束（Claude兼容）", &mut budget, &mut entries ); }
	if !selected {
		if let Some( item ) = read_source( &workspace.join( ".cursorrules" ), "当前工作区项目约束（Cursor兼容）", &mut budget ) { entries.push( item ); }
		let directory = workspace.join( ".cursor/rules" );
		let safe_directory = match std::fs::symlink_metadata( &directory ) { Ok( metadata ) => metadata.is_dir() && !link( &metadata ), Err( _ ) => false };
		let safe_parent = match std::fs::symlink_metadata( workspace.join( ".cursor" ) ) { Ok( metadata ) => metadata.is_dir() && !link( &metadata ), Err( _ ) => false };
		if safe_directory && safe_parent {
			let listing = match std::fs::read_dir( &directory ) { Ok( listing ) => listing, Err( error ) => return Err( AgentError::Io( format!( "读取Cursor规则目录：{error}" ) ) ) };
			let mut paths = Vec::new();
			for entry in listing {
				let entry = match entry { Ok( entry ) => entry, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
				if entry.path().extension().is_some_and( |value| value == "mdc" ) { paths.push( entry.path() ); }
				if paths.len() > 128 { return Err( AgentError::LimitExceeded( "Cursor规则文件超过128个".into() ) ); }
			}
			paths.sort();
			for path in paths { if let Some( item ) = read_source( &path, "当前工作区项目约束（Cursor兼容）", &mut budget ) { entries.push( item ); } }
		}
	}
	Ok( entries )
}

pub async fn context_sources( home: &Path, workspace: &Path ) -> Result< Vec< ContextSource >, AgentError > {
	let home = home.to_path_buf();
	let workspace = workspace.to_path_buf();
	match tokio::task::spawn_blocking( move || discover( &home, &workspace ) ).await { Ok( result ) => result, Err( error ) => Err( AgentError::Io( format!( "读取指令来源任务失败：{error}" ) ) ) }
}
