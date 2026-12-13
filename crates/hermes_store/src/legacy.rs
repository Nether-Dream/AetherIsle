//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/legacy.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:45:00 Sun

use std::{ collections::{ HashMap, HashSet }, path::Path, time::Duration };
use hermes_core::{ AgentError, Message, SessionId, ToolCall, TurnId };
use rusqlite::{ Connection, OpenFlags, Row, TransactionBehavior, params, types::ValueRef };
use serde::Serialize;
use serde_json::{ Map, Value, json };
use crate::{ SqliteStore, db };

pub(crate) const LEGACY_SCHEMA: &str = "CREATE TABLE legacy_imports(source TEXT NOT NULL, legacy_session_id TEXT NOT NULL, session_id TEXT NOT NULL UNIQUE REFERENCES sessions(id), snapshot TEXT NOT NULL, imported_at INTEGER NOT NULL, PRIMARY KEY(source, legacy_session_id));";
const MAX_SESSIONS: usize = 10_000;
const MAX_SESSION_MESSAGES: usize = 100_000;
const MAX_CELL_BYTES: usize = 4 * 1024 * 1024;
const MAX_SESSION_BYTES: usize = 64 * 1024 * 1024;

#[ derive( Debug, Serialize ) ]
pub struct LegacyImportMapping {
	pub legacy_session_id: String,
	pub session_id: SessionId,
	pub skipped: bool,
}

#[ derive( Debug, Serialize ) ]
pub struct LegacyImportReport {
	pub source: String,
	pub dry_run: bool,
	pub imported_sessions: usize,
	pub imported_messages: usize,
	pub skipped_sessions: usize,
	pub repaired_tool_results: usize,
	pub archived_messages: usize,
	pub imported_links: usize,
	pub imported_archived_sessions: usize,
	pub mappings: Vec< LegacyImportMapping >,
	pub warnings: Vec< String >,
}

struct Projection {
	messages: Vec< Message >,
	repairs: usize,
	archived: usize,
	updated_at: i64,
}

struct LegacyRelation { parent: Option< String >, compression: bool, independent: bool, branch: bool, archived: bool, messages: usize }

impl SqliteStore {
	pub async fn import_legacy( &self, source: impl AsRef< Path >, workspace: &str, dry_run: bool ) -> Result< LegacyImportReport, AgentError > {
		if( workspace.trim().is_empty() ) { return Err( AgentError::InvalidInput( "导入工作区不能为空".into() ) ); }
		let source = match std::fs::canonicalize( source.as_ref() ) { Ok( source ) => source, Err( error ) => return Err( AgentError::Io( format!( "读取旧数据库路径：{error}" ) ) ) };
		if( !source.is_file() ) { return Err( AgentError::InvalidInput( "导入来源必须是现有 SQLite 文件".into() ) ); }
		let workspace = workspace.to_owned();
		self.run( move |destination| {
			let mut original = match Connection::open_with_flags( &source, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX ) { Ok( connection ) => connection, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = original.busy_timeout( Duration::from_secs( 5 ) ) { return Err( db::failure( error ) ); }
			if let Err( error ) = original.execute_batch( "PRAGMA query_only = ON; PRAGMA trusted_schema = OFF;" ) { return Err( db::failure( error ) ); }
			let original = match original.transaction() { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let version = match validate_schema( &original ) { Ok( version ) => version, Err( error ) => return Err( error ) };
			let source = source.to_string_lossy().into_owned();
			let destination = match destination.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let mut report = LegacyImportReport {
				source: source.clone(), dry_run, imported_sessions: 0, imported_messages: 0, skipped_sessions: 0, repaired_tool_results: 0, archived_messages: 0, imported_links: 0, imported_archived_sessions: 0, mappings: Vec::new(),
				warnings: vec![ "只导入活动文本会话；压缩/隐藏/推理/模型配置及旧系统提示完整留在归档，不覆盖当前运行配置；多模态非文本内容不发送给模型。".into(), "导入是一次性快照；旧库后续发生变化时重复导入会拒绝覆盖。来源相同指规范化文件路径相同。".into() ],
			};
			if( dry_run ) { report.warnings.push( "预览计数表示将导入的数量；新会话 ID 为预览分配，正式导入会重新分配。本次历史导入不提交；数据目录初始化或模式升级仍按启动规则执行。".into() ); }
			let mut statement = match original.prepare( "SELECT * FROM sessions ORDER BY started_at, id" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( [] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
			let mut relations = HashMap::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				if( report.mappings.len() >= MAX_SESSIONS ) { return Err( AgentError::LimitExceeded( format!( "一次导入最多 {MAX_SESSIONS} 个会话，请拆分来源后重试" ) ) ); }
				let raw_session = match raw_row( row ) { Ok( row ) => row, Err( error ) => return Err( error ) };
				let legacy_id = match required_text( &raw_session, "id" ) { Ok( value ) => value.to_owned(), Err( error ) => return Err( error ) };
				if( legacy_id.len() > 1024 ) { return Err( AgentError::InvalidInput( "旧会话 ID 超过 1024 字节".into() ) ); }
				let started_at = match epoch_ms( &raw_session, "started_at" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let mut budget = match serde_json::to_vec( &raw_session ) { Ok( bytes ) => bytes.len(), Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
				let raw_messages = match read_rows( &original, "SELECT * FROM messages WHERE session_id = ?1 ORDER BY id", &legacy_id, MAX_SESSION_MESSAGES, &mut budget ) { Ok( values ) => values, Err( error ) => return Err( error ) };
				let projection = match project_messages( &raw_messages, started_at ) { Ok( projection ) => projection, Err( error ) => return Err( error ) };
				let relation = match legacy_relation( &raw_session, projection.messages.len() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let archived = relation.archived;
				relations.insert( legacy_id.clone(), relation );
				let usage = match table_exists( &original, "session_model_usage" ) {
					Ok( true ) => match read_rows( &original, "SELECT * FROM session_model_usage WHERE session_id = ?1 ORDER BY model, billing_provider, billing_base_url, billing_mode", &legacy_id, 10_000, &mut budget ) { Ok( usage ) => usage, Err( error ) => return Err( error ) },
					Ok( false ) => Vec::new(),
					Err( error ) => return Err( error ),
				};
				let prompts = match ( optional_text( &raw_session, "system_prompt_hash" ), table_exists( &original, "system_prompts" ) ) {
					( Some( hash ), Ok( true ) ) => match read_rows( &original, "SELECT * FROM system_prompts WHERE hash = ?1", hash, 1, &mut budget ) { Ok( prompts ) => prompts, Err( error ) => return Err( error ) },
					( _, Err( error ) ) => return Err( error ),
					_ => Vec::new(),
				};
				let title = match optional_text( &raw_session, "title" ) { Some( title ) if !title.trim().is_empty() => title.to_owned(), _ => legacy_id.clone() };
				let cwd = match optional_text( &raw_session, "cwd" ) { Some( cwd ) if !cwd.trim().is_empty() => cwd.to_owned(), _ => workspace.clone() };
				let mut updated_at = projection.updated_at;
				for field in [ "last_activity_at", "ended_at" ] {
					if let Some( value ) = raw_session.get( field ) && !value.is_null() {
						match epoch_ms( &raw_session, field ) { Ok( timestamp ) => updated_at = updated_at.max( timestamp ), Err( error ) => return Err( error ) }
					}
				}
				let snapshot = json!( { "schema_version": version, "session": raw_session, "messages": raw_messages, "system_prompts": prompts, "session_model_usage": usage } );
				let snapshot = match serde_json::to_string( &snapshot ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
				if( snapshot.len() > MAX_SESSION_BYTES ) { return Err( AgentError::LimitExceeded( "单会话归档超过 64 MiB，已取消本次导入".into() ) ); }
				let existing = match existing_import( &destination, &source, &legacy_id ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				if let Some( ( id, previous ) ) = existing {
					if( previous != snapshot ) { return Err( AgentError::InvalidInput( format!( "旧会话 {legacy_id} 自上次导入后发生变化，拒绝覆盖已导入的 Rust 会话 {id}" ) ) ); }
					report.skipped_sessions += 1;
					report.mappings.push( LegacyImportMapping { legacy_session_id: legacy_id, session_id: id, skipped: true } );
					continue;
				}
				let session = SessionId::new();
				let turn = TurnId::new();
				if let Err( error ) = destination.execute( "INSERT INTO sessions(id, title, workspace, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![ session.to_string(), title, cwd, started_at, updated_at ] ) { return Err( db::failure( error ) ); }
				if( !projection.messages.is_empty() ) {
					let status = if( projection.repairs > 0 || !matches!( projection.messages.last(), Some( Message::Assistant { tool_calls, .. } ) if tool_calls.is_empty() ) ) { "interrupted" } else { "completed" };
					if let Err( error ) = destination.execute( "INSERT INTO turns(id, session_id, status, started_at, finished_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![ turn.to_string(), session.to_string(), status, started_at, updated_at ] ) { return Err( db::failure( error ) ); }
					for message in &projection.messages {
						let body = match serde_json::to_string( message ) { Ok( body ) => body, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
						if let Err( error ) = destination.execute( "INSERT INTO messages(session_id, turn_id, body) VALUES (?1, ?2, ?3)", params![ session.to_string(), turn.to_string(), body ] ) { return Err( db::failure( error ) ); }
					}
				}
				let imported_at = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
				if archived {
					if let Err( error ) = destination.execute( "INSERT INTO archived_sessions(session_id,archived_at) VALUES(?1,?2)", params![ session.to_string(), imported_at ] ) { return Err( db::failure( error ) ); }
					report.imported_archived_sessions += 1;
				}
				if let Err( error ) = destination.execute( "INSERT INTO legacy_imports(source, legacy_session_id, session_id, snapshot, imported_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![ source, legacy_id, session.to_string(), snapshot, imported_at ] ) { return Err( db::failure( error ) ); }
				report.imported_sessions += 1;
				report.imported_messages += projection.messages.len();
				report.repaired_tool_results += projection.repairs;
				report.archived_messages += projection.archived;
				report.mappings.push( LegacyImportMapping { legacy_session_id: legacy_id, session_id: session, skipped: false } );
			}
			if let Err( error ) = import_relations( &destination, &relations, &mut report ) { return Err( error ); }
			if( !dry_run ) && let Err( error ) = destination.commit() { return Err( db::failure( error ) ); }
			Ok( report )
		} ).await
	}

	pub async fn legacy_archive( &self, session: SessionId ) -> Result< Option< Value >, AgentError > {
		self.run( move |connection| {
			let body: String = match connection.query_row( "SELECT snapshot FROM legacy_imports WHERE session_id = ?1", [ session.to_string() ], |row| row.get( 0 ) ) {
				Ok( body ) => body,
				Err( rusqlite::Error::QueryReturnedNoRows ) => return Ok( None ),
				Err( error ) => return Err( db::failure( error ) ),
			};
			match serde_json::from_str( &body ) { Ok( archive ) => Ok( Some( archive ) ), Err( error ) => Err( AgentError::Storage( format!( "旧库归档格式损坏：{error}" ) ) ) }
		} ).await
	}
}

fn legacy_relation( row: &Value, messages: usize ) -> Result< LegacyRelation, AgentError > {
	let parent = match row.get( "parent_session_id" ) { None | Some( Value::Null ) => None, Some( Value::String( value ) ) if value.is_empty() => None, Some( Value::String( value ) ) if value.len() <= 1024 => Some( value.clone() ), _ => return Err( AgentError::InvalidInput( "旧会话父ID无效".into() ) ) };
	let archived = match row.get( "archived" ) { None | Some( Value::Null ) | Some( Value::Bool( false ) ) => false, Some( Value::Bool( true ) ) => true, Some( Value::Number( number ) ) if number.as_i64() == Some( 0 ) => false, Some( Value::Number( number ) ) if number.as_i64() == Some( 1 ) => true, _ => return Err( AgentError::InvalidInput( "旧会话归档字段须为0或1".into() ) ) };
	let config = match optional_text( row, "model_config" ) { Some( text ) if !text.trim().is_empty() => match serde_json::from_str::< Value >( text ) { Ok( Value::Object( value ) ) => Some( value ), _ => None }, _ => Some( Map::new() ) };
	let marker_matches = |name: &str| match ( &config, parent.as_deref() ) { ( Some( config ), Some( parent ) ) => matches!( config.get( name ), Some( Value::String( value ) ) if value == parent ), _ => false };
	let branch = marker_matches( "_branched_from" );
	let independent = config.is_none() || branch || marker_matches( "_delegate_from" ) || marker_matches( "_reset_from" ) || optional_text( row, "source" ) == Some( "tool" );
	Ok( LegacyRelation { parent, compression: optional_text( row, "end_reason" ) == Some( "compression" ), independent, branch, archived, messages } )
}

fn import_relations( connection: &Connection, relations: &HashMap< String, LegacyRelation >, report: &mut LegacyImportReport ) -> Result< (), AgentError > {
	let mut checked = HashSet::new();
	for start in relations.keys() {
		let mut path = HashSet::new();
		let mut cursor = start.as_str();
		loop {
			if checked.contains( cursor ) { break; }
			if !path.insert( cursor ) { return Err( AgentError::InvalidInput( format!( "旧会话父关系存在自环或循环：{cursor}；整批导入已回滚" ) ) ); }
			let Some( relation ) = relations.get( cursor ) else { break; };
			let Some( parent ) = relation.parent.as_deref() else { break; };
			cursor = parent;
		}
		checked.extend( path );
	}
	let mappings: HashMap< _, _ > = report.mappings.iter().map( |mapping| ( mapping.legacy_session_id.as_str(), mapping.session_id ) ).collect();
	for mapping in &report.mappings {
		let Some( relation ) = relations.get( &mapping.legacy_session_id ) else { return Err( AgentError::Storage( "导入关系缺少原始会话".into() ) ); };
		let Some( parent ) = relation.parent.as_deref() else { continue; };
		let ( Some( parent_id ), Some( parent_relation ) ) = ( mappings.get( parent ), relations.get( parent ) ) else { report.warnings.push( format!( "旧会话 {} 的父会话 {parent} 不在来源快照中，关系仅保留在原始归档，未猜测补建。", mapping.legacy_session_id ) ); continue; };
		let kind = if relation.branch { "branch" } else if parent_relation.compression && !relation.independent { "compression" } else { "legacy_parent" };
		match connection.execute( "INSERT INTO session_links(child_id,parent_id,kind,through_messages) VALUES(?1,?2,?3,?4) ON CONFLICT(child_id) DO NOTHING", params![ mapping.session_id.to_string(), parent_id.to_string(), kind, parent_relation.messages as i64 ] ) { Ok( added ) => report.imported_links += added, Err( error ) => return Err( db::failure( error ) ) }
	}
	Ok( () )
}

fn table_exists( connection: &Connection, name: &str ) -> Result< bool, AgentError > {
	match connection.query_row( "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", [ name ], |row| row.get( 0 ) ) { Ok( value ) => Ok( value ), Err( error ) => Err( db::failure( error ) ) }
}

fn validate_schema( connection: &Connection ) -> Result< i64, AgentError > {
	for name in [ "schema_version", "sessions", "messages" ] {
		match table_exists( connection, name ) { Ok( true ) => {}, Ok( false ) => return Err( AgentError::InvalidInput( format!( "不是可识别的 Python Hermes 数据库：缺少 {name} 表" ) ) ), Err( error ) => return Err( error ) }
	}
	let ( count, version ): ( i64, Option< i64 > ) = match connection.query_row( "SELECT COUNT(*), MAX(version) FROM schema_version", [], |row| {
		let count = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match row.get( 1 ) { Ok( version ) => Ok( ( count, version ) ), Err( error ) => Err( error ) }
	} ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let version = match ( count, version ) { ( 1, Some( version @ 1..=31 ) ) => version, _ => return Err( AgentError::InvalidInput( "不支持的旧库 schema_version：要求唯一版本记录且为 1..31".into() ) ) };
	for sql in [ "SELECT sessions.id, sessions.source, sessions.started_at FROM sessions LIMIT 0", "SELECT messages.id, messages.session_id, messages.role, messages.content, messages.tool_call_id, messages.tool_calls, messages.tool_name, messages.timestamp FROM messages LIMIT 0" ] {
		if let Err( error ) = connection.prepare( sql ) { return Err( AgentError::InvalidInput( format!( "旧库核心列不完整：{error}" ) ) ); }
	}
	let orphan: bool = match connection.query_row( "SELECT EXISTS(SELECT 1 FROM messages m LEFT JOIN sessions s ON s.id = m.session_id WHERE s.id IS NULL)", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	if( orphan ) { return Err( AgentError::InvalidInput( "旧库包含没有所属会话的消息，拒绝丢弃后导入".into() ) ); }
	Ok( version )
}

fn raw_row( row: &Row< '_ > ) -> Result< Value, AgentError > {
	let mut result = Map::new();
	let mut size = 0;
	for index in 0..row.as_ref().column_count() {
		let name = match row.as_ref().column_name( index ) { Ok( name ) => name, Err( error ) => return Err( db::failure( error ) ) };
		let value = match row.get_ref( index ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let value = match value {
			ValueRef::Null => Value::Null,
			ValueRef::Integer( value ) => json!( value ),
			ValueRef::Real( value ) if value.is_finite() => json!( value ),
			ValueRef::Real( _ ) => return Err( AgentError::InvalidInput( format!( "旧库 {name} 存在非有限数值" ) ) ),
			ValueRef::Text( bytes ) => {
				if( bytes.len() > MAX_CELL_BYTES ) { return Err( AgentError::LimitExceeded( format!( "旧库 {name} 超过 4 MiB" ) ) ); }
				size += bytes.len();
				match std::str::from_utf8( bytes ) { Ok( text ) => Value::String( text.to_owned() ), Err( _ ) => return Err( AgentError::InvalidInput( format!( "旧库 {name} 不是有效 UTF-8 文本" ) ) ) }
			},
			ValueRef::Blob( bytes ) => {
				if( bytes.len() > MAX_CELL_BYTES ) { return Err( AgentError::LimitExceeded( format!( "旧库 {name} 超过 4 MiB" ) ) ); }
				size += bytes.len() * 2;
				let hex: String = bytes.iter().map( |byte| format!( "{byte:02x}" ) ).collect();
				json!( { "sqlite_blob_hex": hex } )
			},
		};
		if( size > MAX_SESSION_BYTES ) { return Err( AgentError::LimitExceeded( "旧库单行超过 64 MiB".into() ) ); }
		result.insert( name.to_owned(), value );
	}
	Ok( Value::Object( result ) )
}

fn read_rows( connection: &Connection, sql: &str, key: &str, maximum: usize, budget: &mut usize ) -> Result< Vec< Value >, AgentError > {
	let mut statement = match connection.prepare( sql ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [ key ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	let mut values = Vec::new();
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		if( values.len() >= maximum ) { return Err( AgentError::LimitExceeded( format!( "旧会话 {key} 的记录超过单表限制 {maximum}" ) ) ); }
		let value = match raw_row( row ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let bytes = match serde_json::to_vec( &value ) { Ok( bytes ) => bytes, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
		*budget += bytes.len();
		if( *budget > MAX_SESSION_BYTES ) { return Err( AgentError::LimitExceeded( format!( "旧会话 {key} 的归档超过 64 MiB" ) ) ); }
		values.push( value );
	}
	Ok( values )
}

fn optional_text< 'a >( row: &'a Value, key: &str ) -> Option< &'a str > { match row.get( key ) { Some( Value::String( value ) ) => Some( value ), _ => None } }

fn required_text< 'a >( row: &'a Value, key: &str ) -> Result< &'a str, AgentError > {
	match optional_text( row, key ) { Some( value ) if !value.trim().is_empty() => Ok( value ), _ => Err( AgentError::InvalidInput( format!( "旧库字段 {key} 缺少非空文本" ) ) ) }
}

fn epoch_ms( row: &Value, key: &str ) -> Result< i64, AgentError > {
	let seconds = match row.get( key ) { Some( Value::Number( value ) ) => match value.as_f64() { Some( seconds ) => seconds, None => return Err( AgentError::InvalidInput( format!( "旧库时间 {key} 不可表示" ) ) ) }, _ => return Err( AgentError::InvalidInput( format!( "旧库时间 {key} 不是数值" ) ) ) };
	let milliseconds = seconds * 1000.0;
	if( !milliseconds.is_finite() || !( 0.0..=253_402_300_799_000.0 ).contains( &milliseconds ) ) { return Err( AgentError::InvalidInput( format!( "旧库时间 {key} 超出范围" ) ) ); }
	Ok( milliseconds.round() as i64 )
}

fn existing_import( connection: &Connection, source: &str, legacy_id: &str ) -> Result< Option< ( SessionId, String ) >, AgentError > {
	let found: ( String, String ) = match connection.query_row( "SELECT session_id, snapshot FROM legacy_imports WHERE source = ?1 AND legacy_session_id = ?2", params![ source, legacy_id ], |row| {
		let id = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match row.get( 1 ) { Ok( body ) => Ok( ( id, body ) ), Err( error ) => Err( error ) }
	} ) { Ok( found ) => found, Err( rusqlite::Error::QueryReturnedNoRows ) => return Ok( None ), Err( error ) => return Err( db::failure( error ) ) };
	let id = match found.0.parse::< SessionId >() { Ok( id ) => id, Err( error ) => return Err( error ) };
	Ok( Some( ( id, found.1 ) ) )
}

fn content_text( row: &Value ) -> Result< String, AgentError > {
	let content = match row.get( "content" ) { Some( Value::String( value ) ) => value, Some( Value::Null ) | None => return Ok( String::new() ), _ => return Err( AgentError::InvalidInput( "旧消息 content 不是文本；原库未修改".into() ) ) };
	let Some( encoded ) = content.strip_prefix( "\0json:" ) else { return Ok( content.clone() ); };
	let value: Value = match serde_json::from_str( encoded ) { Ok( value ) => value, Err( error ) => return Err( AgentError::InvalidInput( format!( "旧消息多模态 JSON 无效：{error}" ) ) ) };
	let mut output = String::new();
	if let Value::Array( parts ) = value {
		for part in parts {
			if let ( Some( "text" | "input_text" | "output_text" ), Some( text ) ) = ( optional_text( &part, "type" ), optional_text( &part, "text" ) ) { output.push_str( text ); }
		}
	}
	if( output.is_empty() ) { output.push_str( "[旧消息的非文本内容已保存在导入归档；当前文本运行时未加载附件。]" ); }
	Ok( output )
}

fn tool_calls( row: &Value ) -> Result< Vec< ToolCall >, AgentError > {
	let encoded = match row.get( "tool_calls" ) { Some( Value::String( value ) ) if !value.is_empty() => value, Some( Value::Null ) | None => return Ok( Vec::new() ), Some( Value::String( _ ) ) => return Ok( Vec::new() ), _ => return Err( AgentError::InvalidInput( "旧工具调用必须是 JSON 文本".into() ) ) };
	let calls: Value = match serde_json::from_str( encoded ) { Ok( calls ) => calls, Err( error ) => return Err( AgentError::InvalidInput( format!( "旧工具调用 JSON 无效：{error}" ) ) ) };
	let calls = match calls { Value::Array( calls ) => calls, Value::Null => return Ok( Vec::new() ), _ => return Err( AgentError::InvalidInput( "旧工具调用不是数组".into() ) ) };
	if( calls.len() > 128 ) { return Err( AgentError::LimitExceeded( "旧消息单次工具调用超过 128 个".into() ) ); }
	let mut result = Vec::new();
	for call in calls {
		let id = match required_text( &call, "id" ) { Ok( id ) => id.to_owned(), Err( error ) => return Err( error ) };
		if let Some( kind ) = optional_text( &call, "type" ) && kind != "function" { return Err( AgentError::InvalidInput( format!( "旧工具调用类型不支持：{kind}" ) ) ); }
		let function = match call.get( "function" ) { Some( function ) => function, None => return Err( AgentError::InvalidInput( "旧工具调用缺少 function".into() ) ) };
		let name = match required_text( function, "name" ) { Ok( name ) => name.to_owned(), Err( error ) => return Err( error ) };
		let arguments = match function.get( "arguments" ) {
			Some( Value::String( encoded ) ) => match serde_json::from_str( encoded ) { Ok( value ) => value, Err( _ ) => Value::String( encoded.clone() ) },
			Some( value ) => value.clone(),
			None => json!( {} ),
		};
		result.push( ToolCall { id, name, arguments } );
	}
	Ok( result )
}

fn repair_pending( pending: &mut Vec< ToolCall >, projection: &mut Projection ) {
	for call in pending.drain( .. ) {
		projection.messages.push( Message::Tool { tool_call_id: call.id, name: call.name, content: "旧会话导入：此调用没有已保存的工具结果，执行状态未知；导入过程未执行工具，也不会自动重放。请核实原外部状态。".into(), is_error: true } );
		projection.repairs += 1;
	}
}

fn project_messages( raw: &[ Value ], started_at: i64 ) -> Result< Projection, AgentError > {
	let mut projection = Projection { messages: Vec::new(), repairs: 0, archived: 0, updated_at: started_at };
	let mut pending = Vec::< ToolCall >::new();
	let mut seen = HashSet::new();
	for row in raw {
		let timestamp = match epoch_ms( row, "timestamp" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		projection.updated_at = projection.updated_at.max( timestamp );
		match row.get( "active" ) {
			Some( Value::Number( value ) ) if value.as_i64() == Some( 0 ) => { projection.archived += 1; continue; },
			Some( Value::Number( value ) ) if value.as_i64() == Some( 1 ) => {},
			None => {},
			_ => return Err( AgentError::InvalidInput( "旧消息 active 必须是 0 或 1".into() ) ),
		}
		let role = match required_text( row, "role" ) { Ok( role ) => role, Err( error ) => return Err( error ) };
		if( role == "system" ) { projection.archived += 1; continue; }
		let content = match content_text( row ) { Ok( content ) => content, Err( error ) => return Err( error ) };
		let message = match role {
			"user" => { repair_pending( &mut pending, &mut projection ); Message::User { content } },
			"assistant" => {
				repair_pending( &mut pending, &mut projection );
				let calls = match tool_calls( row ) { Ok( calls ) => calls, Err( error ) => return Err( error ) };
				for call in &calls {
					if( !seen.insert( call.id.clone() ) ) { return Err( AgentError::InvalidInput( format!( "旧会话存在重复工具调用 ID：{}", call.id ) ) ); }
				}
				pending = calls.clone();
				Message::Assistant { content, tool_calls: calls }
			},
			"tool" => {
				let id = match required_text( row, "tool_call_id" ) { Ok( id ) => id, Err( error ) => return Err( error ) };
				let index = match pending.iter().position( |call| call.id == id ) { Some( index ) => index, None => return Err( AgentError::InvalidInput( format!( "旧工具结果没有前置调用或重复完成：{id}" ) ) ) };
				let call = pending.remove( index );
				if let Some( name ) = optional_text( row, "tool_name" ) && !name.is_empty() && name != call.name { return Err( AgentError::InvalidInput( format!( "旧工具结果名称不匹配：{id}" ) ) ); }
				let is_error = matches!( optional_text( row, "effect_disposition" ), Some( "error" | "failed" | "unknown" ) );
				Message::Tool { tool_call_id: call.id, name: call.name, content, is_error }
			},
			_ => return Err( AgentError::InvalidInput( format!( "不支持的旧消息角色：{role}" ) ) ),
		};
		projection.messages.push( message );
	}
	repair_pending( &mut pending, &mut projection );
	Ok( projection )
}
