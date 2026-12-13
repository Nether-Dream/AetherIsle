//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/interaction.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:05:00 Mon

use std::{ collections::BTreeMap, sync::{ Arc, Mutex, atomic::{ AtomicUsize, Ordering } }, time::{ Duration, Instant } };
use hermes_core::{ AgentError, SessionId };
use serde::Serialize;
use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[ derive( Clone, Serialize ) ]
pub struct InteractionRequest { pub id: Uuid, pub session: SessionId, pub kind: String, pub title: String, pub details: Value, pub timeout_seconds: u64 }

struct Pending { request: InteractionRequest, reply: oneshot::Sender< Value >, created: Instant }

#[ derive( Clone, Default ) ]
pub struct InteractionHub { pending: Arc< Mutex< BTreeMap< Uuid, Pending > > >, attached: Arc< AtomicUsize > }

pub struct InteractionAttachment( Arc< AtomicUsize > );
impl Drop for InteractionAttachment { fn drop( &mut self ) { self.0.fetch_sub( 1, Ordering::SeqCst ); } }

struct PendingGuard { id: Uuid, hub: InteractionHub }
impl Drop for PendingGuard {
	fn drop( &mut self ) { let mut pending = match self.hub.pending.lock() { Ok( pending ) => pending, Err( poisoned ) => poisoned.into_inner() }; pending.remove( &self.id ); }
}

impl InteractionHub {
	pub fn attach( &self ) -> InteractionAttachment { self.attached.fetch_add( 1, Ordering::SeqCst ); InteractionAttachment( self.attached.clone() ) }
	pub fn pending( &self, session: Option< SessionId > ) -> Result< Vec< InteractionRequest >, AgentError > {
		let pending = match self.pending.lock() { Ok( pending ) => pending, Err( _ ) => return Err( AgentError::Storage( "交互队列锁损坏".into() ) ) };
		Ok( pending.values().filter( |entry| session.is_none_or( |session| entry.request.session == session ) && entry.created.elapsed() < Duration::from_secs( entry.request.timeout_seconds ) ).map( |entry| entry.request.clone() ).collect() )
	}

	pub fn reply( &self, session: SessionId, id: Uuid, answer: Value ) -> Result< (), AgentError > {
		if answer.to_string().len() > 64 * 1024 { return Err( AgentError::LimitExceeded( "交互回答最多64KiB".into() ) ); }
		let mut pending = match self.pending.lock() { Ok( pending ) => pending, Err( _ ) => return Err( AgentError::Storage( "交互队列锁损坏".into() ) ) };
		let Some( entry ) = pending.get( &id ) else { return Err( AgentError::NotFound( "交互已结束或取消".into() ) ); };
		if entry.request.session != session { return Err( AgentError::InvalidInput( "交互不属于当前会话".into() ) ); }
		if entry.created.elapsed() >= Duration::from_secs( entry.request.timeout_seconds ) { pending.remove( &id ); return Err( AgentError::NotFound( "交互已过期".into() ) ); }
		let entry = match pending.remove( &id ) { Some( entry ) => entry, None => return Err( AgentError::NotFound( "交互已结束".into() ) ) };
		match entry.reply.send( answer ) { Ok( () ) => Ok( () ), Err( _ ) => Err( AgentError::Cancelled ) }
	}

	pub async fn request( &self, session: SessionId, kind: &str, title: &str, details: Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		if self.attached.load( Ordering::SeqCst ) == 0 { return Err( AgentError::Tool( "当前没有可回应的交互界面，请从交互CLI、TUI或WebUI执行此操作".into() ) ); }
		if !matches!( kind, "clarify" | "approval" | "secret" | "interface" ) || title.is_empty() || title.len() > 8192 || details.to_string().len() > 64 * 1024 { return Err( AgentError::InvalidInput( "交互类型、标题或内容无效".into() ) ); }
		let request = InteractionRequest { id: Uuid::new_v4(), session, kind: kind.into(), title: title.into(), details, timeout_seconds: 300 };
		let ( sender, receiver ) = oneshot::channel();
		{
			let mut pending = match self.pending.lock() { Ok( pending ) => pending, Err( _ ) => return Err( AgentError::Storage( "交互队列锁损坏".into() ) ) };
			if pending.len() >= 32 { return Err( AgentError::Busy( "等待回答的交互已达32项".into() ) ); }
			pending.insert( request.id, Pending { request: request.clone(), reply: sender, created: Instant::now() } );
		}
		let _guard = PendingGuard { id: request.id, hub: self.clone() };
		tokio::select! {
			biased;
			_ = cancel.cancelled() => Err( AgentError::Cancelled ),
			result = tokio::time::timeout( Duration::from_secs( request.timeout_seconds ), receiver ) => match result { Ok( Ok( answer ) ) => Ok( answer ), Ok( Err( _ ) ) => Err( AgentError::Cancelled ), Err( _ ) => Err( AgentError::Tool( "等待操作者回应超时，未自动批准或继续".into() ) ) },
		}
	}
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ tokio::test ]
	async fn replies_are_session_bound_and_cancellation_removes_pending_request() {
		let hub = InteractionHub::default(); let session = SessionId::new(); let cancel = CancellationToken::new();
		let _attached = hub.attach();
		let worker = hub.clone(); let signal = cancel.clone();
		let task = tokio::spawn( async move { worker.request( session, "approval", "fixture", Value::Null, &signal ).await } );
		tokio::task::yield_now().await;
		let pending = match hub.pending( Some( session ) ) { Ok( pending ) => pending, Err( error ) => panic!( "{error}" ) };
		assert_eq!( pending.len(), 1 );
		assert!( hub.reply( SessionId::new(), pending[ 0 ].id, Value::Bool( true ) ).is_err() );
		cancel.cancel();
		assert!( matches!( task.await, Ok( Err( AgentError::Cancelled ) ) ) );
		assert!( matches!( hub.pending( None ), Ok( entries ) if entries.is_empty() ) );
	}
}
