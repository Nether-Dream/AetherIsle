//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/build.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 23:00:00 Sun

#![ forbid( unsafe_code ) ]

use std::{ env, fs, path::PathBuf, process::ExitCode };

fn main() -> ExitCode {
	let manifest = match env::var_os( "CARGO_MANIFEST_DIR" ) {
		Some( value ) => PathBuf::from( value ),
		None => { eprintln!( "缺少 CARGO_MANIFEST_DIR" ); return ExitCode::FAILURE; },
	};
	let output = match env::var_os( "OUT_DIR" ) {
		Some( value ) => PathBuf::from( value ),
		None => { eprintln!( "缺少 OUT_DIR" ); return ExitCode::FAILURE; },
	};
	for name in [ "default-system.txt", "context-summary.txt" ] {
		let source = manifest.join( "../../assets/prompts" ).join( name );
		println!( "cargo:rerun-if-changed={}", source.display() );
		if let Err( error ) = fs::copy( &source, output.join( name ) ) {
			eprintln!( "嵌入提示 {} 失败：{error}", source.display() );
			return ExitCode::FAILURE;
		}
	}
	ExitCode::SUCCESS
}
