//! ::  Project Path  ->  AetherIsle :: crates/app/src/snapshots.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:29:50 Mon

use std::path::PathBuf;
use clap::Subcommand;
use aetherisle_core::AgentError;
use aetherisle_store::SqliteStore;
use serde::Deserialize;
use serde_json::Value;

#[ derive( Subcommand, Deserialize ) ]
#[ serde( tag = "action", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum SnapshotAction {
	Create { #[ arg( long ) ] output: PathBuf },
	Inspect { #[ arg( long ) ] source: PathBuf },
	Restore { #[ arg( long ) ] source: PathBuf, #[ arg( long, help = "新的数据库路径，目标不能已经存在" ) ] output: PathBuf },
}

pub async fn run( store: &SqliteStore, action: SnapshotAction ) -> Result< Value, AgentError > {
	match action {
		SnapshotAction::Create { output } => store.create_snapshot( &output ).await,
		SnapshotAction::Inspect { source } => match tokio::task::spawn_blocking( move || SqliteStore::inspect_snapshot( &source ) ).await { Ok( value ) => value, Err( error ) => Err( AgentError::Io( error.to_string() ) ) },
		SnapshotAction::Restore { source, output } => match tokio::task::spawn_blocking( move || SqliteStore::restore_snapshot( &source, &output ) ).await { Ok( value ) => value, Err( error ) => Err( AgentError::Io( error.to_string() ) ) },
	}
}
