//! ::  Project Path  ->  AetherIsle :: crates/app/build.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:50:00 Sun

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
	let assets = manifest.join( "../../assets/web" );
	for name in [ "index.html", "app.css", "icons.css", "app.js", "sidebar.css", "sidebar.js", "task-panels.css", "task-panels.js", "workspaces.js", "composer-actions.js", "attachments.js", "drafts.js", "personal-ui.js", "profile-import.js", "general.js", "profile-prompts.js", "settings.css", "management.js", "model-picker.js", "workbench.js", "workbench.css", "markdown.js", "markdown-it.js", "markdown-it.LICENSE", "export-template.html" ] {
		let source = assets.join( name );
		println!( "cargo:rerun-if-changed={}", source.display() );
		if let Err( error ) = fs::copy( &source, output.join( name ) ) {
			eprintln!( "嵌入 Web 资源 {} 失败：{error}", source.display() );
			return ExitCode::FAILURE;
		}
	}
	ExitCode::SUCCESS
}
