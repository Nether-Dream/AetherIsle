//! ::  Project Path  ->  HermesAgent :: crates/app/tests/migration_cli.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:53:00 Sun

use std::{ path::{ Path, PathBuf }, process::{ Command, Output } };
use rusqlite::Connection;
use serde_json::Value;

struct Fixture { root: PathBuf }

impl Fixture {
	fn new() -> Self {
		let root = std::env::temp_dir().join( format!( "hermes-cli-import-{}", uuid::Uuid::new_v4() ) );
		if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
		Self { root }
	}
	fn command( &self ) -> Command {
		let mut command = Command::new( env!( "CARGO_BIN_EXE_app" ) );
		command.arg( "--home" ).arg( self.root.join( "home" ) ).arg( "--workspace" ).arg( &self.root );
		for name in [ "OPENAI_API_KEY", "OPENAI_BASE_URL", "OPENAI_MODEL", "HERMES_MODEL", "HERMES_HOME", "HERMES_RUST_HOME", "HERMES_PROFILE" ] { command.env_remove( name ); }
		#[ cfg( windows ) ]
		{
			use std::os::windows::process::CommandExt;
			command.creation_flags( 0x08000000 );
		}
		command
	}
}

impl Drop for Fixture {
	fn drop( &mut self ) {
		if matches!( self.root.parent(), Some( parent ) if parent == std::env::temp_dir() ) && matches!( self.root.file_name(), Some( name ) if name.to_string_lossy().starts_with( "hermes-cli-import-" ) ) && let Err( error ) = std::fs::remove_dir_all( &self.root ) { eprintln!( "清理验收目录：{error}" ); }
	}
}

fn json_output( command: &mut Command ) -> Value {
	let output = match command.output() { Ok( output ) => output, Err( error ) => panic!( "{error}" ) };
	assert!( output.status.success(), "{}", String::from_utf8_lossy( &output.stderr ) );
	match serde_json::from_slice( &output.stdout ) { Ok( value ) => value, Err( error ) => panic!( "输出不是 JSON：{error}" ) }
}

fn run( command: &mut Command ) -> Output { match command.output() { Ok( output ) => output, Err( error ) => panic!( "{error}" ) } }

fn bytes( path: &Path ) -> Vec< u8 > { match std::fs::read( path ) { Ok( bytes ) => bytes, Err( error ) => panic!( "{error}" ) } }

#[ test ]
fn launch_overrides_filter_available_tools_without_writing_configuration() {
	let fixture = Fixture::new(); let home = fixture.root.join( "home" ); if let Err( error ) = std::fs::create_dir( &home ) { panic!( "{error}" ); } let path = home.join( "rust-config.toml" ); let config = "model = \"fixture\"\nbase_url = \"https://old.invalid/v1\"\n[provider]\nname = \"custom\"\n[provider.auth]\ntype = \"bearer\"\nenv = \"UNUSED_FIXTURE_SECRET\"\n"; if let Err( error ) = std::fs::write( &path, config ) { panic!( "{error}" ); }
	let tools = json_output( fixture.command().args( [ "--toolsets", "files", "--provider", "deepseek", "--model", "deepseek-chat", "--list-tools" ] ) ); let entries = match tools.as_array() { Some( value ) => value, None => panic!( "tools" ) }; assert!( entries.iter().any( |tool| tool[ "name" ] == "read_file" ) ); assert!( !entries.iter().any( |tool| tool[ "name" ] == "memory_aiws_store" || tool[ "name" ] == "terminal" ) ); assert_eq!( bytes( &path ), config.as_bytes() );
	let groups = json_output( fixture.command().args( [ "--list-toolsets" ] ) ); assert!( matches!( groups.as_array(), Some( values ) if values.iter().any( |group| group[ "name" ] == "local_model" ) ) ); assert!( !run( fixture.command().args( [ "--toolsets", "missing", "--list-tools" ] ) ).status.success() );
	if let Err( error ) = std::fs::write( &path, "not valid [ toml" ) { panic!( "{error}" ); } let ignored = json_output( fixture.command().args( [ "--ignore-user-config", "--toolsets", "none", "--list-tools" ] ) ); assert_eq!( ignored, serde_json::json!( [] ) ); assert_eq!( bytes( &path ), b"not valid [ toml" );
}

#[ test ]
fn worktrees_preserve_dirty_checkout_and_require_a_new_owned_destination() {
	let fixture = Fixture::new();
	for args in [ vec![ "init", "--quiet" ], vec![ "-c", "user.name=Hermes Fixture", "-c", "user.email=fixture@example.invalid", "commit", "--allow-empty", "--no-verify", "-m", "fixture" ] ] { let result = run( Command::new( "git" ).arg( "-C" ).arg( &fixture.root ).args( args ) ); assert!( result.status.success(), "{}", String::from_utf8_lossy( &result.stderr ) ); }
	let sentinel = fixture.root.join( "用户未提交.txt" ); if let Err( error ) = std::fs::write( &sentinel, "keep original" ) { panic!( "{error}" ); }
	let created = json_output( fixture.command().args( [ "worktree", "new", "isolated" ] ) ); let destination = match created[ "created" ].as_str() { Some( value ) => PathBuf::from( value ), None => panic!( "created" ) }; assert!( destination.join( ".git" ).is_file() ); assert!( !destination.join( "用户未提交.txt" ).exists() ); assert_eq!( bytes( &sentinel ), b"keep original" );
	let list = json_output( fixture.command().args( [ "worktree", "list" ] ) ); assert!( matches!( list[ "worktrees" ].as_array(), Some( values ) if values.len() == 2 ) ); assert!( !run( fixture.command().args( [ "worktree", "new", "isolated" ] ) ).status.success() ); assert!( !run( fixture.command().args( [ "worktree", "new", "../escape" ] ) ).status.success() );
	let preview = json_output( fixture.command().args( [ "worktree", "prune", "--dry-run" ] ) ); assert_eq!( preview[ "dry_run" ], true ); assert!( destination.exists() );
	let resolved = match std::fs::canonicalize( &destination ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; let root = match std::fs::canonicalize( &fixture.root ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( resolved.starts_with( root ) );
	let removed = run( Command::new( "git" ).arg( "-C" ).arg( &fixture.root ).args( [ "worktree", "remove", "--" ] ).arg( &destination ) ); assert!( removed.status.success() );
}

#[ test ]
fn profile_selection_and_snapshot_restore_keep_original_state_separate() {
	let fixture = Fixture::new(); let archive = fixture.root.join( "session.json" ); let snapshot = fixture.root.join( "snapshot.db" );
	let input = serde_json::json!( { "format": "hermes-rust-session-v1", "messages": [ { "role": "user", "content": "隔离会话内容" } ] } );
	if let Err( error ) = std::fs::write( &archive, input.to_string() ) { panic!( "{error}" ); }
	for name in [ "first", "second" ] { let result = json_output( fixture.command().args( [ "profile", "create", name ] ) ); assert_eq!( result[ "created" ], name ); }
	let original = json_output( fixture.command().args( [ "--profile", "first", "session", "import", "--source" ] ).arg( &archive ).args( [ "--session-workspace", "fixture", "--title", "第一份状态" ] ) ); let id = match original[ "id" ].as_str() { Some( value ) => value, None => panic!( "id" ) };
	let default_list = run( fixture.command().args( [ "--profile", "default", "sessions" ] ) ); assert!( default_list.status.success() ); assert!( default_list.stdout.is_empty() );
	let created = json_output( fixture.command().args( [ "--profile", "first", "snapshot", "create", "--output" ] ).arg( &snapshot ) ); assert_eq!( created[ "schema" ], 5 );
	let destination = fixture.root.join( "home/profiles/second/rust-state-v1.db" ); let restored = json_output( fixture.command().args( [ "snapshot", "restore", "--source" ] ).arg( &snapshot ).arg( "--output" ).arg( &destination ) ); assert_eq!( restored[ "sha256" ], created[ "sha256" ] );
	let changed = json_output( fixture.command().args( [ "--profile", "second", "session", "rename", "--id", id, "--title", "恢复后的名称" ] ) ); assert_eq!( changed[ "renamed" ], id );
	let first = run( fixture.command().args( [ "--profile", "first", "sessions" ] ) ); let second = run( fixture.command().args( [ "--profile", "second", "sessions" ] ) ); assert!( String::from_utf8_lossy( &first.stdout ).contains( "第一份状态" ) ); assert!( String::from_utf8_lossy( &second.stdout ).contains( "恢复后的名称" ) );
	let before = bytes( &destination ); let rejected = run( fixture.command().args( [ "snapshot", "restore", "--source" ] ).arg( &snapshot ).arg( "--output" ).arg( &destination ) ); assert!( !rejected.status.success() ); assert_eq!( before, bytes( &destination ) );
	for extension in [ "md", "html" ] { let output = fixture.root.join( format!( "readable.{extension}" ) ); let exported = json_output( fixture.command().args( [ "--profile", "first", "session", "export", "--id", id, "--output" ] ).arg( &output ) ); assert!( exported[ "bytes" ].as_u64().is_some_and( |bytes| bytes > 0 ) ); assert!( String::from_utf8_lossy( &bytes( &output ) ).contains( "隔离会话内容" ) ); let original = bytes( &output ); let rejected = run( fixture.command().args( [ "--profile", "first", "session", "export", "--id", id, "--output" ] ).arg( &output ) ); assert!( !rejected.status.success() ); assert_eq!( bytes( &output ), original ); }
}

#[ test ]
fn backup_commands_restore_a_new_home_without_loading_original_configuration() {
	let fixture = Fixture::new(); json_output( fixture.command().args( [ "profile", "list" ] ) );
	let output = fixture.root.join( "profile.zip" ); let created = json_output( fixture.command().args( [ "backup", "create", "--output" ] ).arg( &output ) ); assert_eq!( created[ "credentials_included" ], false );
	let inspected = json_output( fixture.command().args( [ "backup", "inspect", "--source" ] ).arg( &output ) ); assert_eq!( inspected[ "verified" ], true );
	if let Err( error ) = std::fs::write( fixture.root.join( "home/rust-config.toml" ), "invalid config" ) { panic!( "{error}" ); }
	let destination = fixture.root.join( "recovered" ); let restored = json_output( fixture.command().args( [ "backup", "restore", "--source" ] ).arg( &output ).arg( "--output" ).arg( &destination ) ); assert_eq!( restored[ "running_home_changed" ], false ); assert!( destination.join( "rust-state-v1.db" ).exists() ); assert!( !run( fixture.command().args( [ "backup", "restore", "--source" ] ).arg( &output ).arg( "--output" ).arg( &destination ) ).status.success() );
}

#[ test ]
fn config_command_previews_writes_and_rejects_overwrite_without_echoing_credentials() {
	let fixture = Fixture::new();
	let source = fixture.root.join( "config.yaml" );
	let destination = fixture.root.join( "rust-config.toml" );
	if let Err( error ) = std::fs::write( &source, "model:\n  default: fixture-model\n  provider: custom\n  base_url: http://127.0.0.1:1/v1\n  api_key: credential-sentinel\nagent:\n  max_turns: 7\ncompression:\n  enabled: false\n" ) { panic!( "{error}" ); }
	let before = bytes( &source );
	let report = json_output( fixture.command().arg( "import-config" ).arg( "--source" ).arg( &source ).arg( "--output" ).arg( &destination ) );
	assert_eq!( report[ "written" ], false );
	assert!( !destination.exists() );
	assert!( !report.to_string().contains( "credential-sentinel" ) );
	let report = json_output( fixture.command().arg( "import-config" ).arg( "--source" ).arg( &source ).arg( "--output" ).arg( &destination ).arg( "--write" ) );
	assert_eq!( report[ "written" ], true );
	let saved = bytes( &destination );
	assert!( !String::from_utf8_lossy( &saved ).contains( "credential-sentinel" ) );
	let rejected = run( fixture.command().arg( "import-config" ).arg( "--source" ).arg( &source ).arg( "--output" ).arg( &destination ).arg( "--write" ) );
	assert!( !rejected.status.success() );
	assert_eq!( saved, bytes( &destination ) );
	assert_eq!( before, bytes( &source ) );
}

#[ test ]
fn session_commands_manage_export_and_preserve_fork_history_without_model_access() {
	let fixture = Fixture::new();
	let source = fixture.root.join( "legacy.db" );
	let connection = match Connection::open( &source ) { Ok( connection ) => connection, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = connection.execute_batch( "CREATE TABLE schema_version(version INTEGER); INSERT INTO schema_version VALUES(31); CREATE TABLE sessions(id TEXT PRIMARY KEY, source TEXT, started_at REAL, title TEXT); CREATE TABLE messages(id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, timestamp REAL, tool_call_id TEXT, tool_calls TEXT, tool_name TEXT); INSERT INTO sessions VALUES('old','cli',1700000000,'原会话'); INSERT INTO messages VALUES(1,'old','user','保留消息',1700000000,NULL,NULL,NULL); INSERT INTO messages VALUES(2,'old','assistant','保留回答',1700000001,NULL,NULL,NULL);" ) { panic!( "{error}" ); }
	drop( connection );
	let imported = json_output( fixture.command().args( [ "import-history", "--source" ] ).arg( source ) );
	let id = match imported[ "mappings" ][ 0 ][ "session_id" ].as_str() { Some( id ) => id, None => panic!( "没有会话 ID" ) };
	let renamed = json_output( fixture.command().args( [ "session", "rename", "--id", id, "--title", "已改名" ] ) );
	assert_eq!( renamed[ "renamed" ], id );
	let child = json_output( fixture.command().args( [ "session", "fork", "--id", id, "--title", "新分支", "--through", "2" ] ) );
	let child_id = match child[ "id" ].as_str() { Some( id ) => id, None => panic!( "没有分支 ID" ) };
	let usage = json_output( fixture.command().args( [ "session", "usage", "--id", child_id ] ) );
	assert_eq!( usage[ "requests_with_usage" ], 0 );
	assert!( usage[ "usage" ][ "input_tokens" ].is_null() );
	let archived = json_output( fixture.command().args( [ "session", "archive", "--id", id ] ) );
	assert_eq!( archived[ "archived" ], true );
	let restored = json_output( fixture.command().args( [ "session", "archive", "--id", id, "--restore" ] ) );
	assert_eq!( restored[ "archived" ], false );
	let output = fixture.root.join( "export.json" );
	let report = json_output( fixture.command().args( [ "session", "export", "--id", child_id, "--output" ] ).arg( &output ) );
	assert!( report[ "bytes" ].as_u64().is_some_and( |value| value > 0 ) );
	let before = bytes( &output );
	assert!( String::from_utf8_lossy( &before ).contains( "保留消息" ) );
	let repeated = run( fixture.command().args( [ "session", "export", "--id", child_id, "--output" ] ).arg( &output ) );
	assert!( !repeated.status.success() );
	assert_eq!( before, bytes( &output ) );
	let renamed = json_output( fixture.command().args( [ "session", "rename", "--id", child_id, "--title", "导出 sk-fixture1234567890123456789" ] ) ); assert_eq!( renamed[ "renamed" ], child_id );
	for format in [ "json", "md", "html" ] {
		let redacted = fixture.root.join( format!( "redacted.{format}" ) );
		let report = json_output( fixture.command().args( [ "session", "export", "--id", child_id, "--output" ] ).arg( &redacted ).arg( "--redact" ) );
		assert_eq!( report[ "redacted" ], true ); let content = bytes( &redacted ); let content = String::from_utf8_lossy( &content ); assert!( content.contains( "保留消息" ) && !content.contains( "sk-fixture1234567890123456789" ) );
	}
	let original = fixture.root.join( "original.json" ); let _ = json_output( fixture.command().args( [ "session", "export", "--id", child_id, "--output" ] ).arg( &original ) ); assert!( String::from_utf8_lossy( &bytes( &original ) ).contains( "sk-fixture1234567890123456789" ) );
}

#[ test ]
fn history_command_imports_once_and_exposes_sessions_and_original_archive() {
	let fixture = Fixture::new();
	let source = fixture.root.join( "state.db" );
	let connection = match Connection::open( &source ) { Ok( connection ) => connection, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = connection.execute_batch( "CREATE TABLE schema_version(version INTEGER); INSERT INTO schema_version VALUES(31); CREATE TABLE sessions(id TEXT PRIMARY KEY, source TEXT, started_at REAL, title TEXT); CREATE TABLE messages(id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, timestamp REAL, tool_call_id TEXT, tool_calls TEXT, tool_name TEXT); INSERT INTO sessions VALUES('old-cli','cli',1700000000.0,'导入验收'); INSERT INTO messages VALUES(1,'old-cli','user','原历史问题',1700000000.1,NULL,NULL,NULL); INSERT INTO messages VALUES(2,'old-cli','assistant','原历史回答',1700000000.2,NULL,NULL,NULL);" ) { panic!( "{error}" ); }
	drop( connection );
	let before = bytes( &source );
	let preview = json_output( fixture.command().arg( "import-history" ).arg( "--source" ).arg( &source ).arg( "--dry-run" ) );
	assert_eq!( preview[ "imported_sessions" ], 1 );
	let empty = run( fixture.command().arg( "sessions" ) );
	assert!( empty.status.success() && empty.stdout.is_empty() );
	let imported = json_output( fixture.command().arg( "import-history" ).arg( "--source" ).arg( &source ) );
	let id = match imported[ "mappings" ][ 0 ][ "session_id" ].as_str() { Some( id ) => id, None => panic!( "缺少导入后的会话 ID" ) };
	let sessions = run( fixture.command().arg( "sessions" ) );
	assert!( sessions.status.success() && String::from_utf8_lossy( &sessions.stdout ).contains( "导入验收" ) );
	let archive = json_output( fixture.command().arg( "history-archive" ).arg( "--session" ).arg( id ) );
	assert!( archive.to_string().contains( "原历史回答" ) );
	let repeated = json_output( fixture.command().arg( "import-history" ).arg( "--source" ).arg( &source ) );
	assert_eq!( repeated[ "skipped_sessions" ], 1 );
	assert_eq!( repeated[ "imported_sessions" ], 0 );
	assert_eq!( before, bytes( &source ) );
}
