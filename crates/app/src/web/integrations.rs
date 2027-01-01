//! ::  Project Path  ->  AetherIsle :: crates/app/src/web/integrations.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-20
//! 只返回管理页需要的公开字段。密钥、启动参数、环境变量和请求头留在本地服务端。
use super::*;
use aetherisle_runtime::extensions;

#[ derive( Deserialize ) ]
pub(super) struct Selection { session: Option< SessionId > }

pub(super) async fn list( State( state ): State< Arc< ChatState > >, Query( query ): Query< Selection > ) -> Result< Json< serde_json::Value >, ApiError > {
	let Some( personal ) = &state.personal else { return Err( invalid( "仅限个人模式" ) ); };
	let saved = personal.lock().await;
	let mut warnings = Vec::new();
	let plugins = match extensions::list_for( &saved.root, &saved.profile ) {
		Ok( plugins ) => plugins.into_iter().map( |item| json!( {
			"manifest": item.manifest, "enabled": item.enabled, "channel": item.release_channel, "warnings": item.warnings
		} ) ).collect::< Vec< _ > >(),
		Err( error ) => { warnings.push( error.to_string() ); Vec::new() },
	};
	let connections = match query.session { Some( id ) => saved.tools.names( id ), None => Default::default() };
	let servers = match aetherisle_runtime::check_mcp_root( &saved.profile ).and_then( |()| aetherisle_runtime::list_mcp_servers( &saved.profile ) ) {
		Ok( items ) => items.into_iter().map( |item| json!( {
			"name": item.name, "enabled": item.enabled, "transport": item.transport, "command": item.command, "can_use_workspace": item.supports_task_directory(), "tools": connections.get( &item.name )
		} ) ).collect::< Vec< _ > >(),
		Err( error ) => { warnings.push( error.to_string() ); Vec::new() },
	};
	Ok( Json( json!( { "plugins": plugins, "servers": servers, "warnings": warnings } ) ) )
}

#[ derive( Deserialize ) ]
#[ serde( tag = "action", rename_all = "snake_case", deny_unknown_fields ) ]
pub(super) enum Change {
	Install { document: String },
	Plugin { name: String, enabled: bool },
	Import { filename: String, document: String },
	Server { name: String, enabled: bool },
	Connect { name: String, session: SessionId, #[ serde( default ) ] use_workspace: bool },
	Disconnect { name: String, session: SessionId },
}

fn invalid( message: &str ) -> ApiError { ApiError( AgentError::InvalidInput( message.into() ) ) }

pub(super) async fn change( State( state ): State< Arc< ChatState > >, headers: HeaderMap, Json( request ): Json< Change > ) -> Result< Json< serde_json::Value >, ApiError > {
	let Some( personal ) = &state.personal else { return Err( invalid( "仅限个人模式" ) ); };
	let active = state.active.lock().await;
	let mut saved = personal.lock().await;
	if !matches!( client_revision( &headers ), Ok( revision ) if revision == saved.revision ) {
		return Err( ApiError( AgentError::Busy( "其他窗口已更改设置，请先刷新".into() ) ) );
	}
	if !active.is_empty() { return Err( ApiError( AgentError::Busy( "请等待回复结束再调整扩展".into() ) ) ); }
	let home = &saved.profile;
	match request {
		Change::Install { document } => {
			if let Err( error ) = extensions::install_document( &saved.root, document.as_bytes() ) { return Err( ApiError( error ) ); }
		},
		Change::Plugin { name, enabled } => {
			if let Err( error ) = extensions::set_enabled_for( &saved.root, home, &name, enabled ) { return Err( ApiError( error ) ); }
			let context = saved.preferences.compose( &saved ).0;
			if let Err( error ) = state.engine.replace_context( Arc::new( context ), || Ok( () ) ) { return Err( ApiError( error ) ); }
		},
		Change::Import { filename, document } => {
			match aetherisle_runtime::import_mcp_document( home, std::path::Path::new( &filename ), document.as_bytes() ) {
				Ok( servers ) if servers.is_empty() => return Err( invalid( "没有可导入的服务，请检查配置格式或重名项" ) ),
				Ok( _ ) => {},
				Err( error ) => return Err( ApiError( error ) ),
			}
		},
		Change::Server { name, enabled } => {
			if let Err( error ) = aetherisle_runtime::check_mcp_root( home ).and_then( |()| aetherisle_runtime::set_mcp_server_enabled( home, &name, enabled ) ) { return Err( ApiError( error ) ); }
			if !enabled && let Err( error ) = saved.tools.disconnect( None, &name ) { return Err( ApiError( error ) ); }
		},
		Change::Connect { name, session, use_workspace } => {
			let sessions = match state.store.list_sessions().await { Ok( sessions ) => sessions, Err( error ) => return Err( ApiError( error ) ) };
			let archived = match state.store.archived_ids().await { Ok( ids ) => ids, Err( error ) => return Err( ApiError( error ) ) };
			if archived.contains( &session ) || !sessions.iter().any( |row| row.id == session ) { return Err( invalid( "请先打开一个未归档的会话" ) ); }
			let directory = if use_workspace {
				match workspaces::task_root( &state, session ).await { Ok( value ) => Some( value ), Err( error ) => return Err( error ) }
			} else { None };
			match tokio::time::timeout( Duration::from_secs( 20 ), saved.tools.connect_at( session, home, &name, directory.as_deref() ) ).await {
				Ok( Ok( () ) ) => {},
				Ok( Err( error ) ) => return Err( ApiError( error ) ),
				Err( _ ) => return Err( invalid( "连接超时，请检查服务配置" ) ),
			}
		},
		Change::Disconnect { name, session } => {
			if let Err( error ) = saved.tools.disconnect( Some( session ), &name ) { return Err( ApiError( error ) ); }
		},
	}
	saved.revision = Some( Uuid::new_v4() );
	Ok( Json( json!( { "revision": saved.revision } ) ) )
}
