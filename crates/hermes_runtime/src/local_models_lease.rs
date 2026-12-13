//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/local_models_lease.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 03:30:00 Mon

use std::{ future::Future, sync::Arc, time::Duration };
use hermes_core::{ AgentError, SessionId };
use hermes_store::{ ResourceLease, SqliteStore };
use serde::{ Deserialize, Serialize };
use tokio::{ sync::watch, task::JoinHandle };
use tokio_util::sync::CancellationToken;
use super::LocalModels;

#[ derive( Debug, Clone, Serialize, Deserialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct LeaseOptions { pub ttl_seconds: u64, pub exclusive: bool, pub note: String, pub renew: bool, pub renew_interval_seconds: Option< u64 >, pub missing_ok: bool }

impl Default for LeaseOptions {
	fn default() -> Self { Self { ttl_seconds: 3600, exclusive: true, note: String::new(), renew: true, renew_interval_seconds: None, missing_ok: false } }
}

struct Scope {
	stop: CancellationToken,
	failure: watch::Receiver< Option< String > >,
	worker: Option< JoinHandle< Result< (), AgentError > > >,
}

impl Drop for Scope { fn drop( &mut self ) { self.stop.cancel(); } }

impl Scope {
	fn start( store: Arc< SqliteStore >, lease: ResourceLease, options: LeaseOptions ) -> Self {
		let stop = CancellationToken::new();
		let signal = stop.clone();
		let ( failure, receiver ) = watch::channel( None );
		let interval = match options.renew_interval_seconds { Some( seconds ) => seconds, None => ( options.ttl_seconds / 3 ).max( 1 ).min( options.ttl_seconds.saturating_sub( 1 ).max( 1 ) ) };
		let worker = tokio::spawn( async move {
			let mut renewal_error = None;
			loop {
				tokio::select! {
					biased;
					_ = signal.cancelled() => break,
					_ = tokio::time::sleep( Duration::from_secs( interval ) ), if options.renew => {
						if let Err( error ) = store.resource_renew( &lease.id, &lease.holder, options.ttl_seconds ).await {
							let detail = format!( "资源租约续期失败，停止受保护操作：{error}" );
							failure.send_replace( Some( detail.clone() ) );
							renewal_error = Some( detail );
							signal.cancelled().await;
							break;
						}
					},
				}
			}
			let released = store.resource_release( &lease.id, &lease.holder ).await;
			match ( renewal_error, released ) {
				( None, Ok( _ ) ) => Ok( () ),
				( Some( detail ), Ok( _ ) ) => Err( AgentError::Tool( detail ) ),
				( None, Err( error ) ) => Err( error ),
				( Some( detail ), Err( error ) ) => Err( AgentError::Tool( format!( "{detail}；释放租约失败：{error}" ) ) ),
			}
		} );
		Self { stop, failure: receiver, worker: Some( worker ) }
	}

	async fn finish( mut self ) -> Result< (), AgentError > {
		self.stop.cancel();
		match self.worker.take() {
			Some( worker ) => match worker.await { Ok( result ) => result, Err( error ) => Err( AgentError::Tool( format!( "租约维护任务异常：{error}" ) ) ) },
			None => Ok( () ),
		}
	}
}

impl LocalModels {
	pub async fn with_lease< T, F, Fut >( &self, session: SessionId, name: &str, options: LeaseOptions, cancel: &CancellationToken, operation: F ) -> Result< T, AgentError >
	where F: FnOnce( Option< ResourceLease >, CancellationToken ) -> Fut, Fut: Future< Output = Result< T, AgentError > > {
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		if !( 1..=86400 ).contains( &options.ttl_seconds ) || options.note.len() > 4096 || options.renew_interval_seconds.is_some_and( |seconds| seconds == 0 || seconds >= options.ttl_seconds ) || ( options.renew && options.ttl_seconds < 2 ) { return Err( AgentError::InvalidInput( "租约TTL为1..86400秒，自动续租TTL至少2秒，续租周期必须大于0且小于TTL".into() ) ); }
		if !self.config.models.contains_key( name ) {
			return if options.missing_ok { operation( None, cancel.child_token() ).await } else { Err( AgentError::NotFound( format!( "未声明的本地资源：{name}" ) ) ) };
		}
		if let Err( error ) = self.refresh_exited().await { return Err( error ); }
		let holder = format!( "session:{session}" );
		let lease = match self.store.resource_acquire( name, &holder, options.exclusive, options.ttl_seconds, &options.note ).await { Ok( lease ) => lease, Err( error ) => return Err( error ) };
		let mut scope = Scope::start( self.store.clone(), lease.clone(), options );
		let operation_cancel = cancel.child_token();
		let result = {
			let future = operation( Some( lease ), operation_cancel.clone() );
			tokio::pin!( future );
			tokio::select! {
				biased;
				_ = cancel.cancelled() => { operation_cancel.cancel(); Err( AgentError::Cancelled ) },
				changed = scope.failure.changed() => {
					operation_cancel.cancel();
					let detail = match changed { Ok( () ) => match scope.failure.borrow().as_ref() { Some( detail ) => detail.clone(), None => "租约维护状态异常".into() }, Err( _ ) => "租约维护任务意外结束".into() };
					Err( AgentError::Tool( detail ) )
				},
				result = &mut future => result,
			}
		};
		match ( result, scope.finish().await ) {
			( Ok( value ), Ok( () ) ) => Ok( value ),
			( Err( error ), Ok( () ) ) | ( Ok( _ ), Err( error ) ) => Err( error ),
			( Err( error ), Err( cleanup ) ) => Err( AgentError::Tool( format!( "{error}；{cleanup}" ) ) ),
		}
	}
}
