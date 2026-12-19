//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/native_speech_worker.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:54:00 Mon

use std::{ collections::HashMap, io::{ BufRead, Read, Write }, path::Path };
use base64::Engine;
use hermes_core::AgentError;
use ort::{ session::Session, value::Tensor };
use serde::Deserialize;
use crate::LocalSpeechModel;
use super::native_speech::{ PhoneticSegment, SpeechRequest, SpeechResponse, MAX_REQUEST, MAX_WAV };

pub(crate) const RESPONSE_PREFIX: &[ u8 ] = b"HERMES_NATIVE_TTS_V1 ";

pub fn run_native_speech_worker() -> Result< (), AgentError > {
	let mut input = std::io::BufReader::new( std::io::stdin().lock() ); let mut output = std::io::stdout().lock(); let mut cached: Option< ( LocalSpeechModel, SpeechModel ) > = None;
	loop {
		let mut bytes = Vec::new(); let mut limited = ( &mut input ).take( ( MAX_REQUEST + 1 ) as u64 );
		if let Err( error ) = limited.read_until( b'\n', &mut bytes ) { return Err( AgentError::Io( error.to_string() ) ); }
		if bytes.is_empty() { return Ok( () ); }
		if bytes.len() > MAX_REQUEST || bytes.last() != Some( &b'\n' ) { return Err( AgentError::LimitExceeded( "本地语音工作请求超过256KiB或帧不完整".into() ) ); }
		let result = match serde_json::from_slice::< SpeechRequest >( &bytes ) {
			Ok( request ) => synthesize( request, &mut cached ),
			Err( _ ) => Err( AgentError::InvalidInput( "本地语音工作请求不是有效JSON".into() ) ),
		};
		let response = match result { Ok( audio ) => SpeechResponse { audio: Some( base64::engine::general_purpose::STANDARD.encode( audio ) ), error: None }, Err( error ) => SpeechResponse { audio: None, error: Some( error.to_string().chars().take( 2048 ).collect() ) } };
		let bytes = match serde_json::to_vec( &response ) { Ok( bytes ) => bytes, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		if let Err( error ) = output.write_all( RESPONSE_PREFIX ).and_then( |()| output.write_all( &bytes ) ).and_then( |()| output.write_all( b"\n" ) ).and_then( |()| output.flush() ) { return Err( AgentError::Io( error.to_string() ) ); }
	}
}

fn synthesize( request: SpeechRequest, cached: &mut Option< ( LocalSpeechModel, SpeechModel ) > ) -> Result< Vec< u8 >, AgentError > {
	if request.segments.is_empty() || request.segments.len() > 64 || request.segments.iter().any( |part| part.ipa.trim().is_empty() || part.ipa.len() > 16 * 1024 || part.text_length > 400 ) || !request.speed.is_finite() || !( 0.25..=4.0 ).contains( &request.speed ) { return Err( AgentError::InvalidInput( "本地语音分段或速度越界".into() ) ); }
	if let Err( error ) = request.model.validate() { return Err( error ); }
	if !cached.as_ref().is_some_and( |( config, _ )| config == &request.model ) {
		*cached = None;
		let model = match SpeechModel::load( &request.model ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		*cached = Some( ( request.model.clone(), model ) );
	}
	let model = match cached.as_mut() { Some( ( _, model ) ) => model, None => return Err( AgentError::Tool( "本地语音模型未加载".into() ) ) };
	let mut samples = Vec::new(); let mut sample_rate = 24_000;
	for part in request.segments {
		let ( chunk, rate ) = match model.infer( &part, request.speed, request.reference_ipa.as_deref() ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if samples.len().saturating_add( chunk.len() ).saturating_mul( 2 ).saturating_add( 44 ) > MAX_WAV { return Err( AgentError::LimitExceeded( "本地语音音频超过16MiB".into() ) ); }
		sample_rate = rate; samples.extend_from_slice( &chunk );
	}
	encode_wav( &samples, sample_rate )
}

enum SpeechModel {
	Piper( Box< Piper > ),
	Kitten { model: Box< kittentts::KittenTTS >, voice: String },
	Neutts { model: Box< neutts::NeuTTS >, codes: Vec< i32 > },
}
impl SpeechModel {
	fn load( config: &LocalSpeechModel ) -> Result< Self, AgentError > {
		match config {
			LocalSpeechModel::Piper { .. } => match Piper::load( config ) { Ok( model ) => Ok( Self::Piper( Box::new( model ) ) ), Err( error ) => Err( error ) },
			LocalSpeechModel::Kitten { model, voices, config, voice } => {
				let options: KittenOptions = match config { Some( path ) => match read_json( path ) { Ok( value ) => value, Err( error ) => return Err( error ) }, None => KittenOptions::default() };
				let model = match kittentts::KittenTTS::load( model, voices, options.speed_priors, options.voice_aliases ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "Kitten模型加载失败：{error}" ) ) ) };
				Ok( Self::Kitten { model: Box::new( model ), voice: voice.clone() } )
			},
			LocalSpeechModel::Neutts { model, decoder, reference_codes, reference_audio, reference_encoder, max_new_tokens, .. } => {
				let prepared = match ( reference_codes, reference_audio, reference_encoder ) { ( Some( _ ), None, None ) => None, ( None, Some( audio ), Some( encoder ) ) => Some( match crate::reference_audio::encode( encoder, audio ) { Ok( value ) => value, Err( error ) => return Err( error ) } ), _ => return Err( AgentError::InvalidInput( "NeuTTS参考输入配置冲突".into() ) ) };
				let mut model = match neutts::NeuTTS::load_with_decoder( model, decoder, "en-us" ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "NeuTTS加载失败：{error}" ) ) ) };
				model.config.max_new_tokens = match max_new_tokens { Some( value ) => *value, None => 1024 };
				let codes = match ( prepared, reference_codes ) { ( Some( value ), None ) => value, ( None, Some( codes ) ) => match model.load_ref_codes( codes ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "NeuTTS参考编码无效：{error}" ) ) ) }, _ => return Err( AgentError::InvalidInput( "NeuTTS参考输入配置冲突".into() ) ) };
				if codes.is_empty() || codes.len() > 1500 || codes.iter().any( |code| !( 0..65536 ).contains( code ) ) { return Err( AgentError::InvalidInput( "NeuTTS参考编码必须包含1..1500个有效token".into() ) ); }
				Ok( Self::Neutts { model: Box::new( model ), codes } )
			},
		}
	}
	fn infer( &mut self, part: &PhoneticSegment, speed: f32, reference: Option< &str > ) -> Result< ( Vec< f32 >, u32 ), AgentError > {
		match self {
			Self::Piper( model ) => match model.infer( &part.ipa, speed ) { Ok( value ) => Ok( ( value, model.config.audio.sample_rate ) ), Err( error ) => Err( error ) },
			Self::Kitten { model, voice } => match model.generate_from_ipa( &part.ipa, voice, speed, part.text_length ) { Ok( value ) => Ok( ( value, kittentts::SAMPLE_RATE ) ), Err( error ) => Err( AgentError::Tool( format!( "Kitten推理失败：{error}" ) ) ) },
			Self::Neutts { model, codes } => {
				if speed != 1.0 { return Err( AgentError::InvalidInput( "NeuTTS不支持speed参数".into() ) ); }
				let reference = match reference { Some( value ) if !value.is_empty() && value.len() <= 16 * 1024 => value, _ => return Err( AgentError::InvalidInput( "NeuTTS缺少参考音素".into() ) ) };
				match model.infer_from_ipa( &part.ipa, codes, reference ) { Ok( value ) => Ok( ( value, neutts::SAMPLE_RATE ) ), Err( error ) => Err( AgentError::Tool( format!( "NeuTTS推理失败：{error}" ) ) ) }
			},
		}
	}
}

#[ derive( Default, Deserialize ) ]
struct KittenOptions { #[ serde( default ) ] speed_priors: HashMap< String, f32 >, #[ serde( default ) ] voice_aliases: HashMap< String, String > }
#[ derive( Deserialize ) ]
struct PiperConfig { audio: PiperAudio, phoneme_type: String, phoneme_id_map: HashMap< String, Vec< i64 > >, #[ serde( default ) ] phoneme_map: HashMap< String, Vec< String > >, num_speakers: i64, inference: PiperInference }
#[ derive( Deserialize ) ]
struct PiperAudio { sample_rate: u32 }
#[ derive( Deserialize ) ]
struct PiperInference { noise_scale: f32, length_scale: f32, noise_w: f32 }
struct Piper { session: Session, config: PiperConfig, speaker: i64, volume: f32, normalize: bool }

impl Piper {
	fn load( options: &LocalSpeechModel ) -> Result< Self, AgentError > {
		let LocalSpeechModel::Piper { model, config, speaker_id, noise_scale, noise_w, length_scale, volume, normalize_audio } = options else { return Err( AgentError::InvalidInput( "Piper配置类型错误".into() ) ); };
		let mut config: PiperConfig = match read_json( config ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if config.phoneme_type != "espeak" || !( 8000..=96000 ).contains( &config.audio.sample_rate ) || !( 1..=4096 ).contains( &config.num_speakers ) || config.phoneme_id_map.len() > 8192 || config.phoneme_id_map.values().any( |ids| ids.is_empty() || ids.len() > 16 || ids.iter().any( |id| *id < 0 || *id > 65535 ) ) { return Err( AgentError::InvalidInput( "Piper配置不是受支持的有界espeak模型".into() ) ); }
		for symbol in [ "_", "^", "$" ] { if !config.phoneme_id_map.contains_key( symbol ) { return Err( AgentError::InvalidInput( format!( "Piper模型缺少{symbol}边界" ) ) ); } }
		let speaker = match speaker_id { Some( value ) => *value, None => 0 }; if speaker >= config.num_speakers { return Err( AgentError::InvalidInput( "Piper speaker_id超出模型范围".into() ) ); }
		if let Some( value ) = noise_scale { config.inference.noise_scale = *value; }
		if let Some( value ) = noise_w { config.inference.noise_w = *value; }
		if let Some( value ) = length_scale { config.inference.length_scale = *value; }
		if [ config.inference.noise_scale, config.inference.noise_w, config.inference.length_scale ].iter().any( |value| !value.is_finite() || !( 0.0..=4.0 ).contains( value ) ) || config.inference.length_scale == 0.0 { return Err( AgentError::InvalidInput( "Piper模型推理比例无效".into() ) ); }
		let builder = match Session::builder() { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "创建ONNX会话：{error}" ) ) ) };
		let threads = match std::thread::available_parallelism() { Ok( count ) => count.get().min( 4 ), Err( _ ) => 1 };
		let builder = match builder.with_intra_threads( threads ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let session = match builder.commit_from_file( model ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "Piper模型加载失败：{error}" ) ) ) };
		Ok( Self { session, config, speaker, volume: match volume { Some( value ) => *value, None => 1.0 }, normalize: match normalize_audio { Some( value ) => *value, None => true } } )
	}
	fn ids( &self, ipa: &str ) -> Result< Vec< i64 >, AgentError > {
		let padding = match self.config.phoneme_id_map.get( "_" ) { Some( value ) => value, None => return Err( AgentError::Tool( "Piper缺少padding".into() ) ) };
		let mut ids = Vec::new(); if let Some( value ) = self.config.phoneme_id_map.get( "^" ) { ids.extend_from_slice( value ); } ids.extend_from_slice( padding );
		for character in ipa.chars() {
			let key = character.to_string(); let mapped = match self.config.phoneme_map.get( &key ) { Some( values ) => values.clone(), None => vec![ key ] };
			for symbol in mapped { if let Some( values ) = self.config.phoneme_id_map.get( &symbol ) { ids.extend_from_slice( values ); ids.extend_from_slice( padding ); } }
		}
		if let Some( value ) = self.config.phoneme_id_map.get( "$" ) { ids.extend_from_slice( value ); }
		if ids.len() < 5 || ids.len() > 8192 { return Err( AgentError::LimitExceeded( "Piper有效音素数量越界".into() ) ); }
		Ok( ids )
	}
	fn infer( &mut self, ipa: &str, speed: f32 ) -> Result< Vec< f32 >, AgentError > {
		let ids = match self.ids( ipa ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let length = ids.len();
		let tokens = match Tensor::< i64 >::from_array( ( [ 1usize, length ], ids ) ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let lengths = match Tensor::< i64 >::from_array( ( [ 1usize ], vec![ length as i64 ] ) ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let inference = &self.config.inference;
		let scales = match Tensor::< f32 >::from_array( ( [ 3usize ], vec![ inference.noise_scale, inference.length_scale / speed, inference.noise_w ] ) ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let mut inputs = vec![ ( "input", tokens.into_dyn() ), ( "input_lengths", lengths.into_dyn() ), ( "scales", scales.into_dyn() ) ];
		if self.config.num_speakers > 1 { let speaker = match Tensor::< i64 >::from_array( ( [ 1usize ], vec![ self.speaker ] ) ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }; inputs.push( ( "sid", speaker.into_dyn() ) ); }
		let output = match self.session.run( inputs ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "Piper推理失败：{error}" ) ) ) };
		let value = match output.values().next() { Some( value ) => value, None => return Err( AgentError::Tool( "Piper返回空输出".into() ) ) };
		let ( _, samples ) = match value.try_extract_tensor::< f32 >() { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		if samples.len() > MAX_WAV / 2 || samples.iter().any( |value| !value.is_finite() ) { return Err( AgentError::LimitExceeded( "Piper输出不是有界有效音频".into() ) ); }
		let peak = samples.iter().fold( 0.01f32, |peak, value| peak.max( value.abs() ) ); let scale = if self.normalize { self.volume / peak } else { self.volume };
		Ok( samples.iter().map( |value| value * scale ).collect() )
	}
}

fn read_json< T: serde::de::DeserializeOwned >( path: &Path ) -> Result< T, AgentError > {
	let file = match std::fs::File::open( path ) { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) }; let mut bytes = Vec::new(); if let Err( error ) = file.take( 1024 * 1024 + 1 ).read_to_end( &mut bytes ) { return Err( AgentError::Io( error.to_string() ) ); }
	if bytes.len() > 1024 * 1024 { return Err( AgentError::LimitExceeded( "语音模型配置超过1MiB".into() ) ); }
	match serde_json::from_slice( &bytes ) { Ok( value ) => Ok( value ), Err( error ) => Err( AgentError::InvalidInput( format!( "语音模型配置JSON无效：{error}" ) ) ) }
}

fn encode_wav( samples: &[ f32 ], rate: u32 ) -> Result< Vec< u8 >, AgentError > {
	if samples.is_empty() || samples.len() > ( MAX_WAV - 44 ) / 2 || samples.iter().any( |sample| !sample.is_finite() ) || !( 8000..=96000 ).contains( &rate ) { return Err( AgentError::Tool( "本地推理返回空音频、非有限样本或超限音频".into() ) ); }
	let size = samples.len() as u32 * 2; let mut bytes = Vec::with_capacity( size as usize + 44 ); bytes.extend_from_slice( b"RIFF" ); bytes.extend_from_slice( &( size + 36 ).to_le_bytes() ); bytes.extend_from_slice( b"WAVEfmt " ); bytes.extend_from_slice( &16u32.to_le_bytes() ); bytes.extend_from_slice( &1u16.to_le_bytes() ); bytes.extend_from_slice( &1u16.to_le_bytes() ); bytes.extend_from_slice( &rate.to_le_bytes() ); bytes.extend_from_slice( &( rate * 2 ).to_le_bytes() ); bytes.extend_from_slice( &2u16.to_le_bytes() ); bytes.extend_from_slice( &16u16.to_le_bytes() ); bytes.extend_from_slice( b"data" ); bytes.extend_from_slice( &size.to_le_bytes() );
	for sample in samples { bytes.extend_from_slice( &( ( sample.clamp( -1.0, 1.0 ) * i16::MAX as f32 ) as i16 ).to_le_bytes() ); }
	Ok( bytes )
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn wav_rejects_non_finite_and_writes_consistent_pcm_lengths() { assert!( encode_wav( &[ f32::NAN ], 24000 ).is_err() ); assert!( encode_wav( &[], 24000 ).is_err() ); let bytes = match encode_wav( &[ 0.0, 1.0, -1.0 ], 22050 ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert_eq!( bytes.len(), 50 ); assert_eq!( &bytes[ 24..28 ], &22050u32.to_le_bytes() ); assert_eq!( &bytes[ 40..44 ], &6u32.to_le_bytes() ); assert_eq!( &bytes[ 46..48 ], &i16::MAX.to_le_bytes() ); }
}
