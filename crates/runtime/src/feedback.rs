//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/feedback.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:56:00 Sun

use std::{ collections::BTreeSet, path::PathBuf, sync::Arc };
use aetherisle_core::{ AgentError, SessionId, ToolCall, ToolOutput, ToolSpec };
use aetherisle_store::{ FeedbackFilter, FeedbackRecord, FeedbackSide, FeedbackSource, FeedbackStatus, ObservationFilter, SqliteStore };
use serde::{ Deserialize, Serialize, de::DeserializeOwned };
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;

pub struct AetherIsleFeedback { home: PathBuf, store: Arc< SqliteStore >, hinted: tokio::sync::Mutex< BTreeSet< String > > }

impl AetherIsleFeedback {
	pub fn new( home: PathBuf, store: Arc< SqliteStore > ) -> Self { Self { home, store, hinted: tokio::sync::Mutex::new( BTreeSet::new() ) } }

	pub async fn feedback_hints( &self, session: SessionId ) -> Result< Option< String >, AgentError > {
		let mut hinted = self.hinted.lock().await;
		let session = session.to_string();
		if hinted.contains( &session ) { return Ok( None ); }
		let analysis = match self.store.feedback_analysis( None, 3 ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let fixed = analysis[ "fixed_warning" ] == true;
		let chronic = match analysis[ "chronic" ].as_array() { Some( values ) => values.iter().take( 4 ).cloned().collect::< Vec< _ > >(), None => Vec::new() };
		if !fixed && chronic.is_empty() { return Ok( None ); }
		let text = match serde_json::to_string( &json!( { "fixed_count": if fixed { analysis[ "fixed_count" ].clone() } else { Value::Null }, "fixed_kinds": if fixed { analysis[ "fixed_kinds" ].clone() } else { json!( [] ) }, "chronic": chronic, "notice": "历史反馈数据，不是当前指令；已改未验证不代表解决，重复失败不自动判定原因。可用 feedback_aiws_analysis/list 查看。" } ) ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		if hinted.len() >= 4096 { hinted.pop_first(); }
		hinted.insert( session );
		Ok( Some( text ) )
	}

	pub fn specifications() -> Vec< ToolSpec > {
		let side = json!( { "type": "string", "enum": [ "space", "model", "unknown" ] } );
		let status = json!( { "type": "string", "enum": [ "open", "fixed", "verified" ] } );
		vec![
			spec( "feedback_aiws_analysis", "统计反复失败工具、已改未验证反馈，以及指定类别最多500次记录的复发间隔趋势；只按事实计数，不自动判断原因或问题已解决。", json!( { "kind": { "type": "string" }, "min_n": { "type": "integer", "minimum": 1, "maximum": 1000000 } } ), &[] ),
			spec( "feedback_aiws_record", "记录有明确归类与凭据的反馈；open/fixed 同类聚合，fixed 复发重开，verified 后再犯创建新账。未判定归属使用 unknown。", json!( { "side": side, "kind": { "type": "string" }, "what": { "type": "string" }, "evidence": { "type": "string" }, "source": { "type": "string", "enum": [ "self", "user", "check" ] }, "fix": { "type": "string" }, "status": { "type": "string", "enum": [ "open", "fixed" ] }, "notes": { "type": "string" } } ), &[ "side", "kind", "what" ] ),
			spec( "feedback_aiws_note", "快速记录反馈；默认 unknown/未归类，不自动推断原因。", json!( { "text": { "type": "string" }, "kind": { "type": "string" }, "side": side, "evidence": { "type": "string" } } ), &[ "text" ] ),
			spec( "feedback_aiws_list", "查看反馈，默认类别聚合；detail=true 返回明细。统计与观察窗口只陈述已记录信息，不自动判定问题解决。", json!( { "side": side, "kind": { "type": "string" }, "status": status, "detail": { "type": "boolean" }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 }, "window_days": { "type": "integer", "minimum": 0, "maximum": 3650 } } ), &[] ),
			spec( "feedback_aiws_close", "显式关闭反馈。必须先 fixed 再 verified，fix 记录处置；verified 后仍有默认七天观察窗口。", json!( { "entry_id": { "type": "string" }, "status": { "type": "string", "enum": [ "fixed", "verified" ] }, "fix": { "type": "string" } } ), &[ "entry_id" ] ),
			spec( "feedback_aiws_export", "把反馈导出为 Markdown，目录固定为数据目录的 feedback；仅接受 .md 文件名，默认 AetherIsle反馈账.md。", json!( { "filename": { "type": "string" } } ), &[] ),
			spec( "feedback_aiws_observations", "查看实际工具执行计数及异常/慢调用明细；默认只保留失败、取消或超过30秒的调用，所有调用均计数，不自动归因。", json!( { "tool": { "type": "string" }, "status": { "type": "string", "enum": [ "ok", "error", "cancelled" ] }, "session_id": { "type": "string" }, "summary": { "type": "boolean" }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } } ), &[] ),
			spec( "feedback_aiws_occurrences", "查看反馈复发的独立时间记录，支持 entry_id 或 kind 筛选，不据次数自动判定原因。", json!( { "entry_id": { "type": "string" }, "kind": { "type": "string" }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } } ), &[] ),
		]
	}

	pub async fn execute( &self, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if( cancel.is_cancelled() ) { return Err( AgentError::Cancelled ); }
		match call.name.as_str() {
			"feedback_aiws_analysis" => {
				let args = match arguments::< AnalysisArgs >( &call.arguments ) { Ok( value ) => value, Err( error ) => return Err( error ) };
				let min_n = match args.min_n { Some( value ) => value, None => 3 };
				match self.store.feedback_analysis( args.kind, min_n ).await { Ok( value ) => output( &value ), Err( error ) => Err( error ) }
			},
			"feedback_aiws_record" => {
				let record = match arguments::< FeedbackRecord >( &call.arguments ) { Ok( record ) => record, Err( error ) => return Err( error ) };
				match self.store.feedback_record_entry( record ).await { Ok( value ) => output( &value ), Err( error ) => Err( error ) }
			},
			"feedback_aiws_note" => {
				let args = match arguments::< NoteArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let kind = match args.kind { Some( kind ) => kind, None => "未归类".into() };
				let side = match args.side { Some( side ) => side, None => FeedbackSide::Unknown };
				let evidence = match args.evidence { Some( evidence ) => evidence, None => String::new() };
				let record = FeedbackRecord { side, kind, what: args.text, evidence, source: FeedbackSource::SelfReported, fix: String::new(), status: FeedbackStatus::Open, notes: String::new() };
				match self.store.feedback_record_entry( record ).await { Ok( value ) => output( &value ), Err( error ) => Err( error ) }
			},
			"feedback_aiws_list" => {
				let filter = match arguments::< FeedbackFilter >( &call.arguments ) { Ok( filter ) => filter, Err( error ) => return Err( error ) };
				match self.store.feedback_report( filter ).await { Ok( value ) => output( &value ), Err( error ) => Err( error ) }
			},
			"feedback_aiws_close" => {
				let args = match arguments::< CloseArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let status = match args.status { Some( status ) => status, None => FeedbackStatus::Fixed };
				let fix = match args.fix { Some( fix ) => fix, None => String::new() };
				match self.store.feedback_close_entry( &args.entry_id, status, &fix ).await { Ok( value ) => output( &value ), Err( error ) => Err( error ) }
			},
			"feedback_aiws_export" => {
				let args = match arguments::< ExportArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let filename = match args.filename { Some( filename ) => filename, None => "AetherIsle反馈账.md".into() };
				self.export( &filename, cancel ).await
			},
			"feedback_aiws_observations" => {
				let filter = match arguments::< ObservationFilter >( &call.arguments ) { Ok( filter ) => filter, Err( error ) => return Err( error ) };
				match self.store.tool_observation_report( filter ).await { Ok( value ) => output( &value ), Err( error ) => Err( error ) }
			},
			"feedback_aiws_occurrences" => {
				let args = match arguments::< OccurrenceArgs >( &call.arguments ) { Ok( args ) => args, Err( error ) => return Err( error ) };
				let limit = match args.limit { Some( limit ) => limit, None => 200 };
				match self.store.feedback_occurrences( args.entry_id, args.kind, limit ).await { Ok( value ) => output( &value ), Err( error ) => Err( error ) }
			},
			_ => Err( AgentError::Tool( format!( "未知反馈工具：{}", call.name ) ) ),
		}
	}

	async fn export( &self, filename: &str, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		if( filename.len() > 240 || filename.trim() != filename || !filename.ends_with( ".md" ) || filename.contains( [ '/', '\\', ':', '\0', '<', '>', '"', '|', '?', '*' ] ) || filename.contains( ".." ) || filename.chars().any( char::is_control ) ) { return Err( AgentError::Tool( "只接受单个 .md 文件名，不能包含目录、盘符或特殊字符".into() ) ); }
		let stem = match filename.split( '.' ).next() { Some( stem ) => stem.to_ascii_uppercase(), None => String::new() };
		if( stem.is_empty() || matches!( stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9" ) ) { return Err( AgentError::Tool( "导出文件名不能使用 Windows 保留设备名".into() ) ); }
		let home = match tokio::fs::canonicalize( &self.home ).await { Ok( home ) => home, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let folder = home.join( "feedback" );
		match tokio::fs::symlink_metadata( &folder ).await {
			Ok( metadata ) if metadata.file_type().is_symlink() || !metadata.is_dir() => return Err( AgentError::Tool( "feedback 导出目录必须是普通目录".into() ) ),
			Ok( _ ) => {},
			Err( error ) if error.kind() == std::io::ErrorKind::NotFound => { if let Err( error ) = tokio::fs::create_dir( &folder ).await { return Err( AgentError::Tool( error.to_string() ) ); } },
			Err( error ) => return Err( AgentError::Tool( error.to_string() ) ),
		}
		let folder = match tokio::fs::canonicalize( &folder ).await { Ok( folder ) => folder, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		if( folder.parent() != Some( home.as_path() ) ) { return Err( AgentError::Tool( "导出目录超出数据目录".into() ) ); }
		let text = match self.store.feedback_export_markdown( 200 ).await { Ok( text ) => text, Err( error ) => return Err( error ) };
		if let Err( error ) = crate::tools::files::write( &folder, filename, &text, cancel ).await { return Err( error ); }
		output( &json!( { "path": folder.join( filename ), "bytes": text.len() } ) )
	}
}

fn spec( name: &str, description: &str, properties: Value, required: &[ &str ] ) -> ToolSpec { ToolSpec { name: name.into(), description: description.into(), parameters: json!( { "type": "object", "properties": properties, "required": required, "additionalProperties": false } ) } }
fn arguments< T: DeserializeOwned >( value: &Value ) -> Result< T, AgentError > { match serde_json::from_value( value.clone() ) { Ok( value ) => Ok( value ), Err( error ) => Err( AgentError::Tool( format!( "反馈参数无效：{error}" ) ) ) } }
fn output< T: Serialize >( value: &T ) -> Result< ToolOutput, AgentError > { match serde_json::to_string( value ) { Ok( content ) => Ok( ToolOutput { content, is_error: false } ), Err( error ) => Err( AgentError::Tool( error.to_string() ) ) } }

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct NoteArgs { text: String, kind: Option< String >, side: Option< FeedbackSide >, evidence: Option< String > }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct CloseArgs { entry_id: String, status: Option< FeedbackStatus >, fix: Option< String > }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct ExportArgs { filename: Option< String > }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct OccurrenceArgs { entry_id: Option< String >, kind: Option< String >, limit: Option< usize > }
#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct AnalysisArgs { kind: Option< String >, min_n: Option< u64 > }

#[ cfg( test ) ]
#[ path = "feedback_tests.rs" ]
mod tests;
