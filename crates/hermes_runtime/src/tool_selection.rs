//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tool_selection.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 16:38:00 Mon

use std::{ collections::BTreeSet, sync::Arc };
use async_trait::async_trait;
use hermes_core::{ AgentError, SessionId, ToolCall, ToolExecutor, ToolOutput, ToolSpec };
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;

const GROUPS: &[ &str ] = &[ "files", "terminal", "web", "browser", "computer", "media", "memory", "feedback", "local_model", "skills", "mcp", "todo", "clarify", "session", "other" ];

fn group( name: &str ) -> &'static str {
	if name.starts_with( "browser_" ) { return "browser"; }
	if name.starts_with( "computer_" ) || name.starts_with( "desktop_" ) { return "computer"; }
	if name.starts_with( "memory_" ) || name.starts_with( "fact_" ) { return "memory"; }
	if name.starts_with( "feedback_" ) { return "feedback"; }
	if name.starts_with( "local_model_" ) || name.starts_with( "model_aiws_" ) { return "local_model"; }
	if name.starts_with( "skill" ) { return "skills"; }
	if name.starts_with( "mcp__" ) { return "mcp"; }
	if name.starts_with( "session_" ) { return "session"; }
	match name { "read_file" | "write_file" | "edit_file" | "search_files" | "list_directory" | "read_document" | "ocr_document" | "convert_document" => "files", "terminal" | "execute_code" | "process_manage" => "terminal", "web_search" | "web_fetch" | "web_extract" | "x_search" => "web", "image_generate" | "video_generate" | "video_analyze" | "xai_video_edit" | "xai_video_extend" | "text_to_speech" | "transcribe_audio" | "vision_analyze" => "media", "todo" => "todo", "clarify" => "clarify", _ => "other" }
}

pub fn toolsets( specs: &[ ToolSpec ] ) -> Value { Value::Array( GROUPS.iter().map( |name| json!( { "name": name, "tools": specs.iter().filter( |spec| group( &spec.name ) == *name ).map( |spec| &spec.name ).collect::< Vec< _ > >() } ) ).collect() ) }

pub(crate) fn filter_specs( specs: Vec< ToolSpec >, groups: &[ String ] ) -> Result< Vec< ToolSpec >, AgentError > {
	if groups.is_empty() || groups.len() > 32 || groups.iter().any( |name| !GROUPS.contains( &name.as_str() ) && !matches!( name.as_str(), "all" | "none" ) ) || ( groups.len() > 1 && groups.iter().any( |name| name == "none" || name == "all" ) ) { return Err( AgentError::InvalidInput( "toolsets 需要有效类别；all 或 none 必须单独使用，类别可由 --list-toolsets 查询".into() ) ); }
	let all = groups.iter().any( |name| name == "all" ); Ok( specs.into_iter().filter( |spec| all || groups.iter().any( |name| name == group( &spec.name ) ) ).collect() )
}

pub(crate) struct SelectedTools { base: Arc< dyn ToolExecutor >, names: BTreeSet< String > }
impl SelectedTools {
	pub fn new( base: Arc< dyn ToolExecutor >, groups: &[ String ] ) -> Result< Self, AgentError > {
		let specs = match filter_specs( base.specifications(), groups ) { Ok( value ) => value, Err( error ) => return Err( error ) }; Ok( Self { base, names: specs.into_iter().map( |spec| spec.name ).collect() } )
	}
}

#[ async_trait ]
impl ToolExecutor for SelectedTools {
	fn specifications( &self ) -> Vec< ToolSpec > { self.base.specifications().into_iter().filter( |spec| self.names.contains( &spec.name ) ).collect() }
	async fn execute( &self, session: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > { if !self.names.contains( &call.name ) { return Err( AgentError::Tool( "此工具未包含在本次选择的 toolsets 中".into() ) ); } self.base.execute( session, call, cancel ).await }
	async fn shutdown( &self ) -> Result< (), AgentError > { self.base.shutdown().await }
	async fn release_session( &self, session: SessionId ) -> Result< (), AgentError > { self.base.release_session( session ).await }
	async fn notifications( &self, session: SessionId ) -> Result< Vec< Value >, AgentError > { self.base.notifications( session ).await }
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	use std::sync::atomic::{ AtomicUsize, Ordering };
	struct Fixture( AtomicUsize );
	#[ async_trait ]
	impl ToolExecutor for Fixture {
		fn specifications( &self ) -> Vec< ToolSpec > { [ "read_file", "terminal", "memory_aiws_store", "image_generate", "process_manage", "model_aiws_status" ].into_iter().map( |name| ToolSpec { name: name.into(), description: name.into(), parameters: json!( {} ) } ).collect() }
		async fn execute( &self, _session: SessionId, _call: &ToolCall, _cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > { self.0.fetch_add( 1, Ordering::SeqCst ); Ok( ToolOutput { content: "executed".into(), is_error: false } ) }
	}
	#[ tokio::test ]
	async fn selection_filters_schemas_and_rejects_unadvertised_side_effects() {
		let base = Arc::new( Fixture( AtomicUsize::new( 0 ) ) ); let selected = match SelectedTools::new( base.clone(), &[ "files".into() ] ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( selected.specifications().len(), 1 );
		let mut call = ToolCall { id: "call".into(), name: "terminal".into(), arguments: json!( {} ) }; assert!( selected.execute( SessionId::new(), &call, &CancellationToken::new() ).await.is_err() ); assert_eq!( base.0.load( Ordering::SeqCst ), 0 ); call.name = "read_file".into(); assert!( selected.execute( SessionId::new(), &call, &CancellationToken::new() ).await.is_ok() ); assert_eq!( base.0.load( Ordering::SeqCst ), 1 );
		for groups in [ vec![ "none", "files" ], vec![ "ALL" ], vec![] ] { assert!( SelectedTools::new( base.clone(), &groups.into_iter().map( str::to_owned ).collect::< Vec< _ > >() ).is_err() ); }
		assert!( matches!( SelectedTools::new( base.clone(), &[ "none".into() ] ), Ok( value ) if value.specifications().is_empty() ) ); assert!( matches!( filter_specs( base.specifications(), &[ "terminal".into() ] ), Ok( value ) if value.len() == 2 ) );
		assert_eq!( group( "image_generate" ), "media" ); assert_eq!( group( "model_aiws_status" ), "local_model" );
	}
}
