//! ::  Project Path  ->  HermesAgent :: crates/app/src/administration.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:14:00 Mon

use std::path::PathBuf;
use clap::Subcommand;
use hermes_core::{ AgentError, SessionId, SessionStore };
use hermes_store::SqliteStore;
use serde_json::{ Value, json };
use tokio::io::AsyncWriteExt;

#[ derive( Subcommand ) ]
pub enum SessionAction {
	Rename { #[ arg( long ) ] id: SessionId, #[ arg( long ) ] title: String },
	Archive { #[ arg( long ) ] id: SessionId, #[ arg( long ) ] restore: bool },
	Fork { #[ arg( long ) ] id: SessionId, #[ arg( long ) ] title: String, #[ arg( long, help = "复制的消息条数，须位于完整回合边界；省略复制全部" ) ] through: Option< usize > },
	Export { #[ arg( long ) ] id: SessionId, #[ arg( long ) ] output: PathBuf, #[ arg( long, value_enum ) ] format: Option< crate::transcript::Format >, #[ arg( long, help = "隐藏已知密钥与认证字段，并省略附件原文；不修改原会话" ) ] redact: bool },
	Usage { #[ arg( long ) ] id: SessionId },
	Search { query: String, #[ arg( long, default_value_t = 50 ) ] limit: usize },
	Undo { #[ arg( long ) ] id: SessionId, #[ arg( long, default_value_t = 1 ) ] turns: usize },
	Revisions { #[ arg( long ) ] id: SessionId },
	Import { #[ arg( long ) ] source: PathBuf, #[ arg( long = "session-workspace", id = "session_workspace" ) ] workspace: String, #[ arg( long ) ] title: String },
	Links,
}

pub async fn export_value( store: &SqliteStore, id: SessionId ) -> Result< Value, AgentError > {
	let sessions = match store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
	let session = match sessions.into_iter().find( |session| session.id == id ) { Some( session ) => session, None => return Err( AgentError::NotFound( "会话".into() ) ) };
	let messages = match store.load_messages( id ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
	let links = match store.session_links().await { Ok( links ) => links.into_iter().filter( |link| link.child == id || link.parent == id ).collect::< Vec< _ > >(), Err( error ) => return Err( error ) };
	let usage = match store.session_usage( id ).await { Ok( usage ) => usage, Err( error ) => return Err( error ) };
	Ok( json!( { "format": "hermes-rust-session-v1", "session": session, "messages": messages, "links": links, "usage": usage } ) )
}

pub async fn run( store: &SqliteStore, action: &SessionAction ) -> Result< Value, AgentError > {
	match action {
		SessionAction::Search { query, limit } => store.search_sessions( query, *limit ).await,
		SessionAction::Undo { id, turns } => store.undo_session( *id, *turns ).await,
		SessionAction::Revisions { id } => store.session_revisions( *id ).await,
		SessionAction::Import { source, workspace, title } => {
			let file = match tokio::fs::File::open( source ).await { Ok( file ) => file, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
			use tokio::io::AsyncReadExt;
			let mut bytes = Vec::new();
			if let Err( error ) = file.take( 64 * 1024 * 1024 + 1 ).read_to_end( &mut bytes ).await { return Err( AgentError::Io( error.to_string() ) ); }
			if bytes.len() > 64 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "导入文件最多64MiB".into() ) ); }
			let value: Value = match serde_json::from_slice( &bytes ) { Ok( value ) => value, Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
			if value.get( "format" ).and_then( Value::as_str ) != Some( "hermes-rust-session-v1" ) { return Err( AgentError::InvalidInput( "不是Hermes Rust会话导出文件".into() ) ); }
			let messages = match serde_json::from_value( value[ "messages" ].clone() ) { Ok( messages ) => messages, Err( error ) => return Err( AgentError::InvalidInput( error.to_string() ) ) };
			match store.import_session( workspace, title, messages ).await { Ok( session ) => Ok( json!( session ) ), Err( error ) => Err( error ) }
		},
		SessionAction::Rename { id, title } => { if let Err( error ) = store.rename_session( *id, title ).await { return Err( error ); } Ok( json!( { "renamed": id } ) ) },
		SessionAction::Archive { id, restore } => { if let Err( error ) = store.archive_session( *id, !restore ).await { return Err( error ); } Ok( json!( { "session": id, "archived": !restore } ) ) },
		SessionAction::Fork { id, title, through } => match store.fork_session( *id, *through, title ).await { Ok( session ) => Ok( json!( session ) ), Err( error ) => Err( error ) },
		SessionAction::Usage { id } => match store.session_usage( *id ).await { Ok( usage ) => Ok( json!( usage ) ), Err( error ) => Err( error ) },
		SessionAction::Links => match store.session_links().await { Ok( links ) => Ok( json!( links ) ), Err( error ) => Err( error ) },
		SessionAction::Export { id, output, format, redact } => {
			let value = match export_value( store, *id ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let format = match format { Some( value ) => *value, None => match crate::transcript::Format::from_path( output ) { Ok( value ) => value, Err( error ) => return Err( error ) } };
			let bytes = match crate::transcript::render_export( &value, format, *redact ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let mut file = match tokio::fs::OpenOptions::new().write( true ).create_new( true ).open( output ).await { Ok( file ) => file, Err( error ) => return Err( AgentError::Io( format!( "创建导出文件 {}（不覆盖已有文件）：{error}", output.display() ) ) ) };
			if let Err( error ) = file.write_all( &bytes ).await { return Err( AgentError::Io( error.to_string() ) ); }
			if let Err( error ) = file.sync_all().await { return Err( AgentError::Io( error.to_string() ) ); }
			Ok( json!( { "exported": output, "bytes": bytes.len(), "redacted": redact } ) )
		},
	}
}
