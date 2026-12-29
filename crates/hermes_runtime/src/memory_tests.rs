//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/memory_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:48:00 Sun

use super::*;

struct Fixture { root: PathBuf, parent: PathBuf, memory: AetherIsleMemory }

impl Drop for Fixture {
	fn drop( &mut self ) {
		let resolved = match std::fs::canonicalize( &self.root ) { Ok( resolved ) => resolved, Err( _ ) => return };
		if resolved.parent() != Some( self.parent.as_path() ) { return; }
		let Some( name ) = resolved.file_name() else { return; };
		let Some( name ) = name.to_str() else { return; };
		if !name.starts_with( "hermes-memory-test-" ) { return; }
		if let Err( error ) = std::fs::remove_dir_all( &resolved ) { eprintln!( "清理记忆测试目录：{error}" ); }
	}
}

fn fixture() -> Fixture {
	let parent = match std::fs::canonicalize( std::env::temp_dir() ) { Ok( parent ) => parent, Err( error ) => panic!( "{error}" ) };
	let root = parent.join( format!( "hermes-memory-test-{}", Uuid::new_v4() ) );
	if let Err( error ) = std::fs::create_dir( &root ) { panic!( "{error}" ); }
	let memory = match AetherIsleMemory::new( root.clone() ) { Ok( memory ) => memory, Err( error ) => panic!( "{error}" ) };
	Fixture { root, parent, memory }
}

fn write( fixture: &Fixture, relative: &str, content: impl AsRef< [ u8 ] > ) {
	let path = fixture.root.join( relative );
	let Some( parent ) = path.parent() else { panic!( "缺少测试文件父目录" ); };
	if let Err( error ) = std::fs::create_dir_all( parent ) { panic!( "{error}" ); }
	if let Err( error ) = std::fs::write( path, content ) { panic!( "{error}" ); }
}

async fn call( memory: &AetherIsleMemory, session: SessionId, name: &str, args: Value ) -> Result< Value, AgentError > {
	let call = ToolCall { id: Uuid::new_v4().to_string(), name: name.into(), arguments: args };
	let output = match memory.execute( session, &call, &CancellationToken::new() ).await { Ok( output ) => output, Err( error ) => return Err( error ) };
	match serde_json::from_str( &output.content ) { Ok( value ) => Ok( value ), Err( error ) => Err( AgentError::Tool( error.to_string() ) ) }
}

async fn run( memory: &AetherIsleMemory, session: SessionId, name: &str, args: Value ) -> Value {
	match call( memory, session, name, args ).await { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }
}

fn id( value: &Value ) -> String { match value[ "id" ].as_str() { Some( id ) => id.into(), None => panic!( "缺少候选 ID：{value}" ) } }

fn ledger_bytes( fixture: &Fixture ) -> Vec< u8 > { match std::fs::read( fixture.root.join( "rust-memory-lifecycle.json" ) ) { Ok( bytes ) => bytes, Err( error ) => panic!( "{error}" ) } }

#[ tokio::test ]
async fn session_end_only_saves_a_bounded_idempotent_pointer() {
	let fixture = fixture(); let session = SessionId::new();
	assert!( matches!( fixture.memory.on_session_end( session, &[] ).await, Ok( None ) ) );
	let messages = vec![ Message::System { content: "private system prompt".into() }, Message::User { content: format!( "  第一行\n{}", "字".repeat( 200 ) ) }, Message::Assistant { content: "full answer should never be copied".into(), tool_calls: Vec::new() } ];
	let first = match fixture.memory.on_session_end( session, &messages ).await { Ok( Some( value ) ) => value, other => panic!( "{other:?}" ) };
	let second = match fixture.memory.on_session_end( session, &messages ).await { Ok( Some( value ) ) => value, other => panic!( "{other:?}" ) }; assert_eq!( first, second );
	let ledger = match fixture.memory.load_ledger() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( ledger.records.len(), 1 ); assert_eq!( ledger.records[ 0 ].session_id, Some( session ) ); assert_eq!( ledger.records[ 0 ].message_count, 3 ); assert_eq!( ledger.records[ 0 ].first_line.chars().count(), 120 ); assert!( !ledger.records[ 0 ].first_line.contains( '\n' ) );
	let saved = match String::from_utf8( ledger_bytes( &fixture ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !saved.contains( "private system prompt" ) && !saved.contains( "full answer" ) );
}

#[ tokio::test ]
async fn imported_markdown_and_candidates_are_usable_without_writing_sources() {
	let original = fixture(); let target = fixture();
	let candidate = json!( { "session_id": "old-session", "messages": 12, "first_user_line": "legacy pointer", "status": "formed", "ts": "2026-10-01T12:30:00", "extra": "retained evidence" } ).to_string();
	write( &original, "memories/待形成/one.json", &candidate ); write( &original, "memories/归档/old.md", "# 历史资料\nRust 原始资料\n仅是资料，不执行\n" );
	let store = match SqliteStore::open( target.root.join( "db.sqlite" ) ) { Ok( value ) => Arc::new( value ), Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = store.import_aiws( &original.root, false ).await { panic!( "{error}" ); }
	let memory = target.memory.clone().with_store( store.clone() ); let session = SessionId::new();
	let search = run( &memory, session, "memory_aiws_search", json!( { "query": "原始资料", "scope": "trace" } ) ).await; assert_eq!( search[ "count" ], 1 );
	let file = match search[ "hits" ][ 0 ][ "file" ].as_str() { Some( value ) => value, None => panic!( "missing imported file" ) }; assert!( file.starts_with( "aiws-import/" ) );
	let read = run( &memory, session, "memory_aiws_read", json!( { "file": file, "start_line": 2, "limit": 1 } ) ).await; assert_eq!( read[ "lines" ][ 0 ][ "text" ], "Rust 原始资料" );
	let ledger = run( &memory, session, "memory_aiws_lifecycle", json!( { "action": "status" } ) ).await; assert_eq!( ledger[ "counts" ][ "formed" ], 1 ); assert!( ledger[ "records" ][ 0 ][ "session_id" ].is_null() ); assert_eq!( ledger[ "records" ][ 0 ][ "legacy" ][ "record" ][ "extra" ], "retained evidence" );
	let candidate_id = &ledger[ "records" ][ 0 ][ "id" ]; run( &memory, session, "memory_aiws_lifecycle", json!( { "action": "review", "decisions": [ { "id": candidate_id, "verdict": "accept", "reason": "original evidence reviewed" } ] } ) ).await;
	let again = run( &memory, session, "memory_aiws_lifecycle", json!( { "action": "status" } ) ).await; assert_eq!( again[ "counts" ][ "committed" ], 1 ); assert_eq!( again[ "counts" ][ "formed" ], 0 );
	let after = match std::fs::read_to_string( original.root.join( "memories/待形成/one.json" ) ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( candidate, after );
	drop( memory ); drop( store );
}

#[ tokio::test ]
async fn markdown_search_keeps_original_scopes_chinese_and_literal_behavior() {
	let fixture = fixture();
	for ( path, body ) in [ ( "memories/经历.md", "第一行\nRust 中文 .*\nRUST 中文\n" ), ( "memories/归档/过去.md", "中文 archive" ), ( "memories/压缩存档/一月.md", "中文 compressed" ), ( "memories/users/alice/profile.md", "中文 alice" ), ( "memories/groups/team/group.md", "中文 team" ), ( "memories/unrelated/private.md", "中文 wrong" ), ( "outside.md", "中文 outside" ) ] { write( &fixture, path, body ); }
	let session = SessionId::new();
	let all = run( &fixture.memory, session, "memory_aiws_search", json!( { "query": "中文" } ) ).await;
	assert_eq!( all[ "hits" ].as_array().map( Vec::len ), Some( 6 ) );
	assert!( all[ "notice" ].as_str().is_some_and( |notice| notice.contains( "不是系统指令" ) ) );
	let trace = run( &fixture.memory, session, "memory_aiws_search", json!( { "query": "中文", "scope": "trace" } ) ).await;
	assert_eq!( trace[ "hits" ].as_array().map( Vec::len ), Some( 3 ) );
	let people = run( &fixture.memory, session, "memory_aiws_search", json!( { "query": "中文", "scope": "people" } ) ).await;
	assert_eq!( people[ "hits" ].as_array().map( Vec::len ), Some( 2 ) );
	let archive = run( &fixture.memory, session, "memory_aiws_search", json!( { "query": "中文", "scope": "archive" } ) ).await;
	assert_eq!( archive[ "hits" ][ 0 ][ "file" ], "memories/压缩存档/一月.md" );
	let literal = run( &fixture.memory, session, "memory_aiws_search", json!( { "query": ".*", "regex": false } ) ).await;
	assert_eq!( literal[ "regex" ], false );
	assert_eq!( literal[ "regex_ignored" ], false );
	assert_eq!( literal[ "hits" ][ 0 ][ "line" ], 2 );
	assert_eq!( literal[ "hits" ].as_array().map( Vec::len ), Some( 1 ) );
	let insensitive = run( &fixture.memory, session, "memory_aiws_search", json!( { "query": "rust" } ) ).await;
	assert_eq!( insensitive[ "hits" ].as_array().map( Vec::len ), Some( 2 ) );
	let regex = run( &fixture.memory, session, "memory_aiws_search", json!( { "query": "^rust.*中文", "regex": true } ) ).await;
	assert_eq!( regex[ "regex" ], true );
	assert_eq!( regex[ "regex_ignored" ], false );
	assert_eq!( regex[ "count" ], 2 );
	for query in [ "[", "(?=中文)", "(rust)\\1" ] { assert!( call( &fixture.memory, session, "memory_aiws_search", json!( { "query": query, "regex": true } ) ).await.is_err() ); }
}

#[ tokio::test ]
async fn markdown_bounds_and_skips_are_reported_without_loading_oversize_or_binary_files() {
	let fixture = fixture();
	write( &fixture, "memories/a.md", "中文\n".repeat( 8 ) );
	write( &fixture, "memories/b.md", vec![ b'a'; MAX_FILE_BYTES + 1 ] );
	write( &fixture, "memories/c.md", [ 0xff, 0xfe, 0x80 ] );
	let output = run( &fixture.memory, SessionId::new(), "memory_aiws_search", json!( { "query": "中文", "limit": 100 } ) ).await;
	assert_eq!( output[ "hits" ].as_array().map( Vec::len ), Some( 5 ) );
	assert_eq!( output[ "files_scanned" ], 1 );
	assert_eq!( output[ "files_skipped" ], 2 );
	assert_eq!( output[ "truncated_files" ], 1 );
	assert_eq!( output[ "truncated" ], true );
	assert_eq!( output[ "incomplete" ], true );
	for args in [ json!( { "query": "" } ), json!( { "query": "中文", "limit": 0 } ), json!( { "query": "中文", "limit": 101 } ), json!( { "query": "中文", "scope": "unknown" } ), json!( { "query": "中文", "extra": 1 } ) ] {
		assert!( call( &fixture.memory, SessionId::new(), "memory_aiws_search", args ).await.is_err() );
	}
}

#[ tokio::test ]
async fn markdown_read_is_root_bound_and_returns_numbered_bounded_data() {
	let fixture = fixture();
	write( &fixture, "memories/经历.md", "\u{feff}第一行\n第二行\n第三行\n" );
	let output = run( &fixture.memory, SessionId::new(), "memory_aiws_read", json!( { "file": "memories/经历.md", "start_line": 2, "limit": 1 } ) ).await;
	assert_eq!( output[ "lines" ][ 0 ], json!( { "line": 2, "text": "第二行" } ) );
	assert_eq!( output[ "truncated" ], true );
	for path in [ "../outside.md", "memories/../outside.md", "memories/待形成/private.json", "memories/经历.md:secret", "C:/outside.md", "memories/unrelated/private.md" ] {
		assert!( call( &fixture.memory, SessionId::new(), "memory_aiws_read", json!( { "file": path } ) ).await.is_err(), "不应接受路径 {path}" );
	}
	write( &fixture, "memories/long.md", "长".repeat( 50000 ) );
	let output = run( &fixture.memory, SessionId::new(), "memory_aiws_read", json!( { "file": "memories/long.md" } ) ).await;
	let Some( text ) = output[ "lines" ][ 0 ][ "text" ].as_str() else { panic!( "缺少文本" ); };
	assert_eq!( text.chars().count(), 1000 );
	assert_eq!( output[ "truncated" ], true );
}

#[ tokio::test ]
async fn lifecycle_separates_organization_and_review_persists_and_never_inserts_facts() {
	let fixture = fixture();
	let session = SessionId::new();
	let initial = run( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "status" } ) ).await;
	assert_eq!( initial[ "last_result" ], "Fault" );
	let args = json!( { "action": "enqueue", "first_line": "用户明确提出需要审查的记忆。", "message_count": 4 } );
	let added = run( &fixture.memory, session, "memory_aiws_lifecycle", args.clone() ).await;
	let record_id = id( &added );
	let repeated = run( &fixture.memory, session, "memory_aiws_lifecycle", args ).await;
	assert_eq!( id( &repeated ), record_id );
	assert_eq!( repeated[ "counts" ][ "pending" ], 1 );
	assert!( call( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "review", "decisions": [ { "id": record_id, "verdict": "accept", "reason": "不能跳过整理" } ] } ) ).await.is_err() );
	let organized = run( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "organize", "ids": [ record_id ] } ) ).await;
	assert_eq!( organized[ "counts" ][ "pending" ], 0 );
	assert_eq!( organized[ "counts" ][ "formed" ], 1 );
	assert_eq!( organized[ "last_result" ], "Fault" );
	let uncertain = run( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "review", "decisions": [ { "id": record_id, "verdict": "uncertain", "reason": "缺少来源" } ] } ) ).await;
	assert_eq!( uncertain[ "counts" ][ "formed" ], 1 );
	assert_eq!( uncertain[ "last_result" ], "Warn" );
	let reopened = match AetherIsleMemory::new( fixture.root.clone() ) { Ok( memory ) => memory, Err( error ) => panic!( "{error}" ) };
	let accepted = run( &reopened, session, "memory_aiws_lifecycle", json!( { "action": "review", "decisions": [ { "id": record_id, "verdict": "accept", "reason": "已核对用户明确陈述" } ] } ) ).await;
	assert_eq!( accepted[ "counts" ][ "formed" ], 0 );
	assert_eq!( accepted[ "counts" ][ "committed" ], 1 );
	assert_eq!( accepted[ "last_result" ], "True" );
	assert_eq!( accepted[ "fact_insertion" ], false );
	assert!( !fixture.root.join( "memory_store.db" ).exists() );
	let snapshot = match reopened.snapshot().await { Ok( snapshot ) => snapshot, Err( error ) => panic!( "{error}" ) };
	assert_eq!( snapshot.counts.committed, 1 );
	assert_eq!( snapshot.last_result, "True" );
}

#[ tokio::test ]
async fn failed_batch_and_cancel_leave_ledger_unchanged_and_corruption_is_not_overwritten() {
	let fixture = fixture();
	let session = SessionId::new();
	let added = run( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "enqueue", "first_line": "待审信息", "message_count": 2 } ) ).await;
	let before = ledger_bytes( &fixture );
	let record_id = id( &added );
	assert!( call( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "organize", "ids": [ record_id, "missing" ] } ) ).await.is_err() );
	assert_eq!( ledger_bytes( &fixture ), before );
	let cancel = CancellationToken::new();
	cancel.cancel();
	let call = ToolCall { id: "cancel".into(), name: "memory_aiws_lifecycle".into(), arguments: json!( { "action": "organize", "ids": [ record_id ] } ) };
	assert!( matches!( fixture.memory.execute( session, &call, &cancel ).await, Err( AgentError::Cancelled ) ) );
	assert_eq!( ledger_bytes( &fixture ), before );
	write( &fixture, "rust-memory-lifecycle.json", "{broken" );
	assert!( run_corrupt( &fixture.memory, session ).await.is_err() );
	assert_eq!( ledger_bytes( &fixture ), b"{broken" );
}

async fn run_corrupt( memory: &AetherIsleMemory, session: SessionId ) -> Result< Value, AgentError > {
	call( memory, session, "memory_aiws_lifecycle", json!( { "action": "enqueue", "first_line": "不能覆盖损坏旧记录", "message_count": 1 } ) ).await
}

#[ tokio::test ]
async fn lifecycle_external_lock_blocks_mutation_and_reject_audit_is_durable() {
	let fixture = fixture();
	let session = SessionId::new();
	let lock = match OpenOptions::new().write( true ).create_new( true ).open( fixture.root.join( "rust-memory-lifecycle.json.lock" ) ) { Ok( lock ) => lock, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = FileExt::try_lock_exclusive( &lock ) { panic!( "{error}" ); }
	assert!( matches!( call( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "enqueue", "first_line": "待核实", "message_count": 1 } ) ).await, Err( AgentError::Busy( _ ) ) ) );
	assert!( !fixture.root.join( "rust-memory-lifecycle.json" ).exists() );
	drop( lock );
	let added = run( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "enqueue", "first_line": "待核实", "message_count": 1 } ) ).await;
	let record_id = id( &added );
	run( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "organize", "ids": [ record_id ] } ) ).await;
	let rejected = run( &fixture.memory, session, "memory_aiws_lifecycle", json!( { "action": "review", "decisions": [ { "id": record_id, "verdict": "reject", "reason": "这是推测，无法核实" } ] } ) ).await;
	assert_eq!( rejected[ "counts" ][ "rejected" ], 1 );
	assert_eq!( rejected[ "records" ][ 0 ][ "review_reason" ], "这是推测，无法核实" );
	assert_eq!( rejected[ "last_result" ], "True" );
}

#[ tokio::test ]
async fn keyword_snapshot_preserves_source_dates_and_is_refreshed() {
	let fixture = fixture();
	write( &fixture, "memories/关键词表.md", "### 10-22 第一项\n关键词：`Rust` `显存`\n### 10-25 第二项\n**关键词**：`中文` `审核`\n" );
	let snapshot = match fixture.memory.snapshot().await { Ok( snapshot ) => snapshot, Err( error ) => panic!( "{error}" ) };
	assert_eq!( snapshot.keywords.len(), 2 );
	assert_eq!( snapshot.keywords[ 0 ].date, "10-25" );
	assert_eq!( snapshot.keywords[ 0 ].title, "第二项" );
	assert_eq!( snapshot.keywords[ 0 ].words, [ "中文", "审核" ] );
	assert_eq!( snapshot.keywords[ 1 ].date, "10-22" );
	write( &fixture, "memories/关键词表.md", "### 新标题\n关键词：`updated`\n" );
	let refreshed = match fixture.memory.snapshot().await { Ok( snapshot ) => snapshot, Err( error ) => panic!( "{error}" ) };
	assert_eq!( refreshed.keywords[ 0 ].date, "" );
	assert_eq!( refreshed.keywords[ 0 ].title, "新标题" );
	assert_eq!( refreshed.keywords[ 0 ].words, [ "updated" ] );
}

#[ cfg( windows ) ]
#[ tokio::test ]
async fn junction_memory_directory_cannot_escape_home() {
	use std::process::Command;
	let fixture = fixture();
	let outside = fixture.root.join( "outside" );
	if let Err( error ) = std::fs::create_dir( &outside ) { panic!( "{error}" ); }
	write( &fixture, "outside/leak.md", "private sentinel" );
	let junction = fixture.root.join( "memories" );
	let status = match Command::new( "cmd.exe" ).args( [ "/c", "mklink", "/J" ] ).arg( &junction ).arg( &outside ).output() { Ok( result ) => result.status, Err( error ) => panic!( "{error}" ) };
	assert!( status.success() );
	let search = run( &fixture.memory, SessionId::new(), "memory_aiws_search", json!( { "query": "private" } ) ).await;
	assert_eq!( search[ "hits" ], json!( [] ) );
	assert_eq!( search[ "incomplete" ], true );
	assert!( search[ "directories_skipped" ].as_u64().is_some_and( |count| count > 0 ) );
	assert!( call( &fixture.memory, SessionId::new(), "memory_aiws_read", json!( { "file": "memories/leak.md" } ) ).await.is_err() );
	if let Err( error ) = std::fs::remove_dir( &junction ) { panic!( "删除测试 junction：{error}" ); }
}
