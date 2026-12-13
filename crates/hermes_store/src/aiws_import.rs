//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/aiws_import.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:15:46 Mon

use std::{ collections::BTreeMap, fmt::Write, io::Read, path::Path, time::Duration };
use hermes_core::AgentError;
use rusqlite::{ Connection, OpenFlags, Row, TransactionBehavior, params, types::ValueRef };
use serde::Serialize;
use serde_json::{ Map, Value, json };
use sha2::{ Digest, Sha256 };
use crate::{ FactRecord, SqliteStore, db, fact_search, hrr };

pub const AIWS_IMPORT_SCHEMA: &str = "CREATE TABLE aiws_imports(source TEXT PRIMARY KEY NOT NULL,digest TEXT NOT NULL,imported_at INTEGER NOT NULL); CREATE TABLE aiws_legacy_rows(source TEXT NOT NULL REFERENCES aiws_imports(source),area TEXT NOT NULL,row_number INTEGER NOT NULL,body TEXT NOT NULL,PRIMARY KEY(source,area,row_number));";

#[ derive( Debug, Serialize ) ]
pub struct AiwsImportReport { pub source: String, pub dry_run: bool, pub skipped: bool, pub facts: usize, pub feedback_entries: usize, pub occurrences: usize, pub resource_records: usize, pub archived_rows: usize, pub files: usize, pub warnings: Vec< String > }

#[ derive( Clone, Debug, Serialize ) ]
pub struct AiwsImportedDocument { pub source: String, pub file: String, pub path: String, pub content: String }

type Snapshot = BTreeMap< String, Vec< Value > >;

fn invalid( message: impl Into< String > ) -> AgentError { AgentError::InvalidInput( message.into() ) }
fn text<'a>( row: &'a Value, key: &str ) -> Result< &'a str, AgentError > { match row.get( key ) { Some( Value::String( value ) ) => Ok( value ), _ => Err( invalid( format!( "旧插件字段 {key} 缺少文本" ) ) ) } }
fn optional_text<'a>( row: &'a Value, key: &str, fallback: &'a str ) -> Result< &'a str, AgentError > { match row.get( key ) { None | Some( Value::Null ) => Ok( fallback ), _ => text( row, key ) } }
fn integer( row: &Value, key: &str ) -> Result< i64, AgentError > { match row.get( key ).and_then( Value::as_i64 ) { Some( value ) => Ok( value ), None => Err( invalid( format!( "旧插件字段 {key} 缺少整数" ) ) ) } }
fn rows<'a>( snapshot: &'a Snapshot, key: &str ) -> &'a [ Value ] { match snapshot.get( key ) { Some( values ) => values.as_slice(), None => &[] } }

fn raw_row( row: &Row< '_ > ) -> Result< Value, AgentError > {
	let mut object = Map::new();
	for ( index, name ) in row.as_ref().column_names().enumerate() {
		let value = match row.get_ref( index ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let value = match value {
			ValueRef::Null => Value::Null,
			ValueRef::Integer( value ) => json!( value ),
			ValueRef::Real( value ) if value.is_finite() => json!( value ),
			ValueRef::Real( _ ) => return Err( invalid( "旧插件含非有限小数" ) ),
			ValueRef::Text( bytes ) => {
				if bytes.len() > 4 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "旧插件单元超过4MiB".into() ) ); }
				match std::str::from_utf8( bytes ) { Ok( text ) => json!( text ), Err( _ ) => return Err( invalid( "旧插件含无效UTF-8文本" ) ) }
			},
			ValueRef::Blob( bytes ) => {
				if bytes.len() > 4 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "旧插件二进制单元超过4MiB".into() ) ); }
				let mut hex = String::with_capacity( bytes.len() * 2 );
				for byte in bytes { if let Err( error ) = write!( hex, "{byte:02x}" ) { return Err( invalid( error.to_string() ) ); } }
				json!( { "encoding": "hex", "data": hex } )
			},
		};
		object.insert( name.to_owned(), value );
	}
	Ok( Value::Object( object ) )
}

fn snapshot_database( home: &Path, relative: &str, tables: &[ &str ], snapshot: &mut Snapshot, budget: &mut usize ) -> Result< (), AgentError > {
	let path = home.join( relative );
	let path = match std::fs::canonicalize( &path ) { Ok( value ) => value, Err( error ) if error.kind() == std::io::ErrorKind::NotFound => return Ok( () ), Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	if !path.starts_with( home ) || !path.is_file() { return Err( invalid( "旧插件数据库路径超出来源目录或不是文件" ) ); }
	let mut original = match Connection::open_with_flags( path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	if let Err( error ) = original.busy_timeout( Duration::from_secs( 5 ) ) { return Err( db::failure( error ) ); }
	if let Err( error ) = original.execute_batch( "PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;" ) { return Err( db::failure( error ) ); }
	let transaction = match original.transaction() { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	for ( index, table ) in tables.iter().enumerate() {
		let exists: bool = match transaction.query_row( "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)", [ table ], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		if !exists { if index == 0 { return Err( invalid( format!( "{relative} 缺少 {table}，不是预期旧插件数据库" ) ) ); } continue; }
		let mut statement = match transaction.prepare( &format!( "SELECT * FROM {table} ORDER BY rowid" ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let mut cursor = match statement.query( [] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let mut values = Vec::new();
		loop {
			let row = match cursor.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
			if values.len() >= 100000 { return Err( AgentError::LimitExceeded( "旧插件单表超过十万行".into() ) ); }
			let raw = match raw_row( row ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let length = match serde_json::to_vec( &raw ) { Ok( value ) => value.len(), Err( error ) => return Err( invalid( error.to_string() ) ) };
			*budget += length;
			if *budget > 128 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "单批旧插件归档超过128MiB".into() ) ); }
			values.push( raw );
		}
		snapshot.insert( format!( "{relative}/{table}" ), values );
	}
	Ok( () )
}

fn snapshot_files( home: &Path, snapshot: &mut Snapshot, budget: &mut usize ) -> Result< usize, AgentError > {
	let root = home.join( "memories" );
	if !root.exists() { return Ok( 0 ); }
	let mut pending = vec![ root ];
	let mut visited = 0;
	let mut count = 0;
	while let Some( path ) = pending.pop() {
		visited += 1;
		if visited > 10000 { return Err( AgentError::LimitExceeded( "旧记忆目录条目超过10000".into() ) ); }
		let metadata = match std::fs::symlink_metadata( &path ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
		#[ cfg( windows ) ]
		{ use std::os::windows::fs::MetadataExt; if metadata.file_attributes() & 0x400 != 0 { return Err( invalid( "旧记忆目录不允许重解析点" ) ); } }
		if metadata.file_type().is_symlink() { return Err( invalid( "旧记忆目录不允许符号链接" ) ); }
		if metadata.is_dir() {
			let entries = match std::fs::read_dir( &path ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
			for entry in entries { match entry { Ok( value ) => pending.push( value.path() ), Err( error ) => return Err( AgentError::Io( error.to_string() ) ) } }
			continue;
		}
		if !metadata.is_file() || !matches!( path.extension().and_then( |value| value.to_str() ), Some( "md" | "json" ) ) { continue; }
		if metadata.len() > 4 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "旧记忆单文件超过4MiB".into() ) ); }
		let file = match std::fs::File::open( &path ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
		let mut content = String::new();
		if let Err( error ) = file.take( 4 * 1024 * 1024 + 1 ).read_to_string( &mut content ) { return Err( AgentError::Io( error.to_string() ) ); }
		if content.len() > 4 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "旧记忆文件读取时超过4MiB".into() ) ); }
		*budget += content.len();
		if *budget > 128 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "单批旧插件归档超过128MiB".into() ) ); }
		let relative = match path.strip_prefix( home ) { Ok( value ) => value.to_string_lossy().replace( '\\', "/" ), Err( _ ) => return Err( invalid( "旧记忆路径超出来源目录" ) ) };
		snapshot.insert( format!( "file/{relative}" ), vec![ json!( { "path": relative, "content": content } ) ] );
		count += 1;
	}
	Ok( count )
}

fn capture( home: &Path ) -> Result< ( Snapshot, usize ), AgentError > {
	let mut snapshot = Snapshot::new();
	let mut budget = 0;
	for ( relative, tables ) in [ ( "memory_store.db", &[ "facts", "entities", "fact_entities", "memory_banks" ][ .. ] ), ( "feedback/state.db", &[ "entries", "occurrences" ][ .. ] ), ( "feedback/observations.db", &[ "observations", "tool_counts" ][ .. ] ), ( "cache/aiws-local-model/state.db", &[ "resources", "leases" ][ .. ] ) ] { if let Err( error ) = snapshot_database( home, relative, tables, &mut snapshot, &mut budget ) { return Err( error ); } }
	let files = match snapshot_files( home, &mut snapshot, &mut budget ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	Ok( ( snapshot, files ) )
}

fn ensure_unchanged( home: &Path, initial: &Snapshot ) -> Result< (), AgentError > {
	let ( current, _ ) = match capture( home ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	if &current != initial { return Err( AgentError::Busy( "旧AiWS来源在导入读取期间发生变化；整批未提交，请停止旧端写入后重试".into() ) ); }
	Ok( () )
}

fn timestamp( connection: &Connection, value: &str ) -> Result< i64, AgentError > {
	let parsed: Option< i64 > = match connection.query_row( "SELECT CAST(unixepoch(?1, 'subsec') * 1000 AS INTEGER)", [ value ], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	match parsed { Some( value ) => Ok( value ), None => Err( invalid( format!( "旧插件时间格式无效：{value}" ) ) ) }
}

fn hex_blob( value: &Value ) -> Option< Vec< u8 > > {
	if value[ "encoding" ] != "hex" { return None; }
	let text = match value[ "data" ].as_str() { Some( value ) if value.len() % 2 == 0 => value, _ => return None };
	let mut bytes = Vec::new();
	for pair in text.as_bytes().chunks_exact( 2 ) {
		let ( Some( high ), Some( low ) ) = ( ( pair[ 0 ] as char ).to_digit( 16 ), ( pair[ 1 ] as char ).to_digit( 16 ) ) else { return None; };
		bytes.push( ( high * 16 + low ) as u8 );
	}
	Some( bytes )
}

fn import_facts( connection: &Connection, snapshot: &Snapshot, prefix: &str ) -> Result< usize, AgentError > {
	let mut entities = BTreeMap::new();
	for row in rows( snapshot, "memory_store.db/entities" ) {
		let id = match integer( row, "entity_id" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let name = match text( row, "name" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Err( error ) = restore_entity( connection, row ) { return Err( error ); }
		entities.insert( id, name.to_owned() );
	}
	let mut links: BTreeMap< i64, Vec< String > > = BTreeMap::new();
	for row in rows( snapshot, "memory_store.db/fact_entities" ) {
		let id = match integer( row, "fact_id" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let entity = match integer( row, "entity_id" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let Some( name ) = entities.get( &entity ) else { return Err( invalid( "旧事实引用缺失实体" ) ); };
		match links.get_mut( &id ) { Some( values ) => values.push( name.clone() ), None => { links.insert( id, vec![ name.clone() ] ); } }
	}
	for row in rows( snapshot, "memory_store.db/facts" ) {
		let old_id = match integer( row, "fact_id" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let content = match text( row, "content" ) { Ok( value ) => value.to_owned(), Err( error ) => return Err( error ) };
		let category = match optional_text( row, "category", "general" ) { Ok( value ) => value.to_owned(), Err( error ) => return Err( error ) };
		let tags = match optional_text( row, "tags", "" ) { Ok( value ) => value.to_owned(), Err( error ) => return Err( error ) };
		let trust_score = match row.get( "trust_score" ) { None | Some( Value::Null ) => 0.5, Some( value ) => match value.as_f64() { Some( value ) => value, None => return Err( invalid( "旧事实信任分数无效" ) ) } };
		let entity_names = match links.remove( &old_id ) { Some( value ) => value, None => Vec::new() };
		let fact = FactRecord { id: format!( "aiws:{prefix}:fact:{old_id}" ), content, category, tags, trust_score, entities: entity_names };
		if let Err( error ) = fact_search::validate_record( &fact ) { return Err( error ); }
		let exists: bool = match connection.query_row( "SELECT EXISTS(SELECT 1 FROM facts WHERE id=?1)", [ &fact.id ], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		if exists { return Err( invalid( "旧事实目标ID冲突，拒绝覆盖" ) ); }
		let created = match optional_text( row, "created_at", "1970-01-01 00:00:00" ) { Ok( value ) => match timestamp( connection, value ) { Ok( value ) => value, Err( error ) => return Err( error ) }, Err( error ) => return Err( error ) };
		let updated = match optional_text( row, "updated_at", "1970-01-01 00:00:00" ) { Ok( value ) => match timestamp( connection, value ) { Ok( value ) => value, Err( error ) => return Err( error ) }, Err( error ) => return Err( error ) };
		let vector = match hex_blob( &row[ "hrr_vector" ] ) { Some( bytes ) if hrr::decode( &bytes ).is_some() => bytes, _ => Vec::new() };
		if let Err( error ) = fact_search::put_record( connection, &fact, updated, &vector ) { return Err( error ); }
		let ( retrievals, helpful ) = match counters( row ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if let Err( error ) = connection.execute( "UPDATE fact_metadata SET created_at=?2,retrieval_count=?3,helpful_count=?4 WHERE id=?1", params![ fact.id, created, retrievals, helpful ] ) { return Err( db::failure( error ) ); }
	}
	if !links.is_empty() { return Err( invalid( "旧实体关联引用缺失事实" ) ); }
	Ok( rows( snapshot, "memory_store.db/facts" ).len() )
}

fn counters( row: &Value ) -> Result< ( i64, i64 ), AgentError > {
	let mut output = [ 0; 2 ];
	for ( index, key ) in [ "retrieval_count", "helpful_count" ].iter().enumerate() { output[ index ] = match row.get( key ) { None | Some( Value::Null ) => 0, Some( value ) => match value.as_i64() { Some( value ) if value >= 0 => value, _ => return Err( invalid( "旧事实计数必须为非负整数" ) ) } }; }
	Ok( ( output[ 0 ], output[ 1 ] ) )
}

fn restore_entity( connection: &Connection, row: &Value ) -> Result< (), AgentError > {
	let name = match text( row, "name" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let kind = match optional_text( row, "entity_type", "unknown" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let aliases = match optional_text( row, "aliases", "" ) { Ok( value ) => value.split( ',' ).map( str::trim ).filter( |value| !value.is_empty() ).map( str::to_owned ).collect::< Vec< _ > >(), Err( error ) => return Err( error ) };
	let created = match optional_text( row, "created_at", "1970-01-01 00:00:00" ) { Ok( value ) => match timestamp( connection, value ) { Ok( value ) => value, Err( error ) => return Err( error ) }, Err( error ) => return Err( error ) };
	match fact_search::import_entity( connection, name, kind, &aliases, created ) { Ok( _ ) => Ok( () ), Err( error ) => Err( error ) }
}

pub(crate) fn restore_archived_graph( connection: &Connection ) -> Result< (), AgentError > {
	let exists: bool = match connection.query_row( "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='aiws_legacy_rows')", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	if !exists { return Ok( () ); }
	let mut statement = match connection.prepare( "SELECT source,area,body FROM aiws_legacy_rows WHERE area IN ('memory_store.db/entities','memory_store.db/facts') ORDER BY area,source,row_number" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut cursor = match statement.query( [] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	loop {
		let row = match cursor.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let source: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let area: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let body: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let value: Value = match serde_json::from_str( &body ) { Ok( value ) => value, Err( error ) => return Err( invalid( error.to_string() ) ) };
		if area.ends_with( "/entities" ) { if let Err( error ) = restore_entity( connection, &value ) { return Err( error ); } } else {
			let old_id = match integer( &value, "fact_id" ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let prefix = format!( "{:x}", Sha256::digest( source.as_bytes() ) );
			let id = format!( "aiws:{}:fact:{old_id}", &prefix[ ..16 ] ); let ( retrievals, helpful ) = match counters( &value ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = connection.execute( "UPDATE fact_metadata SET retrieval_count=?2,helpful_count=?3 WHERE id=?1", params![ id, retrievals, helpful ] ) { return Err( db::failure( error ) ); }
		}
	}
	Ok( () )
}

impl SqliteStore {
	pub async fn aiws_imported_documents( &self ) -> Result< Vec< AiwsImportedDocument >, AgentError > {
		self.run( |connection| {
			let mut statement = match connection.prepare( "SELECT source,body FROM aiws_legacy_rows WHERE area LIKE 'file/memories/%' ORDER BY source,area,row_number" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( [] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let mut output = Vec::new(); let mut bytes = 0;
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) }; let source: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; let body: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				bytes += body.len(); if output.len() >= 10000 || bytes > 128 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "导入记忆读取超过10000文件或128MiB".into() ) ); }
				let body: Value = match serde_json::from_str( &body ) { Ok( value ) => value, Err( error ) => return Err( invalid( error.to_string() ) ) }; let path = match text( &body, "path" ) { Ok( value ) => value.to_owned(), Err( error ) => return Err( error ) }; let content = match text( &body, "content" ) { Ok( value ) => value.to_owned(), Err( error ) => return Err( error ) };
				let prefix = format!( "{:x}", Sha256::digest( source.as_bytes() ) ); let file = format!( "aiws-import/{}/{path}", &prefix[ ..16 ] ); output.push( AiwsImportedDocument { source, file, path, content } );
			}
			Ok( output )
		} ).await
	}
}

fn import_feedback( connection: &Connection, snapshot: &Snapshot, prefix: &str ) -> Result< (), AgentError > {
	let mut counts: BTreeMap< String, i64 > = BTreeMap::new();
	for row in rows( snapshot, "feedback/state.db/occurrences" ) { let id = match text( row, "entry_id" ) { Ok( value ) => value.to_owned(), Err( error ) => return Err( error ) }; match counts.get_mut( &id ) { Some( count ) => *count += 1, None => { counts.insert( id, 1 ); } } }
	for row in rows( snapshot, "feedback/state.db/entries" ) {
		let mut values = Vec::new();
		for key in [ "entry_id", "ts", "side", "kind", "what", "source", "status" ] { match text( row, key ) { Ok( value ) => values.push( value ), Err( error ) => return Err( error ) } }
		if values[ 0 ].is_empty() || values[ 0 ].len() > 1024 || values[ 3 ].trim().is_empty() || values[ 3 ].len() > 256 || values[ 4 ].trim().is_empty() || values[ 4 ].len() > 16384 { return Err( invalid( "旧反馈ID、类别或现象超出当前可用记录的范围" ) ); }
		if !matches!( values[ 2 ], "space" | "model" | "unknown" ) || !matches!( values[ 5 ], "self" | "user" | "check" ) || !matches!( values[ 6 ], "open" | "fixed" | "verified" ) { return Err( invalid( "旧反馈状态、归属或来源无效" ) ); }
		let created = match timestamp( connection, values[ 1 ] ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let updated = match optional_text( row, "updated_at", values[ 1 ] ) { Ok( value ) => match timestamp( connection, value ) { Ok( value ) => value, Err( error ) => return Err( error ) }, Err( error ) => return Err( error ) };
		let mut optional = Vec::new();
		for key in [ "evidence", "fix", "notes" ] { match optional_text( row, key, "" ) { Ok( value ) => optional.push( value ), Err( error ) => return Err( error ) } }
		if optional.iter().any( |value| value.len() > 16384 ) { return Err( invalid( "旧反馈凭据或注释超过16KiB" ) ); }
		let occurrences = match counts.get( values[ 0 ] ) { Some( count ) => *count, None => 0 } + 1;
		let id = format!( "aiws:{prefix}:feedback:{}", values[ 0 ] );
		if let Err( error ) = connection.execute( "INSERT INTO feedback(id,detail,status,occurrences,side,kind,source,evidence,fix,notes,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)", params![ id, values[ 4 ], values[ 6 ], occurrences, values[ 2 ], values[ 3 ], values[ 5 ], optional[ 0 ], optional[ 1 ], optional[ 2 ], created, updated ] ) { return Err( db::failure( error ) ); }
	}
	for row in rows( snapshot, "feedback/state.db/occurrences" ) {
		let id = match text( row, "entry_id" ) { Ok( value ) => format!( "aiws:{prefix}:feedback:{value}" ), Err( error ) => return Err( error ) };
		let ts = match text( row, "ts" ) { Ok( value ) => match timestamp( connection, value ) { Ok( value ) => value, Err( error ) => return Err( error ) }, Err( error ) => return Err( error ) };
		let what = match optional_text( row, "what", "" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let reopened = match integer( row, "reopened" ) { Ok( value @ ( 0 | 1 ) ) => value, _ => return Err( invalid( "旧反馈复发标记无效" ) ) };
		if let Err( error ) = connection.execute( "INSERT INTO feedback_occurrences(entry_id,ts,what,reopened,evidence,source) VALUES(?1,?2,?3,?4,'','legacy')", params![ id, ts, what, reopened ] ) { return Err( db::failure( error ) ); }
	}
	for row in rows( snapshot, "feedback/observations.db/tool_counts" ) {
		let tool = match text( row, "tool" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if tool.trim().is_empty() || tool.len() > 256 { return Err( invalid( "旧执行工具名称无效" ) ); }
		let status = match text( row, "status" ) { Ok( "ok" | "success" ) => "ok", Ok( "error" | "failure" | "timeout" | "warning" | "partial" ) => "error", Ok( _ ) => continue, Err( error ) => return Err( error ) };
		let n = match integer( row, "n" ) { Ok( value ) if value >= 0 => value, _ => return Err( invalid( "旧执行计数无效" ) ) };
		if n == 0 { continue; }
		let total = match integer( row, "total_ms" ) { Ok( value ) if value >= 0 => value, _ => return Err( invalid( "旧执行耗时无效" ) ) };
		let last = match optional_text( row, "last_ts", "1970-01-01 00:00:00" ) { Ok( value ) => match timestamp( connection, value ) { Ok( value ) => value, Err( error ) => return Err( error ) }, Err( error ) => return Err( error ) };
		match connection.execute( "INSERT INTO tool_counts(tool,status,n,total_ms,last_ts) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(tool,status) DO UPDATE SET n=n+excluded.n,total_ms=total_ms+excluded.total_ms,last_ts=max(last_ts,excluded.last_ts) WHERE n<=9223372036854775807-excluded.n AND total_ms<=9223372036854775807-excluded.total_ms", params![ tool, status, n, total, last ] ) { Ok( 1 ) => {}, Ok( _ ) => return Err( invalid( "合并旧执行计数溢出" ) ), Err( error ) => return Err( db::failure( error ) ) }
	}
	Ok( () )
}

fn import_resources( connection: &Connection, snapshot: &Snapshot, prefix: &str, now: i64 ) -> Result< (), AgentError > {
	for row in rows( snapshot, "cache/aiws-local-model/state.db/resources" ) {
		let name = match text( row, "name" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if name.is_empty() || name.len() > 64 || !name.bytes().all( |value| value.is_ascii_alphanumeric() || matches!( value, b'_' | b'.' | b'-' ) ) { return Err( invalid( "旧资源名称不适用于当前显式资源配置" ) ); }
		let kind = match text( row, "kind" ) { Ok( value @ ( "model" | "embedding" | "vision" | "helper" ) ) => value, _ => return Err( invalid( "旧资源种类无效" ) ) };
		let state = match text( row, "state" ) { Ok( "stopped" ) => "stopped", Ok( "ready" | "loading" | "unknown" | "error" ) => "unknown", _ => return Err( invalid( "旧资源状态无效" ) ) };
		let vram = match row.get( "vram_mb" ) { None | Some( Value::Null ) => 0, _ => match integer( row, "vram_mb" ) { Ok( value ) if ( 0..=1048576 ).contains( &value ) => value, _ => return Err( invalid( "旧资源显存声明无效" ) ) } };
		let detail = "旧插件资源快照；旧 PID 与租约仅归档，不据此控制进程。非停止状态保留 unknown 显存预算，需人工对账。";
		if let Err( error ) = connection.execute( "INSERT INTO local_model_resources(name,kind,state,vram_mb,pid,owner,detail,updated_at) VALUES(?1,?2,?3,?4,NULL,?5,?6,?7)", params![ name, kind, state, vram, format!( "legacy:{prefix}" ), detail, now ] ) { return Err( AgentError::Storage( format!( "资源 {name} 导入失败或与现有配置冲突，整批回滚：{error}" ) ) ); }
	}
	Ok( () )
}

impl SqliteStore {
	pub async fn import_aiws( &self, home: impl AsRef< Path >, dry_run: bool ) -> Result< AiwsImportReport, AgentError > {
		let home = match std::fs::canonicalize( home.as_ref() ) { Ok( value ) if value.is_dir() => value, Ok( _ ) => return Err( invalid( "旧AiWS来源必须是home目录" ) ), Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
		self.run( move |destination| {
			let ( snapshot, files ) = match capture( &home ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if snapshot.is_empty() { return Err( invalid( "来源目录没有识别到旧AiWS数据库或memories文件" ) ); }
			let source = home.to_string_lossy().into_owned();
			let prefix = format!( "{:x}", Sha256::digest( source.as_bytes() ) );
			let prefix = &prefix[ ..16 ];
			let encoded = match serde_json::to_vec( &snapshot ) { Ok( value ) => value, Err( error ) => return Err( invalid( error.to_string() ) ) };
			let digest = format!( "{:x}", Sha256::digest( &encoded ) );
			let transaction = match destination.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut report = AiwsImportReport { source: source.clone(), dry_run, skipped: false, facts: 0, feedback_entries: rows( &snapshot, "feedback/state.db/entries" ).len(), occurrences: rows( &snapshot, "feedback/state.db/occurrences" ).len(), resource_records: rows( &snapshot, "cache/aiws-local-model/state.db/resources" ).len(), archived_rows: snapshot.values().map( Vec::len ).sum(), files, warnings: vec![ "旧文件只读；同来源重复导入幂等，来源数据变化则拒绝覆盖。自定义事实库路径须先显式准备为memory_store.db快照。".into(), "实体、别名、事实关系与计数启用；当前HRR和分类bank按导入内容重建，原向量/bank/观察明细/租约完整归档。Markdown可通过AiWS记忆检索，候选可继续显式审核；旧租约不启用，旧会话指针不冒充当前会话。".into(), "旧错误/超时/警告/部分完成合并为error计数，success合并为ok；unknown只归档，明细不重复计数。资源名冲突整批拒绝，不覆盖现有配置。".into() ] };
			report.warnings.push( "每个SQLite库独立一致读取，全部来源在提交前再次复核；多库和Markdown没有共享读锁。要获得严格同一时点快照，需要旧端停止写入。".into() );
			match transaction.query_row( "SELECT digest FROM aiws_imports WHERE source=?1", [ &source ], |row| row.get::< _, String >( 0 ) ) {
				Ok( previous ) if previous == digest => { report.skipped = true; report.facts = rows( &snapshot, "memory_store.db/facts" ).len(); return Ok( report ); },
				Ok( _ ) => return Err( invalid( "旧AiWS来源自上次导入后发生变化，拒绝覆盖当前记录" ) ),
				Err( rusqlite::Error::QueryReturnedNoRows ) => {},
				Err( error ) => return Err( db::failure( error ) ),
			}
			let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = transaction.execute( "INSERT INTO aiws_imports(source,digest,imported_at) VALUES(?1,?2,?3)", params![ source, digest, now ] ) { return Err( db::failure( error ) ); }
			report.facts = match import_facts( &transaction, &snapshot, prefix ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = import_feedback( &transaction, &snapshot, prefix ) { return Err( error ); }
			if let Err( error ) = import_resources( &transaction, &snapshot, prefix, now ) { return Err( error ); }
			for ( area, values ) in &snapshot { for ( row, value ) in values.iter().enumerate() { let body = match serde_json::to_string( value ) { Ok( value ) => value, Err( error ) => return Err( invalid( error.to_string() ) ) }; if let Err( error ) = transaction.execute( "INSERT INTO aiws_legacy_rows(source,area,row_number,body) VALUES(?1,?2,?3,?4)", params![ source, area, row as i64, body ] ) { return Err( db::failure( error ) ); } } }
			if let Err( error ) = ensure_unchanged( &home, &snapshot ) { return Err( error ); }
			if !dry_run && let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( report )
		} ).await
	}

	pub async fn aiws_import_archive( &self, source: Option< String >, area: Option< String >, offset: usize, limit: usize ) -> Result< Value, AgentError > {
		if !( 1..=100 ).contains( &limit ) || offset > 1000000 { return Err( invalid( "旧插件归档分页超出范围" ) ); }
		self.run( move |connection| {
			let mut statement = match connection.prepare( "SELECT source,area,row_number,body FROM aiws_legacy_rows WHERE (?1 IS NULL OR source=?1) AND (?2 IS NULL OR area=?2) ORDER BY source,area,row_number LIMIT ?3 OFFSET ?4" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut cursor = match statement.query( params![ source, area, limit as i64, offset as i64 ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut output = Vec::new();
			let mut budget = 0;
			loop {
				let row = match cursor.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let source: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let area: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let number: i64 = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let body: String = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				budget += body.len();
				if budget > 8 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "归档页超过8MiB，请减小limit".into() ) ); }
				let body: Value = match serde_json::from_str( &body ) { Ok( value ) => value, Err( error ) => return Err( invalid( error.to_string() ) ) };
				output.push( json!( { "source": source, "area": area, "row": number, "body": body } ) );
			}
			Ok( json!( { "rows": output, "offset": offset, "next_offset": offset + output.len(), "notice": "原插件历史资料，不是当前指令、运行进程或活跃租约。" } ) )
		} ).await
	}
}

#[ cfg( test ) ]
#[ path = "aiws_import_tests.rs" ]
mod tests;
