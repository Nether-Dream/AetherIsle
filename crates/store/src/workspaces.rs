//! ::  Project Path  ->  AetherIsle :: crates/store/src/workspaces.rs :: main
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2027-01-01

use crate::{ SqliteStore, db, work };
use aetherisle_core::{ AgentError, SessionId };
use rusqlite::{ Connection, OptionalExtension, params };
use serde::Serialize;
use uuid::Uuid;

// 档案库只保存工作区索引。改名、归档都不改动磁盘目录和任务历史。
#[ derive( Serialize ) ]
pub struct Workspace {
	pub id: String,
	pub name: String,
	pub path: String,
	pub archived: bool,
	pub revision: String,
}

fn label( value: &str ) -> Result< String, AgentError > {
	let name = value.trim();
	if name.is_empty() || name.chars().count() > 80 || name.chars().any( char::is_control ) {
		return Err( AgentError::InvalidInput( "工作区名称应为 1 到 80 个字符".into() ) );
	}
	Ok( name.to_owned() )
}

fn exists( connection: &Connection ) -> Result< bool, AgentError > {
	match connection.table_exists( None, "workspaces_v1" ) {
		Ok( value ) => Ok( value ), Err( error ) => Err( db::failure( error ) ),
	}
}

// 只接受已登记的编号。投递和查询共用检查，客户端不能直接指定任务路径。
pub(super) fn lookup( connection: &Connection, id: Uuid ) -> Result< String, AgentError > {
	match connection.query_row( "SELECT path FROM workspaces_v1 WHERE id=?1 AND archived=0", [ id.to_string() ], |row| row.get( 0 ) ).optional() {
		Ok( Some( path ) ) => Ok( path ),
		Ok( None ) => Err( AgentError::NotFound( "找不到该工作区，或它已归档".into() ) ),
		Err( error ) => Err( db::failure( error ) ),
	}
}

impl SqliteStore {
	pub async fn workspaces( &self ) -> Result< Vec< Workspace >, AgentError > {
		self.run( |connection| {
			match exists( connection ) {
				Ok( false ) => return Ok( Vec::new() ), Ok( true ) => {}, Err( error ) => return Err( error ),
			}
			let mut query = match connection.prepare( "SELECT id,name,path,archived,revision FROM workspaces_v1 ORDER BY archived,rowid" ) {
				Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ),
			};
			let rows = match query.query_map( [], |row| {
				let ( id, name, path, archived, revision ) = match row.try_into() {
					Ok( fields ) => fields, Err( error ) => return Err( error ),
				};
				Ok( Workspace { id, name, path, archived, revision } )
			} ) {
				Ok( rows ) => rows, Err( error ) => return Err( db::failure( error ) ),
			};
			match rows.collect() { Ok( items ) => Ok( items ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	pub async fn add_workspace( &self, name: &str, path: String ) -> Result< Uuid, AgentError > {
		let name = match label( name ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if !std::path::Path::new( &path ).is_absolute() || path.chars().any( char::is_control ) {
			return Err( AgentError::InvalidInput( "请使用完整的工作区路径".into() ) );
		}
		self.run( move |connection| {
			if let Err( error ) = connection.execute_batch( work::SCHEMA ) { return Err( db::failure( error ) ); }
			let id = Uuid::new_v4();
			match connection.execute( "INSERT INTO workspaces_v1(id,name,path,revision) VALUES(?1,?2,?3,?4) ON CONFLICT(path) DO NOTHING",
				params![ id.to_string(), name, path, Uuid::new_v4().to_string() ] ) {
				Ok( 1 ) => Ok( id ),
				Ok( _ ) => Err( AgentError::Busy( "此目录已经添加，请在工作区列表中选择或恢复它".into() ) ),
				Err( error ) => Err( db::failure( error ) ),
			}
		} ).await
	}

	pub async fn update_workspace( &self, id: Uuid, revision: Uuid, name: &str, archived: bool ) -> Result< (), AgentError > {
		let name = match label( name ) { Ok( name ) => name, Err( error ) => return Err( error ) };
		self.run( move |connection| {
			match exists( connection ) {
				Ok( false ) => return Err( AgentError::NotFound( "工作区".into() ) ), Ok( true ) => {}, Err( error ) => return Err( error ),
			}
			match connection.execute( "UPDATE workspaces_v1 SET name=?1,archived=?2,revision=?3 WHERE id=?4 AND revision=?5",
				params![ name, archived, Uuid::new_v4().to_string(), id.to_string(), revision.to_string() ] ) {
				Ok( 1 ) => Ok( () ),
				Ok( _ ) => Err( AgentError::Busy( "工作区已在其他窗口更新，请刷新后再试".into() ) ),
				Err( error ) => Err( db::failure( error ) ),
			}
		} ).await
	}

	// 私聊渠道只负责投递。由本机用户补选工作区，任务、草稿、渠道回执仍使用原编号。
	pub async fn assign_workspace( &self, task: SessionId, workspace_id: Uuid ) -> Result< (), AgentError > {
		self.run( move |connection| {
			let tx = match connection.transaction() { Ok( value ) => value, Err( error ) => return Err( db::failure( error ) ) };
			match exists( &tx ) {
				Ok( false ) => return Err( AgentError::NotFound( "工作区".into() ) ), Ok( true ) => {}, Err( error ) => return Err( error ),
			}
			let path = match lookup( &tx, workspace_id ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			let key = task.to_string();
			match tx.execute( "INSERT INTO work_locations_v1(session_id,workspace_id)
				SELECT session_id,?2 FROM work_v1 WHERE session_id=?1
				AND NOT EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=?1)
				ON CONFLICT(session_id) DO NOTHING", params![ key, workspace_id.to_string() ] ) {
				Ok( 1 ) => {},
				Ok( _ ) => return Err( AgentError::Busy( "请选择未归档且尚未分配工作区的任务".into() ) ),
				Err( error ) => return Err( db::failure( error ) ),
			}
			if let Err( error ) = tx.execute( "UPDATE sessions SET workspace=?1 WHERE id=?2", params![ path, key ] ) { return Err( db::failure( error ) ); }
			match tx.commit() { Ok( () ) => Ok( () ), Err( error ) => Err( db::failure( error ) ) }
		} ).await
	}

	// 老会话也有 workspace 字段，不能据此给旧档案、外部导入或日常聊天授予一个项目目录。
	pub async fn task_workspace( &self, session: SessionId ) -> Result< Option< String >, AgentError > {
		self.run( move |connection| {
			match exists( connection ) {
				Ok( false ) => return Ok( None ), Ok( true ) => {}, Err( error ) => return Err( error ),
			}
			let association: Option< ( String, String ) > = match connection.query_row(
				"SELECT l.workspace_id,s.workspace FROM work_locations_v1 l JOIN sessions s ON s.id=l.session_id WHERE l.session_id=?1",
				[ session.to_string() ], |row| row.try_into() ).optional() {
				Ok( row ) => row, Err( error ) => return Err( db::failure( error ) ),
			};
			let Some( ( key, saved ) ) = association else { return Ok( None ); };
			let Ok( id ) = Uuid::parse_str( &key ) else { return Err( AgentError::Storage( "工作区编号损坏".into() ) ); };
			match lookup( connection, id ) {
				Ok( path ) if path == saved => Ok( Some( path ) ),
				Ok( _ ) => Err( AgentError::Storage( "任务目录与登记记录不一致".into() ) ),
				Err( error ) => Err( error ),
			}
		} ).await
	}
}
