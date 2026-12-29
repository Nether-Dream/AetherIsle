//! ::  Project Path  ->  AetherIsle :: crates/hermes_runtime/src/speech_config.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15
//! 沿用原 native_speech 的配置定义。精简版也能读懂完整档案，不需要加载任何推理库。

use std::path::{ Path, PathBuf };
use hermes_core::AgentError;
use serde::{ Deserialize, Serialize };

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
