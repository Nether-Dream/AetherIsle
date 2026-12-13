//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/resources.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:55:00 Sun

use hermes_core::AgentError;
use rusqlite::{ Connection, TransactionBehavior, params };
use serde::{ Deserialize, Serialize };
use uuid::Uuid;
use crate::{ SqliteStore, db };

pub const RESOURCE_SCHEMA: &str = "
	CREATE TABLE local_model_resources (
		name TEXT PRIMARY KEY NOT NULL,
		kind TEXT NOT NULL,
		state TEXT NOT NULL CHECK(state IN ('stopped','loading','ready','error','unknown')),
		vram_mb INTEGER NOT NULL CHECK(vram_mb >= 0),
		pid INTEGER,
		owner TEXT NOT NULL,
		detail TEXT NOT NULL,
		updated_at INTEGER NOT NULL
	);
	CREATE TABLE local_model_leases (
		id TEXT PRIMARY KEY NOT NULL,
		name TEXT NOT NULL REFERENCES local_model_resources(name),
		holder TEXT NOT NULL,
		exclusive INTEGER NOT NULL CHECK(exclusive IN (0,1)),
		created_at INTEGER NOT NULL,
		expires_at INTEGER NOT NULL,
		note TEXT NOT NULL
	);
	CREATE INDEX local_model_leases_name ON local_model_leases(name, expires_at);
";

#[ derive( Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum ResourceKind { #[ default ] Model, Embedding, Vision, Helper }

#[ derive( Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum ResourceState { Stopped, Loading, Ready, Error, Unknown }

#[ derive( Clone, Debug, Serialize ) ]
pub struct LocalResource { pub name: String, pub kind: ResourceKind, pub state: ResourceState, pub vram_mb: u64, pub pid: Option< u32 >, pub owner: String, pub detail: String, pub updated_at: i64 }

#[ derive( Clone, Debug, Serialize ) ]
pub struct ResourceLease { pub id: String, pub name: String, pub holder: String, pub exclusive: bool, pub created_at: i64, pub expires_at: i64, pub note: String }

#[ derive( Clone, Debug, Serialize ) ]
pub struct ResourceSnapshot { pub resources: Vec< LocalResource >, pub leases: Vec< ResourceLease > }

fn kind_name( kind: ResourceKind ) -> &'static str { match kind { ResourceKind::Model => "model", ResourceKind::Embedding => "embedding", ResourceKind::Vision => "vision", ResourceKind::Helper => "helper" } }
fn state_name( state: ResourceState ) -> &'static str { match state { ResourceState::Stopped => "stopped", ResourceState::Loading => "loading", ResourceState::Ready => "ready", ResourceState::Error => "error", ResourceState::Unknown => "unknown" } }

fn read_resources( connection: &Connection ) -> Result< Vec< LocalResource >, AgentError > {
	let mut statement = match connection.prepare( "SELECT name, kind, state, vram_mb, pid, owner, detail, updated_at FROM local_model_resources ORDER BY name" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	let mut output = Vec::new();
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let name = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let kind: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let kind = match kind.as_str() { "model" => ResourceKind::Model, "embedding" => ResourceKind::Embedding, "vision" => ResourceKind::Vision, "helper" => ResourceKind::Helper, _ => return Err( AgentError::Storage( "资源种类无效".into() ) ) };
		let state: String = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let state = match state.as_str() { "stopped" => ResourceState::Stopped, "loading" => ResourceState::Loading, "ready" => ResourceState::Ready, "error" => ResourceState::Error, "unknown" => ResourceState::Unknown, _ => return Err( AgentError::Storage( "资源状态无效".into() ) ) };
		let stored_vram: i64 = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let vram_mb = match u64::try_from( stored_vram ) { Ok( value ) if value <= 1048576 => value, _ => return Err( AgentError::Storage( "资源显存预算无效".into() ) ) };
		let pid = match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let owner = match row.get( 5 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let detail = match row.get( 6 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let updated_at = match row.get( 7 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		output.push( LocalResource { name, kind, state, vram_mb, pid, owner, detail, updated_at } );
	}
	Ok( output )
}

fn read_leases( connection: &Connection, now: i64 ) -> Result< Vec< ResourceLease >, AgentError > {
	let mut statement = match connection.prepare( "SELECT id,name,holder,exclusive,created_at,expires_at,note FROM local_model_leases WHERE expires_at > ?1 ORDER BY created_at,id" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
	let mut rows = match statement.query( [ now ] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
	let mut output = Vec::new();
	loop {
		let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
		let id = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let name = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let holder = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let exclusive = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let created_at = match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let expires_at = match row.get( 5 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		let note = match row.get( 6 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
		output.push( ResourceLease { id, name, holder, exclusive, created_at, expires_at, note } );
	}
	Ok( output )
}

fn ttl_expiry( now: i64, ttl_seconds: u64 ) -> Result< i64, AgentError > {
	if !( 1..=86400 ).contains( &ttl_seconds ) { return Err( AgentError::InvalidInput( "租约 TTL 必须在 1..86400 秒内".into() ) ); }
	match now.checked_add( ( ttl_seconds * 1000 ) as i64 ) { Some( expires ) => Ok( expires ), None => Err( AgentError::InvalidInput( "租约时间溢出".into() ) ) }
}

impl SqliteStore {
	pub async fn reconcile_resource_stopped( &self, name: &str, owner: &str, updated_at: i64, reason: &str ) -> Result< (), AgentError > {
		if reason.trim().is_empty() || reason.len() > 2048 { return Err( AgentError::InvalidInput( "资源对账必须有核对依据".into() ) ); }
		let name = name.to_owned();
		let owner = owner.to_owned();
		let detail = format!( "人工确认停止，健康端口拒绝连接；未按旧 PID 操作。依据：{reason}" );
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			let now = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			let leases = match read_leases( &transaction, now ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if leases.iter().any( |lease| lease.name == name ) { return Err( AgentError::Busy( "资源仍有有效租约，拒绝释放预算".into() ) ); }
			match transaction.execute( "UPDATE local_model_resources SET state='stopped',pid=NULL,owner='',detail=?1,updated_at=?2 WHERE name=?3 AND state='unknown' AND owner=?4 AND updated_at=?5", params![ detail, now, name, owner, updated_at ] ) { Ok( 1 ) => {}, Ok( _ ) => return Err( AgentError::Busy( "资源状态已变化，对账未提交".into() ) ), Err( error ) => return Err( db::failure( error ) ) }
			if let Err( error ) = transaction.execute( "DELETE FROM local_model_leases WHERE name=?1 AND expires_at<=?2", params![ name, now ] ) { return Err( db::failure( error ) ); }
			match transaction.commit() { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn register_resource( &self, name: &str, kind: ResourceKind, vram_mb: u64 ) -> Result< (), AgentError > {
		if name.is_empty() || name.len() > 64 || !name.bytes().all( |byte| byte.is_ascii_alphanumeric() || matches!( byte, b'_' | b'.' | b'-' ) ) || vram_mb > 1048576 { return Err( AgentError::InvalidInput( "资源名称或显存配置无效".into() ) ); }
		let vram_mb = vram_mb as i64;
		let name = name.to_owned();
		self.run( move |connection| {
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			match connection.execute( "INSERT INTO local_model_resources(name,kind,state,vram_mb,pid,owner,detail,updated_at) VALUES(?1,?2,'stopped',?3,NULL,'','',?4) ON CONFLICT(name) DO UPDATE SET kind=excluded.kind, vram_mb=CASE WHEN local_model_resources.state IN ('stopped','error') THEN excluded.vram_mb ELSE local_model_resources.vram_mb END", params![ name, kind_name( kind ), vram_mb, now ] ) { Ok( _ ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn resource_snapshot( &self ) -> Result< ResourceSnapshot, AgentError > {
		self.run( |connection| {
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			let resources = match read_resources( connection ) { Ok( resources ) => resources, Err( error ) => return Err( error ) };
			let leases = match read_leases( connection, now ) { Ok( leases ) => leases, Err( error ) => return Err( error ) };
			Ok( ResourceSnapshot { resources, leases } )
		} ).await
	}

	pub async fn recover_resources( &self, owner: &str ) -> Result< usize, AgentError > {
		let owner = owner.to_owned();
		self.run( move |connection| {
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			match connection.execute( "UPDATE local_model_resources SET state='unknown',detail='上次宿主退出；进程存活与后代状态未知，不按旧 PID 操作。',updated_at=?1 WHERE state IN ('loading','ready') AND owner<>?2", params![ now, owner ] ) { Ok( changed ) => Ok( changed ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn reserve_resource_start( &self, name: &str, owner: &str, total_vram_mb: Option< u64 > ) -> Result< (), AgentError > {
		let name = name.to_owned();
		let owner = owner.to_owned();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			let resources = match read_resources( &transaction ) { Ok( resources ) => resources, Err( error ) => return Err( error ) };
			let Some( resource ) = resources.iter().find( |resource| resource.name == name ) else { return Err( AgentError::NotFound( format!( "资源 {name}" ) ) ); };
			if matches!( resource.state, ResourceState::Loading | ResourceState::Ready | ResourceState::Unknown ) { return Err( AgentError::Busy( format!( "资源 {name} 状态为 {}，不能重复启动", state_name( resource.state ) ) ) ); }
			let leases = match read_leases( &transaction, now ) { Ok( leases ) => leases, Err( error ) => return Err( error ) };
			if leases.iter().any( |lease| lease.name == name ) { return Err( AgentError::Busy( format!( "资源 {name} 有使用中的租约" ) ) ); }
			if let Some( total ) = total_vram_mb {
				let used: u64 = resources.iter().filter( |resource| matches!( resource.state, ResourceState::Loading | ResourceState::Ready | ResourceState::Unknown ) ).map( |resource| resource.vram_mb ).sum();
				if resource.vram_mb > total.saturating_sub( used ) { return Err( AgentError::Busy( "已登记资源的显存预算不足；这不是实际 GPU 空闲测量".into() ) ); }
			}
			if let Err( error ) = transaction.execute( "UPDATE local_model_resources SET state='loading',owner=?1,pid=NULL,detail='',updated_at=?2 WHERE name=?3", params![ owner, now, name ] ) { return Err( db::failure( error ) ); }
			match transaction.commit() { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn set_owned_resource_state( &self, name: &str, owner: &str, state: ResourceState, pid: Option< u32 >, detail: &str ) -> Result< (), AgentError > {
		let name = name.to_owned();
		let owner = owner.to_owned();
		let detail: String = detail.chars().take( 1024 ).collect();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			match transaction.execute( "UPDATE local_model_resources SET state=?1,pid=?2,detail=?3,updated_at=?4 WHERE name=?5 AND owner=?6", params![ state_name( state ), pid, detail, now, name, owner ] ) { Ok( 1 ) => {}, Ok( _ ) => return Err( AgentError::Busy( "资源进程所有权已变化".into() ) ), Err( error ) => return Err( db::failure( error ) ) }
			if state == ResourceState::Stopped && let Err( error ) = transaction.execute( "DELETE FROM local_model_leases WHERE name=?1", [ name ] ) { return Err( db::failure( error ) ); }
			match transaction.commit() { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn resource_acquire( &self, name: &str, holder: &str, exclusive: bool, ttl_seconds: u64, note: &str ) -> Result< ResourceLease, AgentError > {
		if name.is_empty() || holder.trim().is_empty() || holder.len() > 256 || note.len() > 4096 { return Err( AgentError::InvalidInput( "租约资源、持有者或备注无效".into() ) ); }
		let name = name.to_owned();
		let holder = holder.to_owned();
		let note = note.to_owned();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			let expires_at = match ttl_expiry( now, ttl_seconds ) { Ok( expires ) => expires, Err( error ) => return Err( error ) };
			let resources = match read_resources( &transaction ) { Ok( resources ) => resources, Err( error ) => return Err( error ) };
			let Some( resource ) = resources.iter().find( |resource| resource.name == name ) else { return Err( AgentError::NotFound( format!( "资源 {name}" ) ) ); };
			if resource.state != ResourceState::Ready { return Err( AgentError::Busy( format!( "资源 {name} 尚未经过健康检查进入 ready" ) ) ); }
			if let Err( error ) = transaction.execute( "DELETE FROM local_model_leases WHERE expires_at<=?1", [ now ] ) { return Err( db::failure( error ) ); }
			let leases = match read_leases( &transaction, now ) { Ok( leases ) => leases, Err( error ) => return Err( error ) };
			if let Some( lease ) = leases.iter().find( |lease| lease.name == name && ( exclusive || lease.exclusive ) ) { return Err( AgentError::Busy( format!( "资源 {name} 由 {} 租用，到期时间 {}", lease.holder, lease.expires_at ) ) ); }
			let lease = ResourceLease { id: Uuid::new_v4().to_string(), name, holder, exclusive, created_at: now, expires_at, note };
			if let Err( error ) = transaction.execute( "INSERT INTO local_model_leases(id,name,holder,exclusive,created_at,expires_at,note) VALUES(?1,?2,?3,?4,?5,?6,?7)", params![ lease.id, lease.name, lease.holder, lease.exclusive, lease.created_at, lease.expires_at, lease.note ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( lease )
		} ).await
	}

	pub async fn resource_renew( &self, id: &str, holder: &str, ttl_seconds: u64 ) -> Result< ResourceLease, AgentError > {
		let id = id.to_owned();
		let holder = holder.to_owned();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			let desired = match ttl_expiry( now, ttl_seconds ) { Ok( expires ) => expires, Err( error ) => return Err( error ) };
			let leases = match read_leases( &transaction, now ) { Ok( leases ) => leases, Err( error ) => return Err( error ) };
			let Some( mut lease ) = leases.into_iter().find( |lease| lease.id == id && lease.holder == holder ) else { return Err( AgentError::NotFound( "租约不存在、已过期或不属于当前持有者".into() ) ); };
			let resources = match read_resources( &transaction ) { Ok( resources ) => resources, Err( error ) => return Err( error ) };
			if !resources.iter().any( |resource| resource.name == lease.name && resource.state == ResourceState::Ready ) { return Err( AgentError::Busy( "租约对应资源已不再 ready，不能续租".into() ) ); }
			lease.expires_at = lease.expires_at.max( desired );
			if let Err( error ) = transaction.execute( "UPDATE local_model_leases SET expires_at=?1 WHERE id=?2 AND holder=?3", params![ lease.expires_at, id, holder ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( lease )
		} ).await
	}

	pub async fn resource_release( &self, id: &str, holder: &str ) -> Result< bool, AgentError > {
		let id = id.to_owned();
		let holder = holder.to_owned();
		self.run( move |connection| { match connection.execute( "DELETE FROM local_model_leases WHERE id=?1 AND holder=?2", params![ id, holder ] ) { Ok( changed ) => Ok( changed == 1 ), Err( error ) => Err( db::failure( error ) ) } } ).await
	}

	pub async fn resource_release_holder( &self, holder: &str ) -> Result< usize, AgentError > {
		let holder = holder.to_owned();
		self.run( move |connection| { match connection.execute( "DELETE FROM local_model_leases WHERE holder=?1", [ holder ] ) { Ok( count ) => Ok( count ), Err( error ) => Err( db::failure( error ) ) } } ).await
	}

	pub async fn reserve_resource_stop( &self, name: &str, owner: &str ) -> Result< (), AgentError > {
		let name = name.to_owned();
		let owner = owner.to_owned();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let now = match db::now() { Ok( now ) => now, Err( error ) => return Err( error ) };
			let leases = match read_leases( &transaction, now ) { Ok( leases ) => leases, Err( error ) => return Err( error ) };
			if leases.iter().any( |lease| lease.name == name ) { return Err( AgentError::Busy( format!( "资源 {name} 仍被租用，不能卸载" ) ) ); }
			match transaction.execute( "UPDATE local_model_resources SET state='loading',detail='正在停止',updated_at=?1 WHERE name=?2 AND owner=?3 AND state='ready'", params![ now, name, owner ] ) { Ok( 1 ) => {}, Ok( _ ) => return Err( AgentError::Busy( "该资源不是当前宿主持有的 ready 进程".into() ) ), Err( error ) => return Err( db::failure( error ) ) }
			match transaction.commit() { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}
}

#[ cfg( test ) ]
#[ path = "resources_tests.rs" ]
mod tests;
