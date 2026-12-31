//! ::  Project Path  ->  AetherIsle :: crates/app/src/web/personal_models.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-17
//! 快捷菜单只读本机目录。配置服务时允许按选中的协议拉取目录，密钥不返回浏览器。

use super::*;
use crate::personal::{ Personal, services::{ Model, Service, valid_id, custom_endpoint } };
use aetherisle_runtime::ProviderProtocol;
use serde_json::Value;

fn invalid( message: &str ) -> ApiError { ApiError( AgentError::InvalidInput( message.into() ) ) }

pub(super) fn info( saved: &Personal, desktop: bool ) -> Value {
	let services: Vec< _ > = saved.services.iter().map( |service| {
		let mut item = json!( service );
		item[ "key_ready" ] = json!( service.key.is_some() );
		// 官方目录可从环境中重新取凭据。只告知是否可用，不把密钥传入页面。
		item[ "env_ready" ] = json!( aetherisle_runtime::personal_providers().any( |preset|
			preset.name == service.provider && preset.base_url == service.endpoint && preset.protocol == service.protocol
				&& std::env::var( preset.key_env ).is_ok_and( |key| !key.trim().is_empty() )
		) );
		item
	} ).collect();
	json!( { "agent_id": saved.agent_id, "drafts": true, "default_core_prompt": aetherisle_runtime::TEXT_PROMPT,
		"reasoning_presets": crate::personal::reasoning::presets(), "services": services, "desktop": desktop, "local_url": saved.local_url(), "preferences": saved.preferences,
		"photo": saved.background().is_file(), "provider": saved.provider, "endpoint": saved.endpoint(),
		"saved_model": saved.model, "problem": saved.problem, "revision": saved.revision } )
}

pub(super) async fn providers() -> Json< Value > {
	Json( Value::Array( aetherisle_runtime::personal_providers().map( |preset| json!( {
		"name": preset.name, "aliases": preset.aliases, "endpoint": preset.base_url, "key_env": preset.key_env, "protocol": preset.protocol,
		"configured": std::env::var( preset.key_env ).is_ok_and( |key| !key.trim().is_empty() )
	} ) ).collect() ) )
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(super) struct Source {
	provider: String,
	port: Option< u16 >,
	endpoint: Option< String >,
	protocol: Option< ProviderProtocol >,
	name: Option< String >,
	api_key: Option< String >,
}

impl Source {
	fn resolve( &self, saved: &Personal ) -> Result< Service, ApiError > {
		let key = self.api_key.as_deref().map( str::trim ).filter( |key| !key.is_empty() );
		let ( endpoint, protocol ) = match ( self.provider.as_str(), self.port, self.endpoint.as_deref() ) {
			( "local", Some( port ), None ) if port != 0 => ( format!( "http://127.0.0.1:{port}/v1" ), ProviderProtocol::ChatCompletions ),
			( "custom", None, Some( raw ) ) => {
				let endpoint = match custom_endpoint( raw, key.is_some() ) { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
				let Some( protocol ) = self.protocol else { return Err( invalid( "请选择 API 协议" ) ); };
				( endpoint, protocol )
			},
			( name, None, None ) => {
				let Some( preset ) = aetherisle_runtime::personal_providers().find( |p| p.name == name ) else { return Err( invalid( "请选择有效服务商" ) ); };
				( preset.base_url.into(), preset.protocol )
			},
			_ => return Err( invalid( "请检查端口或自定义地址" ) ),
		};
		let name = match self.name.as_deref().map( str::trim ) {
			Some( value ) if value.len() > 160 || value.chars().any( char::is_control ) => return Err( invalid( "服务名称过长或含有控制字符" ) ),
			Some( value ) if !value.is_empty() => value.to_owned(),
			_ => String::new(),
		};
		let mut service = Service { provider: self.provider.clone(), name, endpoint, protocol, models: Vec::new(), needs_key: key.is_some(), key: key.map( String::from ) };
		// 仅同一服务、同一地址和同一协议可复用本进程的密钥，改地址不会携带旧密钥。
		if let Some( old ) = saved.services.iter().find( |old| old.same_source( &service ) ) {
			if key.is_none() {
				service.key = old.key.clone();
				service.needs_key = old.needs_key && ( old.key.is_some() || matches!( old.provider.as_str(), "local" | "custom" ) );
			}
			if service.name.is_empty() { service.name = old.name.clone(); }
			service.models = old.models.clone();
		}
		Ok( service )
	}
}

pub(super) async fn models( State( state ): State< Arc< ChatState > >, Json( source ): Json< Source > ) -> Result< Json< Value >, ApiError > {
	let Some( personal ) = &state.personal else { return Err( invalid( "未打开个人档案" ) ); };
	let saved = personal.lock().await.clone();
	let service = match source.resolve( &saved ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let ids = if service.provider == "local" && !service.needs_key {
		match aetherisle_runtime::list_local_models( &service.endpoint ).await { Ok( ids ) => ids, Err( error ) => return Err( ApiError( error ) ) }
	} else {
		let catalog = Model { id: "catalog".into(), ..Default::default() };
		let config = match service.config( saved.profile, Some( state.workspace.clone().into() ), &catalog ) {
			Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ),
		};
		let client = match aetherisle_runtime::OpenAiProvider::new( &config ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "无法初始化服务商连接" ) ) };
		match tokio::time::timeout( std::time::Duration::from_secs( 15 ), client.list_models( true ) ).await {
			Ok( Ok( records ) ) => records.into_iter().map( |item| item.id ).filter( |id| valid_id( id ) ).collect(),
			_ => return Err( invalid( "读取目录失败，请检查地址和密钥，或手动添加模型" ) ),
		}
	};
	Ok( Json( json!( { "models": ids } ) ) )
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(super) struct Selection {
	source: Source,
	model: String,
	revision: Option< Uuid >,
	#[ serde( default ) ]
	confirm: bool,
	// 不传目录即为日常切换，保留当前列表。设置界面可提交一组勾选的模型 ID。
	catalog: Option< Vec< String > >,
	options: Option< Model >,
}

pub(super) async fn connect( State( state ): State< Arc< ChatState > >, Json( choice ): Json< Selection > ) -> Result< Json< Value >, ApiError > {
	let Some( personal ) = &state.personal else { return Err( invalid( "未打开个人档案" ) ); };
	if !valid_id( &choice.model ) { return Err( invalid( "请填写有效的模型 ID" ) ); }
	let saved = personal.lock().await.clone();
	let workspace = Some( state.workspace.clone().into() );
	let mut service = match choice.source.resolve( &saved ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let local = service.provider == "local";
	let mut selected = match choice.options {
		Some( settings ) => settings,
		None => match service.models.iter().find( |m| m.id == choice.model ) {
			Some( item ) => item.clone(), None => Model::default(),
		},
	};
	selected.id = choice.model;
	if selected.label.len() > 160 || selected.label.chars().any( char::is_control ) { return Err( invalid( "请检查模型显示名称" ) ); }
	if let Some( ids ) = choice.catalog {
		if ids.len() > 1024 || ids.iter().any( |id| !valid_id( id ) ) { return Err( invalid( "请保留至多 1024 个有效模型" ) ); }
		let mut old: std::collections::HashMap< _, _ > = service.models.drain( .. ).map( |m| ( m.id.clone(), m ) ).collect();
		let mut seen = std::collections::HashSet::new();
		for id in ids {
			if !seen.insert( id.clone() ) { continue; }
			service.models.push( match old.remove( &id ) { Some( entry ) => entry, None => Model { id, ..Default::default() } } );
		}
	}
	service.models.retain( |m| m.id != selected.id );
	service.models.insert( 0, selected.clone() );
	if service.models.len() > 1024 { return Err( invalid( "每个服务最多保留 1024 个模型" ) ); }
	let mut config = match service.config( saved.profile.clone(), workspace, &selected ) { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	config.system_prompt = saved.preferences.prompt();
	if !choice.confirm && ( !local || !saved.endpoint().is_empty() ) && ( saved.endpoint() != config.base_url || saved.provider != config.launch.provider ) {
		return Err( invalid( "请确认服务变更，后续发送会携带当前会话上下文" ) );
	}
	let model = match aetherisle_runtime::personal_model( &config, &saved.root, state.store.clone() ) {
		Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ),
	};
	// 使用最新的会话位置和偏好。写入失败则保留正在使用的模型，切换期间禁止开始新回合。
	let result = {
		let active = state.active.lock().await;
		if !active.is_empty() { return Err( ApiError( AgentError::Busy( "请等当前回复完成后切换模型".into() ) ) ); }
		let mut current = personal.lock().await;
		if choice.revision != current.revision || saved.revision != current.revision { return Err( invalid( "其他页面已切换模型，请刷新" ) ); }
		let mut next = current.with_connection( &config, local );
		next.services.retain( |old| !old.same_source( &service ) );
		next.services.insert( 0, service );
		if let Err( error ) = state.engine.replace_model( model, || next.save() ) { return Err( ApiError( error ) ); }
		*current = next;
		info( &current, state.desktop )
	};
	if let Err( error ) = state.engine.reap_models().await { eprintln!( "旧连接释放失败：{error}" ); }
	Ok( Json( result ) )
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	use crate::personal::Layout;

	// 只在随机回环端口模拟服务，检查密钥的去向、实际请求体和离线重开。
	#[ tokio::test ]
	async fn custom_service_switch_and_restart() {
		let dir = std::env::temp_dir().join( format!( "aiws-custom-{}", Uuid::new_v4() ) );
		let layout = Layout::new( dir.clone(), None );
		let Ok( ( config, saved ) ) = Personal::open( &layout, true, None, false, false, None, None ).await else { panic!( "新建档案失败" ) };
		let Ok( ( engine, store ) ) = aetherisle_runtime::build_personal_engine( &config, &dir ).await else { panic!( "创建引擎失败" ) };
		let Ok( session ) = store.create_session( ".", "保留原文" ).await else { panic!( "新建会话失败" ) };
		let state = Arc::new( ChatState {
			desktop: false, engine, store, model: String::new(), workspace: ".".into(), profile_name: "测试".into(),
			active: Mutex::new( HashMap::new() ), shutdown: CancellationToken::new(), tasks: TaskTracker::new(), personal: Some( Mutex::new( saved ) ),
		} );
		let Ok( listener ) = TcpListener::bind( "127.0.0.1:0" ).await else { panic!( "监听失败" ) };
		let Ok( address ) = listener.local_addr() else { panic!( "无法获取端口" ) };
		let app = Router::new()
			.route( "/v1/models", get( |headers: HeaderMap| async move {
				assert_eq!( header_text( &headers, "authorization" ), Some( "Bearer mock-personal-key" ) );
				Json( json!( { "data": [ { "id": "a" }, { "id": "b" } ] } ) )
			} ) )
			.route( "/v1/chat/completions", post( |headers: HeaderMap, Json( body ): Json< Value >| async move {
				assert_eq!( header_text( &headers, "authorization" ), Some( "Bearer mock-personal-key" ) );
				assert_eq!( body[ "model" ], "b" );
				let Some( prompt ) = body[ "messages" ][ 0 ][ "content" ].as_str() else { panic!( "缺少核心提示" ) };
				assert!( prompt.contains( "星舟" ) && prompt.contains( "小舟" ) && !prompt.contains( "AiWS" ) && !prompt.contains( "data:image" ) );
				assert_eq!( body[ "reasoning_effort" ], "low" );
				assert_eq!( body[ "max_tokens" ], 192 );
				Json( json!( { "choices": [ { "message": { "role": "assistant", "content": "测试通过" }, "finish_reason": "stop" } ] } ) )
			} ) );
		let server = tokio::spawn( async move { axum::serve( listener, app ).await } );
		let mut source = json!( { "provider": "custom", "name": "模拟站", "protocol": "chat_completions",
			"endpoint": format!( "http://{address}/v1" ), "api_key": "mock-personal-key" } );
		let Ok( request ) = serde_json::from_value( source.clone() ) else { panic!( "读取目录参数" ) };
		let Ok( Json( result ) ) = models( State( state.clone() ), Json( request ) ).await else { panic!( "读取目录" ) };
		assert_eq!( result[ "models" ], json!( [ "a", "b" ] ) );
		let Ok( choice ) = serde_json::from_value( json!( { "source": source, "model": "a", "catalog": [ "a", "b" ], "confirm": true } ) ) else { panic!( "配置参数" ) };
		let Ok( Json( first ) ) = connect( State( state.clone() ), Json( choice ) ).await else { panic!( "初次连接" ) };
		assert!( !first.to_string().contains( "mock-personal-key" ) );
		let mut headers = HeaderMap::new();
		let Some( raw ) = first[ "revision" ].as_str() else { panic!( "缺少版本" ) };
		let Ok( tag ) = raw.parse() else { panic!( "版本格式" ) };
		headers.insert( "x-aiws-revision", tag );
		let mut identity = json!( { "agent": "星舟", "user": "小舟", "agent_avatar": "data:image/jpeg;base64,/9j/AA==" } );
		let Ok( local ) = serde_json::from_value::< crate::personal::Preferences >( json!( { "identity": identity, "plain": false, "ctrl_enter": false } ) ) else { panic!( "本地称呼" ) };
		assert!( !local.prompt().contains( "星舟" ) && !local.prompt().contains( "小舟" ) );
		identity[ "share_names" ] = json!( true );
		let Ok( prefs ) = serde_json::from_value( json!( { "plain": false, "ctrl_enter": false, "identity": identity } ) ) else { panic!( "配置称呼" ) };
		let Ok( change ) = save_preferences( State( state.clone() ), headers.clone(), Json( prefs ) ).await else { panic!( "保存称呼" ) };
		let Some( revision ) = header_text( change.headers(), "x-aiws-revision" ) else { panic!( "更新版本" ) };
		assert!( save_preferences( State( state.clone() ), headers, Json( Default::default() ) ).await.is_err() );
		source[ "api_key" ] = Value::Null;
		let Ok( choice ) = serde_json::from_value( json!( { "source": source, "model": "b", "revision": revision, "confirm": true,
			"options": { "effort": "low", "max_output_tokens": 192, "compression": { "budget": 6144, "trigger": 4800, "keep": 2, "self_review": true } } } ) ) else { panic!( "快捷切换参数" ) };
		let Ok( Json( second ) ) = connect( State( state.clone() ), Json( choice ) ).await else { panic!( "切换模型" ) };
		let Ok( preview ) = state.engine.inspect_context( session.id ).await else { panic!( "预览失败" ) };
		assert_eq!( preview[ "budget" ], 6144 );
		assert_eq!( preview[ "trigger" ], 4800 );
		assert_eq!( second[ "services" ][ 0 ][ "models" ][ 1 ][ "id" ], "a" );
		let Ok( revision ) = serde_json::from_value( second[ "revision" ].clone() ) else { panic!( "版本" ) };
		let input = TurnRequest { draft: None, text: "测试".into(), attachments: Vec::new(), revision };
		let Ok( response ) = run_turn( State( state.clone() ), Path( session.id ), HeaderMap::new(), Json( input ) ).await else { panic!( "发送" ) };
		let Ok( body ) = axum::body::to_bytes( response.into_response().into_body(), 65536 ).await else { panic!( "读取流" ) };
		assert!( String::from_utf8_lossy( &body ).contains( "测试通过" ) );
		let Some( personal ) = &state.personal else { panic!( "档案" ) };
		let saved = personal.lock().await.clone();
		source[ "endpoint" ] = json!( format!( "http://{address}/different" ) );
		let Ok( request ) = serde_json::from_value::< Source >( source ) else { panic!( "修改地址" ) };
		assert!( matches!( request.resolve( &saved ), Ok( service ) if service.key.is_none() ) );
		assert!( matches!( std::fs::read_to_string( dir.join( "personal.json" ) ), Ok( file ) if !file.contains( "mock-personal-key" ) ) );
		assert!( state.engine.shutdown().await.is_ok() );
		drop( state );
		server.abort();
		let Ok( ( offline, reopened ) ) = Personal::open( &layout, true, None, false, false, None, None ).await else { panic!( "离线重开" ) };
		assert!( offline.model.is_empty() && reopened.problem.is_some() && reopened.model == "b" );
		assert!( std::fs::remove_dir_all( dir ).is_ok() );
	}

	#[ test ]
	fn custom_address_boundaries() {
		for url in [ "file:///x", "https://a:b@test.invalid", "https://example.invalid/v1#secret", "https://example.invalid/v1?key=secret", "http://example.invalid", "http://169.254.169.254" ] {
			assert!( custom_endpoint( url, false ).is_err() );
		}
		assert!( custom_endpoint( "http://192.168.1.20:8080/v1", true ).is_err() );
		assert!( custom_endpoint( "http://192.168.1.20:8080/v1", false ).is_ok() );
		assert!( custom_endpoint( "https://example.invalid/v1", true ).is_ok() );
	}
}
