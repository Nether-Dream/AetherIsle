//! ::  Project Path  ->  HermesAgent :: crates/app/tests/native_speech_worker.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:57:00 Mon

use std::{ io::Write, process::{ Command, Stdio } };

fn worker( bytes: &[ u8 ] ) -> std::process::Output {
	let mut child = match Command::new( env!( "CARGO_BIN_EXE_app" ) ).arg( "--internal-native-tts" ).stdin( Stdio::piped() ).stdout( Stdio::piped() ).stderr( Stdio::piped() ).spawn() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	let mut input = match child.stdin.take() { Some( value ) => value, None => panic!( "worker input" ) };
	let write = input.write_all( bytes ); drop( input );
	let output = match child.wait_with_output() { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
	if let Err( error ) = write && output.status.success() { panic!( "worker stopped early: {error}" ); }
	output
}

#[ test ]
fn native_worker_keeps_protocol_after_invalid_requests_without_opening_user_home() {
	let output = worker( b"{bad json}\n{}\n" ); assert!( output.status.success(), "{}", String::from_utf8_lossy( &output.stderr ) );
	let stdout = String::from_utf8_lossy( &output.stdout ); let lines = stdout.lines().collect::< Vec< _ > >(); assert_eq!( lines.len(), 2 );
	for line in lines { let json = match line.strip_prefix( "HERMES_NATIVE_TTS_V1 " ) { Some( value ) => value, None => panic!( "unexpected worker output" ) }; let value: serde_json::Value = match serde_json::from_str( json ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( value[ "audio" ].is_null() ); assert!( value[ "error" ].as_str().is_some_and( |error| !error.is_empty() ) ); }
}

#[ test ]
fn native_worker_rejects_oversized_and_incomplete_frames() { let oversized = vec![ b'x'; 256 * 1024 + 1 ]; for bytes in [ oversized.as_slice(), b"{}".as_slice() ] { let output = worker( bytes ); assert!( !output.status.success() ); assert!( output.stdout.is_empty() ); } }
