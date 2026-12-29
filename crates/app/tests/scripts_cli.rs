//! ::  Project Path  ->  AetherIsle :: crates/app/tests/scripts_cli.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15

use std::{ fs, path::PathBuf, process::{ Command, Output } };

struct Home( PathBuf );

impl Home {
	fn new() -> Self {
		let path = std::env::temp_dir().join( format!( "aetherisle-script-test-{}", uuid::Uuid::new_v4() ) );
		if let Err( error ) = fs::create_dir( &path ) { panic!( "{error}" ); }
		Self( path )
	}

	fn add( &self, name: &str, enabled: bool ) {
		let dir = self.0.join( "scripts" ).join( name );
		if let Err( error ) = fs::create_dir_all( &dir ) { panic!( "{error}" ); }
		// 测试只使用临时生成的 Python 文件，不依赖 Windows PowerShell 的本地脚本策略。
		let Some( path ) = std::env::var_os( "PATH" ) else { panic!( "PATH" ); };
		let binary = if cfg!( windows ) { "python.exe" } else { "python3" };
		let Some( interpreter ) = std::env::split_paths( &path ).map( |dir| dir.join( binary ) ).find( |file| file.is_absolute() && file.is_file() ) else { panic!( "脚本集成测试需要 Python 3" ); };
		let args = "['-I','-B']";
		let entry = "main.py";
		let body = "import os, time\nassert 'AETHERISLE_TEST_SECRET' not in os.environ\nassert os.environ['AETHERISLE_EVENT'] == os.environ['AIWS_EVENT']\nassert os.environ['AETHERISLE_DATA'] == os.environ['AIWS_DATA']\nif os.environ['AETHERISLE_EVENT'] == 'slow': time.sleep(10)\nprint(os.environ['AETHERISLE_EVENT'])\nprint(os.environ['AETHERISLE_DATA'])\n";
		let manifest = format!( "enabled={enabled}\ninterpreter='{}'\ninterpreter_args={args}\nentry='{entry}'\nevents=['demo','slow']\ntimeout_seconds=3\n", interpreter.display() );
		if let Err( error ) = fs::write( dir.join( entry ), body ) { panic!( "{error}" ); }
		if let Err( error ) = fs::write( dir.join( "script.toml" ), manifest ) { panic!( "{error}" ); }
	}

	fn call( &self, args: &[ &str ] ) -> Output {
		match Command::new( env!( "CARGO_BIN_EXE_app" ) ).arg( "--home" ).arg( &self.0 ).arg( "scripts" )
			.args( args ).env( "AETHERISLE_TEST_SECRET", "not-for-scripts" ).env_remove( "HERMES_PROFILE" ).output() {
			Ok( output ) => output, Err( error ) => panic!( "{error}" ),
		}
	}
}

impl Drop for Home {
	fn drop( &mut self ) {
		if self.0.parent() == Some( std::env::temp_dir().as_path() ) && self.0.file_name().is_some_and( |name| name.to_string_lossy().starts_with( "aetherisle-script-test-" ) ) {
			if let Err( error ) = fs::remove_dir_all( &self.0 ) { eprintln!( "{error}" ); }
		}
	}
}

#[ test ]
fn advanced_gate_and_input_validation() {
	let home = Home::new();
	home.add( "enabled", true );
	home.add( "disabled", false );
	for args in [ &[ "run", "enabled" ][ .. ], &[ "--advanced", "run", "disabled" ], &[ "--advanced", "run", "../enabled" ],
		&[ "--advanced", "trigger", "unknown" ], &[ "--advanced", "run", "enabled", "--data", "[]" ] ] {
		assert!( !home.call( args ).status.success(), "{args:?}" );
	}
	assert!( home.call( &[ "--advanced", "list" ] ).status.success() );
	assert!( !home.0.join( "scripts/enabled/.run.lock" ).exists() );
}

#[ test ]
fn event_order_and_literal_data() {
	let home = Home::new();
	for name in [ "z", "a", "disabled" ] { home.add( name, name != "disabled" ); }
	let data = r#"{"text":"$(exit 7)"}"#;
	let output = home.call( &[ "--advanced", "trigger", "demo", "--data", data ] );
	assert!( output.status.success(), "{output:?}" );
	let report: serde_json::Value = match serde_json::from_slice( &output.stdout ) { Ok( value ) => value, Err( error ) => panic!( "{error}: {output:?}" ) };
	let Some( results ) = report[ "results" ].as_array() else { panic!( "{report}" ); };
	assert_eq!( results.len(), 2 );
	assert_eq!( results[ 0 ][ "script" ], "a" );
	assert_eq!( results[ 1 ][ "script" ], "z" );
	assert!( results[ 0 ][ "stdout" ].as_str().is_some_and( |text| text.contains( data ) && text.contains( "demo" ) ) );
}

#[ test ]
fn overlapping_run_fails_then_timeout_releases_lock() {
	let home = Home::new();
	home.add( "worker", true );
	std::thread::scope( |scope| {
		let task = scope.spawn( || home.call( &[ "--advanced", "trigger", "slow" ] ) );
		for _ in 0..100 {
			if home.0.join( "scripts/worker/.run.lock" ).exists() { break; }
			std::thread::sleep( std::time::Duration::from_millis( 20 ) );
		}
		let overlap = home.call( &[ "--advanced", "run", "worker" ] );
		assert!( !overlap.status.success() && String::from_utf8_lossy( &overlap.stderr ).contains( "正在执行" ), "{overlap:?}" );
		let Ok( timeout ) = task.join() else { panic!( "脚本测试线程异常" ); };
		assert!( !timeout.status.success() && String::from_utf8_lossy( &timeout.stderr ).contains( "超过" ), "{timeout:?}" );
	} );
	assert!( home.call( &[ "--advanced", "run", "worker" ] ).status.success() );
}
