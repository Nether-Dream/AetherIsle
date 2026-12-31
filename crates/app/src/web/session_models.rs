//! ::  Project Path  ->  AetherIsle :: crates/app/src/web/session_models.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-30
//! 个人版的会话选型。目录由档案管理，聊天仅保存引用，不收 API Key。

use super::*;
use crate::personal::Personal;
use aetherisle_store::SessionModel;
use serde_json::Value;

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(super) struct Change {
	revision: Option< Uuid >,
	version: Option< Uuid >,
	// 只有显式传 null 才表示重新跟随档案默认，缺字段不能清除已选模型。
	#[ serde( deserialize_with = "Option::deserialize" ) ]
	selection: Option< Choice >,
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Choice {
	provider: String,
	endpoint: String,
	protocol: String,
	model: String,
	effort: Option< String >,
}

fn stale() -> ApiError {
	ApiError( AgentError::Busy( "模型或档案已在其他页面更新，请刷新后确认再发送".into() ) )
}

pub(super) fn describe( saved: &Personal, workspace: &str, selection: Option< &SessionModel > ) -> Value {
	let Some( choice ) = selection else { return Value::Null; };
	let mut data = json!( choice );
	// 未配置密钥、目录已修改时仍能打开历史。显示原选择，绝不改投档案的默认地址。
	data[ "problem" ] = match saved.selection_config( choice, workspace ) {
		Ok( _ ) => Value::Null, Err( error ) => json!( error.to_string() ),
	};
	data
}

pub(super) async fn change(
	State( state ): State< Arc< ChatState > >, Path( id ): Path< SessionId >, Json( change ): Json< Change >,
) -> Result< Json< Value >, ApiError > {
	let Some( personal ) = &state.personal else { return Err( ApiError( AgentError::NotFound( "个人档案".into() ) ) ); };
	let active = state.active.lock().await;
	if active.contains_key( &id ) { return Err( ApiError( AgentError::Busy( "请等本会话回复完成后再切换模型".into() ) ) ); }
	let saved = personal.lock().await;
	if change.revision != saved.revision { return Err( stale() ); }
	let next = change.selection.map( |choice| SessionModel {
		provider: choice.provider, endpoint: choice.endpoint, protocol: choice.protocol,
		model: choice.model, effort: choice.effort, version: Uuid::new_v4(),
	} );
	if let Some( choice ) = &next && let Err( error ) = saved.selection_config( choice, &state.workspace ) {
		return Err( ApiError( error ) );
	}
	let mut data = json!( next );
	if data.is_object() { data[ "problem" ] = Value::Null; }
	match state.store.set_session_model( id, change.version, next ).await {
		Ok( () ) => Ok( Json( json!( { "selection": data } ) ) ),
		Err( error ) => Err( ApiError( error ) ),
	}
}

fn client_version( headers: &HeaderMap ) -> Result< Option< Uuid >, ApiError > {
	let mut values = headers.get_all( "x-aetherisle-selection" ).iter();
	let Some( raw ) = values.next() else { return Ok( None ); };
	if values.next().is_none() && let Ok( value ) = raw.to_str() && let Ok( id ) = Uuid::parse_str( value ) {
		return Ok( Some( id ) );
	}
	Err( ApiError( AgentError::InvalidInput( "会话模型版本无效".into() ) ) )
}

// 附件提取可能持续数秒。先用目标模型判断格式，登记回合前再检查两个版本，
// 不在耗时的解析期间锁定其它会话，也不允许旧请求在切换后换地址发送。
pub(super) struct RequestModel {
	pub engine: Arc< Engine >,
	revision: Option< Uuid >,
	version: Option< Uuid >,
}

impl RequestModel {
	pub async fn load( state: &ChatState, id: SessionId, headers: &HeaderMap, revision: Option< Uuid > ) -> Result< Self, ApiError > {
		let Some( personal ) = &state.personal else {
			return Ok( Self { engine: state.engine.clone(), revision: None, version: None } );
		};
		let version = match client_version( headers ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let saved = personal.lock().await;
		if saved.revision != revision { return Err( stale() ); }
		let selection = match state.store.session_model( id ).await { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
		if selection.as_ref().map( |choice| choice.version ) != version { return Err( stale() ); }
		match saved.engine_for_selection( &state.engine, &state.store, &state.workspace, selection.as_ref() ) {
			Ok( engine ) => Ok( Self { engine, revision, version } ), Err( error ) => Err( ApiError( error ) ),
		}
	}

	// 调用方持有 active 锁，模型变更与入队、开新回合互斥。
	pub async fn check( &self, state: &ChatState, id: SessionId ) -> Result< (), ApiError > {
		let Some( personal ) = &state.personal else { return Ok( () ); };
		if personal.lock().await.revision != self.revision { return Err( stale() ); }
		match state.store.session_model( id ).await {
			Ok( value ) if value.as_ref().map( |choice| choice.version ) == self.version => Ok( () ),
			Ok( _ ) => Err( stale() ), Err( error ) => Err( ApiError( error ) ),
		}
	}
}

pub(super) async fn inspect( state: &ChatState, id: SessionId ) -> Result< ( Arc< Engine >, Option< Uuid > ), ApiError > {
	let Some( personal ) = &state.personal else { return Ok( ( state.engine.clone(), None ) ); };
	let saved = personal.lock().await;
	let selection = match state.store.session_model( id ).await { Ok( value ) => value, Err( error ) => return Err( ApiError( error ) ) };
	match saved.engine_for_selection( &state.engine, &state.store, &state.workspace, selection.as_ref() ) {
		Ok( engine ) => Ok( ( engine, selection.map( |choice| choice.version ) ) ), Err( error ) => Err( ApiError( error ) ),
	}
}
