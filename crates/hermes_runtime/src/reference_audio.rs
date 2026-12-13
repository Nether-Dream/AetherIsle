//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/reference_audio.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 14:34:55 Mon

use std::path::Path;
use hermes_core::AgentError;
use ort::{ session::Session, value::Tensor };

fn invalid( text: &str ) -> AgentError { AgentError::InvalidInput( text.into() ) }
fn failure( error: impl std::fmt::Display ) -> AgentError { AgentError::Tool( format!( "参考语音编码：{error}" ) ) }

fn audio( path: &Path ) -> Result< Vec< f32 >, AgentError > {
	if let Err( error ) = crate::tools::files::check_plain_components( path ) { return Err( error ); } match std::fs::metadata( path ) { Ok( value ) if value.is_file() && value.len() <= 32 * 1024 * 1024 => {}, _ => return Err( invalid( "参考WAV须为最多32MiB的普通文件" ) ) }
	let mut reader = match hound::WavReader::open( path ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; let spec = reader.spec();
	if !( 8000..=192000 ).contains( &spec.sample_rate ) || !( 1..=8 ).contains( &spec.channels ) || reader.duration() < spec.sample_rate || reader.duration() >= 30 * spec.sample_rate || reader.len() % u32::from( spec.channels ) != 0 { return Err( invalid( "参考WAV须为1到不足30秒、8..192kHz、1..8声道" ) ); }
	let count = reader.len() as usize; let mut raw = Vec::with_capacity( count );
	match spec.sample_format {
		hound::SampleFormat::Float if spec.bits_per_sample == 32 => for sample in reader.samples::< f32 >() { match sample { Ok( value ) if value.is_finite() && value.abs() <= 8.0 => raw.push( value ), Ok( _ ) => return Err( invalid( "参考WAV含非有限或异常幅度样本" ) ), Err( error ) => return Err( failure( error ) ) } },
		hound::SampleFormat::Int if matches!( spec.bits_per_sample, 8 | 16 | 24 | 32 ) => { let scale = 2f32.powi( i32::from( spec.bits_per_sample ) - 1 ); for sample in reader.samples::< i32 >() { match sample { Ok( value ) => raw.push( value as f32 / scale ), Err( error ) => return Err( failure( error ) ) } } },
		_ => return Err( invalid( "参考WAV仅支持PCM 8/16/24/32位或float32" ) ),
	}
	if raw.len() != count { return Err( invalid( "参考WAV样本长度与头部不一致" ) ); } let mono: Vec< f32 > = raw.chunks_exact( usize::from( spec.channels ) ).map( |frame| frame.iter().sum::< f32 >() / f32::from( spec.channels ) ).collect(); drop( raw );
	let mut samples = resample( &mono, spec.sample_rate ); if samples.iter().all( |value| value.abs() < 0.000001 ) { return Err( invalid( "参考WAV为静音，无法提供音色参考" ) ); }
	// NeuCodec的输入合同要求即使整除320也追加一个零帧。
	let padding = 320 - samples.len() % 320; samples.resize( samples.len() + padding, 0.0 ); Ok( samples )
}
fn resample( samples: &[ f32 ], rate: u32 ) -> Vec< f32 > {
	if rate == 16000 { return samples.to_vec(); }
	let length = ( samples.len() as u64 * 16000 / u64::from( rate ) ) as usize; let ratio = f64::from( rate ) / 16000.0; let cutoff = ( 1.0 / ratio ).min( 1.0 ) * 0.94; let radius = ( 32.0 / cutoff ).ceil() as i64; let mut output = Vec::with_capacity( length );
	fn sinc( value: f64 ) -> f64 { if value.abs() < 1e-9 { 1.0 } else { let angle = std::f64::consts::PI * value; angle.sin() / angle } }
	for index in 0..length { let position = index as f64 * ratio; let centre = position.floor() as i64; let mut sum = 0.0; let mut weight_sum = 0.0;
		for sample in ( centre - radius )..=( centre + radius ) { if sample < 0 || sample >= samples.len() as i64 { continue; } let distance = position - sample as f64; let weight = cutoff * sinc( distance * cutoff ) * sinc( distance / radius as f64 ); sum += f64::from( samples[ sample as usize ] ) * weight; weight_sum += weight; }
		output.push( if weight_sum.abs() > 1e-9 { ( sum / weight_sum ) as f32 } else { 0.0 } );
	} output
}

pub(crate) fn encode( model: &Path, reference: &Path ) -> Result< Vec< i32 >, AgentError > {
	if let Err( error ) = crate::tools::files::check_plain_components( model ) { return Err( error ); } let samples = match audio( reference ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let length = samples.len();
	let builder = match Session::builder() { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; let builder = match builder.with_intra_threads( 4 ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; let mut session = match builder.commit_from_file( model ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) };
	if session.inputs().len() != 1 || session.inputs()[ 0 ].name() != "audio" || session.outputs().len() != 1 || session.outputs()[ 0 ].name() != "codes" { return Err( invalid( "编码器须遵循DistillNeuCodec ONNX合同：audio float32[1,1,T] → codes int32/int64[1,1,F]，不自动猜测预处理" ) ); }
	let input = match Tensor::< f32 >::from_array( ( [ 1usize, 1, length ], samples ) ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; let outputs = match session.run( vec![ ( "audio", input.into_dyn() ) ] ) { Ok( value ) => value, Err( error ) => return Err( failure( error ) ) }; let output = match outputs.values().next() { Some( value ) => value, None => return Err( invalid( "参考编码器未返回结果" ) ) };
	let ( shape, codes ): ( Vec< i64 >, Vec< i32 > ) = match output.try_extract_tensor::< i32 >() { Ok( ( shape, values ) ) if shape.len() == 3 && values.len() <= 1500 => ( shape.to_vec(), values.to_vec() ), _ => match output.try_extract_tensor::< i64 >() { Ok( ( shape, values ) ) if shape.len() == 3 && values.len() <= 1500 && values.iter().all( |value| ( 0..65536 ).contains( value ) ) => ( shape.to_vec(), values.iter().map( |value| *value as i32 ).collect() ), _ => return Err( invalid( "参考编码器输出类型、长度或范围无效" ) ) } };
	if shape.len() != 3 || shape[ 0 ] != 1 || shape[ 1 ] != 1 || codes.is_empty() || codes.len() > 1500 || codes.iter().any( |value| !( 0..65536 ).contains( value ) ) { return Err( invalid( "参考编码器输出须为1..1500个16位FSQ token，形状[1,1,F]" ) ); } Ok( codes )
}

#[ cfg( test ) ]
#[ path = "reference_audio_tests.rs" ]
mod tests;
