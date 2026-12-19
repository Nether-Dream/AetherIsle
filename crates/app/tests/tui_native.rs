//! ::  Project Path  ->  HermesAgent :: crates/app/tests/tui_native.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:40:00 Mon

#![ cfg( windows ) ]

use std::{ io::{ Read, Write }, path::PathBuf, sync::mpsc, time::{ Duration, Instant } };
use portable_pty::{ CommandBuilder, PtySize };

struct Terminal {
	root: PathBuf, master: Box< dyn portable_pty::MasterPty + Send >,
	child: Box< dyn portable_pty::Child + Send + Sync >,
	input: Box< dyn Write + Send >, output: mpsc::Receiver< Vec< u8 > >, bytes: Vec< u8 >,
}
impl Drop for Terminal { fn drop( &mut self ) { let _kill = self.child.kill(); let _wait = self.child.wait(); if self.root.parent() == Some( std::env::temp_dir().as_path() ) && self.root.file_name().is_some_and( |name| name.to_string_lossy().starts_with( "hermes-tui-native-" ) ) { let _cleanup = std::fs::remove_dir_all( &self.root ); } } }
impl Terminal {
	fn start() -> Self {
		Self::start_mode( "tui", false )
	}
	fn start_mode( mode: &str, missing_auth: bool ) -> Self {
		let root = std::env::temp_dir().join( format!( "hermes-tui-native-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir_all( root.join( "home" ) ) { panic!( "{error}" ); }
		if let Err( error ) = std::fs::write( root.join( "home/rust-config.toml" ), "model='tui-initial'\nbase_url='http://127.0.0.1:9/v1'\napi_key_env='HERMES_TUI_UNUSED_FIXTURE_KEY'\n" ) { panic!( "{error}" ); }
		let editor = root.join( "editor.ps1" ); if let Err( error ) = std::fs::write( &editor, "param([string]$draft)\n[IO.File]::WriteAllText($draft, ([char]0x7f16).ToString() + [char]0x8f91 + ' fixture', [Text.UTF8Encoding]::new($false))\n" ) { panic!( "{error}" ); }
		let pair = match portable_pty::native_pty_system().openpty( PtySize { rows: 32, cols: 110, pixel_width: 0, pixel_height: 0 } ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		let executable = match std::env::var_os( "HERMES_VERIFY_EXECUTABLE" ) { Some( value ) => PathBuf::from( value ), None => PathBuf::from( env!( "CARGO_BIN_EXE_app" ) ) };
		let mut command = CommandBuilder::new( executable ); command.arg( "--home" ); command.arg( root.join( "home" ) ); command.arg( "--workspace" ); command.arg( &root ); command.arg( "--model" ); command.arg( "tui-initial" ); command.arg( "--base-url" ); command.arg( if missing_auth { "https://api.deepseek.com/v1" } else { "http://127.0.0.1:9/v1" } ); match mode {
			"config" => { command.arg( "config" ); command.arg( "setup" ); },
			"compression" => { command.arg( "config" ); command.arg( "compression" ); },
			_ => { command.arg( mode ); },
		} command.cwd( &root ); command.env( "TERM", "xterm-256color" );
		// 让 ConPTY 子进程继承测试进程的本地依赖搜索路径，包括 DirectML。
		if let Some( path ) = std::env::var_os( "PATH" ) { command.env( "PATH", path ); }
		let windows = match std::env::var_os( "SystemRoot" ) { Some( value ) => PathBuf::from( value ), None => panic!( "SystemRoot" ) }; command.env( "HERMES_EDITOR", format!( "\"{}\" -NoProfile -File \"{}\"", windows.join( "System32/WindowsPowerShell/v1.0/powershell.exe" ).display(), editor.display() ) );
		let child = match pair.slave.spawn_command( command ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; drop( pair.slave );
		let input = match pair.master.take_writer() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let mut reader = match pair.master.try_clone_reader() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		let ( sender, output ) = mpsc::channel(); std::thread::spawn( move || { let mut buffer = [ 0u8; 4096 ]; loop { match reader.read( &mut buffer ) { Ok( 0 ) | Err( _ ) => break, Ok( count ) => if sender.send( buffer[ ..count ].to_vec() ).is_err() { break; } } } } );
		Self { root, master: pair.master, child, input, output, bytes: Vec::new() }
	}
	fn send( &mut self, text: &str ) { self.bytes.clear(); if let Err( error ) = self.input.write_all( text.as_bytes() ).and_then( |()| self.input.flush() ) { panic!( "{error}" ); } }
	fn until( &mut self, predicate: impl Fn( &str ) -> bool ) {
		let start = Instant::now(); loop {
			let text = String::from_utf8_lossy( &self.bytes ); if predicate( &text ) { return; }
			if start.elapsed() > Duration::from_secs( 10 ) { panic!( "TUI operation timeout: {text}" ); }
			match self.output.recv_timeout( Duration::from_millis( 50 ) ) { Ok( bytes ) => { if bytes.windows( 4 ).any( |part| part == b"\x1b[6n" ) && let Err( error ) = self.input.write_all( b"\x1b[1;1R" ).and_then( |()| self.input.flush() ) { panic!( "{error}" ); } self.bytes.extend_from_slice( &bytes ); }, Err( mpsc::RecvTimeoutError::Timeout ) => {}, Err( error ) => panic!( "TUI output closed: {error}: {text}" ) }
		}
	}
}

#[ test ]
fn native_conpty_standalone_config_setup_saves_and_exits_without_model_request() {
	let mut terminal = Terminal::start_mode( "config", false ); terminal.until( |text| text.contains( "模型服务（" ) );
	terminal.send( "\r" ); terminal.until( |text| text.contains( "接口基地址" ) );
	terminal.send( "\r" ); terminal.until( |text| text.contains( "模型名称" ) );
	terminal.send( "standalone-configured\r" ); terminal.until( |text| text.contains( "上下文压缩" ) );
	terminal.send( "2\r" ); terminal.until( |text| text.contains( "输入内容不会回显" ) );
	terminal.send( "-\r" ); terminal.until( |text| text.contains( "reloaded" ) );
	let start = Instant::now(); loop { match terminal.child.try_wait() { Ok( Some( status ) ) => { assert!( status.success() ); break; }, Ok( None ) => {}, Err( error ) => panic!( "{error}" ) } if start.elapsed() > Duration::from_secs( 10 ) { panic!( "configuration did not exit" ); } std::thread::sleep( Duration::from_millis( 20 ) ); }
	assert!( matches!( std::fs::read_to_string( terminal.root.join( "home/rust-config.toml" ) ), Ok( value ) if value.contains( "standalone-configured" ) && value.contains( "self_review = true" ) && value.contains( "none" ) ) );
}

#[ test ]
fn native_conpty_cli_configures_hidden_key_reloads_and_cancels_without_history_leaks() {
	let mut terminal = Terminal::start_mode( "chat", true );
	terminal.until( |text| text.contains( "模型服务（" ) );
	terminal.send( "/cancel\r" ); terminal.until( |text| text.contains( "你 >" ) );
	terminal.send( "/config setup\r" ); terminal.until( |text| text.contains( "模型服务（" ) );
	terminal.send( "custom\r" ); terminal.until( |text| text.contains( "接口基地址" ) );
	terminal.send( "http://127.0.0.1:9/v1\r" ); terminal.until( |text| text.contains( "模型名称" ) );
	terminal.send( "cli-configured\r" ); terminal.until( |text| text.contains( "上下文压缩" ) );
	terminal.send( "\r" ); terminal.until( |text| text.contains( "输入内容不会回显" ) );
	terminal.send( "fixture-cli-secret\r" ); terminal.until( |text| text.contains( "reloaded" ) && text.contains( "你 >" ) );
	assert!( !String::from_utf8_lossy( &terminal.bytes ).contains( "fixture-cli-secret" ) );
	let path = terminal.root.join( "home/rust-config.toml" );
	let saved = match std::fs::read_to_string( &path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !saved.contains( "fixture-cli-secret" ) ); assert!( saved.contains( "cli-configured" ) ); assert!( saved.contains( "stored" ) );
	terminal.send( "/config key\r" ); terminal.until( |text| text.contains( "输入内容不会回显" ) );
	terminal.send( "\x1b" ); terminal.until( |text| text.contains( "你 >" ) );
	assert!( matches!( std::fs::read_to_string( &path ), Ok( value ) if value == saved ) );
	if let Err( error ) = std::fs::write( &path, saved.replace( "cli-configured", "cli-reloaded" ) ) { panic!( "{error}" ); }
	terminal.send( "/config reload\r" ); terminal.until( |text| text.contains( "cli-reloaded" ) && text.contains( "你 >" ) );
	terminal.send( "/model cli-latest\r" ); terminal.until( |text| text.contains( "reloaded" ) && text.contains( "你 >" ) );
	terminal.send( "/config\r" ); terminal.until( |text| text.contains( "cli-latest" ) && text.contains( "Windows 凭据管理器" ) && text.contains( "你 >" ) );
	assert!( !String::from_utf8_lossy( &terminal.bytes ).contains( "fixture-cli-secret" ) );
	terminal.send( "/config key clear\r" ); terminal.until( |text| text.contains( "reloaded" ) && text.contains( "你 >" ) );
	terminal.send( "/exit\r" );
	let start = Instant::now(); loop { match terminal.child.try_wait() { Ok( Some( status ) ) => { assert!( status.success() ); break; }, Ok( None ) => {}, Err( error ) => panic!( "{error}" ) } if start.elapsed() > Duration::from_secs( 10 ) { panic!( "CLI did not exit" ); } std::thread::sleep( Duration::from_millis( 20 ) ); }
	let database = match rusqlite::Connection::open( terminal.root.join( "home/rust-state-v1.db" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let count: i64 = match database.query_row( "SELECT COUNT(*) FROM messages", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( count, 0 );
}

#[ test ]
fn native_conpty_tui_handles_unicode_dialogs_model_switch_resize_and_clean_exit() {
	let mut terminal = Terminal::start(); terminal.until( |text| text.contains( "HermesAgent" ) && text.contains( "准备就绪" ) );
	terminal.send( "\x1bOQ" ); terminal.until( |text| text.contains( "新建会话" ) );
	terminal.send( "\x1b[200~中文终端验收\x1b[201~\r" ); terminal.until( |text| text.contains( "中文终端验收" ) );
	terminal.send( "/model tui-switched\r" ); terminal.until( |text| text.contains( "操作结果" ) && text.contains( "restart_required" ) );
	assert!( matches!( std::fs::read_to_string( terminal.root.join( "home/rust-config.toml" ) ), Ok( value ) if value.contains( "tui-switched" ) ) );
	terminal.send( "\x1b" ); std::thread::sleep( Duration::from_millis( 150 ) ); terminal.send( "\x1bOR" ); terminal.until( |text| text.contains( "会话" ) && text.contains( "中文终端验收" ) );
	terminal.send( "\x1b" ); std::thread::sleep( Duration::from_millis( 150 ) ); terminal.send( "\x1b[15~" ); terminal.until( |text| text.contains( "已启用的工具" ) );
	terminal.send( "\x1b" ); std::thread::sleep( Duration::from_millis( 150 ) ); terminal.send( "/compose draft\r" ); terminal.until( |text| text.contains( "编辑完成" ) && text.contains( "fixture" ) );
	if let Err( error ) = terminal.master.resize( PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 } ) { panic!( "{error}" ); }
	terminal.send( "\x11" );
	let start = Instant::now(); loop { match terminal.child.try_wait() { Ok( Some( status ) ) => { assert!( status.success() ); break; }, Ok( None ) => {}, Err( error ) => panic!( "{error}" ) } if start.elapsed() > Duration::from_secs( 10 ) { panic!( "TUI did not exit" ); } std::thread::sleep( Duration::from_millis( 20 ) ); }
	let database = match rusqlite::Connection::open( terminal.root.join( "home/rust-state-v1.db" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let count: i64 = match database.query_row( "SELECT COUNT(*) FROM sessions WHERE title = '中文终端验收'", [], |row| row.get( 0 ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( count, 1 );
}

#[ test ]
fn native_conpty_standalone_compression_keeps_main_model_and_sets_auxiliary() {
	let mut terminal = Terminal::start_mode( "compression", false );
	terminal.until( |text| text.contains( "上下文压缩" ) );
	terminal.send( "3\r" );
	terminal.until( |text| text.contains( "独立摘要模型名称" ) );
	terminal.send( "auxiliary-fixture\r" );
	terminal.until( |text| text.contains( "摘要服务基地址" ) );
	terminal.send( "http://127.0.0.1:8/v1\r" );
	terminal.until( |text| text.contains( "环境变量名" ) );
	terminal.send( "\r" );
	terminal.until( |text| text.contains( "reloaded" ) );
	let path = terminal.root.join( "home/rust-config.toml" );
	let source = match std::fs::read_to_string( path ) { Ok( text ) => text, Err( error ) => panic!( "{error}" ) };
	assert!( source.contains( "tui-initial" ) && source.contains( "127.0.0.1:9" ) );
	assert!( source.contains( "auxiliary-fixture" ) && source.contains( "127.0.0.1:8" ) );
}
