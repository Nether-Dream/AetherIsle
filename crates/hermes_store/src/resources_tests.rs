//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/resources_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 00:00:00 Mon

use super::*;
use std::path::PathBuf;

struct Fixture { store: SqliteStore, _directory: TestDirectory }

struct TestDirectory { root: PathBuf, parent: PathBuf }

impl Drop for TestDirectory {
	fn drop( &mut self ) {
		let resolved = match std::fs::canonicalize( &self.root ) { Ok( resolved ) => resolved, Err( _ ) => return };
		if resolved.parent() != Some( self.parent.as_path() ) { return; }
		let Some( name ) = resolved.file_name() else { return; };
		let Some( name ) = name.to_str() else { return; };
		if !name.starts_with( "hermes-resource-test-" ) { return; }
		if let Err( error ) = std::fs::remove_dir_all( &resolved ) { eprintln!( "清理资源测试目录：{error}" ); }
	}
}

fn fixture() -> Fixture {
	let parent = match std::fs::canonicalize( std::env::temp_dir() ) { Ok( parent ) => parent, Err( error ) => panic!( "{error}" ) };
	let root = parent.join( format!( "hermes-resource-test-{}", Uuid::new_v4() ) );
	if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
	let store = match SqliteStore::open( root.join( "state.db" ) ) { Ok( store ) => store, Err( error ) => panic!( "{error}" ) };
	Fixture { store, _directory: TestDirectory { root, parent } }
}

async fn ready( store: &SqliteStore, name: &str, vram: u64 ) {
	if let Err( error ) = store.register_resource( name, ResourceKind::Model, vram ).await { panic!( "{error}" ); }
	if let Err( error ) = store.reserve_resource_start( name, "owner", None ).await { panic!( "{error}" ); }
	if let Err( error ) = store.set_owned_resource_state( name, "owner", ResourceState::Ready, Some( 123 ), "fixture" ).await { panic!( "{error}" ); }
}

#[ tokio::test ]
async fn exclusive_lease_acquire_is_atomic_and_shared_lease_conflicts_are_consistent() {
	let fixture = fixture();
	ready( &fixture.store, "model", 100 ).await;
	let ( first, second ) = tokio::join!( fixture.store.resource_acquire( "model", "a", true, 60, "" ), fixture.store.resource_acquire( "model", "b", true, 60, "" ) );
	let winning = match ( first, second ) { ( Ok( lease ), Err( AgentError::Busy( _ ) ) ) | ( Err( AgentError::Busy( _ ) ), Ok( lease ) ) => lease, results => panic!( "独占竞争结果无效：{results:?}" ) };
	assert!( matches!( fixture.store.resource_release( &winning.id, "wrong-holder" ).await, Ok( false ) ) );
	assert!( matches!( fixture.store.resource_release( &winning.id, &winning.holder ).await, Ok( true ) ) );
	assert!( fixture.store.resource_acquire( "model", "a", false, 60, "" ).await.is_ok() );
	assert!( fixture.store.resource_acquire( "model", "b", false, 60, "" ).await.is_ok() );
	assert!( matches!( fixture.store.resource_acquire( "model", "c", true, 60, "" ).await, Err( AgentError::Busy( _ ) ) ) );
}

#[ tokio::test ]
async fn renewal_never_shortens_or_revives_expired_lease_and_cannot_use_other_holder() {
	let fixture = fixture();
	ready( &fixture.store, "model", 100 ).await;
	let lease = match fixture.store.resource_acquire( "model", "a", true, 3600, "" ).await { Ok( lease ) => lease, Err( error ) => panic!( "{error}" ) };
	let renewed = match fixture.store.resource_renew( &lease.id, "a", 1 ).await { Ok( lease ) => lease, Err( error ) => panic!( "{error}" ) };
	assert_eq!( renewed.expires_at, lease.expires_at );
	assert!( fixture.store.resource_renew( &lease.id, "b", 86400 ).await.is_err() );
	let id = lease.id.clone();
	if let Err( error ) = fixture.store.run( move |connection| { match connection.execute( "UPDATE local_model_leases SET expires_at=0 WHERE id=?1", [ id ] ) { Ok( _ ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) } } ).await { panic!( "{error}" ); }
	assert!( fixture.store.resource_renew( &lease.id, "a", 86400 ).await.is_err() );
	assert!( fixture.store.resource_acquire( "model", "b", true, 60, "" ).await.is_ok() );
}

#[ tokio::test ]
async fn vram_reservation_is_atomic_and_unknown_state_retains_budget_without_process_operations() {
	let fixture = fixture();
	for name in [ "a", "b" ] { if let Err( error ) = fixture.store.register_resource( name, ResourceKind::Embedding, 70 ).await { panic!( "{error}" ); } }
	let ( a, b ) = tokio::join!( fixture.store.reserve_resource_start( "a", "old", Some( 100 ) ), fixture.store.reserve_resource_start( "b", "old", Some( 100 ) ) );
	assert!( matches!( ( a, b ), ( Ok( () ), Err( AgentError::Busy( _ ) ) ) | ( Err( AgentError::Busy( _ ) ), Ok( () ) ) ) );
	assert!( matches!( fixture.store.recover_resources( "new" ).await, Ok( 1 ) ) );
	let snapshot = match fixture.store.resource_snapshot().await { Ok( snapshot ) => snapshot, Err( error ) => panic!( "{error}" ) };
	assert_eq!( snapshot.resources.iter().filter( |resource| resource.state == ResourceState::Unknown ).count(), 1 );
	for name in [ "a", "b" ] { assert!( matches!( fixture.store.reserve_resource_start( name, "new", Some( 100 ) ).await, Err( AgentError::Busy( _ ) ) ) ); }
}

#[ tokio::test ]
async fn active_lease_prevents_stop_and_stop_reservation_prevents_new_leases() {
	let fixture = fixture();
	ready( &fixture.store, "model", 100 ).await;
	let lease = match fixture.store.resource_acquire( "model", "a", true, 60, "" ).await { Ok( lease ) => lease, Err( error ) => panic!( "{error}" ) };
	assert!( matches!( fixture.store.reserve_resource_stop( "model", "owner" ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( matches!( fixture.store.resource_release( &lease.id, "a" ).await, Ok( true ) ) );
	assert!( fixture.store.reserve_resource_stop( "model", "owner" ).await.is_ok() );
	assert!( matches!( fixture.store.resource_acquire( "model", "b", true, 60, "" ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( fixture.store.set_owned_resource_state( "model", "wrong-owner", ResourceState::Stopped, None, "" ).await.is_err() );
}

#[ tokio::test ]
async fn restart_preserves_unknown_budget_and_existing_lease_despite_new_configuration() {
	let Fixture { store, _directory: directory } = fixture();
	ready( &store, "model", 70 ).await;
	let lease = match store.resource_acquire( "model", "session:old", true, 3600, "persist" ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	drop( store );
	let store = match SqliteStore::open( directory.root.join( "state.db" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = store.recover_resources( "new-owner" ).await { panic!( "{error}" ); }
	if let Err( error ) = store.register_resource( "model", ResourceKind::Model, 0 ).await { panic!( "{error}" ); }
	if let Err( error ) = store.register_resource( "new", ResourceKind::Model, 40 ).await { panic!( "{error}" ); }
	let snapshot = match store.resource_snapshot().await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let Some( old ) = snapshot.resources.iter().find( |value| value.name == "model" ) else { panic!( "missing resource" ); };
	assert_eq!( old.state, ResourceState::Unknown );
	assert_eq!( old.vram_mb, 70 );
	assert_eq!( old.pid, Some( 123 ) );
	assert_eq!( snapshot.leases.len(), 1 );
	assert_eq!( snapshot.leases[ 0 ].id, lease.id );
	assert_eq!( snapshot.leases[ 0 ].expires_at, lease.expires_at );
	assert!( matches!( store.reserve_resource_start( "new", "new-owner", Some( 100 ) ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( store.reconcile_resource_stopped( "model", &old.owner, old.updated_at, "cannot while lease active" ).await.is_err() );
}
