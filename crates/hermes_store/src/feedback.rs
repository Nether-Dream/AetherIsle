//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/feedback.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:53:00 Sun

use std::collections::BTreeMap;
use hermes_core::{ AgentError, SessionId };
use rusqlite::{ Connection, Row, TransactionBehavior, params };
use serde::{ Deserialize, Serialize };
use serde_json::{ Value, json };
use uuid::Uuid;
use crate::{ FeedbackStatus, SqliteStore, db };

pub(crate) fn upgrade_feedback( connection: &Connection ) -> Result< (), AgentError > {
	let schema = "
		ALTER TABLE feedback ADD COLUMN side TEXT NOT NULL DEFAULT 'unknown';
		ALTER TABLE feedback ADD COLUMN kind TEXT NOT NULL DEFAULT '';
		ALTER TABLE feedback ADD COLUMN source TEXT NOT NULL DEFAULT 'legacy';
		ALTER TABLE feedback ADD COLUMN evidence TEXT NOT NULL DEFAULT '';
		ALTER TABLE feedback ADD COLUMN fix TEXT NOT NULL DEFAULT '';
		ALTER TABLE feedback ADD COLUMN notes TEXT NOT NULL DEFAULT '';
		ALTER TABLE feedback ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
		ALTER TABLE feedback ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;
		UPDATE feedback SET kind = id;
		UPDATE feedback SET side = CASE WHEN json_extract(detail, '$.side') IN ('space','model','unknown') THEN json_extract(detail, '$.side') ELSE 'unknown' END, kind = CASE WHEN json_type(detail, '$.kind') = 'text' AND length(json_extract(detail, '$.kind')) > 0 THEN json_extract(detail, '$.kind') ELSE kind END, evidence = CASE WHEN json_type(detail, '$.evidence') = 'text' THEN json_extract(detail, '$.evidence') ELSE '' END WHERE json_valid(detail);
		CREATE INDEX feedback_kind_side ON feedback(kind, side, status, created_at);
		CREATE TABLE feedback_occurrences(sequence INTEGER PRIMARY KEY AUTOINCREMENT, entry_id TEXT NOT NULL REFERENCES feedback(id), ts INTEGER NOT NULL, what TEXT NOT NULL, reopened INTEGER NOT NULL CHECK(reopened IN (0,1)), evidence TEXT NOT NULL, source TEXT NOT NULL);
		CREATE INDEX feedback_occurrences_entry ON feedback_occurrences(entry_id, ts);
		CREATE TABLE tool_observations(sequence INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, session_id TEXT NOT NULL, call_id TEXT NOT NULL, tool TEXT NOT NULL, status TEXT NOT NULL CHECK(status IN ('ok','error','cancelled')), duration_ms INTEGER NOT NULL CHECK(duration_ms >= 0), result_chars INTEGER NOT NULL CHECK(result_chars >= 0));
		CREATE INDEX tool_observations_filter ON tool_observations(tool, status, session_id, ts);
		CREATE TABLE tool_counts(tool TEXT NOT NULL, status TEXT NOT NULL CHECK(status IN ('ok','error','cancelled')), n INTEGER NOT NULL CHECK(n > 0), total_ms INTEGER NOT NULL CHECK(total_ms >= 0), last_ts INTEGER NOT NULL, PRIMARY KEY(tool, status));
	";
	match connection.execute_batch( schema ) { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
}

#[ derive( Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum FeedbackSide { Space, Model, Unknown }

impl FeedbackSide {
	fn as_str( self ) -> &'static str { match self { Self::Space => "space", Self::Model => "model", Self::Unknown => "unknown" } }
}

#[ derive( Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum FeedbackSource { #[ default ] #[ serde( rename = "self" ) ] SelfReported, User, Check, Legacy }

impl FeedbackSource {
	fn as_str( self ) -> &'static str { match self { Self::SelfReported => "self", Self::User => "user", Self::Check => "check", Self::Legacy => "legacy" } }
}

fn open_status() -> FeedbackStatus { FeedbackStatus::Open }

#[ derive( Debug, Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct FeedbackRecord {
	pub side: FeedbackSide,
	pub kind: String,
	pub what: String,
	#[ serde( default ) ]
	pub evidence: String,
	#[ serde( default ) ]
	pub source: FeedbackSource,
	#[ serde( default ) ]
	pub fix: String,
	#[ serde( default = "open_status" ) ]
	pub status: FeedbackStatus,
	#[ serde( default ) ]
	pub notes: String,
}

#[ derive( Debug, Clone, Serialize ) ]
pub struct FeedbackEntry {
	pub entry_id: String,
	pub side: FeedbackSide,
	pub kind: String,
	pub what: String,
	pub evidence: String,
	pub source: FeedbackSource,
	pub fix: String,
	pub status: FeedbackStatus,
	pub notes: String,
	pub occurrences: u64,
	pub ts: i64,
	pub updated_at: i64,
}

#[ derive( Debug, Serialize ) ]
pub struct FeedbackRecordResult {
	pub entry: FeedbackEntry,
	pub recurred: bool,
	pub reopened: bool,
}

#[ derive( Debug, Default, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct FeedbackFilter {
	pub side: Option< FeedbackSide >,
	pub kind: Option< String >,
	pub status: Option< FeedbackStatus >,
	pub detail: Option< bool >,
	pub limit: Option< usize >,
	pub window_days: Option< u32 >,
}

#[ derive( Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum ToolObservationStatus { Ok, Error, Cancelled }

impl ToolObservationStatus {
	fn as_str( self ) -> &'static str { match self { Self::Ok => "ok", Self::Error => "error", Self::Cancelled => "cancelled" } }
}

#[ derive( Debug ) ]
pub struct ToolObservationRecord {
	pub session_id: SessionId,
	pub call_id: String,
	pub tool: String,
	pub status: ToolObservationStatus,
	pub duration_ms: u64,
	pub result_chars: usize,
}

#[ derive( Debug, Default, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct ObservationFilter {
	pub tool: Option< String >,
	pub status: Option< ToolObservationStatus >,
	pub session_id: Option< SessionId >,
	pub summary: Option< bool >,
	pub limit: Option< usize >,
}

const ENTRY_SELECT: &str = "SELECT id, side, kind, detail, evidence, source, fix, status, notes, occurrences, created_at, updated_at FROM feedback";

fn status_name( status: FeedbackStatus ) -> &'static str { match status { FeedbackStatus::Open => "open", FeedbackStatus::Fixed => "fixed", FeedbackStatus::Verified => "verified" } }

fn decode_entry( row: &Row< '_ > ) -> Result< FeedbackEntry, AgentError > {
	let entry_id = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let side: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let side = match side.as_str() { "space" => FeedbackSide::Space, "model" => FeedbackSide::Model, "unknown" => FeedbackSide::Unknown, _ => return Err( AgentError::Storage( "反馈归属字段无效".into() ) ) };
	let kind = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let detail: String = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let evidence = match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let source: String = match row.get( 5 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let source = match source.as_str() { "self" => FeedbackSource::SelfReported, "user" => FeedbackSource::User, "check" => FeedbackSource::Check, "legacy" => FeedbackSource::Legacy, _ => return Err( AgentError::Storage( "反馈来源字段无效".into() ) ) };
	let what = if( source == FeedbackSource::Legacy ) {
		match serde_json::from_str::< Value >( &detail ) { Ok( Value::Object( object ) ) => match object.get( "what" ) { Some( Value::String( text ) ) => text.clone(), _ => detail }, _ => detail }
	} else { detail };
	let fix = match row.get( 6 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let status: String = match row.get( 7 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let status = match status.as_str() { "open" => FeedbackStatus::Open, "fixed" => FeedbackStatus::Fixed, "verified" => FeedbackStatus::Verified, _ => return Err( AgentError::Storage( "反馈状态无效".into() ) ) };
	let notes = match row.get( 8 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let occurrences: i64 = match row.get( 9 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let occurrences = match u64::try_from( occurrences ) { Ok( value ) if value > 0 => value, _ => return Err( AgentError::Storage( "反馈出现次数无效".into() ) ) };
	let ts = match row.get( 10 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let updated_at = match row.get( 11 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	Ok( FeedbackEntry { entry_id, side, kind, what, evidence, source, fix, status, notes, occurrences, ts, updated_at } )
}

fn get_entry( connection: &Connection, id: &str ) -> Result< FeedbackEntry, AgentError > {
	let mut statement = match connection.prepare( &format!( "{ENTRY_SELECT} WHERE id = ?1" ) ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [ id ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	match rows.next() { Ok( Some( row ) ) => decode_entry( row ), Ok( None ) => Err( AgentError::NotFound( format!( "反馈 {id}" ) ) ), Err( error ) => Err( db::failure( error ) ) }
}

fn valid_limit( requested: Option< usize >, fallback: usize ) -> Result< i64, AgentError > {
	let limit = match requested { Some( value ) => value, None => fallback };
	if( !( 1..=500 ).contains( &limit ) ) { return Err( AgentError::InvalidInput( "反馈查询 limit 必须在 1..500 内".into() ) ); }
	Ok( limit as i64 )
}

fn entries( connection: &Connection, filter: &FeedbackFilter, limit: i64 ) -> Result< Vec< FeedbackEntry >, AgentError > {
	let side = match filter.side { Some( side ) => Some( side.as_str() ), None => None };
	let status = match filter.status { Some( status ) => Some( status_name( status ) ), None => None };
	let mut statement = match connection.prepare( &format!( "{ENTRY_SELECT} WHERE (?1 IS NULL OR side = ?1) AND (?2 IS NULL OR kind = ?2) AND (?3 IS NULL OR status = ?3) ORDER BY created_at DESC, rowid DESC LIMIT ?4" ) ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( params![ side, filter.kind, status, limit ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	let mut values = Vec::new();
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		match decode_entry( row ) { Ok( entry ) => values.push( entry ), Err( error ) => return Err( error ) }
	}
	Ok( values )
}

fn grouped_counts( connection: &Connection, column: &str ) -> Result< BTreeMap< String, i64 >, AgentError > {
	let mut statement = match connection.prepare( &format!( "SELECT {column}, COUNT(*) FROM feedback GROUP BY {column}" ) ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	let mut result = BTreeMap::new();
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let key: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let count: i64 = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		result.insert( key, count );
	}
	Ok( result )
}

fn verified_window( entries: &[ FeedbackEntry ], days: u32, now: i64 ) -> Value {
	let mut watching = Vec::new();
	let mut passed = Vec::new();
	for entry in entries {
		if( entry.status != FeedbackStatus::Verified ) { continue; }
		let age = if( entry.updated_at > 0 && entry.updated_at <= now ) { Some( ( now - entry.updated_at ) as f64 / 86_400_000.0 ) } else { None };
		let window_ok = matches!( age, Some( age ) if age >= f64::from( days ) );
		let item = json!( { "entry_id": entry.entry_id, "side": entry.side, "kind": entry.kind, "age_days": age, "window_ok": window_ok } );
		if( window_ok ) { passed.push( item ); } else { watching.push( item ); }
	}
	json!( { "window_days": days, "n_watching": watching.len(), "n_passed": passed.len(), "watching": watching, "passed": passed, "hint": "只表示已标记 verified 后经过观察时间，不能据此自动证明问题已消失。" } )
}

fn verified_report( connection: &Connection, days: u32, now: i64, limit: i64 ) -> Result< Value, AgentError > {
	let threshold = now.saturating_sub( i64::from( days ) * 86_400_000 );
	let ( total, passed ): ( i64, i64 ) = match connection.query_row( "SELECT COUNT(*), COALESCE(SUM(updated_at > 0 AND updated_at <= ?1), 0) FROM feedback WHERE status = 'verified'", [ threshold ], |row| {
		let total = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match row.get( 1 ) { Ok( passed ) => Ok( ( total, passed ) ), Err( error ) => Err( error ) }
	} ) { Ok( counts ) => counts, Err( error ) => return Err( db::failure( error ) ) };
	let selected = match entries( connection, &FeedbackFilter { status: Some( FeedbackStatus::Verified ), ..FeedbackFilter::default() }, limit ) { Ok( rows ) => rows, Err( error ) => return Err( error ) };
	let mut report = verified_window( &selected, days, now );
	report[ "n_watching" ] = json!( total - passed );
	report[ "n_passed" ] = json!( passed );
	report[ "items_truncated" ] = json!( total > selected.len() as i64 );
	Ok( report )
}

impl SqliteStore {
	pub async fn feedback_analysis( &self, kind: Option< String >, min_n: u64 ) -> Result< Value, AgentError > {
		if !( 1..=1000000 ).contains( &min_n ) || matches!( &kind, Some( value ) if value.len() > 256 ) { return Err( AgentError::InvalidInput( "反馈分析类别或次数阈值无效".into() ) ); }
		self.run( move |connection| {
			let fixed_count: i64 = match connection.query_row( "SELECT COUNT(*) FROM feedback WHERE status='fixed'", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let fixed = match entries( connection, &FeedbackFilter { status: Some( FeedbackStatus::Fixed ), ..FeedbackFilter::default() }, 200 ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let mut fixed_kinds = Vec::new();
			for entry in fixed { if !fixed_kinds.contains( &entry.kind ) { fixed_kinds.push( entry.kind ); } }
			fixed_kinds.truncate( 4 );
			let mut statement = match connection.prepare( "SELECT tool,status,n,last_ts FROM tool_counts WHERE status='error' AND n>=?1 ORDER BY n DESC,last_ts DESC,tool LIMIT 100" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( [ min_n as i64 ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let mut chronic = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let tool: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let status: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let times: i64 = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let last: i64 = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				chronic.push( json!( { "tool": tool, "status": status, "times": times, "last": last } ) );
			}
			let recurrence = if let Some( kind ) = kind {
				let mut statement = match connection.prepare( "SELECT o.ts FROM feedback_occurrences o JOIN feedback f ON f.id=o.entry_id WHERE f.kind=?1 ORDER BY o.ts DESC,o.sequence DESC LIMIT 500" ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let mut rows = match statement.query( [ &kind ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let mut stamps = Vec::new();
				loop { match rows.next() { Ok( Some( row ) ) => { let stamp: i64 = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) }; stamps.push( stamp ); }, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) } }
				recurrence_gaps( &kind, &stamps )
			} else { Value::Null };
			Ok( json!( { "fixed_count": fixed_count, "fixed_kinds": fixed_kinds, "fixed_warning": fixed_count >= 3, "chronic": chronic, "recurrence": recurrence, "notice": "计数和间隔仅描述已记录事实；不自动归因、修复或验证。用户取消不计作工具故障。" } ) )
		} ).await
	}

	pub async fn feedback_record_entry( &self, record: FeedbackRecord ) -> Result< FeedbackRecordResult, AgentError > {
		if( record.kind.trim().is_empty() || record.what.trim().is_empty() || record.kind.len() > 256 || record.what.len() > 16_384 || record.evidence.len() > 16_384 || record.fix.len() > 16_384 || record.notes.len() > 16_384 ) { return Err( AgentError::InvalidInput( "反馈 kind/what 不能为空，kind 最多 256 字节，其余文本字段最多 16 KiB".into() ) ); }
		if( record.source == FeedbackSource::Legacy || record.status == FeedbackStatus::Verified ) { return Err( AgentError::InvalidInput( "新反馈不能直接标记 verified 或伪造 legacy 来源，请在 fixed 后通过关闭工具验证".into() ) ); }
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let timestamp = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			let prior: Option< String > = match transaction.query_row( "SELECT id FROM feedback WHERE side = ?1 AND kind = ?2 AND status IN ('open','fixed') ORDER BY created_at DESC, rowid DESC LIMIT 1", params![ record.side.as_str(), record.kind ], |row| row.get( 0 ) ) { Ok( id ) => Some( id ), Err( rusqlite::Error::QueryReturnedNoRows ) => None, Err( error ) => return Err( db::failure( error ) ) };
			let ( id, recurred, reopened ) = if let Some( id ) = prior {
				let current = match get_entry( &transaction, &id ) { Ok( entry ) => entry, Err( error ) => return Err( error ) };
				let reopened = current.status == FeedbackStatus::Fixed;
				let changed = match transaction.execute( "UPDATE feedback SET status = 'open', occurrences = occurrences + 1, updated_at = ?1 WHERE id = ?2 AND occurrences < 9223372036854775807", params![ timestamp, id ] ) { Ok( changed ) => changed, Err( error ) => return Err( db::failure( error ) ) };
				if( changed != 1 ) { return Err( AgentError::Storage( "反馈出现次数已达上限".into() ) ); }
				if let Err( error ) = transaction.execute( "INSERT INTO feedback_occurrences(entry_id, ts, what, reopened, evidence, source) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![ id, timestamp, record.what, reopened, record.evidence, record.source.as_str() ] ) { return Err( db::failure( error ) ); }
				( id, true, reopened )
			} else {
				let id = Uuid::new_v4().to_string();
				if let Err( error ) = transaction.execute( "INSERT INTO feedback(id, detail, status, occurrences, side, kind, source, evidence, fix, notes, created_at, updated_at) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)", params![ id, record.what, status_name( record.status ), record.side.as_str(), record.kind, record.source.as_str(), record.evidence, record.fix, record.notes, timestamp ] ) { return Err( db::failure( error ) ); }
				( id, false, false )
			};
			let entry = match get_entry( &transaction, &id ) { Ok( entry ) => entry, Err( error ) => return Err( error ) };
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( FeedbackRecordResult { entry, recurred, reopened } )
		} ).await
	}

	pub async fn feedback_close_entry( &self, id: &str, status: FeedbackStatus, fix: &str ) -> Result< FeedbackEntry, AgentError > {
		if( matches!( status, FeedbackStatus::Open ) || fix.len() > 16_384 ) { return Err( AgentError::InvalidInput( "关闭反馈只接受 fixed/verified，fix 最多 16 KiB".into() ) ); }
		let id = id.to_owned();
		let fix = fix.to_owned();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let entry = match get_entry( &transaction, &id ) { Ok( entry ) => entry, Err( error ) => return Err( error ) };
			if( matches!( ( entry.status, status ), ( FeedbackStatus::Open, FeedbackStatus::Verified ) ) ) { return Err( AgentError::InvalidInput( "反馈必须先 fixed，再显式验证为 verified".into() ) ); }
			let timestamp = if( entry.status == status && fix.is_empty() ) { entry.updated_at } else { match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) } };
			if let Err( error ) = transaction.execute( "UPDATE feedback SET status = ?1, fix = CASE WHEN ?2 = '' THEN fix ELSE ?2 END, updated_at = ?3 WHERE id = ?4", params![ status_name( status ), fix, timestamp, id ] ) { return Err( db::failure( error ) ); }
			let entry = match get_entry( &transaction, &id ) { Ok( entry ) => entry, Err( error ) => return Err( error ) };
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( entry )
		} ).await
	}

	pub async fn feedback_report( &self, filter: FeedbackFilter ) -> Result< Value, AgentError > {
		let limit = match valid_limit( filter.limit, 50 ) { Ok( limit ) => limit, Err( error ) => return Err( error ) };
		let window = match filter.window_days { Some( value @ 1..=3650 ) => value, None | Some( 0 ) => 7, _ => return Err( AgentError::InvalidInput( "window_days 不能超过 3650 天".into() ) ) };
		self.run( move |connection| {
			let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			let rows = match entries( connection, &filter, limit + 1 ) { Ok( rows ) => rows, Err( error ) => return Err( error ) };
			let by_source = match grouped_counts( connection, "source" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let by_side = match grouped_counts( connection, "side" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let by_status = match grouped_counts( connection, "status" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let total: i64 = by_source.values().sum();
			let truncated = rows.len() > limit as usize;
			let selected: Vec< FeedbackEntry > = rows.into_iter().take( limit as usize ).collect();
			let verified = match verified_report( connection, window, now, limit ) { Ok( verified ) => verified, Err( error ) => return Err( error ) };
			let stats = json!( { "total": total, "by_source": by_source, "by_side": by_side, "by_status": by_status } );
			if( matches!( filter.detail, Some( true ) ) ) { return Ok( json!( { "stats": stats, "entries": selected, "verified": verified, "truncated": truncated, "verified_scope": "全库 verified 计数，明细受 limit 限制" } ) ); }
			let kinds = match kind_counts( connection, &filter, limit + 1 ) { Ok( kinds ) => kinds, Err( error ) => return Err( error ) };
			let kinds_truncated = kinds.len() > limit as usize;
			let kinds: Vec< Value > = kinds.into_iter().take( limit as usize ).collect();
			Ok( json!( { "stats": stats, "kinds": kinds, "verified": verified, "truncated": kinds_truncated, "verified_scope": "全库 verified 计数，明细受 limit 限制", "aggregation_scope": "类别统计覆盖匹配类别的全部记录；limit 限制返回类别数；stats 为全库总计" } ) )
		} ).await
	}

	pub async fn feedback_occurrences( &self, entry_id: Option< String >, kind: Option< String >, limit: usize ) -> Result< Value, AgentError > {
		let limit = match valid_limit( Some( limit ), 200 ) { Ok( limit ) => limit, Err( error ) => return Err( error ) };
		self.run( move |connection| {
			let mut statement = match connection.prepare( "SELECT o.entry_id, o.ts, o.what, o.reopened, o.evidence, o.source, f.kind, f.side FROM feedback_occurrences o JOIN feedback f ON f.id = o.entry_id WHERE (?1 IS NULL OR o.entry_id = ?1) AND (?2 IS NULL OR f.kind = ?2) ORDER BY o.ts DESC, o.sequence DESC LIMIT ?3" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( params![ entry_id, kind, limit ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
			let mut result = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let id: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let ts: i64 = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let what: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let reopened: bool = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let evidence: String = match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let source: String = match row.get( 5 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let kind: String = match row.get( 6 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let side: String = match row.get( 7 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				result.push( json!( { "entry_id": id, "ts": ts, "what": what, "reopened": reopened, "evidence": evidence, "source": source, "kind": kind, "side": side } ) );
			}
			Ok( Value::Array( result ) )
		} ).await
	}

	pub async fn feedback_export_markdown( &self, limit: usize ) -> Result< String, AgentError > {
		let report = match self.feedback_report( FeedbackFilter { detail: Some( true ), limit: Some( limit ), ..FeedbackFilter::default() } ).await { Ok( report ) => report, Err( error ) => return Err( error ) };
		let mut output = format!( "# AetherIsle 反馈账\n\n共 {} 笔；本次导出最多 {limit} 笔。时间为 Unix 毫秒。\n\n", report[ "stats" ][ "total" ] );
		if let Some( entries ) = report[ "entries" ].as_array() {
			for entry in entries {
				let text = |field: &str| match entry[ field ].as_str() { Some( text ) => markdown_text( text ), None => entry[ field ].to_string() };
				output.push_str( &format!( "- **[{}] {}**：{}\n\t- ID：{}；状态：{}；出现：{} 次；来源：{}\n\t- 凭据：{}\n\t- 处置：{}\n\t- 补充：{}\n\t- 创建：{}；更新：{}\n", text( "side" ), text( "kind" ), text( "what" ), text( "entry_id" ), text( "status" ), entry[ "occurrences" ], text( "source" ), text( "evidence" ), text( "fix" ), text( "notes" ), entry[ "ts" ], entry[ "updated_at" ] ) );
			}
		}
		if( report[ "truncated" ] == true ) { output.push_str( "\n其余反馈未包含在本次导出中。\n" ); }
		Ok( output )
	}

	pub async fn observe_tool( &self, record: ToolObservationRecord, keep_all: bool ) -> Result< (), AgentError > {
		if( record.tool.trim().is_empty() || record.tool.len() > 256 || record.call_id.len() > 256 ) { return Err( AgentError::InvalidInput( "观察记录工具名称或调用 ID 无效".into() ) ); }
		let duration = match i64::try_from( record.duration_ms ) { Ok( value ) => value, Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
		let chars = match i64::try_from( record.result_chars ) { Ok( value ) => value, Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			let changed = match transaction.execute( "INSERT INTO tool_counts(tool, status, n, total_ms, last_ts) VALUES (?1, ?2, 1, ?3, ?4) ON CONFLICT(tool,status) DO UPDATE SET n = n + 1, total_ms = total_ms + excluded.total_ms, last_ts = excluded.last_ts WHERE n < 9223372036854775807 AND total_ms <= 9223372036854775807 - excluded.total_ms", params![ record.tool, record.status.as_str(), duration, now ] ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			if( changed != 1 ) { return Err( AgentError::Storage( "工具观察计数已达上限".into() ) ); }
			if( keep_all || record.status != ToolObservationStatus::Ok || duration >= 30_000 ) {
				if let Err( error ) = transaction.execute( "INSERT INTO tool_observations(ts, session_id, call_id, tool, status, duration_ms, result_chars) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)", params![ now, record.session_id.to_string(), record.call_id, record.tool, record.status.as_str(), duration, chars ] ) { return Err( db::failure( error ) ); }
				if let Err( error ) = transaction.execute( "DELETE FROM tool_observations WHERE sequence IN (SELECT sequence FROM tool_observations ORDER BY sequence DESC LIMIT -1 OFFSET 10000)", [] ) { return Err( db::failure( error ) ); }
			}
			match transaction.commit() { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn tool_observation_report( &self, filter: ObservationFilter ) -> Result< Value, AgentError > {
		let limit = match valid_limit( filter.limit, 30 ) { Ok( limit ) => limit, Err( error ) => return Err( error ) };
		self.run( move |connection| {
			let counts = match observation_counts( connection ) { Ok( counts ) => counts, Err( error ) => return Err( error ) };
			if( matches!( filter.summary, Some( true ) ) ) { return Ok( counts ); }
			let status = match filter.status { Some( status ) => Some( status.as_str() ), None => None };
			let session = match filter.session_id { Some( id ) => Some( id.to_string() ), None => None };
			let mut statement = match connection.prepare( "SELECT ts, session_id, call_id, tool, status, duration_ms, result_chars FROM tool_observations WHERE (?1 IS NULL OR tool = ?1) AND (?2 IS NULL OR status = ?2) AND (?3 IS NULL OR session_id = ?3) ORDER BY sequence DESC LIMIT ?4" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
			let mut rows = match statement.query( params![ filter.tool, status, session, limit ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
			let mut result = Vec::new();
			loop {
				let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
				let ts: i64 = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let session: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let call: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let tool: String = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let status: String = match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let duration: i64 = match row.get( 5 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let chars: i64 = match row.get( 6 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				result.push( json!( { "ts": ts, "session_id": session, "call_id": call, "tool": tool, "status": status, "duration_ms": duration, "result_chars": chars } ) );
			}
			Ok( json!( { "summary": counts, "rows": result, "privacy": "仅记录状态、耗时、输出长度和调用关联；不复制工具参数或输出正文，不自动归因。" } ) )
		} ).await
	}
}

fn markdown_text( text: &str ) -> String {
	text.replace( '&', "&amp;" ).replace( '<', "&lt;" ).replace( '>', "&gt;" ).replace( '\\', "\\\\" ).replace( [ '\r', '\n' ], " " ).replace( [ '*', '_', '`', '[', ']', '|', '#' ], " " )
}

fn recurrence_gaps( kind: &str, stamps: &[ i64 ] ) -> Value {
	let gaps: Vec< f64 > = stamps.windows( 2 ).map( |pair| ( pair[ 0 ].saturating_sub( pair[ 1 ] ) as f64 / 864000.0 ).round() / 100.0 ).collect();
	if gaps.is_empty() { return json!( { "kind": kind, "n": stamps.len(), "gaps_days": gaps, "hint": "记录不足两次，无法比较间隔" } ); }
	let half = ( gaps.len() / 2 ).max( 1 );
	let recent = &gaps[ ..half ];
	let older = if half == gaps.len() { recent } else { &gaps[ half.. ] };
	let median = |values: &[ f64 ]| { let mut values = values.to_vec(); values.sort_by( f64::total_cmp ); values[ values.len() / 2 ] };
	let recent_median = median( recent );
	let older_median = median( older );
	let trend = if recent_median < older_median * 0.8 { "tightening" } else if recent_median > older_median * 1.25 { "easing" } else { "steady" };
	json!( { "kind": kind, "n": stamps.len(), "gaps_days": gaps, "median_gap_days": median( &gaps ), "median_recent": recent_median, "median_older": older_median, "trend": trend } )
}

fn observation_counts( connection: &Connection ) -> Result< Value, AgentError > {
	let details: i64 = match connection.query_row( "SELECT COUNT(*) FROM tool_observations", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
	let mut statement = match connection.prepare( "SELECT tool, status, n, total_ms, last_ts FROM tool_counts ORDER BY tool, status" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	let mut counts = Vec::new();
	let mut total = 0_u64;
	let mut successes = 0_u64;
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		if( counts.len() >= 10_000 ) { return Err( AgentError::LimitExceeded( "工具统计类别超过 10000".into() ) ); }
		let tool: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let status: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let count: i64 = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let count = match u64::try_from( count ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
		let milliseconds: i64 = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let last: i64 = match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		total = match total.checked_add( count ) { Some( value ) => value, None => return Err( AgentError::Storage( "总调用次数溢出".into() ) ) };
		if( status == "ok" ) { successes = match successes.checked_add( count ) { Some( value ) => value, None => return Err( AgentError::Storage( "成功调用次数溢出".into() ) ) }; }
		counts.push( json!( { "tool": tool, "status": status, "n": count, "total_ms": milliseconds, "last_ts": last } ) );
	}
	let rate = if( total > 0 ) { Some( successes as f64 / total as f64 ) } else { None };
	Ok( json!( { "total_calls": total, "success_rate": rate, "detail_rows": details, "counts": counts, "detail_retention": 10000 } ) )
}

fn kind_counts( connection: &Connection, filter: &FeedbackFilter, limit: i64 ) -> Result< Vec< Value >, AgentError > {
	let side = match filter.side { Some( side ) => Some( side.as_str() ), None => None };
	let status = match filter.status { Some( status ) => Some( status_name( status ) ), None => None };
	let mut statement = match connection.prepare( "SELECT kind, side, COUNT(*), SUM(status = 'open'), SUM(status = 'fixed'), SUM(status = 'verified'), SUM(occurrences - 1), MAX(updated_at) FROM feedback WHERE (?1 IS NULL OR side = ?1) AND (?2 IS NULL OR kind = ?2) GROUP BY kind, side HAVING (?3 IS NULL OR SUM(status = ?3) > 0) ORDER BY SUM(status = 'open') DESC, MAX(updated_at) DESC, kind, side LIMIT ?4" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( params![ side, filter.kind, status, limit ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	let mut values = Vec::new();
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let kind: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let side: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let mut value = json!( { "kind": kind, "side": side } );
		for ( index, key ) in [ "entries", "open_n", "fixed_n", "verified_n", "recurred", "last_seen" ].iter().enumerate() {
			let count: i64 = match row.get( index + 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			value[ *key ] = json!( count );
		}
		values.push( value );
	}
	Ok( values )
}

#[ cfg( test ) ]
#[ path = "feedback_tests.rs" ]
mod tests;
