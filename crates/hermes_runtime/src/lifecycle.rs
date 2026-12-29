//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/lifecycle.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 03:25:00 Mon

use std::sync::Arc;
use async_trait::async_trait;
use hermes_core::{ AgentError, Message, SessionEndReason, SessionId, SessionLifecycle };
use hermes_store::SqliteStore;
use crate::AetherIsleMemory;

pub(crate) struct RuntimeLifecycle { pub memory: Arc< AetherIsleMemory >, pub store: Arc< SqliteStore > }

#[ async_trait ]
impl SessionLifecycle for RuntimeLifecycle {
	async fn session_end( &self, session: SessionId, messages: &[ Message ], _reason: SessionEndReason ) -> Result< (), AgentError > {
		let memory = self.memory.on_session_end( session, messages ).await;
		let release = self.store.resource_release_holder( &format!( "session:{session}" ) ).await;
		match ( memory, release ) {
			( Ok( _ ), Ok( _ ) ) => Ok( () ),
			( Err( error ), Ok( _ ) ) | ( Ok( _ ), Err( error ) ) => Err( error ),
			( Err( error ), Err( release ) ) => Err( AgentError::Storage( format!( "{error}；租约清理失败：{release}" ) ) ),
		}
	}
}
