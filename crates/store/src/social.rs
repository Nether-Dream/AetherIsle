//! ::  Project Path  ->  AetherIsle :: crates/store/src/social.rs :: main
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2027-01-02

use crate::{ SqliteStore, db, sessions, work, workspaces };
use aetherisle_core::{ AgentError, Message, SessionId, TurnId };
use rusqlite::{ Connection, OptionalExtension, params };
use serde::{ Deserialize, Serialize };
use sha2::{ Digest, Sha256 };
use uuid::Uuid;

// 渠道归属和工作区可见性彼此独立。解除链接不改变会话目录、工具权限或任何消息。
// 只有收件或首次链接才创建附表。旧档案没有这些表时，列表仍然可以直接打开。
const SCHEMA: &str = "
	CREATE TABLE IF NOT EXISTS social_peers_v1 (
		session_id TEXT PRIMARY KEY REFERENCES sessions(id),
		channel TEXT NOT NULL,
		binding TEXT UNIQUE NOT NULL,
		label TEXT NOT NULL
	);
	CREATE TABLE IF NOT EXISTS social_events_v1 (
		session_id TEXT NOT NULL REFERENCES social_peers_v1(session_id),
		event_key TEXT NOT NULL,
		fingerprint TEXT NOT NULL,
		turn_id TEXT UNIQUE NOT NULL,
		PRIMARY KEY(session_id,event_key)
	);
	CREATE TABLE IF NOT EXISTS social_links_v1 (
		session_id TEXT PRIMARY KEY REFERENCES sessions(id),
		link_id TEXT UNIQUE NOT NULL,
		workspace_id TEXT REFERENCES workspaces_v1(id)
	);";

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct SocialMessage {
	pub channel: String,
	pub instance: String,
	pub sender: String,
	pub message_id: String,
	pub display_name: Option< String >,
	pub text: String,
}

#[ derive( Serialize ) ]
pub struct SocialSession {
	pub id: String,
	pub channel: String,
	pub label: String,
	pub link_id: Option< String >,
	pub workspace_id: Option< String >,
	pub message_seq: i64,
}

fn invalid( text: &str ) -> AgentError { AgentError::InvalidInput( text.into() ) }

fn prepare( connection: &Connection ) -> Result< (), AgentError > {
	match exists( connection ) { Ok( true ) => return Ok( () ), Ok( false ) => {}, Err( error ) => return Err( error ) }
	if let Err( error ) = connection.execute_batch( work::SCHEMA ) { return Err( db::failure( error ) ); }
	match connection.execute_batch( SCHEMA ) { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
}

pub(super) fn exists( connection: &Connection ) -> Result< bool, AgentError > {
	match connection.table_exists( None, "social_peers_v1" ) {
		Ok( value ) => Ok( value ), Err( error ) => Err( db::failure( error ) ),
	}
}

// 长度前缀避免不同字段组合拼成同一来源。昵称可以变化，不参与会话定位。
fn digest( fields: &[ &str ] ) -> String {
	let mut hash = Sha256::new();
	for field in fields {
		hash.update( ( field.len() as u64 ).to_be_bytes() );
		hash.update( field.as_bytes() );
	}
	format!( "{:x}", hash.finalize() )
}

fn identifier( value: &str ) -> bool {
	!value.is_empty() && value.len() <= 256 && value.trim() == value && !value.chars().any( char::is_control )
}

impl SqliteStore {
	// 适配器只提供经过平台授权的原始文本。收件请求不能指定目标会话、工作区、角色或发起执行。
	pub async fn receive_social( &self, profile: Uuid, workspace: &str, input: SocialMessage ) -> Result< SessionId, AgentError > {
		if profile.is_nil() || workspace.trim().is_empty() || input.channel.is_empty() || input.channel.len() > 48
			|| matches!( input.channel.as_str(), "chat" | "work" | "local" )
			|| !input.channel.bytes().all( |ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!( ch, b'-' | b'_' ) )
			|| !identifier( &input.sender ) || !identifier( &input.instance ) || !identifier( &input.message_id )
			|| input.text.trim().is_empty() || input.text.len() > 65536 || input.text.contains( '\0' ) {
			return Err( invalid( "请检查渠道、实例、联系人、消息编号和正文（最多 64 KiB）" ) );
		}
		let key = digest( &[ "social-v1", &profile.to_string(), &input.channel, &input.instance, &input.sender ] );
		let label = match input.display_name {
			Some( name ) if identifier( &name ) && name.chars().count() <= 60 => name,
			Some( _ ) => return Err( invalid( "联系人名称应为 1 到 60 个字符" ) ),
			None => format!( "联系人 {}", &key[..8] ),
		};
		let event = digest( &[ &input.message_id ] );
		let fingerprint = digest( &[ &input.text ] );
		let workspace = workspace.to_owned();
		self.run( move |connection| {
			let tx = match connection.transaction() { Ok( tx ) => tx, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = prepare( &tx ) { return Err( error ); }
			let stamp = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			let peer: Option< String > = match tx.query_row( "SELECT session_id FROM social_peers_v1 WHERE binding=?1", [ &key ], |row| row.get( 0 ) ).optional() {
				Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ),
			};
			let id = match peer {
				Some( raw ) => match raw.parse::< SessionId >() {
					Ok( id ) => id, Err( _ ) => return Err( AgentError::Storage( "社交会话编号无效".into() ) ),
				},
				None => {
					let id = SessionId::new();
					if let Err( error ) = tx.execute( "INSERT INTO sessions(id,title,workspace,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",
						params![ id.to_string(), label, workspace, stamp ] ) { return Err( db::failure( error ) ); }
					if let Err( error ) = tx.execute( "INSERT INTO social_peers_v1(session_id,channel,binding,label) VALUES(?1,?2,?3,?4)",
						params![ id.to_string(), input.channel, key, label ] ) { return Err( db::failure( error ) ); }
					id
				},
			};
			let session = id.to_string();
			let old: Option< String > = match tx.query_row( "SELECT fingerprint FROM social_events_v1 WHERE session_id=?1 AND event_key=?2",
				params![ session, event ], |row| row.get( 0 ) ).optional() {
				Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ),
			};
			if let Some( saved ) = old {
				if saved != fingerprint { return Err( AgentError::Busy( "同一消息编号的内容发生变化，已保留原文".into() ) ); }
				return Ok( id );
			}
			// 外部来信只记入历史，不能抢占正在使用的本地回合、执行待发队列或覆盖草稿。
			match tx.query_row( "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND status='running')", [ &session ], |row| row.get::< _, bool >( 0 ) ) {
				Ok( true ) => return Err( AgentError::Busy( "社交会话正在生成，请按原消息编号重试".into() ) ),
				Ok( false ) => {}, Err( error ) => return Err( db::failure( error ) ),
			}
			let turn = TurnId::new();
			if let Err( error ) = tx.execute( "INSERT INTO turns(id,session_id,status,started_at,finished_at) VALUES(?1,?2,'completed',?3,?3)",
				params![ turn.to_string(), session, stamp ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = sessions::insert_message( &tx, id, turn, &Message::User { content: input.text } ) { return Err( error ); }
			if let Err( error ) = tx.execute( "INSERT INTO social_events_v1(session_id,event_key,fingerprint,turn_id) VALUES(?1,?2,?3,?4)",
				params![ session, event, fingerprint, turn.to_string() ] ) { return Err( db::failure( error ) ); }
			if let Err( error ) = tx.execute( "UPDATE sessions SET updated_at=?2 WHERE id=?1", params![ session, stamp ] ) { return Err( db::failure( error ) ); }
			match tx.commit() { Ok( () ) => Ok( id ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn social_sessions( &self ) -> Result< Vec< SocialSession >, AgentError > {
		self.run( |connection| {
			match exists( connection ) { Ok( true ) => {}, Ok( false ) => return Ok( Vec::new() ), Err( error ) => return Err( error ) }
			// 老档案里的普通对话也可以显式链接。只列出来源和可见性，正文在选中时加载。
			let mut query = match connection.prepare( "
				WITH ids AS (SELECT session_id FROM social_peers_v1 UNION SELECT session_id FROM social_links_v1)
				SELECT i.session_id,coalesce(p.channel,'local'),coalesce(p.label,''),l.link_id,l.workspace_id,
					coalesce((SELECT max(sequence) FROM messages WHERE session_id=i.session_id),0)
				FROM ids i LEFT JOIN social_peers_v1 p ON p.session_id=i.session_id
				LEFT JOIN social_links_v1 l ON l.session_id=i.session_id ORDER BY i.session_id" ) {
				Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ),
			};
			let rows = match query.query_map( [], |row| {
				row.try_into().map( |( id, channel, label, link_id, workspace_id, message_seq )| SocialSession { id, channel, label, link_id, workspace_id, message_seq } )
			} ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
			match rows.collect() { Ok( values ) => Ok( values ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	// 未链接时没有记录；已链接且目录为空表示内置的默认工作区。任务目录绑定仍由 work_locations_v1 独立管理。
	pub async fn link_social( &self, session: SessionId, workspace: Option< Uuid > ) -> Result< Uuid, AgentError > {
		self.run( move |connection| {
			let tx = match connection.transaction() { Ok( tx ) => tx, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = prepare( &tx ) { return Err( error ); }
			if let Some( id ) = workspace && let Err( error ) = workspaces::lookup( &tx, id ) { return Err( error ); }
			let link = Uuid::new_v4();
			let result = tx.execute( "INSERT INTO social_links_v1(session_id,link_id,workspace_id)
				SELECT id,?2,?3 FROM sessions WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM work_v1 WHERE session_id=?1)
				AND NOT EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=?1) ON CONFLICT(session_id) DO NOTHING",
				params![ session.to_string(), link.to_string(), workspace.map( |id| id.to_string() ) ] );
			match result {
				Ok( 1 ) => {}, Ok( _ ) => return Err( AgentError::Busy( "请选择未归档且未链接的社交会话".into() ) ),
				Err( error ) => return Err( db::failure( error ) ),
			}
			match tx.commit() { Ok( () ) => Ok( link ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn unlink_social( &self, session: SessionId, link: Uuid ) -> Result< (), AgentError > {
		self.run( move |connection| {
			match exists( connection ) {
				Ok( true ) => {}, Ok( false ) => return Err( AgentError::NotFound( "没有链接记录".into() ) ), Err( error ) => return Err( error ),
			}
			// 使用版本编号，旧窗口无法解除刚在另一窗口新建的链接。
			match connection.execute( "DELETE FROM social_links_v1 WHERE session_id=?1 AND link_id=?2", params![ session.to_string(), link.to_string() ] ) {
				Ok( 1 ) => Ok( () ), Ok( _ ) => Err( AgentError::Busy( "链接已变更，请刷新后再试".into() ) ),
				Err( error ) => Err( db::failure( error ) ),
			}
		} ).await
	}
}
