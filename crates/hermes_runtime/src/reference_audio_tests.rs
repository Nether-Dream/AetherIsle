//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/reference_audio_tests.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 14:35:52 Mon

use super::*;

#[ track_caller ]
fn take< T, E: std::fmt::Display >( result: Result< T, E > ) -> T { match result { Ok( value ) => value, Err( error ) => panic!( "{error}" ) } }
fn varint( mut value: u64 ) -> Vec< u8 > { let mut bytes = Vec::new(); while value >= 128 { bytes.push( value as u8 | 128 ); value >>= 7; } bytes.push( value as u8 ); bytes }
fn number( field: u64, value: u64 ) -> Vec< u8 > { let mut bytes = varint( field << 3 ); bytes.extend( varint( value ) ); bytes }
fn data( field: u64, value: &[ u8 ] ) -> Vec< u8 > { let mut bytes = varint( field << 3 | 2 ); bytes.extend( varint( value.len() as u64 ) ); bytes.extend_from_slice( value ); bytes }
fn tensor_info( name: &str, kind: u64, shape: &[ u64 ] ) -> Vec< u8 > {
	let mut dimensions = Vec::new(); for dimension in shape { dimensions.extend( data( 1, &number( 1, *dimension ) ) ); } let tensor_type = [ number( 1, kind ), data( 2, &dimensions ) ].concat(); [ data( 1, name.as_bytes() ), data( 2, &data( 1, &tensor_type ) ) ].concat()
}
fn fixture( first: u64 ) -> Vec< u8 > {
	// 小型ONNX Constant图只验证原生运行时和张量合同，不代表真实语音模型。
	let tensor = [ number( 1, 1 ), number( 1, 1 ), number( 1, 2 ), number( 2, 6 ), number( 5, first ), number( 5, 11 ) ].concat(); let attribute = [ data( 1, b"value" ), data( 5, &tensor ), number( 20, 4 ) ].concat(); let node = [ data( 2, b"codes" ), data( 4, b"Constant" ), data( 5, &attribute ) ].concat();
	let graph = [ data( 1, &node ), data( 2, b"fixture" ), data( 11, &tensor_info( "audio", 1, &[ 1, 1, 16320 ] ) ), data( 12, &tensor_info( "codes", 6, &[ 1, 1, 2 ] ) ) ].concat(); [ number( 1, 8 ), data( 7, &graph ), data( 8, &number( 2, 13 ) ) ].concat()
}

#[ test ]
fn resampling_retains_speech_band_and_rejects_out_of_band_aliases() {
	let signal = |hz: f64| ( 0..4800 ).map( |n| ( 2.0 * std::f64::consts::PI * hz * n as f64 / 48000.0 ).sin() as f32 ).collect::< Vec< _ > >(); let low = resample( &signal( 1000.0 ), 48000 ); let high = resample( &signal( 12000.0 ), 48000 ); assert_eq!( low.len(), 1600 ); let energy = |data: &[ f32 ]| data[ 100..1500 ].iter().map( |sample| sample * sample ).sum::< f32 >() / 1400.0; assert!( energy( &low ) > 0.45 && energy( &high ) < 0.001 ); assert!( low.iter().all( |sample| sample.is_finite() ) );
}

#[ test ]
fn wav_downmix_padding_and_native_onnx_encoder_return_validated_codes() {
	let root = std::env::temp_dir().join( format!( "hermes-reference-{}", uuid::Uuid::new_v4() ) ); take( std::fs::create_dir( &root ) ); let root = take( std::fs::canonicalize( root ) ); let wav = root.join( "reference.wav" ); let model = root.join( "encoder.onnx" ); let spec = hound::WavSpec { channels: 2, sample_rate: 48000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }; let mut writer = take( hound::WavWriter::create( &wav, spec ) );
	for index in 0..48000 { let sample = ( ( 2.0 * std::f64::consts::PI * 440.0 * index as f64 / 48000.0 ).sin() * 16000.0 ) as i16; take( writer.write_sample( sample ) ); take( writer.write_sample( sample ) ); } take( writer.finalize() ); let samples = take( audio( &wav ) ); assert_eq!( samples.len(), 16320 ); assert!( samples[ 16000.. ].iter().all( |sample| *sample == 0.0 ) );
	take( std::fs::write( &model, fixture( 7 ) ) ); assert_eq!( take( encode( &model, &wav ) ), vec![ 7, 11 ] ); take( std::fs::write( &model, fixture( 70000 ) ) ); assert!( encode( &model, &wav ).is_err() );
	let mut writer = take( hound::WavWriter::create( &wav, hound::WavSpec { channels: 1, sample_rate: 16000, bits_per_sample: 32, sample_format: hound::SampleFormat::Float } ) ); for _ in 0..16000 { take( writer.write_sample( f32::NAN ) ); } take( writer.finalize() ); assert!( audio( &wav ).is_err() );
	let parent = take( std::fs::canonicalize( std::env::temp_dir() ) ); assert!( root.starts_with( &parent ) && root != parent ); take( std::fs::remove_dir_all( root ) );
}
