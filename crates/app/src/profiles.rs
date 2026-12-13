//! ::  Project Path  ->  HermesAgent :: crates/app/src/profiles.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:23:48 Mon

use std::path::PathBuf;
use clap::Subcommand;
use hermes_core::AgentError;
use hermes_runtime::ProfileService;
use serde::Deserialize;
use serde_json::Value;

#[ derive( Subcommand, Deserialize ) ]
#[ serde( tag = "action", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum ProfileAction {
	List,
	Create { name: String, #[ arg( long ) ] clone: Option< String >, #[ arg( long ) ] directory: Option< PathBuf > },
	Use { name: String },
	Workspace { name: String, directory: PathBuf },
	Rename { name: String, new_name: String },
	Archive { name: String },
	Archives,
	Restore { archive: String, name: String },
	Export { name: String, #[ arg( long ) ] output: PathBuf },
	Import { name: String, #[ arg( long ) ] source: PathBuf, #[ arg( long ) ] directory: Option< PathBuf > },
}

pub fn run( service: &ProfileService, action: &ProfileAction ) -> Result< Value, AgentError > {
	match action {
		ProfileAction::List => service.list(),
		ProfileAction::Create { name, clone, directory } => service.create( name, clone.as_deref(), directory.as_deref() ),
		ProfileAction::Use { name } => service.activate( name ),
		ProfileAction::Workspace { name, directory } => service.set_workspace( name, directory ),
		ProfileAction::Rename { name, new_name } => service.rename( name, new_name ),
		ProfileAction::Archive { name } => service.archive( name ),
		ProfileAction::Archives => service.archives(),
		ProfileAction::Restore { archive, name } => service.restore( archive, name ),
		ProfileAction::Export { name, output } => service.export( name, output ),
		ProfileAction::Import { name, source, directory } => service.import( name, source, directory.as_deref() ),
	}
}
