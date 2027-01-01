//! ::  Project Path  ->  AetherIsle :: crates/runtime/src/session_tools.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-20
//! 服务配置随档案保存。正在运行的连接仅属于主动接入它的会话，归档或退出时释放。
use std::{ collections::{ BTreeMap, HashMap }, path::Path, sync::{ Arc, RwLock } };
use aetherisle_core::{ AgentError, SessionId, ToolCall, ToolExecutor, ToolOutput, ToolSpec };
use tokio_util::sync::CancellationToken;
use crate::McpTools;

type Connections = BTreeMap< String, Arc< McpTools > >;

#[ derive( Default ) ]
pub struct SessionTools( RwLock< HashMap< SessionId, Connections > > );

fn busy() -> AgentError { AgentError::Busy( "工具状态暂时不可用".into() ) }

impl SessionTools {
	pub fn names( &self, session: SessionId ) -> BTreeMap< String, Vec< String > > {
		let Ok( map ) = self.0.read() else { return BTreeMap::new(); };
		let Some( items ) = map.get( &session ) else { return BTreeMap::new(); };
		items.iter().map( |( name, server )| ( name.clone(), server.specifications().into_iter().map( |tool| tool.name ).collect() ) ).collect()
	}

	pub async fn connect( &self, session: SessionId, home: &Path, name: &str ) -> Result< (), AgentError > {
		self.connect_at( session, home, name, None ).await
	}

	// 只修改本次 stdio 子进程的 cwd，不改主进程或共享的 server.json。
	pub async fn connect_at( &self, session: SessionId, home: &Path, name: &str, project: Option< &Path > ) -> Result< (), AgentError > {
		if self.names( session ).contains_key( name ) { return Ok( () ); }
		let result = match project {
			Some( directory ) => McpTools::load_at( home, name, directory ).await,
			None => McpTools::load_named( home, name ).await,
		};
		let server = match result { Ok( server ) => server, Err( error ) => return Err( error ) };
		let specs = server.specifications();
		if specs.is_empty() { return Err( AgentError::Tool( "未找到可用工具，请检查服务开关、连接和工具过滤设置".into() ) ); }
		let Ok( mut map ) = self.0.write() else { return Err( busy() ); };
		let items = map.entry( session ).or_default();
		if items.values().flat_map( |item| item.specifications() ).any( |old| specs.iter().any( |new| new.name == old.name ) ) {
			return Err( AgentError::InvalidInput( "与本会话已有工具重名，请修改服务名".into() ) );
		}
		items.insert( name.into(), Arc::new( server ) );
		Ok( () )
	}

	pub fn disconnect( &self, session: Option< SessionId >, name: &str ) -> Result< (), AgentError > {
		let Ok( mut map ) = self.0.write() else { return Err( busy() ); };
		for ( id, items ) in map.iter_mut() {
			if session.is_none() || session == Some( *id ) { items.remove( name ); }
		}
		map.retain( |_, items| !items.is_empty() );
		Ok( () )
	}
}

#[ async_trait::async_trait ]
impl ToolExecutor for SessionTools {
	fn specifications( &self ) -> Vec< ToolSpec > { Vec::new() }

	fn specifications_for( &self, session: SessionId ) -> Vec< ToolSpec > {
		let Ok( map ) = self.0.read() else { return Vec::new(); };
		map.get( &session ).into_iter().flat_map( |items| items.values() ).flat_map( |item| item.specifications() ).collect()
	}

	async fn execute( &self, session: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		// 执行时再次按会话查找，避免模型猜中其他会话的工具名。
		let server = {
			let Ok( map ) = self.0.read() else { return Err( busy() ); };
			map.get( &session ).and_then( |items| items.values().find( |item| item.specifications().iter().any( |tool| tool.name == call.name ) ) ).cloned()
		};
		let Some( server ) = server else { return Err( AgentError::NotFound( "本会话未接入该工具".into() ) ); };
		server.execute( call, cancel ).await
	}

	async fn release_session( &self, session: SessionId ) -> Result< (), AgentError > {
		let Ok( mut map ) = self.0.write() else { return Err( busy() ); };
		map.remove( &session );
		Ok( () )
	}

	async fn shutdown( &self ) -> Result< (), AgentError > {
		let Ok( mut map ) = self.0.write() else { return Err( busy() ); };
		map.clear();
		Ok( () )
	}
}
