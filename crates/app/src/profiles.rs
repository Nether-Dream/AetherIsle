//! ::  Project Path  ->  AetherIsle :: crates/app/src/profiles.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 13:23:48 Mon
//! ::  Agent Profiles  ->  ND-Astralan

use std::path::PathBuf;
use clap::Subcommand;
use aetherisle_core::AgentError;
use aetherisle_runtime::ProfileService;
use serde::Deserialize;
use serde_json::Value;

#[ derive( Subcommand, Deserialize ) ]
#[ serde( tag = "action", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum ProfileAction {
	List,
	/// 创建独立档案，写入显示名，用户资料和记忆从空白开始。
	CreateAgent {
		name: String,
		#[ arg( long ) ]
		display_name: String,
		#[ arg( long ) ]
		directory: Option< PathBuf >,
	},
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
		ProfileAction::CreateAgent { name, display_name, directory } => service.create_agent( name, display_name, directory.as_deref() ),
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
