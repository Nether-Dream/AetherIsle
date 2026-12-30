//! ::  Project Path  ->  AetherIsle :: crates/hermes_store/src/session_model.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-30

use hermes_core::{ AgentError, SessionId };
use rusqlite::{ Connection, Transaction, TransactionBehavior, params };
use serde::{ Deserialize, Serialize };
use uuid::Uuid;
use crate::{ SqliteStore, db, sessions };

pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS session_models(
	session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id),
	body TEXT NOT NULL
);";

/// 仅保存选型。连接密钥由档案提供，协议使用 Serde 的 snake_case 名称。
#[ derive( Clone, Debug, PartialEq, Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct SessionModel {
	pub provider: String,
	pub endpoint: String,
	pub protocol: String,
	pub model: String,
	/// null 使用服务默认值，字符串 "none" 表示关闭。
	#[ serde( deserialize_with = "Option::deserialize" ) ]
	pub effort: Option< String >,
	pub version: Uuid,
}

impl SessionModel {
	fn valid( &self ) -> bool {
		[ &self.provider, &self.endpoint, &self.protocol, &self.model ].iter().all( |value| !value.trim().is_empty() )
			&& !self.endpoint.contains( [ '?', '#' ] )
			&& !matches!( self.endpoint.split_once( "://" ), Some( ( _, rest ) ) if rest.split( '/' ).next().is_some_and( |host| host.contains( '@' ) ) )
			&& self.protocol.bytes().all( |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' )
			&& self.effort.as_ref().is_none_or( |value| !value.trim().is_empty() )
	}
}

fn read( connection: &Connection, id: SessionId ) -> Result< Option< SessionModel >, AgentError > {
	if let Err( error ) = sessions::require_session( connection, id ) { return Err( error ); }
	let body: String = match connection.query_row( "SELECT body FROM session_models WHERE session_id=?1", [ id.to_string() ], |row| row.get( 0 ) ) {
		Ok( body ) => body,
		Err( rusqlite::Error::QueryReturnedNoRows ) => return Ok( None ),
		Err( error ) => return Err( db::failure( error ) ),
	};
	// 只有缺行才跟随档案。损坏的原文留在库内，不回显到错误消息。
	match serde_json::from_str::< SessionModel >( &body ) {
		Ok( model ) if body.trim_start().starts_with( '{' ) && model.valid() => Ok( Some( model ) ),
		_ => Err( AgentError::Storage( format!( "会话 {id} 的模型绑定损坏" ) ) ),
	}
}

pub(crate) fn insert( tx: &Transaction< '_ >, id: SessionId, model: &SessionModel ) -> Result< (), AgentError > {
	if !model.valid() { return Err( AgentError::InvalidInput( "会话模型绑定无效".into() ) ); }
	let body = match serde_json::to_string( model ) {
		Ok( body ) => body,
		Err( error ) => return Err( AgentError::Storage( error.to_string() ) ),
	};
	match tx.execute( "INSERT INTO session_models(session_id,body) VALUES (?1,?2)", params![ id.to_string(), body ] ) {
		Ok( _ ) => Ok( () ),
		Err( error ) => Err( db::failure( error ) ),
	}
}

pub(crate) fn inherit( tx: &Transaction< '_ >, parent: SessionId, child: SessionId ) -> Result< (), AgentError > {
	match read( tx, parent ) {
		Ok( Some( mut model ) ) => {
			model.version = Uuid::new_v4();
			insert( tx, child, &model )
		},
		Ok( None ) => Ok( () ),
		Err( error ) => Err( error ),
	}
}

impl SqliteStore {
	pub async fn session_model( &self, id: SessionId ) -> Result< Option< SessionModel >, AgentError > {
		self.run( move |connection| read( connection, id ) ).await
	}

	pub async fn set_session_model( &self, id: SessionId, expected: Option< Uuid >, next: Option< SessionModel > ) -> Result< (), AgentError > {
		self.run( move |connection| {
			let tx = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) {
				Ok( tx ) => tx,
				Err( error ) => return Err( db::failure( error ) ),
			};
			let current = match read( &tx, id ) {
				Ok( model ) => model.map( |value| value.version ),
				Err( error ) => return Err( error ),
			};
			if current != expected { return Err( AgentError::Busy( "会话模型已更改，请刷新后重试".into() ) ); }
			if let Some( model ) = &next && current == Some( model.version ) {
				return Err( AgentError::InvalidInput( "更新会话模型需要新版本号".into() ) );
			}
			if current.is_some() && let Err( error ) = tx.execute( "DELETE FROM session_models WHERE session_id=?1", [ id.to_string() ] ) {
				return Err( db::failure( error ) );
			}
			if let Some( model ) = next && let Err( error ) = insert( &tx, id, &model ) { return Err( error ); }
			match tx.commit() { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}
}
