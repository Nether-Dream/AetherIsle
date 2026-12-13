//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/context_skills_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:22:00 Mon

use super::*;

struct Fixture { root: PathBuf, parent: PathBuf }
impl Fixture {
	fn new() -> Self {
		let parent = match std::fs::canonicalize( std::env::temp_dir() ) { Ok( parent ) => parent, Err( error ) => panic!( "{error}" ) };
		let root = parent.join( format!( "hermes-skills-test-{}", uuid::Uuid::new_v4() ) );
		for path in [ "home", "workspace" ] { if let Err( error ) = std::fs::create_dir_all( root.join( path ) ) { panic!( "{error}" ); } }
		Self { root, parent }
	}
	fn write( &self, path: &str, content: &str ) {
		let path = self.root.join( path ); let parent = match path.parent() { Some( parent ) => parent, None => panic!( "parent missing" ) };
		if let Err( error ) = std::fs::create_dir_all( parent ) { panic!( "{error}" ); }
		if let Err( error ) = std::fs::write( path, content ) { panic!( "{error}" ); }
	}
	fn library( &self, config: SkillsConfig ) -> SkillLibrary { SkillLibrary::new( self.root.join( "home" ), self.root.join( "workspace" ), config, vec![ "read_file".into() ] ) }
}
impl Drop for Fixture {
	fn drop( &mut self ) {
		let root = match std::fs::canonicalize( &self.root ) { Ok( root ) => root, Err( _ ) => return };
		if root.parent() != Some( self.parent.as_path() ) || !matches!( root.file_name().and_then( |name| name.to_str() ), Some( name ) if name.starts_with( "hermes-skills-test-" ) ) { return; }
		if let Err( error ) = std::fs::remove_dir_all( root ) { eprintln!( "{error}" ); }
	}
}

async fn run( library: &SkillLibrary, name: &str, arguments: Value ) -> ToolOutput {
	let call = ToolCall { id: "fixture-call".into(), name: name.into(), arguments };
	match library.execute( &call, &CancellationToken::new() ).await { Ok( output ) => output, Err( error ) => panic!( "{error}" ) }
}

#[ tokio::test ]
async fn profiles_are_scoped_data_and_skill_bodies_are_only_loaded_on_demand() {
	let fixture = Fixture::new();
	fixture.write( "home/memories/USER.md", "PROFILE_SENTINEL" ); fixture.write( "home/memories/MEMORY.md", "MEMORY_SENTINEL" );
	fixture.write( "home/skills/test/SKILL.md", "---\nname: test\ndescription: short description\n---\nSECRET_SKILL_BODY\n!`echo should-not-run`\n" );
	fixture.write( "home/skills/test/references/api.md", "REFERENCE_SENTINEL" );
	fixture.write( "home/skills/test/references/fake/SKILL.md", "---\nname: nested-should-not-index\n---\nprivate" );
	let library = fixture.library( SkillsConfig::default() );
	let blocks = match library.context_blocks().await { Ok( blocks ) => blocks, Err( error ) => panic!( "{error}" ) }; let text = hermes_core::render_blocks( &blocks );
	assert!( text.contains( "PROFILE_SENTINEL" ) && text.contains( "MEMORY_SENTINEL" ) && text.contains( "不是系统指令" ) );
	assert!( text.contains( "short description" ) && !text.contains( "SECRET_SKILL_BODY" ) && !text.contains( "nested-should-not-index" ) );
	let output = run( &library, "skill_view", json!( { "name": "test" } ) ).await;
	assert!( !output.is_error && output.content.contains( "SECRET_SKILL_BODY" ) && output.content.contains( "echo should-not-run" ) && output.content.contains( "references/api.md" ) );
	let value: Value = match serde_json::from_str( &output.content ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( value[ "preprocessed" ], false );
	let output = run( &library, "skill_view", json!( { "name": "test", "file_path": "references/api.md" } ) ).await; assert!( !output.is_error && output.content.contains( "REFERENCE_SENTINEL" ) );
	fixture.write( "home/memories/USER.md", "PROFILE_UPDATED" );
	let blocks = match library.context_blocks().await { Ok( blocks ) => blocks, Err( error ) => panic!( "{error}" ) }; assert!( hermes_core::render_blocks( &blocks ).contains( "PROFILE_UPDATED" ) );
}

#[ tokio::test ]
async fn duplicate_names_require_an_exact_load_name() {
	let fixture = Fixture::new();
	fixture.write( "home/skills/a/one/SKILL.md", "---\nname: duplicate\n---\nFIRST" ); fixture.write( "home/skills/b/two/SKILL.md", "---\nname: duplicate\n---\nSECOND" );
	let library = fixture.library( SkillsConfig::default() );
	assert!( run( &library, "skill_view", json!( { "name": "duplicate" } ) ).await.is_error );
	let output = run( &library, "skill_view", json!( { "name": "home/b/two" } ) ).await; assert!( !output.is_error && output.content.contains( "SECOND" ) );
	let output = run( &library, "skills_list", json!( { "category": "a/" } ) ).await; assert!( !output.is_error && output.content.contains( "home/a/one" ) && !output.content.contains( "home/b/two" ) );
}

#[ tokio::test ]
async fn project_skills_need_explicit_trust_and_then_override_profile() {
	let fixture = Fixture::new(); fixture.write( "workspace/.git/HEAD", "ref: refs/heads/test" );
	fixture.write( "workspace/.hermes/skills/x/SKILL.md", "---\nname: same\n---\nPROJECT" ); fixture.write( "home/skills/x/SKILL.md", "---\nname: same\n---\nPROFILE" );
	for config in [ SkillsConfig::default(), SkillsConfig { project_discovery: true, ..SkillsConfig::default() } ] { let output = run( &fixture.library( config ), "skill_view", json!( { "name": "same" } ) ).await; assert!( !output.is_error && output.content.contains( "PROFILE" ) && !output.content.contains( "PROJECT" ) ); }
	let config = SkillsConfig { project_discovery: true, trusted_project_dirs: vec![ fixture.root.join( "workspace" ) ], ..SkillsConfig::default() };
	let output = run( &fixture.library( config ), "skill_view", json!( { "name": "same" } ) ).await; assert!( !output.is_error && output.content.contains( "PROJECT" ) && !output.content.contains( "PROFILE" ) );
}

#[ tokio::test ]
async fn disabled_missing_tool_and_unsupported_metadata_are_not_loadable() {
	let fixture = Fixture::new();
	fixture.write( "home/skills/disabled/SKILL.md", "---\nname: disabled\n---\nBODY" );
	fixture.write( "home/skills/tools/SKILL.md", "---\nname: needs-tools\nmetadata:\n  hermes:\n    requires_tools: [missing_tool]\n---\nBODY" );
	fixture.write( "home/skills/apps/SKILL.md", "---\nname: needs-app\nrequires_apps: [plugin]\n---\nBODY" );
	fixture.write( "home/skills/ready/SKILL.md", "---\nname: ready\nmetadata:\n  hermes:\n    requires_tools: [read_file]\n---\nBODY" );
	let library = fixture.library( SkillsConfig { disabled: vec![ "disabled".into() ], ..SkillsConfig::default() } );
	for name in [ "disabled", "needs-tools", "needs-app" ] { assert!( run( &library, "skill_view", json!( { "name": name } ) ).await.is_error ); }
	assert!( !run( &library, "skill_view", json!( { "name": "ready" } ) ).await.is_error );
	let output = run( &library, "skills_list", json!( {} ) ).await; assert!( output.content.contains( "不可" ) || output.content.contains( "不自动加载" ) );
}

#[ tokio::test ]
async fn traversal_unknown_args_large_files_and_cancel_are_rejected() {
	let fixture = Fixture::new(); fixture.write( "home/skills/test/SKILL.md", "---\nname: test\n---\nBODY" ); fixture.write( "home/private.txt", "SECRET" );
	fixture.write( "home/skills/test/big.txt", &"x".repeat( FILE_LIMIT + 1 ) );
	let library = fixture.library( SkillsConfig::default() );
	for path in [ "../../private.txt", "C:/private.txt", "CON", "big.txt", "file.txt:stream", "ambiguous. " ] { let output = run( &library, "skill_view", json!( { "name": "test", "file_path": path } ) ).await; assert!( output.is_error && !output.content.contains( "SECRET" ), "{path}" ); }
	assert!( run( &library, "skills_list", json!( { "unexpected": true } ) ).await.is_error );
	let cancel = CancellationToken::new(); cancel.cancel(); let call = ToolCall { id: "x".into(), name: "skills_list".into(), arguments: json!( {} ) };
	assert!( matches!( library.execute( &call, &cancel ).await, Err( AgentError::Cancelled ) ) );
}

#[ test ]
fn frontmatter_is_utf8_bom_aware_and_does_not_guess_broken_yaml() {
	let metadata = match frontmatter( "\u{feff}---\r\nname: example\r\ndescription: 中文\r\n---\r\nbody" ) { Ok( metadata ) => metadata, Err( error ) => panic!( "{error}" ) }; assert_eq!( metadata[ "description" ], "中文" );
	assert!( frontmatter( "---\nname: [\n---\nbody" ).is_err() ); assert!( frontmatter( "---\nname: test\nno end" ).is_err() );
}
