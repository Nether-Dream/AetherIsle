//! ::  Project Path  ->  AetherIsle :: crates/app/src/tui.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:45:00 Mon

use std::{ io::{ self, IsTerminal }, sync::Arc, time::Duration };
use crossterm::{ ExecutableCommand, cursor::{ Hide, Show }, event::{ DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyCode, KeyEventKind, KeyModifiers }, terminal::{ EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode } };
use futures_util::StreamExt;
use aetherisle_core::{ AgentError, AgentEvent, Engine, Message, Session, SessionEndReason, SessionId, SessionStore };
use aetherisle_store::SqliteStore;
use ratatui::{ Terminal, backend::CrosstermBackend, layout::{ Constraint, Direction, Layout, Rect }, style::{ Color, Style }, widgets::{ Block, Borders, Clear, List, ListItem, Paragraph, Wrap } };
use tokio::{ sync::mpsc, task::JoinHandle };
use tokio_util::sync::CancellationToken;

struct Screen;
impl Drop for Screen {
	fn drop( &mut self ) {
		let mut output = io::stdout();
		let mut errors = Vec::new();
		if let Err( error ) = output.execute( DisableBracketedPaste ) { errors.push( error.to_string() ); }
		if let Err( error ) = output.execute( Show ) { errors.push( error.to_string() ); }
		if let Err( error ) = output.execute( LeaveAlternateScreen ) { errors.push( error.to_string() ); }
		if let Err( error ) = disable_raw_mode() { errors.push( error.to_string() ); }
		if !errors.is_empty() { eprintln!( "终端恢复：{}", errors.join( "；" ) ); }
	}
}

enum Dialog { None, NewSession( String ), Sessions { items: Vec< Session >, selected: usize }, Information { title: String, text: String, scroll: u16 }, Interaction { request: aetherisle_runtime::InteractionRequest, answer: String, index: usize, answers: serde_json::Map< String, serde_json::Value > } }

struct View { session: Session, model: String, history: String, streamed: String, input: String, cursor: usize, scroll: u16, follow_tail: bool, status: String, dialog: Dialog, busy: bool }

fn display_text( value: &str ) -> String { value.chars().filter( |character| !character.is_control() || matches!( character, '\n' | '\t' ) ).collect() }

fn transcript( messages: &[ Message ] ) -> String {
	let mut text = String::new();
	for message in messages {
		let role = match message { Message::User { .. } | Message::UserRich { .. } => "你", Message::Assistant { .. } | Message::AssistantRich { .. } => "智能体", Message::Tool { name, .. } => name, Message::System { .. } => "系统资料" };
		text.push_str( &format!( "{role}\n{}\n\n", display_text( message.text() ) ) );
	}
	text
}

fn draw( frame: &mut ratatui::Frame< '_ >, view: &mut View ) {
	let rows = Layout::default().direction( Direction::Vertical ).constraints( [ Constraint::Length( 3 ), Constraint::Min( 3 ), Constraint::Length( 6 ), Constraint::Length( 2 ) ] ).split( frame.area() );
	frame.render_widget( Paragraph::new( format!( "{}  ·  {}", display_text( &view.session.title ), display_text( &view.model ) ) ).block( Block::default().title( " AetherIsle " ).borders( Borders::ALL ) ).style( Style::default().fg( Color::LightGreen ) ), rows[ 0 ] );
	let text = format!( "{}{}", view.history, view.streamed );
	let width = rows[ 1 ].width.saturating_sub( 2 ).max( 1 ) as usize;
	let lines = text.lines().map( |line| unicode_width::UnicodeWidthStr::width( line ).max( 1 ).div_ceil( width ) ).sum::< usize >();
	let maximum = lines.saturating_sub( rows[ 1 ].height as usize ).min( u16::MAX as usize ) as u16;
	view.scroll = if view.follow_tail { maximum } else { view.scroll.min( maximum ) };
	frame.render_widget( Paragraph::new( text ).wrap( Wrap { trim: false } ).scroll( ( view.scroll, 0 ) ).block( Block::default().borders( Borders::LEFT | Borders::RIGHT ) ), rows[ 1 ] );
	let input = format!( "{}▏{}", &view.input[ ..view.cursor ], &view.input[ view.cursor.. ] );
	frame.render_widget( Paragraph::new( display_text( &input ) ).wrap( Wrap { trim: false } ).block( Block::default().title( if view.busy { " Enter排队 · Ctrl+Enter追加要求 · Ctrl+C停止 " } else { " 消息 · Enter发送 / Alt+Enter换行 " } ).borders( Borders::ALL ) ), rows[ 2 ] );
	frame.render_widget( Paragraph::new( format!( "F2 新会话  F3 会话  F4 上下文  F5 工具  PgUp/PgDn 历史  Ctrl+Q 退出\n{}", display_text( &view.status ) ) ).style( Style::default().fg( Color::DarkGray ) ), rows[ 3 ] );
	if matches!( view.dialog, Dialog::None ) { return; }
	let area = frame.area();
	let width = area.width.saturating_sub( 8 ).min( 100 );
	let height = area.height.saturating_sub( 4 ).min( 30 );
	let popup = Rect::new( ( area.width - width ) / 2, ( area.height - height ) / 2, width, height );
	frame.render_widget( Clear, popup );
	match &view.dialog {
		Dialog::None => {},
		Dialog::NewSession( title ) => frame.render_widget( Paragraph::new( format!( "名称：{}\n\nEnter 创建 / Esc 取消", display_text( title ) ) ).block( Block::default().title( " 新建会话 " ).borders( Borders::ALL ) ), popup ),
		Dialog::Sessions { items, selected } => {
			let entries = items.iter().enumerate().map( |( index, session )| ListItem::new( format!( "{} {}", if index == *selected { "›" } else { " " }, display_text( &session.title ) ) ).style( if index == *selected { Style::default().fg( Color::LightGreen ) } else { Style::default() } ) ).collect::< Vec< _ > >();
			let mut selection = ratatui::widgets::ListState::default().with_selected( Some( *selected ) );
			frame.render_stateful_widget( List::new( entries ).block( Block::default().title( " 会话 · ↑↓选择 / Enter打开 / Esc关闭 " ).borders( Borders::ALL ) ), popup, &mut selection );
		},
		Dialog::Information { title, text, scroll } => frame.render_widget( Paragraph::new( display_text( text ) ).wrap( Wrap { trim: false } ).scroll( ( *scroll, 0 ) ).block( Block::default().title( format!( " {title} · ↑↓滚动 / Esc关闭 " ) ).borders( Borders::ALL ) ), popup ),
		Dialog::Interaction { request, answer, index, .. } => {
			let secret = request.kind == "secret" || request.details[ "questions" ].as_array().and_then( |questions| questions.get( *index ) ).is_some_and( |question| question[ "secret" ] == true );
			let answer = if secret { "*".repeat( answer.chars().count() ) } else { display_text( answer ) };
			let hint = if request.kind == "approval" { "输入 yes 批准，其他回答拒绝。" } else { "填写回答后按 Enter，Esc 取消。" };
			let details = match request.details[ "questions" ].as_array().and_then( |questions| questions.get( *index ) ) { Some( question ) => question.to_string(), None => request.details.to_string() };
			frame.render_widget( Paragraph::new( format!( "{}\n{}\n\n{hint}\n{answer}", display_text( &request.title ), display_text( &details ) ) ).wrap( Wrap { trim: false } ).block( Block::default().title( " 等待你的回答 " ).borders( Borders::ALL ) ), popup );
		},
	}
}

type TaskResult = Result< Option< ( Session, serde_json::Value ) >, AgentError >;
struct Running { task: JoinHandle< TaskResult >, cancel: CancellationToken }
enum Update { Input( Option< Result< Event, io::Error > > ), Agent( Option< AgentEvent > ), Finished( Result< TaskResult, tokio::task::JoinError > ), Tick }

async fn read_history( store: &SqliteStore, id: SessionId ) -> Result< String, AgentError > { match store.load_messages( id ).await { Ok( messages ) => Ok( transcript( &messages ) ), Err( error ) => Err( error ) } }

pub async fn run( engine: Arc< Engine >, store: Arc< SqliteStore >, services: Arc< aetherisle_runtime::RuntimeServices >, config: &aetherisle_runtime::RuntimeConfig, session: Session ) -> Result< u8, AgentError > {
	if !io::stdin().is_terminal() || !io::stdout().is_terminal() { return Err( AgentError::InvalidInput( "TUI需要交互终端；重定向输入请用 chat".into() ) ); }
	let history = match read_history( &store, session.id ).await { Ok( history ) => history, Err( error ) => return Err( error ) };
	let interactions = services.interactions.clone();
	let _attached = interactions.attach();
	if let Err( error ) = enable_raw_mode() { return Err( AgentError::Io( error.to_string() ) ); }
	let screen = Screen;
	let mut output = io::stdout();
	for result in [ output.execute( EnterAlternateScreen ).map( |_| () ), output.execute( EnableBracketedPaste ).map( |_| () ), output.execute( Hide ).map( |_| () ) ] { if let Err( error ) = result { return Err( AgentError::Io( error.to_string() ) ); } }
	let mut terminal = match Terminal::new( CrosstermBackend::new( output ) ) { Ok( terminal ) => terminal, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	let mut view = View { session, model: config.model.clone(), history, streamed: String::new(), input: String::new(), cursor: 0, scroll: 0, follow_tail: true, status: "准备就绪".into(), dialog: Dialog::None, busy: false };
	let mut input = EventStream::new();
	let ( events, mut incoming ) = mpsc::channel( 64 );
	let mut running: Option< Running > = None;
	if config.connection_info()[ "authentication" ][ "needs_setup" ] == true {
		let worker = engine.clone(); let models = services.models.clone(); let session = view.session.clone(); let cancel = CancellationToken::new(); let signal = cancel.clone();
		view.busy = true; view.status = "请完成模型服务设置，Esc 可取消；稍后也可输入 /config setup".into();
		running = Some( Running { task: tokio::spawn( async move { match crate::configuration::slash( "setup", &worker, &models, session.id, &signal ).await { Ok( value ) => Ok( Some( ( session, value ) ) ), Err( error ) => Err( error ) } } ), cancel } );
	}
	let mut exiting = false;
	let mut tick = tokio::time::interval( Duration::from_millis( 100 ) );
	let result = loop {
		if let Err( error ) = terminal.draw( |frame| draw( frame, &mut view ) ) { break Err( AgentError::Io( error.to_string() ) ); }
		let update = tokio::select! {
			value = input.next() => Update::Input( value ),
			value = incoming.recv(), if running.is_some() => Update::Agent( value ),
			value = async { match running.as_mut() { Some( running ) => ( &mut running.task ).await, None => std::future::pending().await } } => Update::Finished( value ),
			_ = tick.tick() => Update::Tick,
		};
		match update {
			Update::Tick => {
				if let Ok( info ) = engine.runtime_info() && let Some( model ) = info[ "model" ].as_str() { view.model = model.into(); }
				match interactions.pending( Some( view.session.id ) ) {
					Ok( requests ) => {
						if let Dialog::Interaction { request, .. } = &view.dialog && !requests.iter().any( |entry| entry.id == request.id ) { view.dialog = Dialog::None; }
						if matches!( view.dialog, Dialog::None ) && let Some( request ) = requests.into_iter().next() { view.dialog = Dialog::Interaction { request, answer: String::new(), index: 0, answers: serde_json::Map::new() }; }
					},
					Err( error ) => view.status = error.to_string(),
				}
			},
			Update::Agent( Some( event ) ) => match event {
				AgentEvent::InputApplied { message } => view.streamed.push_str( &format!( "\n\n追加要求\n{}\n\n智能体\n", display_text( message.text() ) ) ),
				AgentEvent::TextDelta { text } => view.streamed.push_str( &display_text( &text ) ),
				AgentEvent::ToolStarted { call } => view.status = format!( "正在执行 {}", call.name ),
				AgentEvent::ToolFinished { name, output, .. } => view.status = format!( "{}：{}", name, if output.is_error { "失败，请查看详情" } else { "完成" } ),
				AgentEvent::Usage { usage } => view.status = format!( "输入 {:?} / 输出 {:?} tokens", usage.input_tokens, usage.output_tokens ),
				_ => {},
			},
			Update::Agent( None ) => {},
			Update::Finished( result ) => {
				let completed = matches!( result, Ok( Ok( None ) ) );
				running = None; view.busy = false; view.streamed.clear();
				while incoming.try_recv().is_ok() {}
				view.status = match result {
					Ok( Ok( Some( ( session, result ) ) ) ) => { view.session = session; view.dialog = Dialog::Information { title: "操作结果".into(), text: match serde_json::to_string_pretty( &result ) { Ok( text ) => text, Err( error ) => error.to_string() }, scroll: 0 }; "操作完成".into() },
					Ok( Ok( None ) ) => "本轮完成".into(), Ok( Err( error ) ) => error.to_string(), Err( error ) => format!( "回合任务异常：{error}" ),
				};
				view.history = match read_history( &store, view.session.id ).await { Ok( history ) => history, Err( error ) => break Err( error ) };
				if exiting { break Ok( 0 ); }
				if completed {
					match store.queue_list( view.session.id ).await {
						Ok( pending ) => if let Some( next ) = pending.as_array().and_then( |items| items.first() ) && let Some( id ) = next[ "id" ].as_str() {
							let worker = engine.clone(); let session = view.session.id; let id = id.to_owned(); let sender = events.clone(); let cancel = CancellationToken::new(); let signal = cancel.clone();
							view.busy = true; view.streamed = format!( "你\n{}\n\n智能体\n", match next[ "text" ].as_str() { Some( text ) => text, None => "[附件]" } ); view.status = "正在发送排队消息…".into();
							running = Some( Running { task: tokio::spawn( async move { match worker.run_queued_turn( session, &id, sender, signal ).await { Ok( _ ) => Ok( None ), Err( error ) => Err( error ) } } ), cancel } );
						},
						Err( error ) => view.status = error.to_string(),
					}
				}
			},
			Update::Input( None ) => break Ok( 0 ),
			Update::Input( Some( Err( error ) ) ) => break Err( AgentError::Io( error.to_string() ) ),
			Update::Input( Some( Ok( Event::Paste( text ) ) ) ) => {
				if let Dialog::Interaction { answer, .. } = &mut view.dialog { if answer.len().saturating_add( text.len() ) <= 8192 { answer.push_str( &text.replace( [ '\r', '\n' ], " " ) ); } }
				else if let Dialog::NewSession( title ) = &mut view.dialog { let remaining = 120usize.saturating_sub( title.chars().count() ); title.extend( text.chars().filter( |character| !character.is_control() ).take( remaining ) ); }
				else if matches!( view.dialog, Dialog::None ) && view.input.len().saturating_add( text.len() ) <= 1024 * 1024 { view.input.insert_str( view.cursor, &text ); view.cursor += text.len(); }
			},
			Update::Input( Some( Ok( Event::Key( key ) ) ) ) if key.kind != KeyEventKind::Release => {
				if key.modifiers.contains( KeyModifiers::CONTROL ) && matches!( key.code, KeyCode::Char( 'q' | 'c' ) ) {
					if let Some( running ) = &running { running.cancel.cancel(); exiting = key.code == KeyCode::Char( 'q' ); view.status = "正在停止并保存结果…".into(); } else { break Ok( 0 ); }
					continue;
				}
				if !matches!( view.dialog, Dialog::None ) {
					if key.code == KeyCode::Esc { if let Dialog::Interaction { request, .. } = &view.dialog && let Err( error ) = interactions.reply( request.session, request.id, serde_json::Value::Null ) { view.status = error.to_string(); } view.dialog = Dialog::None; continue; }
					match &mut view.dialog {
						Dialog::NewSession( title ) => match key.code {
							KeyCode::Char( character ) if !character.is_control() && title.chars().count() < 120 => title.push( character ),
							KeyCode::Backspace => { title.pop(); },
							KeyCode::Enter => {
								if let Err( error ) = engine.close_session( view.session.id, SessionEndReason::NewSession ).await { view.status = error.to_string(); continue; }
								let title = if title.trim().is_empty() { "新会话" } else { title.trim() };
								match store.create_session( &config.workspace.to_string_lossy(), title ).await { Ok( session ) => { view.session = session; view.history.clear(); view.scroll = 0; view.dialog = Dialog::None; }, Err( error ) => view.status = error.to_string() }
							},
							_ => {},
						},
						Dialog::Sessions { items, selected } => match key.code {
							KeyCode::Up => *selected = selected.saturating_sub( 1 ),
							KeyCode::Down => *selected = selected.saturating_add( 1 ).min( items.len().saturating_sub( 1 ) ),
							KeyCode::Enter => if let Some( session ) = items.get( *selected ).cloned() {
								if session.id != view.session.id && let Err( error ) = engine.close_session( view.session.id, SessionEndReason::Close ).await { view.status = error.to_string(); continue; }
								match read_history( &store, session.id ).await { Ok( history ) => { view.session = session; view.history = history; view.scroll = 0; view.dialog = Dialog::None; }, Err( error ) => view.status = error.to_string() }
							},
							_ => {},
						},
						Dialog::Information { scroll, .. } => match key.code { KeyCode::Down | KeyCode::PageDown => *scroll = scroll.saturating_add( 5 ), KeyCode::Up | KeyCode::PageUp => *scroll = scroll.saturating_sub( 5 ), _ => {} },
						Dialog::None => {},
						Dialog::Interaction { request, answer, index, answers } => match key.code {
							KeyCode::Char( character ) if !character.is_control() && answer.len() < 8192 => answer.push( character ),
							KeyCode::Backspace => { answer.pop(); },
							KeyCode::Enter => {
								let reply = if request.kind == "approval" { serde_json::Value::Bool( answer.trim() == "yes" ) } else if let Some( questions ) = request.details[ "questions" ].as_array() {
									if let Some( id ) = questions.get( *index ).and_then( |question| question[ "id" ].as_str() ) { answers.insert( id.into(), serde_json::json!( { "answers": [ std::mem::take( answer ) ] } ) ); } else { view.status = "问题缺少有效标识，无法提交".into(); continue; }
									*index += 1;
									if *index < questions.len() { continue; }
									serde_json::json!( { "answers": std::mem::take( answers ) } )
								} else { serde_json::Value::String( std::mem::take( answer ) ) };
								if let Err( error ) = interactions.reply( request.session, request.id, reply ) { view.status = error.to_string(); }
								view.dialog = Dialog::None;
							},
							_ => {},
						},
					}
					continue;
				}
				match key.code {
					KeyCode::PageUp => { view.follow_tail = false; view.scroll = view.scroll.saturating_sub( 10 ); },
					KeyCode::PageDown => { view.follow_tail = false; view.scroll = view.scroll.saturating_add( 10 ); },
					KeyCode::End if key.modifiers.contains( KeyModifiers::CONTROL ) => view.follow_tail = true,
					KeyCode::F( 2 ) if !view.busy => view.dialog = Dialog::NewSession( String::new() ),
					KeyCode::F( 3 ) if !view.busy => match store.list_sessions().await { Ok( items ) => view.dialog = Dialog::Sessions { items, selected: 0 }, Err( error ) => view.status = error.to_string() },
					KeyCode::F( 4 ) if !view.busy => match engine.inspect_context( view.session.id ).await { Ok( context ) => view.dialog = Dialog::Information { title: "当前上下文".into(), text: match serde_json::to_string_pretty( &context ) { Ok( text ) => text, Err( error ) => error.to_string() }, scroll: 0 }, Err( error ) => view.status = error.to_string() },
					KeyCode::F( 5 ) => view.dialog = Dialog::Information { title: "已启用的工具".into(), text: engine.tool_specifications().iter().map( |tool| format!( "{}\n{}\n", tool.name, tool.description ) ).collect::< Vec< _ > >().join( "\n" ), scroll: 0 },
					KeyCode::Enter if key.modifiers.intersects( KeyModifiers::ALT | KeyModifiers::SHIFT ) => { view.input.insert( view.cursor, '\n' ); view.cursor += 1; },
					KeyCode::Enter if view.busy && !view.input.trim().is_empty() => {
						if let Err( error ) = engine.validate_input( &view.input, &[] ) { view.status = error.to_string(); continue; }
						let mode = if key.modifiers.contains( KeyModifiers::CONTROL ) { aetherisle_store::QueuedInputMode::Steer } else { aetherisle_store::QueuedInputMode::Queue };
						match store.queue_add( view.session.id, Message::User { content: view.input.clone() }, mode ).await {
							Ok( _ ) => { view.input.clear(); view.cursor = 0; view.status = if mode == aetherisle_store::QueuedInputMode::Steer { "已保存追加要求，整批工具结果完成后采用".into() } else { "已排队，本轮成功结束后发送；取消会保留队列".into() }; },
							Err( error ) => view.status = error.to_string(),
						}
					},
					KeyCode::Enter if !view.input.trim().is_empty() => {
						if matches!( view.input.trim(), "/quit" | "/exit" ) { break Ok( 0 ); }
						if view.input.trim() == "/redraw" { if let Err( error ) = terminal.clear() { view.status = error.to_string(); } view.input.clear(); view.cursor = 0; continue; }
						if let Some( initial ) = crate::composer::initial( &view.input ) {
							let initial = initial.to_owned(); drop( input );
							if let Err( error ) = crossterm::execute!( terminal.backend_mut(), DisableBracketedPaste, Show, LeaveAlternateScreen ) { break Err( AgentError::Io( error.to_string() ) ); }
							if let Err( error ) = disable_raw_mode() { break Err( AgentError::Io( error.to_string() ) ); }
							let edited = crate::composer::edit( &config.home, &config.workspace, &initial ).await;
							if let Err( error ) = enable_raw_mode() { break Err( AgentError::Io( error.to_string() ) ); }
							if let Err( error ) = crossterm::execute!( terminal.backend_mut(), EnterAlternateScreen, EnableBracketedPaste, Hide ) { break Err( AgentError::Io( error.to_string() ) ); }
							input = EventStream::new(); if let Err( error ) = terminal.clear() { break Err( AgentError::Io( error.to_string() ) ); }
							match edited { Ok( Some( text ) ) => { view.input = text; view.cursor = view.input.len(); view.status = "编辑完成，按Enter发送".into(); }, Ok( None ) => { view.input.clear(); view.cursor = 0; view.status = "空草稿未发送".into(); }, Err( error ) => view.status = error.to_string() } continue;
						}
						let text = std::mem::take( &mut view.input ); view.cursor = 0; view.busy = true; view.follow_tail = true; view.status = "正在思考…".into();
						let command = text.starts_with( '/' );
						view.streamed = if command { String::new() } else { format!( "你\n{text}\n\n智能体\n" ) };
						let worker = engine.clone(); let mut session = view.session.clone(); let sender = events.clone(); let cancel = CancellationToken::new(); let signal = cancel.clone(); let storage = store.clone(); let configuration = config.clone(); let models = services.models.clone();
						running = Some( Running { task: tokio::spawn( async move {
							if command {
								match crate::commands::run( &text, &worker, &storage, Some( &models ), &configuration, &mut session, &signal ).await {
									Ok( crate::commands::Outcome::Display( value ) ) => Ok( Some( ( session, value ) ) ),
									Ok( crate::commands::Outcome::Exit ) => Ok( None ),
									Ok( crate::commands::Outcome::Retry { text, attachments } ) => match worker.run_rich_turn( session.id, &text, &attachments, sender, signal ).await { Ok( _ ) => Ok( None ), Err( error ) => Err( error ) },
									Ok( crate::commands::Outcome::Queued( id ) ) => match worker.run_queued_turn( session.id, &id, sender, signal ).await { Ok( _ ) => Ok( None ), Err( error ) => Err( error ) },
									Err( error ) => Err( error ),
								}
							} else { match worker.run_turn( session.id, &text, sender, signal ).await { Ok( _ ) => Ok( None ), Err( error ) => Err( error ) } }
						} ), cancel } );
					},
					KeyCode::Char( character ) if !key.modifiers.intersects( KeyModifiers::CONTROL | KeyModifiers::ALT ) && view.input.len() < 1024 * 1024 => { view.input.insert( view.cursor, character ); view.cursor += character.len_utf8(); },
					KeyCode::Backspace if view.cursor > 0 => { let before = view.input[ ..view.cursor ].char_indices().next_back().map( |( index, _ )| index ); if let Some( before ) = before { view.input.drain( before..view.cursor ); view.cursor = before; } },
					KeyCode::Delete if view.cursor < view.input.len() => { if let Some( character ) = view.input[ view.cursor.. ].chars().next() { view.input.drain( view.cursor..view.cursor + character.len_utf8() ); } },
					KeyCode::Left => if let Some( ( index, _ ) ) = view.input[ ..view.cursor ].char_indices().next_back() { view.cursor = index; },
					KeyCode::Right => if let Some( character ) = view.input[ view.cursor.. ].chars().next() { view.cursor += character.len_utf8(); },
					KeyCode::Home => view.cursor = 0,
					KeyCode::End => view.cursor = view.input.len(),
					_ => {},
				}
			},
			Update::Input( Some( _ ) ) => {},
		}
	};
	if let Some( running ) = running { running.cancel.cancel(); match running.task.await { Ok( _ ) => {}, Err( error ) => eprintln!( "终端回合收尾失败：{error}" ) } }
	drop( terminal ); drop( screen );
	result
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn terminal_renders_chinese_and_dialog_without_control_sequences() {
		let mut terminal = match Terminal::new( ratatui::backend::TestBackend::new( 100, 30 ) ) { Ok( terminal ) => terminal, Err( error ) => panic!( "{error}" ) };
		let mut view = View { session: Session { id: SessionId::new(), title: "中文会话".into(), workspace: "test".into(), created_at: 0, updated_at: 0 }, model: "fixture".into(), history: "你\n测试".into(), streamed: String::new(), input: "输入".into(), cursor: 0, scroll: 0, follow_tail: true, status: "准备就绪".into(), dialog: Dialog::NewSession( "计划".into() ), busy: false };
		if let Err( error ) = terminal.draw( |frame| draw( frame, &mut view ) ) { panic!( "{error}" ); }
		let cells = terminal.backend().buffer().content.iter().map( |cell| cell.symbol() ).collect::< String >();
		assert!( cells.contains( "AetherIsle" ) );
		assert!( cells.replace( ' ', "" ).contains( "创建" ) );
		assert_eq!( display_text( "a\u{1b}[2J\u{7}b" ), "a[2Jb" );
	}
}
