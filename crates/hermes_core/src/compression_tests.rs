//! ::  Project Path  ->  HermesAgent :: crates/hermes_core/src/compression_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:53:00 Sun

use super::*;
use tokio::sync::Mutex;
use crate::ToolCall;

#[ test ]
fn document_text_is_budgeted_but_not_copied_to_summary_requests() {
	let files = vec![ InputAttachment::Text { name: "notes.md".into(), data: "binary-private".into(), text: "正文".repeat( 3000 ) } ];
	let messages = vec![ Message::UserRich { content: "原问题".into(), attachments: files } ];
	let projected = summary_projection( &messages );
	assert!( projected[0].text().contains( "notes.md" ) );
	assert!( !projected[0].text().contains( "正文" ) && !projected[0].text().contains( "binary-private" ) );
	assert!( matches!( estimate_request( &messages, &[] ), Ok( count ) if count >= 6000 ) );
}

#[ test ]
fn rich_summary_excludes_binary_and_reasoning_but_budget_counts_them() {
	let messages = vec![ Message::UserRich { content: "附件问题".into(), attachments: vec![ InputAttachment::Image { mime_type: "image/png".into(), data: "binary-sentinel".repeat( 1000 ) } ] }, Message::AssistantRich { content: "可见答案".into(), tool_calls: Vec::new(), reasoning: vec![ crate::ReasoningBlock::Plain { text: "private-thinking-sentinel".repeat( 1000 ) } ] } ];
	let projected = summary_projection( &messages );
	let serialized = match serde_json::to_string( &projected ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	assert!( serialized.contains( "附件问题" ) && serialized.contains( "可见答案" ) && serialized.contains( "image/png" ) );
	assert!( !serialized.contains( "binary-sentinel" ) && !serialized.contains( "private-thinking-sentinel" ) );
	let full = match estimate_request( &messages, &[] ) { Ok( tokens ) => tokens, Err( error ) => panic!( "{error}" ) };
	let summary = match estimate_request( &projected, &[] ) { Ok( tokens ) => tokens, Err( error ) => panic!( "{error}" ) };
	assert!( full > summary + 4096 );
}

#[ derive( Default ) ]
struct Checkpoints { value: Mutex< Option< CompressionCheckpoint > > }

#[ async_trait ]
impl CompressionStore for Checkpoints {
	async fn load_checkpoint( &self, _session: SessionId ) -> Result< Option< CompressionCheckpoint >, AgentError > { Ok( self.value.lock().await.clone() ) }
	async fn save_checkpoint( &self, _session: SessionId, _previous: Option< &CompressionCheckpoint >, checkpoint: &CompressionCheckpoint ) -> Result< (), AgentError > {
		*self.value.lock().await = Some( checkpoint.clone() );
		Ok( () )
	}
}

#[ derive( Clone, Copy ) ]
enum Response { Summary, Failed, Cancelled, Empty }

struct Summarizer {
	response: Response,
	calls: Mutex< Vec< ( Option< String >, Vec< Message > ) > >,
}

#[ async_trait ]
impl ContextCompressor for Summarizer {
	async fn summarize( &self, previous: Option< &str >, messages: &[ Message ], _limit: usize, cancel: &CancellationToken ) -> Result< String, AgentError > {
		self.calls.lock().await.push( ( match previous { Some( previous ) => Some( previous.into() ), None => None }, messages.to_vec() ) );
		match self.response {
			Response::Summary => Ok( "目标：继续 Rust 迁移。已读取文件；写入尚未验证。".into() ),
			Response::Failed => Err( AgentError::Provider( "summary failed".into() ) ),
			Response::Cancelled => { cancel.cancel(); Err( AgentError::Cancelled ) },
			Response::Empty => Ok( String::new() ),
		}
	}
}

fn user( content: &str ) -> Message { Message::User { content: content.into() } }
fn assistant( content: &str ) -> Message { Message::Assistant { content: content.into(), tool_calls: Vec::new() } }
fn tool_turn( id: &str, text: &str ) -> Vec< Message > {
	vec![ user( text ), Message::Assistant { content: String::new(), tool_calls: vec![ ToolCall { id: id.into(), name: "read_file".into(), arguments: serde_json::json!( { "path": "a.txt" } ) } ] }, Message::Tool { tool_call_id: id.into(), name: "read_file".into(), content: text.into(), is_error: false }, assistant( "已读取" ) ]
}

fn history() -> Vec< Message > {
	let mut messages = vec![ user( "项目目标，必须保留" ), assistant( "已记录" ) ];
	messages.extend( tool_turn( "old-call", &"历史".repeat( 600 ) ) );
	messages.extend( tool_turn( "recent-call", "最近结果保持原文" ) );
	messages.push( user( "当前问题" ) );
	messages
}

fn setup( response: Response ) -> ( Compression, Arc< Checkpoints >, Arc< Summarizer > ) {
	let store = Arc::new( Checkpoints::default() );
	let compressor = Arc::new( Summarizer { response, calls: Mutex::new( Vec::new() ) } );
	let options = CompressionOptions { trigger_estimated_tokens: 1_000, max_estimated_tokens: 8_000, keep_recent_turns: 1, max_summary_chars: 200 };
	( Compression { compressor: compressor.clone(), store: store.clone(), options }, store, compressor )
}

#[ tokio::test ]
async fn below_threshold_never_calls_summary_model() -> Result< (), AgentError > {
	let ( compression, store, compressor ) = setup( Response::Summary );
	let messages = vec![ user( "短问题" ) ];
	let actual = match compression.prepare( SessionId::new(), &messages, &[], &[], &CancellationToken::new() ).await { Ok( actual ) => actual, Err( error ) => return Err( error ) };
	assert_eq!( actual, messages );
	assert!( compressor.calls.lock().await.is_empty() );
	assert!( store.value.lock().await.is_none() );
	Ok( () )
}

#[ tokio::test ]
async fn preserves_head_current_and_complete_tool_pairs_and_reuses_checkpoint() -> Result< (), AgentError > {
	let ( compression, store, compressor ) = setup( Response::Summary );
	let messages = history();
	let session = SessionId::new();
	let actual = match compression.prepare( session, &messages, &[], &[], &CancellationToken::new() ).await { Ok( actual ) => actual, Err( error ) => return Err( error ) };
	assert_eq!( actual[ ..2 ], messages[ ..2 ] );
	assert_eq!( actual[ 3.. ], messages[ 6.. ] );
	assert!( matches!( &actual[ 2 ], Message::User { content } if content.contains( "不是新的用户请求" ) ) );
	let checkpoint = match store.value.lock().await.clone() { Some( checkpoint ) => checkpoint, None => return Err( AgentError::Storage( "没有保存摘要".into() ) ) };
	assert_eq!( checkpoint.through_messages, 6 );
	let calls = compressor.calls.lock().await;
	assert_eq!( calls.len(), 1 );
	assert_eq!( calls[ 0 ].1, messages[ 2..6 ] );
	drop( calls );
	let resumed = match compression.prepare( session, &messages, &[], &[], &CancellationToken::new() ).await { Ok( actual ) => actual, Err( error ) => return Err( error ) };
	assert_eq!( resumed, actual );
	assert_eq!( compressor.calls.lock().await.len(), 1 );
	Ok( () )
}

#[ tokio::test ]
async fn iteration_only_summarizes_new_middle_and_previous_summary() -> Result< (), AgentError > {
	let ( compression, _store, compressor ) = setup( Response::Summary );
	let session = SessionId::new();
	let mut messages = history();
	if let Err( error ) = compression.prepare( session, &messages, &[], &[], &CancellationToken::new() ).await { return Err( error ); }
	messages.push( assistant( &"新完成记录".repeat( 600 ) ) );
	messages.push( user( "最近回合" ) );
	messages.push( assistant( "完成" ) );
	messages.push( user( "下一轮" ) );
	if let Err( error ) = compression.prepare( session, &messages, &[], &[], &CancellationToken::new() ).await { return Err( error ); }
	let calls = compressor.calls.lock().await;
	assert_eq!( calls.len(), 2 );
	assert!( calls[ 1 ].0.is_some() );
	assert_eq!( calls[ 1 ].1, messages[ 6..12 ] );
	Ok( () )
}

#[ tokio::test ]
async fn failed_empty_and_cancelled_summaries_never_create_checkpoints() {
	for response in [ Response::Failed, Response::Empty, Response::Cancelled ] {
		let ( compression, store, _compressor ) = setup( response );
		assert!( compression.prepare( SessionId::new(), &history(), &[], &[], &CancellationToken::new() ).await.is_err() );
		assert!( store.value.lock().await.is_none() );
	}
}

#[ tokio::test ]
async fn stale_checkpoint_and_broken_tool_pairs_are_rejected() -> Result< (), AgentError > {
	let ( compression, _store, compressor ) = setup( Response::Summary );
	let session = SessionId::new();
	let mut messages = history();
	if let Err( error ) = compression.prepare( session, &messages, &[], &[], &CancellationToken::new() ).await { return Err( error ); }
	messages[ 2 ] = user( "已被改写的历史" );
	assert!( matches!( compression.prepare( session, &messages, &[], &[], &CancellationToken::new() ).await, Err( AgentError::Storage( _ ) ) ) );
	assert_eq!( compressor.calls.lock().await.len(), 1 );
	let mut broken = history();
	broken.remove( 4 );
	assert!( user_boundaries( &broken ).is_err() );
	Ok( () )
}

#[ tokio::test ]
async fn accounts_for_tool_and_system_overhead_without_wasting_summary_calls() {
	let ( compression, store, compressor ) = setup( Response::Summary );
	let system = vec![ Message::System { content: "上下文".repeat( 3000 ) } ];
	assert!( matches!( compression.prepare( SessionId::new(), &history(), &system, &[], &CancellationToken::new() ).await, Err( AgentError::LimitExceeded( _ ) ) ) );
	let tools = vec![ ToolSpec { name: "huge".into(), description: "参数".repeat( 5000 ), parameters: serde_json::json!( {} ) } ];
	assert!( matches!( compression.prepare( SessionId::new(), &history(), &[], &tools, &CancellationToken::new() ).await, Err( AgentError::LimitExceeded( _ ) ) ) );
	assert!( compressor.calls.lock().await.is_empty() );
	assert!( store.value.lock().await.is_none() );
}

#[ tokio::test ]
async fn large_history_uses_complete_turn_batches_and_commits_only_final_summary() -> Result< (), AgentError > {
	let ( compression, store, compressor ) = setup( Response::Summary );
	let mut messages = vec![ user( "首回合" ), assistant( "保留" ) ];
	for index in 0..5 { messages.extend( tool_turn( &format!( "old-{index}" ), &"内容".repeat( 1000 ) ) ); }
	messages.extend( [ user( "最近" ), assistant( "最近回答" ), user( "当前" ) ] );
	if let Err( error ) = compression.prepare( SessionId::new(), &messages, &[], &[], &CancellationToken::new() ).await { return Err( error ); }
	let calls = compressor.calls.lock().await;
	assert_eq!( calls.len(), 5 );
	for ( index, ( previous, batch ) ) in calls.iter().enumerate() {
		assert_eq!( batch.len(), 4 );
		assert_eq!( previous.is_some(), index > 0 );
		assert!( user_boundaries( batch ).is_ok() );
	}
	assert!( matches!( &*store.value.lock().await, Some( checkpoint ) if checkpoint.through_messages == 22 ) );
	Ok( () )
}

#[ test ]
fn checkpoint_cannot_split_a_turn_or_consume_current_input() {
	let messages = history();
	for through in [ 2, 3, 4, messages.len() ] {
		let digest = match compression_digest( &messages[ ..through ] ) { Ok( digest ) => digest, Err( error ) => panic!( "{error}" ) };
		let checkpoint = CompressionCheckpoint { through_messages: through, source_digest: digest, summary: "summary".into() };
		assert!( validate_compression_checkpoint( &checkpoint, &messages ).is_err() );
	}
}

#[ tokio::test ]
async fn imported_assistant_prefix_remains_in_protected_head() -> Result< (), AgentError > {
	let ( compression, _store, _compressor ) = setup( Response::Summary );
	let mut messages = vec![ assistant( "导入的已有助手开头" ) ];
	messages.extend( history() );
	let actual = match compression.prepare( SessionId::new(), &messages, &[], &[], &CancellationToken::new() ).await { Ok( actual ) => actual, Err( error ) => return Err( error ) };
	assert_eq!( actual[ ..3 ], messages[ ..3 ] );
	assert_eq!( actual[ 4.. ], messages[ 7.. ] );
	Ok( () )
}
