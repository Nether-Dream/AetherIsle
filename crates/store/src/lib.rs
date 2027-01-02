//! ::  Project Path  ->  AetherIsle :: crates/store/src/lib.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:55:00 Sun

#![ forbid( unsafe_code ) ]

mod aiws;
mod compression;
mod db;
mod objects;
mod profile_copy;
pub use objects::preview_tag;
mod drafts;
mod feedback;
mod legacy;
mod resources;
mod sessions;
mod session_model;
mod work;
mod workspaces;
mod social;
mod management;
mod fact_search;
mod hrr;
mod aiws_import;
mod usage;
mod session_ops;
mod session_queue;
mod snapshots;
mod memory_trace;

#[ cfg( test ) ]
mod tests;

#[ cfg( test ) ]
mod legacy_tests;

use std::fs::File;
use std::path::Path;
use std::sync::{ Arc, Mutex };
use aetherisle_core::AgentError;
use rusqlite::Connection;

pub use aiws::{ Fact, Feedback, FeedbackStatus };
pub use drafts::{ Draft, draft_conflict };
pub use feedback::{ FeedbackEntry, FeedbackFilter, FeedbackRecord, FeedbackRecordResult, FeedbackSide, FeedbackSource, ObservationFilter, ToolObservationRecord, ToolObservationStatus };
pub use legacy::{ LegacyImportMapping, LegacyImportReport };
pub use management::{ SessionLink, UsageReport, sum_usage };
pub use session_model::SessionModel;
pub use workspaces::Workspace;
pub use social::{ SocialMessage, SocialSession };
pub use work::{ WorkItem, WorkProgress, WorkReceipt, WorkReceiptRequest, WorkRequest, WorkUpdate };
pub use session_queue::QueuedInputMode;
pub use fact_search::{ FACT_SEARCH_SCHEMA, FactRecord, FactQuery, FactSearchMode, RankedFact };
pub use fact_search::{ FactGraphAction, initialize_fact_graph };
pub use aiws_import::{ AIWS_IMPORT_SCHEMA, AiwsImportReport, AiwsImportedDocument };
pub use resources::{ RESOURCE_SCHEMA, ResourceKind, ResourceState, LocalResource, ResourceLease, ResourceSnapshot };

struct Database {
	connection: Mutex< Connection >,
	_lock: File,
}

#[ derive( Clone ) ]
pub struct SqliteStore {
	database: Arc< Database >,
}

impl SqliteStore {
	pub fn open( path: impl AsRef< Path > ) -> Result< Self, AgentError > {
		let ( connection, lock ) = match db::open( path.as_ref() ) {
			Ok( opened ) => opened,
			Err( error ) => return Err( error ),
		};
		if let Err( error ) = work::prepare( &connection ) { return Err( error ); }
		Ok( Self { database: Arc::new( Database { connection: Mutex::new( connection ), _lock: lock } ) } )
	}

	async fn run< R, F >( &self, operation: F ) -> Result< R, AgentError >
	where
		R: Send + 'static,
		F: FnOnce( &mut Connection ) -> Result< R, AgentError > + Send + 'static,
	{
		let database = Arc::clone( &self.database );
		let task = tokio::task::spawn_blocking( move || {
			let mut connection = match database.connection.lock() {
				Ok( connection ) => connection,
				Err( _ ) => return Err( AgentError::Storage( "数据库锁已损坏，拒绝继续使用".into() ) ),
			};
			operation( &mut connection )
		} );
		match task.await {
			Ok( result ) => result,
			Err( error ) => Err( AgentError::Storage( format!( "数据库任务异常：{error}" ) ) ),
		}
	}
}
