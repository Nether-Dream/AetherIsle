//! ::  Project Path  ->  HermesAgent :: crates/hermes_core/src/lifecycle.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 03:10:00 Mon

use std::{ collections::HashSet, sync::{ Arc, Mutex } };
use async_trait::async_trait;
use serde::{ Deserialize, Serialize };
use crate::{ AgentError, Message, SessionId };

#[ derive( Debug, Clone, Copy, Serialize, Deserialize ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum SessionEndReason { Close, NewSession, Archive, Shutdown }

#[ async_trait ]
pub trait SessionLifecycle: Send + Sync {
	async fn session_end( &self, session: SessionId, messages: &[ Message ], reason: SessionEndReason ) -> Result< (), AgentError >;
	async fn before_compression( &self, _session: SessionId, _messages: &[ Message ] ) -> Result< (), AgentError > { Ok( () ) }
}

#[ derive( Default ) ]
struct State { running: HashSet< SessionId >, touched: HashSet< SessionId >, stopping: bool }

#[ derive( Clone, Default ) ]
pub(crate) struct EngineSessions { state: Arc< Mutex< State > > }

pub(crate) struct SessionGuard { state: Arc< Mutex< State > >, session: SessionId }

impl EngineSessions {
	pub fn enter( &self, session: SessionId, closing: bool ) -> Result< SessionGuard, AgentError > {
		let mut state = match self.state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Storage( "会话生命周期锁损坏".into() ) ) };
		if state.stopping && !closing { return Err( AgentError::Busy( "运行时正在关闭".into() ) ); }
		if !state.running.insert( session ) { return Err( AgentError::Busy( "会话仍在运行或关闭中".into() ) ); }
		Ok( SessionGuard { state: self.state.clone(), session } )
	}

	pub fn touch( &self, session: SessionId ) -> Result< (), AgentError > {
		let mut state = match self.state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Storage( "会话生命周期锁损坏".into() ) ) };
		state.touched.insert( session ); Ok( () )
	}

	pub fn closed( &self, session: SessionId ) -> Result< (), AgentError > {
		let mut state = match self.state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Storage( "会话生命周期锁损坏".into() ) ) };
		state.touched.remove( &session );
		Ok( () )
	}

	pub fn stop( &self ) -> Result< Vec< SessionId >, AgentError > {
		let mut state = match self.state.lock() { Ok( state ) => state, Err( _ ) => return Err( AgentError::Storage( "会话生命周期锁损坏".into() ) ) };
		state.stopping = true;
		if !state.running.is_empty() { return Err( AgentError::Busy( "关闭前必须等待正在执行的回合结束".into() ) ); }
		Ok( state.touched.iter().copied().collect() )
	}
}

impl Drop for SessionGuard {
	fn drop( &mut self ) {
		let mut state = match self.state.lock() { Ok( state ) => state, Err( poisoned ) => poisoned.into_inner() };
		state.running.remove( &self.session );
	}
}
