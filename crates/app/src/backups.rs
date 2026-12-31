//! ::  Project Path  ->  AetherIsle :: crates/app/src/backups.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 14:25:44 Mon

use std::path::{ Path, PathBuf };
use clap::Subcommand;
use aetherisle_core::AgentError;
use aetherisle_store::SqliteStore;
use serde::Deserialize;
use serde_json::Value;

#[ derive( Subcommand, Deserialize ) ]
#[ serde( tag = "action", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum BackupAction {
	Create { #[ arg( long ) ] output: PathBuf, #[ arg( long, help = "明确包含本配置的auth、.env和凭据库；ZIP未加密，请妥善保管" ) ] #[ serde( default ) ] include_credentials: bool },
	Inspect { #[ arg( long ) ] source: PathBuf },
	Restore { #[ arg( long ) ] source: PathBuf, #[ arg( long, help = "尚不存在的新资料目录" ) ] output: PathBuf },
}

pub async fn run( home: &Path, store: &SqliteStore, action: BackupAction ) -> Result< Value, AgentError > {
	match action {
		BackupAction::Create { output, include_credentials } => aetherisle_runtime::create_profile_backup( home, store, &output, include_credentials ).await,
		BackupAction::Inspect { source } => match tokio::task::spawn_blocking( move || aetherisle_runtime::inspect_profile_backup( &source ) ).await { Ok( value ) => value, Err( error ) => Err( AgentError::Io( error.to_string() ) ) },
		BackupAction::Restore { source, output } => match tokio::task::spawn_blocking( move || aetherisle_runtime::restore_profile_backup( &source, &output ) ).await { Ok( value ) => value, Err( error ) => Err( AgentError::Io( error.to_string() ) ) },
	}
}
