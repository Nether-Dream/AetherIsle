//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/native_speech.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:52:00 Mon

use std::{ path::{ Path, PathBuf }, process::Stdio, sync::Arc, time::Duration };
use base64::Engine;
use hermes_core::AgentError;
use serde::{ Deserialize, Serialize };
use tokio::{ io::{ AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader }, process::{ Child, ChildStdin, ChildStdout, Command }, sync::Mutex };
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_WAV: usize = 16 * 1024 * 1024;
pub(crate) const MAX_REQUEST: usize = 256 * 1024;

#[ derive( Clone, Deserialize, Serialize, PartialEq ) ]
#[ serde( deny_unknown_fields ) ]
pub struct LocalSpeechConfig { pub phonemizer: PathBuf, pub phonemizer_data: Option< PathBuf >, #[ serde( default = "default_language" ) ] pub language: String, pub model: LocalSpeechModel }
fn default_language() -> String { "en-us".into() }

#[ derive( Clone, Deserialize, Serialize, PartialEq ) ]
#[ serde( tag = "engine", rename_all = "snake_case", deny_unknown_fields ) ]
pub enum LocalSpeechModel {
	Piper { model: PathBuf, config: PathBuf, speaker_id: Option< i64 >, noise_scale: Option< f32 >, noise_w: Option< f32 >, length_scale: Option< f32 >, volume: Option< f32 >, normalize_audio: Option< bool > },
	Kitten { model: PathBuf, voices: PathBuf, config: Option< PathBuf >, voice: String },
	Neutts { model: PathBuf, decoder: PathBuf, reference_codes: Option< PathBuf >, reference_audio: Option< PathBuf >, reference_encoder: Option< PathBuf >, reference_text: String, max_new_tokens: Option< u32 > },
}

impl LocalSpeechConfig {
	pub fn validate( &self ) -> Result< (), AgentError > {
		if self.language.is_empty() || self.language.len() > 32 || !self.language.chars().all( |ch| ch.is_ascii_alphanumeric() || ch == '-' ) { return Err( AgentError::InvalidInput( "本地语音language不是有效语言短名".into() ) ); }
		if let Err( error ) = checked_file( &self.phonemizer, 128 * 1024 * 1024 ) { return Err( error ); }
		if let Some( path ) = &self.phonemizer_data && ( !path.is_absolute() || !path.is_dir() ) { return Err( AgentError::InvalidInput( "phonemizer_data须为发音器数据目录的绝对路径".into() ) ); }
		self.model.validate()
	}
}

impl LocalSpeechModel {
	pub(crate) fn validate( &self ) -> Result< (), AgentError > {
		match self {
			Self::Piper { model, config, speaker_id, noise_scale, noise_w, length_scale, volume, .. } => {
				for ( path, limit ) in [ ( model, 512 * 1024 * 1024 ), ( config, 1024 * 1024 ) ] { if let Err( error ) = checked_file( path, limit ) { return Err( error ); } }
				if speaker_id.is_some_and( |value| value < 0 ) || noise_scale.is_some_and( |value| !value.is_finite() || !( 0.0..=2.0 ).contains( &value ) ) || noise_w.is_some_and( |value| !value.is_finite() || !( 0.0..=2.0 ).contains( &value ) ) || length_scale.is_some_and( |value| !value.is_finite() || !( 0.1..=4.0 ).contains( &value ) ) || volume.is_some_and( |value| !value.is_finite() || !( 0.0..=4.0 ).contains( &value ) ) { return Err( AgentError::InvalidInput( "Piper说话人或音频参数越界".into() ) ); }
			},
			Self::Kitten { model, voices, config, voice } => {
				for ( path, limit ) in [ ( model, 512 * 1024 * 1024 ), ( voices, 64 * 1024 * 1024 ) ] { if let Err( error ) = checked_file( path, limit ) { return Err( error ); } }
				if let Some( config ) = config && let Err( error ) = checked_file( config, 1024 * 1024 ) { return Err( error ); }
				if voice.trim().is_empty() || voice.len() > 128 { return Err( AgentError::InvalidInput( "Kitten voice须为有效短名".into() ) ); }
			},
			Self::Neutts { model, decoder, reference_codes, reference_audio, reference_encoder, reference_text, max_new_tokens } => {
				for ( path, limit ) in [ ( model, 4 * 1024 * 1024 * 1024u64 ), ( decoder, 2 * 1024 * 1024 * 1024 ) ] { if let Err( error ) = checked_file( path, limit ) { return Err( error ); } }
				match ( reference_codes, reference_audio, reference_encoder ) {
					( Some( codes ), None, None ) => if let Err( error ) = checked_file( codes, 64 * 1024 ) { return Err( error ); },
					( None, Some( audio ), Some( encoder ) ) => {
						if let Err( error ) = checked_file( audio, 32 * 1024 * 1024 ) { return Err( error ); }
						if let Err( error ) = checked_file( encoder, 2 * 1024 * 1024 * 1024 ) { return Err( error ); }
					},
					_ => return Err( AgentError::InvalidInput( "NeuTTS须选择reference_codes，或同时配置reference_audio WAV和reference_encoder ONNX，不能混用".into() ) ),
				}
				if reference_text.trim().is_empty() || reference_text.chars().count() > 2000 || max_new_tokens.is_some_and( |count| !( 32..=2048 ).contains( &count ) ) { return Err( AgentError::InvalidInput( "NeuTTS参考正文须为1..2000字符，生成上限为32..2048".into() ) ); }
			},
		}
		Ok( () )
	}
}

fn checked_file( path: &Path, maximum: u64 ) -> Result< (), AgentError > {
	if !path.is_absolute() { return Err( AgentError::InvalidInput( "本地语音模型和发音器必须配置绝对文件路径".into() ) ); }
	match std::fs::metadata( path ) { Ok( meta ) if meta.is_file() && meta.len() > 0 && meta.len() <= maximum => Ok( () ), Ok( _ ) => Err( AgentError::InvalidInput( format!( "本地语音文件为空、类型错误或超过{maximum}字节：{}", path.display() ) ) ), Err( error ) => Err( AgentError::Io( format!( "读取本地语音文件{}：{error}", path.display() ) ) ) }
}

#[ derive( Deserialize, Serialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(crate) struct SpeechRequest { pub model: LocalSpeechModel, pub segments: Vec< PhoneticSegment >, pub reference_ipa: Option< String >, pub speed: f32 }
#[ derive( Deserialize, Serialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(crate) struct PhoneticSegment { pub ipa: String, pub text_length: usize }
#[ derive( Deserialize, Serialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(crate) struct SpeechResponse { pub audio: Option< String >, pub error: Option< String > }

struct Worker { child: Child, input: ChildStdin, output: BufReader< ChildStdout > }
#[ derive( Default ) ]
struct WorkerState { worker: Option< Worker >, generation: u64, closed: bool }

pub(crate) struct NativeSpeech { config: LocalSpeechConfig, state: Arc< Mutex< WorkerState > > }
impl NativeSpeech {
	pub fn new( config: LocalSpeechConfig ) -> Result< Self, AgentError > { if let Err( error ) = config.validate() { return Err( error ); } Ok( Self { config, state: Arc::new( Mutex::new( WorkerState::default() ) ) } ) }
	pub async fn synthesize( &self, text: &str, speed: f32, cancel: &CancellationToken ) -> Result< Vec< u8 >, AgentError > {
		if text.trim().is_empty() || text.chars().count() > 4096 || !speed.is_finite() || !( 0.25..=4.0 ).contains( &speed ) { return Err( AgentError::InvalidInput( "本地语音文本须为1..4096字符，speed为0.25..4".into() ) ); }
		if matches!( self.config.model, LocalSpeechModel::Neutts { .. } ) && speed != 1.0 { return Err( AgentError::InvalidInput( "NeuTTS原生模型不提供speed参数；请使用1.0".into() ) ); }
		let mut state = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), state = self.state.lock() => state };
		if state.closed { return Err( AgentError::Tool( "本地语音已关闭".into() ) ); }
		let text = if matches!( self.config.model, LocalSpeechModel::Kitten { .. } ) { kittentts::preprocess::TextPreprocessor::new().process( text ) } else { text.to_string() };
		let mut segments = Vec::new();
		for text in chunks( &text ) {
			let ipa = match phonemize( &self.config, &text, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			segments.push( PhoneticSegment { ipa, text_length: text.chars().count() } );
		}
		let reference_ipa = match &self.config.model { LocalSpeechModel::Neutts { reference_text, .. } => match phonemize( &self.config, reference_text, cancel ).await { Ok( value ) => Some( value ), Err( error ) => return Err( error ) }, _ => None };
		let request = SpeechRequest { model: self.config.model.clone(), segments, reference_ipa, speed };
		let mut bytes = match serde_json::to_vec( &request ) { Ok( bytes ) if bytes.len() < MAX_REQUEST => bytes, Ok( _ ) => return Err( AgentError::LimitExceeded( "本地语音请求超过256KiB".into() ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }; bytes.push( b'\n' );
		if state.worker.is_none() { state.worker = Some( match spawn_worker() { Ok( worker ) => worker, Err( error ) => return Err( error ) } ); }
		let worker = match state.worker.as_mut() { Some( worker ) => worker, None => return Err( AgentError::Tool( "本地语音进程缺失".into() ) ) };
		let exchange = async {
			if let Err( error ) = worker.input.write_all( &bytes ).await { return Err( AgentError::Tool( format!( "本地语音输入失败：{error}" ) ) ); }
			if let Err( error ) = worker.input.flush().await { return Err( AgentError::Tool( error.to_string() ) ); }
			let prefix = crate::native_speech_worker::RESPONSE_PREFIX; let mut discarded = 0usize;
			let bytes = loop {
				let mut bytes = Vec::new(); let mut limited = ( &mut worker.output ).take( ( MAX_WAV * 2 + 1 ) as u64 );
				if let Err( error ) = limited.read_until( b'\n', &mut bytes ).await { return Err( AgentError::Tool( error.to_string() ) ); }
				if bytes.is_empty() || bytes.len() > MAX_WAV * 2 || bytes.last() != Some( &b'\n' ) { return Err( AgentError::Tool( "本地语音响应中断或超过32MiB".into() ) ); }
				if bytes.starts_with( prefix ) { break bytes; }
				discarded = discarded.saturating_add( bytes.len() ); if discarded > 64 * 1024 { return Err( AgentError::LimitExceeded( "本地推理初始化日志超过64KiB".into() ) ); }
			};
			let response: SpeechResponse = match serde_json::from_slice( &bytes[ prefix.len().. ] ) { Ok( value ) => value, Err( _ ) => return Err( AgentError::Tool( "本地语音返回无效协议".into() ) ) };
			match ( response.audio, response.error ) { ( Some( encoded ), None ) => match base64::engine::general_purpose::STANDARD.decode( encoded ) { Ok( bytes ) if bytes.len() >= 44 && bytes.len() <= MAX_WAV && bytes.starts_with( b"RIFF" ) && &bytes[ 8..12 ] == b"WAVE" => Ok( bytes ), _ => Err( AgentError::Tool( "本地语音返回无效WAV".into() ) ) }, ( None, Some( error ) ) => Err( AgentError::Tool( format!( "本地语音：{error}" ) ) ), _ => Err( AgentError::Tool( "本地语音响应字段冲突".into() ) ) }
		};
		let result = tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Cancelled ), result = tokio::time::timeout( Duration::from_secs( 180 ), exchange ) => match result { Ok( value ) => value, Err( _ ) => Err( AgentError::Tool( "本地语音推理超过180秒，已停止原生工作进程".into() ) ) } };
		if result.is_err() && let Some( mut worker ) = state.worker.take() && let Err( error ) = stop_worker( &mut worker ).await { return Err( error ); }
		state.generation = state.generation.wrapping_add( 1 ); let generation = state.generation; let weak = Arc::downgrade( &self.state );
		tokio::spawn( async move { tokio::time::sleep( Duration::from_secs( 60 ) ).await; if let Some( state ) = weak.upgrade() { let mut state = state.lock().await; if state.generation == generation && let Some( mut worker ) = state.worker.take() { let _stopped = stop_worker( &mut worker ).await; } } } );
		result
	}
	pub async fn shutdown( &self ) -> Result< (), AgentError > { let mut state = self.state.lock().await; state.closed = true; match state.worker.take() { Some( mut worker ) => stop_worker( &mut worker ).await, None => Ok( () ) } }
}

fn spawn_worker() -> Result< Worker, AgentError > {
	let executable = match std::env::current_exe() { Ok( value ) => value, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) };
	let mut command = Command::new( executable ); command.arg( "--internal-native-tts" ).stdin( Stdio::piped() ).stdout( Stdio::piped() ).stderr( Stdio::null() ).kill_on_drop( true );
	#[ cfg( windows ) ]
	command.creation_flags( 0x08000000 );
	let mut child = match command.spawn() { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "本地语音启动失败：{error}" ) ) ) };
	let input = match child.stdin.take() { Some( value ) => value, None => return Err( AgentError::Tool( "本地语音没有输入管道".into() ) ) };
	let output = match child.stdout.take() { Some( value ) => BufReader::new( value ), None => return Err( AgentError::Tool( "本地语音没有输出管道".into() ) ) };
	Ok( Worker { child, input, output } )
}
async fn stop_worker( worker: &mut Worker ) -> Result< (), AgentError > { match worker.child.try_wait() { Ok( Some( _ ) ) => return Ok( () ), Ok( None ) => {}, Err( error ) => return Err( AgentError::Io( error.to_string() ) ) } if let Err( error ) = worker.child.kill().await { return Err( AgentError::Tool( format!( "停止语音进程失败：{error}" ) ) ); } match worker.child.wait().await { Ok( _ ) => Ok( () ), Err( error ) => Err( AgentError::Io( error.to_string() ) ) } }

async fn phonemize( config: &LocalSpeechConfig, text: &str, cancel: &CancellationToken ) -> Result< String, AgentError > {
	let mut command = Command::new( &config.phonemizer ); command.args( [ "-q", "--ipa=1", "-v", &config.language, "--stdin" ] ).stdin( Stdio::piped() ).stdout( Stdio::piped() ).stderr( Stdio::null() ).kill_on_drop( true );
	let data = match &config.phonemizer_data { Some( path ) => Some( path.clone() ), None => config.phonemizer.parent().map( |path| path.join( "espeak-ng-data" ) ).filter( |path| path.is_dir() ) };
	if let Some( data ) = data { command.env( "ESPEAK_DATA_PATH", data ); }
	#[ cfg( windows ) ]
	command.creation_flags( 0x08000000 );
	let mut child = match command.spawn() { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "发音器启动失败：{error}" ) ) ) };
	let mut input = match child.stdin.take() { Some( value ) => value, None => return Err( AgentError::Tool( "发音器缺少输入管道".into() ) ) };
	let output = match child.stdout.take() { Some( value ) => value, None => return Err( AgentError::Tool( "发音器缺少输出管道".into() ) ) };
	let operation = async {
		if let Err( error ) = input.write_all( text.as_bytes() ).await { return Err( AgentError::Io( error.to_string() ) ); }
		drop( input ); let mut bytes = Vec::new();
		if let Err( error ) = output.take( 64 * 1024 + 1 ).read_to_end( &mut bytes ).await { return Err( AgentError::Io( error.to_string() ) ); }
		if bytes.len() > 64 * 1024 { return Err( AgentError::LimitExceeded( "发音器输出超过64KiB".into() ) ); }
		match child.wait().await { Ok( status ) if status.success() => {}, _ => return Err( AgentError::Tool( "发音器执行失败".into() ) ) }
		match String::from_utf8( bytes ) { Ok( value ) if !value.trim().is_empty() => Ok( value.replace( '_', "" ).split_whitespace().collect::< Vec< _ > >().join( " " ) ), _ => Err( AgentError::Tool( "发音器未返回UTF-8音素".into() ) ) }
	};
	let result = tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Cancelled ), result = tokio::time::timeout( Duration::from_secs( 15 ), operation ) => match result { Ok( value ) => value, Err( _ ) => Err( AgentError::Tool( "发音器超时".into() ) ) } };
	if result.is_err() { let _kill = child.kill().await; let _wait = child.wait().await; }
	result
}

fn chunks( text: &str ) -> Vec< String > {
	let mut chunks = Vec::new(); let mut chunk = String::new(); let mut count = 0;
	for character in text.chars() { chunk.push( character ); count += 1; if count >= 400 || count >= 80 && matches!( character, '.' | '!' | '?' | '。' | '！' | '？' | '\n' ) { if !chunk.trim().is_empty() { chunks.push( std::mem::take( &mut chunk ) ); } else { chunk.clear(); } count = 0; } }
	if !chunk.trim().is_empty() { chunks.push( chunk ); }
	chunks
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn speech_chunking_preserves_unicode_and_rejects_unknown_configuration() { let input = "中文内容。".repeat( 900 ); let parts = chunks( &input ); assert_eq!( parts.concat(), input ); assert!( parts.iter().all( |part| part.chars().count() <= 400 ) ); assert!( serde_json::from_str::< LocalSpeechModel >( "{\"engine\":\"python\",\"model\":\"x\"}" ).is_err() ); }
}
