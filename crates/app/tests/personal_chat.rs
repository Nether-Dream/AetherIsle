//! ::  Project Path  ->  AetherIsle :: crates/app/tests/personal_chat.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15
//! 真实终端跨进程验收，回环模型仅记录合成请求，不需要在线 API。

use std::{ fs, io::{ Read, Write }, path::Path, process::Command, sync::mpsc, time::{ Duration, Instant } };
use axum::{ Json, Router, http::HeaderMap, routing::post };
use portable_pty::{ CommandBuilder, PtySize };
use serde_json::Value;

fn executable() -> std::path::PathBuf {
	match std::env::var_os( "AETHERISLE_TEST_EXE" ) {
		Some( path ) => path.into(),
		None => env!( "CARGO_BIN_EXE_app" ).into(),
	}
}

fn terminal( exe: &Path, root: &Path, args: &[ &str ], message: &str, setup: Option< &str > ) {
	let Ok( pair ) = portable_pty::native_pty_system().openpty( PtySize { rows: 30, cols: 140, pixel_width: 0, pixel_height: 0 } ) else { panic!( "PTY" ) };
	let mut cmd = CommandBuilder::new( exe );
	cmd.cwd( root );
	let Some( profile ) = root.parent() else { panic!( "缺少临时用户目录" ) };
	cmd.env( "USERPROFILE", profile );
	cmd.env( "HOME", profile );
	cmd.env( "HERMES_HOME", root.join( "unused" ) );
	cmd.env( "AETHERISLE_API_KEY", "private-test-key" );
	for arg in args { cmd.arg( arg ); }
	let Ok( mut child ) = pair.slave.spawn_command( cmd ) else { panic!( "spawn" ) };
	drop( pair.slave );
	let Ok( mut writer ) = pair.master.take_writer() else { panic!( "input" ) };
	let Ok( mut reader ) = pair.master.try_clone_reader() else { panic!( "output" ) };
	let ( tx, rx ) = mpsc::channel();
	std::thread::spawn( move || {
		let mut buf = [ 0u8; 4096 ];
		while let Ok( n ) = reader.read( &mut buf ) {
			if n == 0 || tx.send( buf[..n].to_vec() ).is_err() { break; }
		}
	} );
	// 每次看到下一轮输入提示才继续，避免把退出命令当作待处理输入。
	let mut steps = Vec::new();
	if args.is_empty() && exe.with_extension( "portable" ).is_file() { steps.push( ( "选择入口", "" ) ); }
	if let Some( url ) = setup {
		steps.extend( [ ( "首次配置", "" ), ( "本机接口地址", url ), ( "模型名", "fixture" ) ] );
	}
	steps.extend( [ ( "你 >", message ), ( "你 >", "/exit" ) ] );
	for ( prompt, line ) in steps {
		let mut data = Vec::new();
		let start = Instant::now();
		loop {
			if let Ok( bytes ) = rx.recv_timeout( Duration::from_millis( 100 ) ) {
				if bytes.windows( 4 ).any( |seq| seq == b"\x1b[6n" ) { assert!( writer.write_all( b"\x1b[1;1R" ).is_ok() ); }
				data.extend_from_slice( &bytes );
			}
			let text = String::from_utf8_lossy( &data );
			if text.contains( prompt ) && text.contains( ">" ) { break; }
			if start.elapsed() > Duration::from_secs( 12 ) {
				let _stopped = child.kill();
				panic!( "等待输入超时 {text}" );
			}
		}
		if setup.is_some() && line == message && exe.with_extension( "portable" ).is_file() {
			let Ok( out ) = Command::new( exe ).args( [ "profile", "rename", "default", "占用时改名" ] ).current_dir( root ).output() else { panic!( "rename" ) };
			assert!( !out.status.success() && String::from_utf8_lossy( &out.stderr ).contains( "正在使用" ) );
		}
		assert!( writeln_cr( &mut writer, line ).is_ok() );
	}
	let start = Instant::now();
	loop {
		match child.try_wait() {
			Ok( Some( status ) ) => { assert!( status.success() ); break; },
			Ok( None ) if start.elapsed() < Duration::from_secs( 10 ) => std::thread::sleep( Duration::from_millis( 25 ) ),
			_ => { let _stopped = child.kill(); panic!( "退出失败" ); },
		}
	}
}

fn writeln_cr( writer: &mut impl Write, line: &str ) -> std::io::Result< () > {
	if let Err( error ) = write!( writer, "{line}\r" ) { return Err( error ); }
	writer.flush()
}

#[ tokio::test( flavor = "multi_thread", worker_threads = 2 ) ]
async fn personal_round_trip() { exercise( false ).await; }

#[ tokio::test( flavor = "multi_thread", worker_threads = 2 ) ]
async fn portable_round_trip() { exercise( true ).await; }

async fn exercise( portable: bool ) {
	let root = std::env::temp_dir().join( format!( "aetherisle-personal-{}", uuid::Uuid::new_v4() ) );
	let home = if portable { root.join( "便携版 AetherIsle" ) } else { root.join( ".aetherisle/personal" ) };
	let settings = if portable { home.join( "config/personal.json" ) } else { home.join( "personal.json" ) };
	let package = root.join( "star-note" );
	for dir in [ &package, &root.join( "first" ), &root.join( "second" ) ] { assert!( fs::create_dir_all( dir ).is_ok() ); }
	let manifest = include_str!( "../../../docs/examples/star-note/plugin.json" );
	assert!( fs::write( package.join( "plugin.json" ), manifest ).is_ok() );
	// 始终使用测试副本，不向成品目录写入合成会话或改动用户安装的插件。
	let bin = if portable { home.clone() } else { root.join( "bin" ) };
	assert!( fs::create_dir( &bin ).is_ok() );
	let exe = bin.join( format!( "AetherIsle{}", std::env::consts::EXE_SUFFIX ) );
	assert!( fs::copy( executable(), &exe ).is_ok() );
	if portable { assert!( fs::write( exe.with_extension( "portable" ), "portable" ).is_ok() ); }
	let cli = |args: &[ &str ]| {
		let mut cmd = Command::new( &exe );
		if !portable { cmd.arg( "--personal" ); }
		let Ok( out ) = cmd.args( args ).current_dir( &root )
			.env( "USERPROFILE", &root ).env( "HOME", &root ).env( "HERMES_HOME", root.join( "unused" ) )
			.env( "AETHERISLE_API_KEY", "private-test-key" ).output() else { panic!( "CLI" ) };
		assert!( out.status.success(), "{}", String::from_utf8_lossy( &out.stderr ) );
		String::from_utf8_lossy( &out.stdout ).into_owned()
	};
	// 模型尚未部署也能列出档案中的会话，不创建空聊天或连接设置。
	assert!( matches!( serde_json::from_str::< Value >( &cli( &[ "sessions" ] ) ), Ok( data ) if data[ "sessions" ] == serde_json::json!( [] ) ) );
	assert!( !settings.exists() );
	// 在模型端口尚不存在时也能完成安装、启用和卸载。
	let report = cli( &[ "plugins", "install", "star-note" ] );
	let Ok( installed ) = serde_json::from_str::< Value >( &report ) else { panic!( "安装报告格式无效" ) };
	assert_eq!( installed[ "installed" ][ "release_channel" ], "development" );
	cli( &[ "plugins", "enable", "star-note" ] );
	// 相同安装位置、相同启用状态，只有清单中的版本决定展示的发布通道。
	let path = home.join( "plugins/star-note/plugin.json" );
	for ( version, channel ) in [
		( "1.2.3+build.7", "stable" ), ( "1.2.3-rc.1", "prerelease" ),
		( "0.3.1", "development" ), ( "1.2.3-dev.5", "development" ),
		( "not-semver", "unknown" ), ( "0.0.0", "unknown" ),
	] {
		assert!( fs::write( &path, manifest.replace( "1.0.0-dev.1", version ) ).is_ok() );
		let Ok( listing ) = serde_json::from_str::< Value >( &cli( &[ "plugins", "list" ] ) ) else { panic!( "插件列表格式无效" ) };
		let entry = &listing[ "plugins" ][ 0 ];
		assert_eq!( entry[ "manifest" ][ "version" ], version );
		assert_eq!( entry[ "release_channel" ], channel );
		assert_eq!( entry[ "enabled" ], true );
	}
	cli( &[ "plugins", "remove", "star-note" ] );
	assert!( !settings.exists() );
	let Ok( listener ) = tokio::net::TcpListener::bind( "127.0.0.1:0" ).await else { panic!( "bind" ) };
	let Ok( addr ) = listener.local_addr() else { panic!( "addr" ) };
	let url = format!( "http://{addr}/v1" );
	let ( tx, mut rx ) = tokio::sync::mpsc::unbounded_channel();
	let api = Router::new().route( "/v1/chat/completions", post( move |headers: HeaderMap, Json( body ): Json< Value >| async move {
		assert!( !headers.contains_key( "authorization" ) && body.get( "tools" ).is_none() );
		assert!( tx.send( body ).is_ok() );
		( [ ( "content-type", "text/event-stream" ) ], "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ack\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n" )
	} ) );
	let server = tokio::spawn( async move { assert!( axum::serve( listener, api ).await.is_ok() ); } );
	let mut request = |enabled: bool| {
		let Ok( body ) = rx.try_recv() else { panic!( "模型未收到消息" ) };
		let Some( messages ) = body[ "messages" ].as_array() else { panic!( "缺少消息" ) };
		assert_eq!( messages.iter().filter( |item| item[ "role" ] == "system" ).count(), 1 );
		let Some( system ) = messages[ 0 ][ "content" ].as_str() else { panic!( "缺少系统提示" ) };
		assert!( system.contains( "仅在本轮提供了工具时按需调用" ) && !system.contains( "AetherIsle" ) && !system.contains( "AiWS" ) && !system.contains( "Hermes" ) );
		assert_eq!( system.contains( "星海472" ), enabled );
		let text = body.to_string();
		assert_eq!( text.matches( "星海472" ).count(), usize::from( enabled ) );
		assert_eq!( text.matches( "star-note" ).count(), usize::from( enabled ) );
		text
	};
	if portable {
		terminal( &exe, &root.join( "first" ), &[], "previous-turn", Some( &url ) );
	} else {
		terminal( &exe, &root.join( "first" ), &[ "--personal", "--local", "--base-url", &url, "-m", "fixture" ], "previous-turn", None );
	}
	assert!( request( false ).contains( "previous-turn" ) );
	assert!( cli( &[ "sessions", "--continue", "latest" ] ).contains( "previous-turn" ) );
	let Ok( saved ) = fs::read_to_string( &settings ) else { panic!( "没有保存交互设置" ) };
	assert!( !saved.contains( "private-test-key" ) && !saved.contains( "previous-turn" ) );
	if portable {
		// 改名发生在进程间。拒绝覆盖、路径穿越和错误旧名，检查数据库及交互位置未被重写。
		let original = home.join( "profiles/default" );
		let Ok( before ) = fs::read( original.join( "rust-state-v1.db" ) ) else { panic!( "找不到原数据库" ) };
		let Ok( id ) = fs::read_to_string( original.join( "agent-id" ) ) else { panic!( "没有档案 ID" ) };
		assert!( saved.contains( &id ) );
		let occupied = home.join( "profiles/已占用" );
		assert!( fs::create_dir( &occupied ).is_ok() );
		for ( old, new ) in [ ( "default", "../越界" ), ( "default", "已占用" ), ( "default", "CON" ), ( "不存在", "星澜" ) ] {
			let Ok( out ) = Command::new( &exe ).args( [ "profile", "rename", old, new ] ).current_dir( &root ).output() else { panic!( "rename" ) };
			assert!( !out.status.success() );
		}
		assert!( occupied.is_dir() && !home.join( "越界" ).exists() );
		assert!( cli( &[ "profile", "rename", "default", "星澜" ] ).contains( &id ) );
		let listing = cli( &[ "profile", "list" ] );
		assert!( listing.contains( "星澜" ) && listing.contains( &id ) && !original.exists() );
		assert!( matches!( fs::read( home.join( "profiles/星澜/rust-state-v1.db" ) ), Ok( after ) if after == before ) );
		assert!( matches!( fs::read_to_string( &settings ), Ok( after ) if after == saved ) );
	}
	cli( &[ "plugins", "install", "star-note" ] );
	cli( &[ "-z", "isolated-query" ] );
	assert!( !request( false ).contains( "previous-turn" ) );
	cli( &[ "plugins", "enable", "star-note" ] );
	let resume_args: &[ &str ] = if portable { &[] } else { &[ "--personal" ] };
	terminal( &exe, &root.join( "second" ), resume_args, "continued-turn", None );
	let text = request( true );
	assert!( text.contains( "previous-turn" ) && text.contains( "continued-turn" ) && text.contains( "ack" ) && !text.contains( "isolated-query" ) );
	let installed = home.join( "plugins/star-note/plugin.json" );
	assert!( fs::write( &installed, manifest.replace( "\"api\": 1", "\"api\": 99" ) ).is_ok() );
	assert!( cli( &[ "plugins", "list" ] ).contains( "不兼容" ) );
	cli( &[ "-z", "broken" ] );
	request( false );
	cli( &[ "plugins", "disable", "star-note" ] );
	assert!( fs::write( &installed, manifest ).is_ok() );
	cli( &[ "-z", "disabled" ] );
	request( false );
	cli( &[ "plugins", "remove", "star-note" ] );
	terminal( &exe, &root.join( "first" ), &[ "--personal" ], "after-uninstall", None );
	assert!( request( false ).contains( "continued-turn" ) );
	cli( &[ "plugins", "install", "star-note" ] );
	cli( &[ "plugins", "enable", "star-note" ] );
	cli( &[ "-z", "again" ] );
	request( true );
	if portable {
		assert!( home.join( "profiles/星澜/rust-state-v1.db" ).is_file() );
		assert!( !home.join( "profiles/default" ).exists() );
		assert!( !home.join( "rust-state-v1.db" ).exists() );
		let other = root.join( "指定根目录" );
		let Some( target ) = other.to_str() else { panic!( "根目录编码" ) };
		cli( &[ "--home", target, "plugins", "install", "star-note" ] );
		assert!( other.join( "plugins/star-note/plugin.json" ).is_file() );
		let moved = root.join( "搬家后" );
		assert!( fs::rename( &home, &moved ).is_ok() );
		let Some( name ) = exe.file_name() else { panic!( "缺少启动文件" ) };
		terminal( &moved.join( name ), &root.join( "second" ), &[], "after-move", None );
		let text = request( true );
		assert!( text.contains( "previous-turn" ) && text.contains( "after-uninstall" ) && text.contains( "after-move" ) );
		assert!( !home.exists() && !root.join( ".aetherisle" ).exists() );
	}
	assert!( !root.join( "unused" ).exists() );
	server.abort();
	// 仅清理本测试创建的随机目录。
	assert!( fs::remove_dir_all( root ).is_ok() );
}
