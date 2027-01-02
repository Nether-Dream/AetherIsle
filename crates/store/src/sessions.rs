//! ::  Project Path  ->  AetherIsle :: crates/store/src/sessions.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:58:00 Sun

use async_trait::async_trait;
use aetherisle_core::{ AgentError, InputAttachment, Message, ModelUsage, Session, SessionId, SessionStore, ToolCall, TurnId, TurnStatus };
use rusqlite::{ Connection, TransactionBehavior, params };
use uuid::Uuid;
use crate::{ SqliteStore, db };

pub(crate) fn require_session( connection: &Connection, session: SessionId ) -> Result< (), AgentError > {
	let exists: bool = match connection.query_row( "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)", [ session.to_string() ], |row| row.get( 0 ) ) {
		Ok( value ) => value,
		Err( error ) => return Err( db::failure( error ) ),
	};
	if( exists ) { Ok( () ) } else { Err( AgentError::NotFound( format!( "会话 {session}" ) ) ) }
}

pub(crate) fn require_turn( connection: &Connection, session: SessionId, turn: TurnId ) -> Result< (), AgentError > {
	if let Err( error ) = require_session( connection, session ) { return Err( error ); }
	let running: bool = match connection.query_row( "SELECT EXISTS(SELECT 1 FROM turns WHERE id = ?1 AND session_id = ?2 AND status = 'running')", params![ turn.to_string(), session.to_string() ], |row| row.get( 0 ) ) {
		Ok( value ) => value,
		Err( error ) => return Err( db::failure( error ) ),
	};
	if( running ) { Ok( () ) } else { Err( AgentError::Storage( format!( "回合 {turn} 不属于该会话的活动回合" ) ) ) }
}

impl SqliteStore {
	pub async fn create_session_with_draft( &self, workspace: &str, title: &str, draft: Option< Uuid > ) -> Result< Session, AgentError > {
		self.create_session_with_draft_and_model( workspace, title, draft, None ).await
	}

	pub async fn create_session_with_draft_and_model( &self, workspace: &str, title: &str, draft: Option< Uuid >, model: Option< crate::SessionModel > ) -> Result< Session, AgentError > {
		if workspace.trim().is_empty() { return Err( AgentError::InvalidInput( "工作区不能为空".into() ) ); }
		let workspace = workspace.to_owned();
		let title = title.to_owned();
		self.run( move |connection| {
			let timestamp = match db::now() { Ok( value ) => value, Err( error ) => return Err( error ) };
			let session = Session { id: SessionId::new(), title, workspace, created_at: timestamp, updated_at: timestamp };
			let tx = match connection.transaction() { Ok( tx ) => tx, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = tx.execute( "INSERT INTO sessions(id, title, workspace, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)", params![ session.id.to_string(), session.title, session.workspace, timestamp ] ) { return Err( db::failure( error ) ); }
			if let Some( revision ) = draft && let Err( error ) = crate::drafts::transfer( &tx, session.id, revision, true ) { return Err( error ); }
			if let Some( model ) = model && let Err( error ) = crate::session_model::insert( &tx, session.id, &model ) { return Err( error ); }
			match tx.commit() { Ok( () ) => Ok( session ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	// 此视图只用于界面。列表不读附件文件，个别图片不可用也能继续浏览文字。
	pub async fn message_previews( &self, session: SessionId ) -> Result< Vec< Message >, AgentError > {
		match self.conversation_preview( session ).await {
			Ok( ( messages, _ ) ) => Ok( messages ), Err( error ) => Err( error ),
		}
	}

	// 来信标记和消息在同一次读取中取得，避免另一窗口撤销消息后下标错位。
	pub async fn conversation_preview( &self, session: SessionId ) -> Result< ( Vec< Message >, Vec< usize > ), AgentError > {
		self.run( move |connection| {
			if let Err( error ) = require_session( connection, session ) { return Err( error ); }
			let ( rows, incoming ) = match read_rows( connection, session, None, true ) { Ok( data ) => data, Err( error ) => return Err( error ) };
			if let Err( error ) = pending_calls( &rows ) { return Err( error ); }
			Ok( ( rows, incoming ) )
		} ).await
	}

	// 预览按历史列表中的位置取单条消息，避免每张图片都反序列化整段历史。
	pub async fn message_at( &self, session: SessionId, index: u32 ) -> Result< Message, AgentError > {
		self.run( move |connection| {
			let body: String = match connection.query_row(
				"SELECT body FROM messages WHERE session_id = ?1 ORDER BY sequence LIMIT 1 OFFSET ?2",
				params![ session.to_string(), index ], |row| row.get( 0 ),
			) {
				Ok( body ) => body,
				Err( rusqlite::Error::QueryReturnedNoRows ) => return Err( AgentError::NotFound( "消息不存在".into() ) ),
				Err( error ) => return Err( db::failure( error ) ),
			};
			match crate::objects::decode( connection, &body ) {
				Ok( message ) => Ok( message ),
				Err( error ) => Err( AgentError::Storage( format!( "消息格式无效：{error}" ) ) ),
			}
		} ).await
	}
}

pub(crate) fn read_messages( connection: &Connection, session: SessionId, turn: Option< TurnId > ) -> Result< Vec< Message >, AgentError > {
	read_rows( connection, session, turn, false ).map( |( rows, _ )| rows )
}

fn read_rows( connection: &Connection, session: SessionId, turn: Option< TurnId >, preview: bool ) -> Result< ( Vec< Message >, Vec< usize > ), AgentError > {
	let turn = match turn {
		Some( turn ) => Some( turn.to_string() ),
		None => None,
	};
	// 只给渠道实际投递的回合加来信标记。同一条查询按顺序读出，撤销后也不会把本机提问标成来信。
	let track = preview && match crate::social::exists( connection ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let sql = if track {
		"SELECT m.body,e.turn_id IS NOT NULL FROM messages m
		 LEFT JOIN social_events_v1 e ON m.turn_id=e.turn_id AND m.session_id=e.session_id
		 WHERE m.session_id=?1 AND (?2 IS NULL OR m.turn_id=?2) ORDER BY m.sequence"
	} else { "SELECT body FROM messages WHERE session_id = ?1 AND (?2 IS NULL OR turn_id = ?2) ORDER BY sequence" };
	let mut statement = match connection.prepare( sql ) {
		Ok( statement ) => statement,
		Err( error ) => return Err( db::failure( error ) ),
	};
	let mut rows = match statement.query( params![ session.to_string(), turn ] ) {
		Ok( rows ) => rows,
		Err( error ) => return Err( db::failure( error ) ),
	};
	let mut messages = Vec::new();
	let mut incoming = Vec::new();
	loop {
		let row = match rows.next() {
			Ok( Some( row ) ) => row,
			Ok( None ) => break,
			Err( error ) => return Err( db::failure( error ) ),
		};
		let body: String = match row.get( 0 ) {
			Ok( body ) => body,
			Err( error ) => return Err( db::failure( error ) ),
		};
		if preview {
			if track {
				match row.get::< _, bool >( 1 ) {
					Ok( true ) => incoming.push( messages.len() ), Ok( false ) => {}, Err( error ) => return Err( db::failure( error ) ),
				}
			}
			match serde_json::from_str( &body ) {
				Ok( message ) => messages.push( message ),
				Err( error ) => return Err( AgentError::Storage( format!( "无法显示消息：{error}" ) ) ),
			}
			continue;
		}
		let message = match crate::objects::decode( connection, &body ) {
			Ok( message ) => message,
			Err( error ) => return Err( AgentError::Storage( format!( "消息格式无效：{error}" ) ) ),
		};
		messages.push( message );
	}
	Ok( ( messages, incoming ) )
}

pub(crate) fn insert_message( connection: &Connection, session: SessionId, turn: TurnId, message: &Message ) -> Result< (), AgentError > {
	let body = match crate::objects::encode( connection, message ) {
		Ok( body ) => body,
		Err( error ) => return Err( AgentError::Storage( format!( "消息序列化失败：{error}" ) ) ),
	};
	match connection.execute( "INSERT INTO messages(session_id, turn_id, body) VALUES (?1, ?2, ?3)", params![ session.to_string(), turn.to_string(), body ] ) {
		Ok( _ ) => Ok( () ),
		Err( error ) => Err( db::failure( error ) ),
	}
}

pub(crate) fn pending_calls( messages: &[ Message ] ) -> Result< Vec< ToolCall >, AgentError > {
	let mut pending: Vec< ToolCall > = Vec::new();
	for message in messages {
		match message {
			Message::Assistant { tool_calls, .. } | Message::AssistantRich { tool_calls, .. } => {
				if( !pending.is_empty() ) { return Err( AgentError::Storage( "尚有未配对的工具调用，不能追加助手消息".into() ) ); }
				for call in tool_calls {
					if( call.id.trim().is_empty() || call.name.trim().is_empty() ) { return Err( AgentError::Storage( "工具调用 ID 和名称不能为空".into() ) ); }
					if( pending.iter().any( |item| item.id == call.id ) ) { return Err( AgentError::Storage( format!( "重复工具调用 ID：{}", call.id ) ) ); }
					pending.push( call.clone() );
				}
			}
			Message::Tool { tool_call_id, name, .. } => {
				let index = match pending.iter().position( |call| call.id == *tool_call_id && call.name == *name ) {
					Some( index ) => index,
					None => return Err( AgentError::Storage( format!( "工具结果没有匹配的未完成调用：{tool_call_id}" ) ) ),
				};
				pending.remove( index );
			}
			Message::System { .. } | Message::User { .. } | Message::UserRich { .. } => {
				if( !pending.is_empty() ) { return Err( AgentError::Storage( "工具结果未配对时不能开始新消息".into() ) ); }
			}
		}
	}
	Ok( pending )
}

fn status_name( status: TurnStatus ) -> &'static str {
	match status {
		TurnStatus::Running => "running",
		TurnStatus::Completed => "completed",
		TurnStatus::Cancelled => "cancelled",
		TurnStatus::Failed => "failed",
		TurnStatus::Interrupted => "interrupted",
	}
}

fn close_turn( connection: &Connection, session: SessionId, turn: TurnId, status: TurnStatus, timestamp: i64 ) -> Result< (), AgentError > {
	if( matches!( status, TurnStatus::Running ) ) { return Err( AgentError::InvalidInput( "结束回合不能使用 running 状态".into() ) ); }
	if let Err( error ) = require_turn( connection, session, turn ) { return Err( error ); }
	let messages = match read_messages( connection, session, Some( turn ) ) {
		Ok( messages ) => messages,
		Err( error ) => return Err( error ),
	};
	let pending = match pending_calls( &messages ) {
		Ok( pending ) => pending,
		Err( error ) => return Err( error ),
	};
	if( matches!( status, TurnStatus::Completed ) && !pending.is_empty() ) { return Err( AgentError::Storage( "存在未完成的工具调用，不能将回合标记为成功".into() ) ); }
	for call in pending {
		let message = Message::Tool { tool_call_id: call.id, name: call.name, content: format!( "回合已结束（{}）。该工具调用没有已提交的结果，执行状态未知；未自动重试，请核实外部状态后再决定。", status_name( status ) ), is_error: true };
		if let Err( error ) = insert_message( connection, session, turn, &message ) { return Err( error ); }
	}
	if let Err( error ) = connection.execute( "UPDATE turns SET status = ?1, finished_at = ?2 WHERE id = ?3 AND session_id = ?4 AND status = 'running'", params![ status_name( status ), timestamp, turn.to_string(), session.to_string() ] ) { return Err( db::failure( error ) ); }
	if let Err( error ) = connection.execute( "UPDATE sessions SET updated_at = ?1 WHERE id = ?2", params![ timestamp, session.to_string() ] ) { return Err( db::failure( error ) ); }
	Ok( () )
}

#[ async_trait ]
impl SessionStore for SqliteStore {
	async fn queued_input( &self, session: SessionId, id: &str ) -> Result< Message, AgentError > { self.queue_message( session, id ).await }
	async fn begin_queued_turn( &self, session: SessionId, turn: TurnId, id: &str, expected: &Message ) -> Result< Vec< Message >, AgentError > { self.queue_begin( session, turn, id, expected ).await }
	async fn take_steering( &self, session: SessionId, turn: TurnId ) -> Result< Vec< Message >, AgentError > { self.queue_steering( session, turn ).await }
	async fn create_session( &self, workspace: &str, title: &str ) -> Result< Session, AgentError > {
		self.create_session_with_draft( workspace, title, None ).await
	}

	async fn list_sessions( &self ) -> Result< Vec< Session >, AgentError > {
		self.run( |connection| {
			let mut statement = match connection.prepare( "SELECT id, title, workspace, created_at, updated_at FROM sessions ORDER BY updated_at DESC, id" ) {
				Ok( statement ) => statement,
				Err( error ) => return Err( db::failure( error ) ),
			};
			let mut rows = match statement.query( [] ) {
				Ok( rows ) => rows,
				Err( error ) => return Err( db::failure( error ) ),
			};
			let mut sessions = Vec::new();
			loop {
				let row = match rows.next() {
					Ok( Some( row ) ) => row,
					Ok( None ) => break,
					Err( error ) => return Err( db::failure( error ) ),
				};
				let id: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let id = match id.parse::< SessionId >() { Ok( id ) => id, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
				let title = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let workspace = match row.get( 2 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let created_at = match row.get( 3 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				let updated_at = match row.get( 4 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
				sessions.push( Session { id, title, workspace, created_at, updated_at } );
			}
			Ok( sessions )
		} ).await
	}

	async fn load_messages( &self, session: SessionId ) -> Result< Vec< Message >, AgentError > {
		self.run( move |connection| {
			if let Err( error ) = require_session( connection, session ) { return Err( error ); }
			let messages = match read_messages( connection, session, None ) {
				Ok( messages ) => messages,
				Err( error ) => return Err( error ),
			};
			if let Err( error ) = pending_calls( &messages ) { return Err( error ); }
			Ok( messages )
		} ).await
	}

	async fn begin_turn( &self, session: SessionId, turn: TurnId, input: &str ) -> Result< Vec< Message >, AgentError > {
		self.begin_rich_turn( session, turn, input, &[] ).await
	}

	async fn begin_rich_turn( &self, session: SessionId, turn: TurnId, input: &str, attachments: &[ InputAttachment ] ) -> Result< Vec< Message >, AgentError > {
		self.begin_input( session, turn, input, attachments, None ).await
	}

	async fn begin_input( &self, session: SessionId, turn: TurnId, input: &str, attachments: &[ InputAttachment ], draft: Option< Uuid > ) -> Result< Vec< Message >, AgentError > {
		if input.trim().is_empty() && attachments.is_empty() { return Err( AgentError::InvalidInput( "消息不能为空".into() ) ); }
		if let Err( error ) = InputAttachment::check_size( attachments ) { return Err( error ); }
		let attachments = attachments.to_vec();
		let input = input.to_owned();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) {
				Ok( transaction ) => transaction,
				Err( error ) => return Err( db::failure( error ) ),
			};
			if let Err( error ) = require_session( &transaction, session ) { return Err( error ); }
			let busy: bool = match transaction.query_row( "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id = ?1 AND status = 'running')", [ session.to_string() ], |row| row.get( 0 ) ) {
				Ok( value ) => value,
				Err( error ) => return Err( db::failure( error ) ),
			};
			if( busy ) { return Err( AgentError::Busy( format!( "会话 {session} 已有活动回合" ) ) ); }
			if let Some( revision ) = draft && let Err( error ) = crate::drafts::transfer( &transaction, session, revision, false ) { return Err( error ); }
			let mut messages = match read_messages( &transaction, session, None ) {
				Ok( messages ) => messages,
				Err( error ) => return Err( error ),
			};
			let pending = match pending_calls( &messages ) {
				Ok( pending ) => pending,
				Err( error ) => return Err( error ),
			};
			if( !pending.is_empty() ) { return Err( AgentError::Storage( "会话仍有未恢复的工具调用".into() ) ); }
			let timestamp = match db::now() { Ok( timestamp ) => timestamp, Err( error ) => return Err( error ) };
			if let Err( error ) = transaction.execute( "INSERT INTO turns(id, session_id, status, started_at) VALUES (?1, ?2, 'running', ?3)", params![ turn.to_string(), session.to_string(), timestamp ] ) { return Err( db::failure( error ) ); }
			let message = if attachments.is_empty() { Message::User { content: input } } else { Message::UserRich { content: input, attachments } };
			if let Err( error ) = insert_message( &transaction, session, turn, &message ) { return Err( error ); }
			if let Err( error ) = transaction.execute( "UPDATE sessions SET updated_at = ?1 WHERE id = ?2", params![ timestamp, session.to_string() ] ) { return Err( db::failure( error ) ); }
			messages.push( message );
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( messages )
		} ).await
	}

	async fn append_messages( &self, session: SessionId, turn: TurnId, messages: &[ Message ] ) -> Result< (), AgentError > {
		if( messages.iter().any( |message| matches!( message, Message::User { .. } | Message::UserRich { .. } | Message::System { .. } ) ) ) { return Err( AgentError::InvalidInput( "回合追加只允许助手消息和工具结果".into() ) ); }
		let messages = messages.to_vec();
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			if let Err( error ) = require_turn( &transaction, session, turn ) { return Err( error ); }
			let mut combined = match read_messages( &transaction, session, Some( turn ) ) { Ok( messages ) => messages, Err( error ) => return Err( error ) };
			combined.extend_from_slice( &messages );
			if let Err( error ) = pending_calls( &combined ) { return Err( error ); }
			for message in &messages {
				if let Err( error ) = insert_message( &transaction, session, turn, message ) { return Err( error ); }
			}
			match transaction.commit() {
				Ok( () ) => Ok( () ),
				Err( error ) => Err( db::failure( error ) ),
			}
		} ).await
	}

	async fn record_usage( &self, session: SessionId, turn: TurnId, usage: &ModelUsage ) -> Result< (), AgentError > {
		let body = match serde_json::to_string( usage ) { Ok( body ) => body, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
		self.run( move |connection| {
			if let Err( error ) = require_turn( connection, session, turn ) { return Err( error ); }
			match connection.execute( "INSERT INTO model_usage(session_id,turn_id,body) VALUES (?1,?2,?3)", params![ session.to_string(), turn.to_string(), body ] ) { Ok( _ ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	async fn finish_turn( &self, session: SessionId, turn: TurnId, status: TurnStatus ) -> Result< (), AgentError > {
		self.run( move |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let timestamp = match db::now() { Ok( timestamp ) => timestamp, Err( error ) => return Err( error ) };
			if let Err( error ) = close_turn( &transaction, session, turn, status, timestamp ) { return Err( error ); }
			match transaction.commit() {
				Ok( () ) => Ok( () ),
				Err( error ) => Err( db::failure( error ) ),
			}
		} ).await
	}

	async fn recover_interrupted( &self ) -> Result< usize, AgentError > {
		self.run( |connection| {
			let transaction = match connection.transaction_with_behavior( TransactionBehavior::Immediate ) { Ok( transaction ) => transaction, Err( error ) => return Err( db::failure( error ) ) };
			let running = {
				let mut statement = match transaction.prepare( "SELECT id, session_id FROM turns WHERE status = 'running' ORDER BY started_at, id" ) { Ok( statement ) => statement, Err( error ) => return Err( db::failure( error ) ) };
				let mut rows = match statement.query( [] ) { Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ) };
				let mut running = Vec::new();
				loop {
					let row = match rows.next() { Ok( Some( row ) ) => row, Ok( None ) => break, Err( error ) => return Err( db::failure( error ) ) };
					let turn: String = match row.get( 0 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
					let session: String = match row.get( 1 ) { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
					let turn = match Uuid::parse_str( &turn ) { Ok( turn ) => TurnId( turn ), Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
					let session = match session.parse::< SessionId >() { Ok( session ) => session, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
					running.push( ( session, turn ) );
				}
				running
			};
			let timestamp = match db::now() { Ok( timestamp ) => timestamp, Err( error ) => return Err( error ) };
			for ( session, turn ) in &running {
				if let Err( error ) = close_turn( &transaction, *session, *turn, TurnStatus::Interrupted, timestamp ) { return Err( error ); }
			}
			let count = running.len();
			if let Err( error ) = transaction.commit() { return Err( db::failure( error ) ); }
			Ok( count )
		} ).await
	}
}
