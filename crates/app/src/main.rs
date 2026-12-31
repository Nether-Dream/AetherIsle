//! ::  Project Path  ->  AetherIsle :: crates/app/src/main.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:50:00 Sun

#![ forbid( unsafe_code ) ]

mod cli;
mod personal;
mod web;
mod attachments;
mod administration;
mod tui;
mod interaction;
mod configuration;
mod commands;
mod profiles;
mod plugins;
mod snapshots;
mod backups;
mod transcript;
mod composer;
mod git_workspace;

fn main() -> std::process::ExitCode {
	#[ cfg( feature = "native-speech" ) ]
	if matches!( std::env::args().nth( 1 ).as_deref(), Some( "--internal-native-tts" ) ) { return match aetherisle_runtime::run_native_speech_worker() { Ok( () ) => std::process::ExitCode::SUCCESS, Err( error ) => { eprintln!( "{error}" ); std::process::ExitCode::FAILURE } }; }
	let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
		Ok( runtime ) => runtime,
		Err( error ) => { eprintln!( "启动运行时失败：{error}" ); return std::process::ExitCode::FAILURE; },
	};
	let result = runtime.block_on( cli::run() );
	runtime.shutdown_timeout( std::time::Duration::from_secs( 1 ) );
	match result {
		Ok( code ) => std::process::ExitCode::from( code ),
		Err( error ) => { eprintln!( "{error}" ); std::process::ExitCode::FAILURE },
	}
}
