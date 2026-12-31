//! ::  Project Path  ->  AetherIsle :: crates/app/src/commands.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:40:00 Mon

use aetherisle_core::{ AgentError, Engine, InputAttachment, Message, Session, SessionEndReason, SessionStore };
use aetherisle_runtime::RuntimeConfig;
use aetherisle_store::SqliteStore;
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;

pub enum Outcome { Display( Value ), Retry { text: String, attachments: Vec< InputAttachment > }, Queued( String ), Exit }

pub async fn run( line: &str, engine: &Engine, store: &SqliteStore, models: Option< &aetherisle_runtime::ModelSettings >, config: &RuntimeConfig, session: &mut Session, cancel: &CancellationToken ) -> Result< Outcome, AgentError > {
	let ( command, argument ) = match line.trim().split_once( char::is_whitespace ) { Some( ( command, argument ) ) => ( command, argument.trim() ), None => ( line.trim(), "" ) };
	if models.is_none() {
		// 个人版和纯文本入口都没有完整的模型管理服务，只有个人版开放档案操作。
		let personal = matches!( engine.runtime_info(), Ok( info ) if info[ "personal" ] == true );
		match command {
			"/help" if !personal => return Ok( Outcome::Display( json!( { "会话": "/new /sessions /resume /history /title /usage /model /exit" } ) ) ),
			"/help" => return Ok( Outcome::Display( json!( {
				"会话": "/new /sessions /resume /history /title /fork 标题 /usage /model /exit",
				"上下文": "/context /compact preview /compact（需为模型启用压缩）",
				"数据": "/save 文件.json /snapshot 新文件.db /revisions /undo 回合数 /retry（后两项会回退历史）",
				"队列": "/queue list · add 内容 · edit ID 内容 · move ID 位置 · remove ID · run ID"
			} ) ) ),
			"/branch" | "/fork" | "/context" | "/compress" | "/compact" | "/queue" | "/steer" | "/revisions" | "/undo" | "/retry" | "/save" | "/snapshot" | "/notifications" if personal => {},
			"/exit" | "/quit" | "/new" | "/sessions" | "/resume" | "/history" | "/title" | "/usage" => {},
			"/model" if argument.is_empty() => return match engine.runtime_info() { Ok( info ) => Ok( Outcome::Display( info ) ), Err( error ) => Err( error ) },
			_ => return Err( AgentError::InvalidInput( "最小模式不支持此命令，输入 /help 查看可用命令".into() ) ),
		}
	}
	let result = match command {
		"/exit" | "/quit" => return Ok( Outcome::Exit ),
		"/help" => Ok( json!( { "会话": "/new [标题] · /clear · /redraw · /sessions · /resume ID或标题 · /title 标题 · /branch 标题 · /fork 标题", "历史": "/history · /save 路径.json|md|html · /undo [回合数] · /retry · /revisions", "文件恢复": "/rollback [ID] [--all] · /rollback archive ID · /rollback archived · /rollback unarchive ID；默认保留手动修改，--all仍先保存恢复副本", "备份": "/snapshot 新文件.db · /backup 新文件.zip；完整资料备份和恢复也可用 AetherIsle backup --help", "编辑": "/prompt · /compose 初始内容（使用HERMES_EDITOR、VISUAL或EDITOR）", "工作目录": "/worktree [list|new 名称|prune --dry-run] · /profile [名称] · /workspace [目录]；配置和目录调整在重启后生效", "运行信息": "/status · /usage · /context · /compress [preview] · /tools · /todo · /notifications", "队列": "/queue list · /queue add 内容 · /steer 内容 · /queue edit ID 内容 · /queue move ID 位置 · /queue remove ID · /queue clear · /queue run ID", "配置": "/config · /config setup · /config compression · /config key [clear] · /config set 字段 值 · /config reload（或 /reload）· /models [refresh] · /model 模型名；连接设置后续回合生效，外部CLI桥接需重启", "说明": "撤销/重试只改变会话历史；文件检查点覆盖Rust文件工具。终端、浏览器和外部程序的写入不会自动回退。" } ) ),
		"/new" | "/reset" | "/clear" => {
			if let Err( error ) = engine.close_session( session.id, SessionEndReason::NewSession ).await { return Err( error ); }
			let title = if argument.is_empty() { "新会话" } else { argument };
			*session = match store.create_session( &config.workspace.to_string_lossy(), title ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			Ok( json!( { "session": session } ) )
		},
		"/sessions" => match store.list_sessions().await { Ok( value ) => Ok( json!( value ) ), Err( error ) => Err( error ) },
		"/resume" => {
			let sessions = match store.list_sessions().await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let selected = match sessions.into_iter().find( |entry| entry.id.to_string() == argument || entry.title == argument ) { Some( entry ) => entry, None => return Err( AgentError::NotFound( "会话ID或完整标题".into() ) ) };
			if selected.id != session.id { if let Err( error ) = engine.close_session( session.id, SessionEndReason::Close ).await { return Err( error ); } *session = selected; }
			Ok( json!( { "session": session } ) )
		},
		"/history" => match store.load_messages( session.id ).await { Ok( value ) => Ok( json!( value ) ), Err( error ) => Err( error ) },
		"/title" => match store.rename_session( session.id, argument ).await { Ok( () ) => { session.title = argument.into(); Ok( json!( { "title": argument } ) ) }, Err( error ) => Err( error ) },
		"/branch" | "/fork" => {
			let title = if argument.is_empty() { format!( "{} 分支", session.title ) } else { argument.into() };
			let child = match store.fork_session( session.id, None, &title ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			if let Err( error ) = engine.close_session( session.id, SessionEndReason::Close ).await { return Err( error ); }
			*session = child; Ok( json!( { "session": session } ) )
		},
		"/undo" | "/retry" => {
			let count = if argument.is_empty() { 1 } else { match argument.parse::< usize >() { Ok( value ) => value, Err( _ ) => return Err( AgentError::InvalidInput( "回合数必须是正整数".into() ) ) } };
			let result = match store.undo_session( session.id, count ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			if command == "/retry" {
				let input: Message = match serde_json::from_value( result[ "input" ].clone() ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Storage( error.to_string() ) ) };
				return match input { Message::User { content } => Ok( Outcome::Retry { text: content, attachments: Vec::new() } ), Message::UserRich { content, attachments } => Ok( Outcome::Retry { text: content, attachments } ), _ => Err( AgentError::Storage( "回退边界不是用户消息".into() ) ) };
			}
			Ok( result )
		},
		"/revisions" if models.is_none() => store.revision_list( session.id ).await,
		"/revisions" => store.session_revisions( session.id ).await,
		"/rollback" => {
			let checkpoints = match aetherisle_runtime::FileCheckpoints::open( &config.home, &config.workspace ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if argument.is_empty() || argument == "list" { checkpoints.list( session.id ) } else if argument == "archived" { checkpoints.list_area( session.id, true ) } else if let Some( id ) = argument.strip_prefix( "archive " ) { checkpoints.set_archived( session.id, id.trim(), true ) } else if let Some( id ) = argument.strip_prefix( "unarchive " ) { checkpoints.set_archived( session.id, id.trim(), false ) } else {
				let ( id, force ) = match argument.strip_suffix( " --all" ) { Some( value ) => ( value.trim(), true ), None => ( argument, false ) }; checkpoints.restore( session.id, id, force ).await
			}
		},
		"/snapshot" => if argument.is_empty() { Err( AgentError::InvalidInput( "用法：/snapshot 新文件路径.db".into() ) ) } else { store.create_snapshot( std::path::Path::new( argument ) ).await },
		"/backup" => if argument.is_empty() { Err( AgentError::InvalidInput( "用法：/backup 新文件路径.zip；默认不包括凭据文件".into() ) ) } else { aetherisle_runtime::create_profile_backup( &config.home, store, std::path::Path::new( argument ), false ).await },
		"/steer" | "/s" => {
			if let Err( error ) = engine.validate_input( argument, &[] ) { return Err( error ); }
			store.queue_add( session.id, Message::User { content: argument.into() }, aetherisle_store::QueuedInputMode::Steer ).await
		},
		"/queue" | "/q" => {
			let ( action, value ) = match argument.split_once( char::is_whitespace ) { Some( ( action, value ) ) => ( action, value.trim() ), None => ( argument, "" ) };
			match action {
				"" | "list" => store.queue_list( session.id ).await,
				"add" | "steer" if !value.is_empty() => {
					if let Err( error ) = engine.validate_input( value, &[] ) { return Err( error ); }
					store.queue_add( session.id, Message::User { content: value.into() }, if action == "steer" { aetherisle_store::QueuedInputMode::Steer } else { aetherisle_store::QueuedInputMode::Queue } ).await
				},
				"remove" | "rm" if !value.is_empty() => store.queue_remove( session.id, value ).await,
				"clear" if value.is_empty() => store.queue_clear( session.id ).await,
				"edit" => {
					let ( id, text ) = match value.split_once( char::is_whitespace ) { Some( ( id, text ) ) => ( id, text.trim() ), None => return Err( AgentError::InvalidInput( "用法：/queue edit ID 新正文".into() ) ) };
					let input = match store.queued_input( session.id, id ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
					let attachments = match &input { Message::UserRich { attachments, .. } => attachments.as_slice(), _ => &[] };
					if let Err( error ) = engine.validate_input( text, attachments ) { return Err( error ); }
					store.queue_edit( session.id, id, text, input.text() ).await
				},
				"move" => {
					let ( id, position ) = match value.split_once( char::is_whitespace ) { Some( ( id, position ) ) => ( id, position.trim() ), None => return Err( AgentError::InvalidInput( "用法：/queue move ID 新位置（从1起）".into() ) ) };
					let position = match position.parse::< usize >() { Ok( value ) => value, Err( _ ) => return Err( AgentError::InvalidInput( "位置必须是正整数".into() ) ) }; store.queue_move( session.id, id, position ).await
				},
				"run" if !value.is_empty() => { if let Err( error ) = store.queued_input( session.id, value ).await { return Err( error ); } return Ok( Outcome::Queued( value.into() ) ); },
				_ => Err( AgentError::InvalidInput( "用法：/queue [list | add 正文 | steer 追加要求 | edit ID 正文 | move ID 位置 | remove ID | clear | run ID]".into() ) ),
			}
		},
		"/save" => {
			let ( argument, redact ) = match argument.strip_suffix( " --redact" ).or_else( || argument.strip_suffix( " redact" ) ) { Some( value ) => ( value.trim_end(), true ), None => ( argument, false ) };
			if argument.is_empty() { return Err( AgentError::InvalidInput( "用法：/save [json|md|html] 新文件路径 [--redact]".into() ) ); }
			let ( format, path ) = match argument.split_once( char::is_whitespace ) { Some( ( "json", path ) ) => ( Some( crate::transcript::Format::Json ), path.trim() ), Some( ( "md", path ) ) => ( Some( crate::transcript::Format::Md ), path.trim() ), Some( ( "html", path ) ) => ( Some( crate::transcript::Format::Html ), path.trim() ), _ => ( None, argument ) };
			crate::administration::run( store, &crate::administration::SessionAction::Export { id: session.id, output: path.into(), format, redact } ).await
		},
		"/usage" => match store.session_usage( session.id ).await { Ok( value ) => Ok( json!( value ) ), Err( error ) => Err( error ) },
		"/status" => match engine.runtime_info() { Ok( info ) => Ok( json!( { "session": session, "model": info[ "model" ], "workspace": config.workspace, "tools": engine.tool_specifications().len(), "max_tool_rounds": info[ "max_tool_rounds" ] } ) ), Err( error ) => Err( error ) },
		"/context" => engine.inspect_context( session.id ).await,
		"/compress" | "/compact" => if argument == "preview" { engine.inspect_context( session.id ).await } else if argument.is_empty() { engine.compact( session.id, cancel ).await } else { Err( AgentError::InvalidInput( "用法：/compress [preview]".into() ) ) },
		"/tools" => Ok( json!( engine.tool_specifications() ) ),
		"/todo" => store.session_todos( session.id, None ).await,
		"/notifications" => match engine.notifications( session.id ).await { Ok( value ) => Ok( json!( value ) ), Err( error ) => Err( error ) },
		"/config" | "/reload" | "/models" | "/model" => {
			let Some( models ) = models else { return Err( AgentError::InvalidInput( "最小模式未加载设置服务".into() ) ); };
			match command {
				"/config" => crate::configuration::slash( argument, engine, models, session.id, cancel ).await,
				"/reload" => models.reload( engine ).await,
				"/model" => if argument.is_empty() { engine.runtime_info() } else { models.change_model( engine, argument ).await },
				_ => if matches!( argument, "" | "refresh" | "--refresh" ) { match models.models( !argument.is_empty() ).await { Ok( value ) => Ok( json!( value ) ), Err( error ) => Err( error ) } } else { Err( AgentError::InvalidInput( "用法：/models [refresh]".into() ) ) },
			}
		},
		"/worktree" => {
			let action = match argument { "" | "list" => crate::git_workspace::Action::List, "prune" => crate::git_workspace::Action::Prune { dry_run: false }, "prune --dry-run" => crate::git_workspace::Action::Prune { dry_run: true }, "new" => crate::git_workspace::Action::New { name: None }, _ => match argument.strip_prefix( "new " ) { Some( name ) => crate::git_workspace::Action::New { name: Some( name.trim().into() ) }, None => return Err( AgentError::InvalidInput( "用法：/worktree [list|new 名称|prune [--dry-run]]".into() ) ) } };
			crate::git_workspace::run( &config.home, &config.workspace, &action ).await
		},
		"/profile" => {
			let profiles = match aetherisle_runtime::ProfileService::open( config.profile_root.clone() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if argument.is_empty() || argument == "list" { let mut result = match profiles.list() { Ok( value ) => value, Err( error ) => return Err( error ) }; result[ "current" ] = json!( config.profile_name ); Ok( result ) } else { profiles.activate( argument ) }
		},
		"/workspace" => {
			if argument.is_empty() { Ok( json!( { "workspace": config.workspace, "profile": config.profile_name } ) ) } else { let profiles = match aetherisle_runtime::ProfileService::open( config.profile_root.clone() ) { Ok( value ) => value, Err( error ) => return Err( error ) }; profiles.set_workspace( &config.profile_name, std::path::Path::new( argument ) ) }
		},
		_ => Err( AgentError::InvalidInput( "未知命令；输入 /help 查看可用命令。要发送以 / 开头的原文，请加一个空格前缀。".into() ) ),
	};
	match result { Ok( value ) => Ok( Outcome::Display( value ) ), Err( error ) => Err( error ) }
}
