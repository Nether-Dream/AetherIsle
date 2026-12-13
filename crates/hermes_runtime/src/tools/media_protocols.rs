//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/media_protocols.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:20:00 Mon

use std::time::Duration;
use base64::Engine;
use hermes_core::AgentError;
use serde_json::{ Value, json };
use tokio_util::sync::CancellationToken;
use super::media::{ MediaTools, MediaProtocol, MediaServiceConfig, required, service_json, service_request, service_bytes };

impl MediaTools {
	pub(super) async fn image_request( &self, service: &MediaServiceConfig, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let prompt = match required( args, "prompt" ) { Ok( prompt ) => prompt, Err( error ) => return Err( error ) };
		let mut sources = Vec::new();
		if let Some( source ) = args[ "image_url" ].as_str() { sources.push( source.to_string() ); }
		if let Some( references ) = args[ "reference_image_urls" ].as_array() { for reference in references { match reference.as_str() { Some( source ) => sources.push( source.to_string() ), None => return Err( AgentError::Tool( "参考图须为字符串".into() ) ) } } }
		if sources.len() > 4 { return Err( AgentError::LimitExceeded( "单次最多4张参考图".into() ) ); }
		let mut images = Vec::new();
		for source in &sources { match self.image_data( source, None, cancel ).await { Ok( data ) => images.push( data ), Err( error ) => return Err( error ) } }
		let ratio = match args[ "aspect_ratio" ].as_str() { Some( ratio ) => ratio, None => "1:1" };
		let size = match ratio { "1:1" | "square" => "1024x1024", "3:2" | "16:9" | "landscape" => "1536x1024", "2:3" | "9:16" | "portrait" => "1024x1536", _ => "auto" };
		let mut body = Value::Object( service.options.clone() );
		body[ "model" ] = json!( service.model ); body[ "prompt" ] = json!( prompt );
		let mut endpoint = service.endpoint.clone();
		if args[ "upscale" ] == true && !matches!( service.protocol, MediaProtocol::KreaImage | MediaProtocol::FalQueue ) { return Err( AgentError::Tool( "所选协议没有upscale操作，未发起请求".into() ) ); }
		match service.protocol {
			MediaProtocol::OpenaiImage | MediaProtocol::CodexImage => {
				body[ "size" ] = json!( size ); body[ "n" ] = json!( 1 );
				if !images.is_empty() {
					endpoint = replace_operation( &endpoint, "edits" );
					if service.protocol == MediaProtocol::OpenaiImage { return multipart_images( service, &endpoint, &body, &images, cancel ).await; }
					body[ "images" ] = json!( images.iter().map( |image| json!( { "image_url": image } ) ).collect::< Vec< _ > >() );
				}
			},
			MediaProtocol::XaiImage => {
				if images.len() > 3 { return Err( AgentError::Tool( "xAI编辑最多3张参考图".into() ) ); }
				if images.is_empty() { body[ "aspect_ratio" ] = json!( ratio ); } else {
					endpoint = replace_operation( &endpoint, "edits" );
					let values: Vec< Value > = images.iter().map( |image| json!( { "url": image, "type": "image_url" } ) ).collect();
					if values.len() == 1 { body[ "image" ] = values[ 0 ].clone(); } else { body[ "images" ] = json!( values ); }
				}
			},
			MediaProtocol::ChatImage => {
				let mut content = vec![ json!( { "type": "text", "text": prompt } ) ];
				for image in &images { content.push( json!( { "type": "image_url", "image_url": { "url": image } } ) ); }
				body.as_object_mut().map( |map| map.remove( "prompt" ) );
				body[ "messages" ] = json!( [ { "role": "user", "content": content } ] ); body[ "modalities" ] = json!( [ "image", "text" ] ); body[ "image_config" ] = json!( { "aspect_ratio": ratio } );
			},
			MediaProtocol::KreaImage => {
				body.as_object_mut().map( |map| map.remove( "model" ) );
				body[ "aspect_ratio" ] = json!( ratio );
				if body.get( "resolution" ).is_none() { body[ "resolution" ] = json!( "1K" ); }
				if body.get( "creativity" ).is_none() { body[ "creativity" ] = json!( "medium" ); }
				if !images.is_empty() { body[ "image_style_references" ] = json!( images.iter().map( |image| json!( { "url": image, "strength": 0.5 } ) ).collect::< Vec< _ > >() ); }
			},
			MediaProtocol::FalQueue => {
				body.as_object_mut().map( |map| map.remove( "model" ) );
				body[ "aspect_ratio" ] = json!( ratio );
				if !images.is_empty() { body[ "image_url" ] = json!( images[ 0 ] ); if images.len() > 1 { body[ "image_urls" ] = json!( images ); } }
				if args[ "upscale" ] == true { body[ "upscale" ] = json!( true ); }
				return self.generate( service, body, cancel ).await;
			},
			_ => return Err( AgentError::Tool( "所选媒体协议不是图片生成协议".into() ) ),
		}
		let result = match service_json( service, &endpoint, Some( body ), cancel ).await { Ok( result ) => result, Err( error ) => return Err( error ) };
		if service.protocol == MediaProtocol::ChatImage {
			let images = match result[ "choices" ][ 0 ][ "message" ][ "images" ].as_array() { Some( images ) => images, None => return Err( AgentError::Tool( "聊天图像服务没有返回images".into() ) ) };
			return Ok( json!( { "data": images.iter().filter_map( |image| image[ "image_url" ][ "url" ].as_str().map( |url| json!( { "url": url } ) ) ).collect::< Vec< _ > >() } ) );
		}
		if service.protocol == MediaProtocol::KreaImage {
			let image = match krea_result( service, &result, cancel ).await { Ok( url ) => url, Err( error ) => return Err( error ) };
			if args[ "upscale" ] != true { return Ok( json!( { "data": [ { "url": image } ] } ) ); }
			let origin = match reqwest::Url::parse( &service.endpoint ) { Ok( url ) => url.origin().ascii_serialization(), Err( _ ) => return Err( AgentError::Tool( "Krea源无效".into() ) ) };
			let enhanced = match service_json( service, &format!( "{origin}/generate/enhance/krea/enhance" ), Some( json!( { "image_url": image, "image_scaling_factor": 2, "prompt": prompt } ) ), cancel ).await { Ok( result ) => result, Err( error ) => return Ok( json!( { "data": [ { "url": image } ], "upscale_error": error.to_string() } ) ) };
			return match krea_result( service, &enhanced, cancel ).await { Ok( url ) => Ok( json!( { "data": [ { "url": url } ], "upscaled": true } ) ), Err( error ) => Ok( json!( { "data": [ { "url": image } ], "upscale_error": error.to_string() } ) ) };
		}
		Ok( result )
	}
	pub(super) async fn speech_request( &self, service: &MediaServiceConfig, text: &str, speed: f64, instructions: Option< &str >, cancel: &CancellationToken ) -> Result< ( Vec< u8 >, &'static str ), AgentError > {
		if service.protocol == MediaProtocol::EdgeSpeech { return edge_speech( service, text, speed, instructions, cancel ).await; }
		let voice = match &service.voice { Some( voice ) => voice.as_str(), None => "alloy" };
		let mut body = Value::Object( service.options.clone() );
		match service.protocol {
			MediaProtocol::OpenaiSpeech => { body[ "model" ] = json!( service.model ); body[ "input" ] = json!( text ); body[ "voice" ] = json!( voice ); body[ "speed" ] = json!( speed ); body[ "response_format" ] = json!( "mp3" ); if let Some( instructions ) = instructions { body[ "instructions" ] = json!( instructions ); } },
			MediaProtocol::ElevenlabsSpeech => { body[ "text" ] = json!( text ); body[ "model_id" ] = json!( service.model ); body[ "voice_settings" ][ "speed" ] = json!( speed ); },
			MediaProtocol::MinimaxSpeech => { body[ "model" ] = json!( service.model ); body[ "text" ] = json!( text ); body[ "voice_setting" ][ "voice_id" ] = json!( voice ); body[ "voice_setting" ][ "speed" ] = json!( speed ); body[ "audio_setting" ][ "format" ] = json!( "mp3" ); body[ "stream" ] = json!( false ); },
			MediaProtocol::MistralSpeech => { body[ "model" ] = json!( service.model ); body[ "input" ] = json!( text ); body[ "voice_id" ] = json!( voice ); body[ "response_format" ] = json!( "mp3" ); if speed != 1.0 { return Err( AgentError::Tool( "Mistral语音不支持speed，未发起请求".into() ) ); } },
			MediaProtocol::GeminiSpeech => { if speed != 1.0 { return Err( AgentError::Tool( "Gemini语音使用instructions控制语速，不支持speed字段".into() ) ); } let text = match instructions { Some( value ) => format!( "{value}\n{text}" ), None => text.to_string() }; body[ "contents" ] = json!( [ { "parts": [ { "text": text } ] } ] ); body[ "generationConfig" ] = json!( { "responseModalities": [ "AUDIO" ], "speechConfig": { "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": voice } } } } ); },
			MediaProtocol::XaiSpeech => { if !( 0.7..=1.5 ).contains( &speed ) { return Err( AgentError::Tool( "xAI语速范围为0.7..1.5".into() ) ); } body[ "text" ] = json!( text ); body[ "voice_id" ] = json!( voice ); body[ "speed" ] = json!( speed ); body[ "output_format" ] = json!( { "codec": "mp3", "sample_rate": 24000, "bit_rate": 128000 } ); },
			_ => return Err( AgentError::Tool( "所选媒体协议不是语音协议".into() ) ),
		}
		let bytes = match service_request( service, &service.endpoint, Some( body ), cancel ).await { Ok( bytes ) => bytes, Err( error ) => return Err( error ) };
		let value = match service.protocol { MediaProtocol::MinimaxSpeech | MediaProtocol::MistralSpeech | MediaProtocol::GeminiSpeech => match serde_json::from_slice::< Value >( &bytes ) { Ok( value ) => Some( value ), Err( _ ) => return Err( AgentError::Tool( "语音服务没有返回预期JSON".into() ) ) }, _ => None };
		if let Some( value ) = value {
			if service.protocol == MediaProtocol::MinimaxSpeech { if value[ "base_resp" ][ "status_code" ].as_u64().is_some_and( |status| status != 0 ) { return Err( AgentError::Tool( "MiniMax语音API返回失败状态".into() ) ); } let hex = match value[ "data" ][ "audio" ].as_str() { Some( data ) if data.len() <= 96 * 1024 * 1024 && data.len() % 2 == 0 => data, _ => return Err( AgentError::Tool( "MiniMax缺少有界十六进制音频".into() ) ) }; let mut bytes = Vec::new(); for chunk in hex.as_bytes().chunks_exact( 2 ) { let text = match std::str::from_utf8( chunk ) { Ok( text ) => text, Err( _ ) => return Err( AgentError::Tool( "MiniMax音频编码无效".into() ) ) }; match u8::from_str_radix( text, 16 ) { Ok( value ) => bytes.push( value ), Err( _ ) => return Err( AgentError::Tool( "MiniMax音频编码无效".into() ) ) } } return checked_audio( bytes, "mp3" ); }
			let encoded = if service.protocol == MediaProtocol::MistralSpeech { value[ "audio_data" ].as_str() } else { value[ "candidates" ][ 0 ][ "content" ][ "parts" ].as_array().and_then( |parts| parts.iter().find_map( |part| part[ "inlineData" ][ "data" ].as_str().or_else( || part[ "inline_data" ][ "data" ].as_str() ) ) ) };
			let encoded = match encoded { Some( encoded ) => encoded, None => return Err( AgentError::Tool( "语音服务缺少音频内容".into() ) ) };
			let bytes = match base64::engine::general_purpose::STANDARD.decode( encoded ) { Ok( bytes ) => bytes, Err( _ ) => return Err( AgentError::Tool( "音频base64无效".into() ) ) };
			if service.protocol == MediaProtocol::GeminiSpeech { return Ok( ( pcm_wav( &bytes ), "wav" ) ); }
			return checked_audio( bytes, "mp3" );
		}
		checked_audio( bytes, "mp3" )
	}
	pub(super) async fn openai_video( &self, service: &MediaServiceConfig, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let mut body = Value::Object( service.options.clone() );
		body[ "model" ] = json!( service.model );
		for key in [ "prompt", "duration", "aspect_ratio", "resolution", "seed" ] { if let Some( value ) = args.get( key ) { body[ key ] = value.clone(); } }
		if let Some( value ) = args.get( "audio" ) { body[ "generate_audio" ] = value.clone(); }
		if let Some( image ) = args[ "image_url" ].as_str() { let data = match self.image_data( image, None, cancel ).await { Ok( data ) => data, Err( error ) => return Err( error ) }; body[ "frame_images" ] = json!( [ { "type": "image_url", "image_url": { "url": data }, "frame_type": "first_frame" } ] ); }
		if let Some( references ) = args[ "reference_image_urls" ].as_array() { if references.len() > 3 { return Err( AgentError::Tool( "视频最多3张参考图".into() ) ); } let mut images = Vec::new(); for reference in references { let source = match reference.as_str() { Some( source ) => source, None => return Err( AgentError::Tool( "参考图须为字符串".into() ) ) }; let data = match self.image_data( source, None, cancel ).await { Ok( data ) => data, Err( error ) => return Err( error ) }; images.push( json!( { "type": "image_url", "image_url": { "url": data } } ) ); } body[ "input_references" ] = json!( images ); }
		let created = match service_json( service, &service.endpoint, Some( body ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let id = match safe_id( &created, "id" ) { Ok( id ) => id, Err( error ) => return Err( error ) };
		let status_url = format!( "{}/{id}", service.endpoint.trim_end_matches( '/' ) );
		for _ in 0..90 {
			let status = match service_json( service, &status_url, None, cancel ).await { Ok( value ) => value, Err( error ) => return Err( AgentError::Tool( format!( "视频任务{id}查询失败：{error}；不要重复创建" ) ) ) };
			match status[ "status" ].as_str() {
				Some( "completed" ) => { let bytes = match service_request( service, &format!( "{status_url}/content" ), None, cancel ).await { Ok( bytes ) => bytes, Err( error ) => return Err( error ) }; let path = match self.save( &bytes, None, "mp4", cancel ).await { Ok( path ) => path, Err( error ) => return Err( error ) }; return Ok( json!( { "request_id": id, "status": "completed", "video": path } ) ); },
				Some( "failed" | "cancelled" | "canceled" | "expired" ) => return Err( AgentError::Tool( format!( "视频任务{id}失败：{}", status[ "status" ] ) ) ),
				_ => {},
			}
			if let Err( error ) = wait_job( &id, cancel ).await { return Err( error ); }
		}
		Ok( json!( { "request_id": id, "status": "pending", "poll_url": status_url, "warning": "有界等待结束，远端任务未确认完成，不要重复创建" } ) )
	}
}

async fn edge_speech( service: &MediaServiceConfig, text: &str, speed: f64, instructions: Option< &str >, cancel: &CancellationToken ) -> Result< ( Vec< u8 >, &'static str ), AgentError > {
	use kothok_edge_tts::Engine;
	if instructions.is_some_and( |value| !value.is_empty() ) || service.options.keys().any( |key| key != "language" ) { return Err( AgentError::InvalidInput( "Edge语音只支持voice、speed和options.language，未忽略额外参数".into() ) ); }
	let voice = match service.voice.as_deref() { Some( voice ) => voice, None => "zh-CN-XiaoxiaoNeural" };
	if voice.len() > 128 || !voice.chars().all( |character| character.is_ascii_alphanumeric() || character == '-' ) { return Err( AgentError::InvalidInput( "Edge voice须为有效短名称".into() ) ); }
	let inferred = voice.split( '-' ).take( 2 ).collect::< Vec< _ > >().join( "-" ); let language = match service.options.get( "language" ).and_then( Value::as_str ) { Some( value ) => value, None => &inferred };
	if language.len() > 32 || !language.chars().all( |character| character.is_ascii_alphanumeric() || character == '-' ) { return Err( AgentError::InvalidInput( "Edge语言代码无效".into() ) ); }
	kothok_edge_tts::init_tls(); let rate = format!( "{:+.0}%", ( speed - 1.0 ) * 100.0 );
	let request = kothok_edge_tts::EdgeTts.synthesize( text, voice, &rate, language );
	let events = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), result = tokio::time::timeout( Duration::from_secs( 90 ), request ) => match result { Ok( Ok( events ) ) => events, Ok( Err( _ ) ) => return Err( AgentError::Tool( "Edge语音请求失败，没有返回音频".into() ) ), Err( _ ) => return Err( AgentError::Tool( "Edge语音请求超时".into() ) ) } };
	let mut audio = Vec::new(); for event in events { if let kothok_edge_tts::TtsEvent::Audio( bytes ) = event { if audio.len().saturating_add( bytes.len() ) > 16 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "Edge音频超过16MiB".into() ) ); } audio.extend_from_slice( &bytes ); } }
	checked_audio( audio, "mp3" )
}

fn replace_operation( endpoint: &str, operation: &str ) -> String { match endpoint.trim_end_matches( '/' ).rsplit_once( '/' ) { Some( ( base, _ ) ) => format!( "{base}/{operation}" ), None => endpoint.to_string() } }
fn safe_id( value: &Value, field: &str ) -> Result< String, AgentError > { match value[ field ].as_str() { Some( id ) if !id.is_empty() && id.len() <= 200 && id.chars().all( |ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' ) => Ok( id.to_string() ), _ => Err( AgentError::Tool( format!( "任务服务未返回安全{field}" ) ) ) } }
async fn wait_job( id: &str, cancel: &CancellationToken ) -> Result< (), AgentError > { tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Tool( format!( "已停止等待任务{id}，远端可能仍在运行，请勿重复提交" ) ) ), _ = tokio::time::sleep( Duration::from_secs( 2 ) ) => Ok( () ) } }
async fn krea_result( service: &MediaServiceConfig, created: &Value, cancel: &CancellationToken ) -> Result< String, AgentError > {
	let id = match safe_id( created, "job_id" ) { Ok( id ) => id, Err( error ) => return Err( error ) };
	let origin = match reqwest::Url::parse( &service.endpoint ) { Ok( url ) => url.origin().ascii_serialization(), Err( _ ) => return Err( AgentError::Tool( "Krea源无效".into() ) ) };
	for _ in 0..90 {
		let result = match service_json( service, &format!( "{origin}/jobs/{id}" ), None, cancel ).await { Ok( result ) => result, Err( error ) => return Err( error ) };
		if matches!( result[ "status" ].as_str(), Some( "failed" | "cancelled" ) ) { return Err( AgentError::Tool( format!( "Krea任务{id}失败" ) ) ); }
		if result[ "status" ] == "completed" || result.get( "completed_at" ).is_some_and( |value| !value.is_null() ) { return match result[ "result" ][ "urls" ][ 0 ].as_str().or_else( || result[ "result" ][ "url" ].as_str() ) { Some( url ) => Ok( url.into() ), None => Err( AgentError::Tool( "Krea完成但没有图像URL".into() ) ) }; }
		if let Err( error ) = wait_job( &id, cancel ).await { return Err( error ); }
	}
	Err( AgentError::Tool( format!( "Krea任务{id}仍未完成，不要重复提交" ) ) )
}
async fn multipart_images( service: &MediaServiceConfig, endpoint: &str, body: &Value, images: &[ String ], cancel: &CancellationToken ) -> Result< Value, AgentError > {
	let boundary = format!( "hermes-{}", uuid::Uuid::new_v4() );
	let mut bytes = Vec::new();
	if let Some( fields ) = body.as_object() { for ( name, value ) in fields { if !name.chars().all( |ch| ch.is_ascii_alphanumeric() || ch == '_' ) { return Err( AgentError::Tool( "multipart字段名无效".into() ) ); } let text = match value.as_str() { Some( text ) => text.to_string(), None => value.to_string() }; bytes.extend_from_slice( format!( "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{text}\r\n" ).as_bytes() ); } }
	for ( index, image ) in images.iter().enumerate() { let data = match image.split_once( ',' ) { Some( ( _, data ) ) => data, None => return Err( AgentError::Tool( "编辑图像编码无效".into() ) ) }; let raw = match base64::engine::general_purpose::STANDARD.decode( data ) { Ok( raw ) => raw, Err( _ ) => return Err( AgentError::Tool( "编辑图像编码无效".into() ) ) }; bytes.extend_from_slice( format!( "--{boundary}\r\nContent-Disposition: form-data; name=\"image[]\"; filename=\"image-{index}.png\"\r\nContent-Type: image/png\r\n\r\n" ).as_bytes() ); bytes.extend_from_slice( &raw ); bytes.extend_from_slice( b"\r\n" ); }
	bytes.extend_from_slice( format!( "--{boundary}--\r\n" ).as_bytes() );
	let bytes = match service_bytes( service, endpoint, Some( ( format!( "multipart/form-data; boundary={boundary}" ), bytes ) ), cancel ).await { Ok( bytes ) => bytes, Err( error ) => return Err( error ) };
	match serde_json::from_slice( &bytes ) { Ok( value ) => Ok( value ), Err( _ ) => Err( AgentError::Tool( "图像编辑响应不是JSON".into() ) ) }
}
fn checked_audio( bytes: Vec< u8 >, extension: &'static str ) -> Result< ( Vec< u8 >, &'static str ), AgentError > { if bytes.len() < 4 || !( bytes.starts_with( b"ID3" ) || ( bytes[ 0 ] == 0xff && bytes[ 1 ] & 0xe0 == 0xe0 ) ) { return Err( AgentError::Tool( "语音响应不是MP3，未将错误正文保存为音频".into() ) ); } Ok( ( bytes, extension ) ) }
fn pcm_wav( pcm: &[ u8 ] ) -> Vec< u8 > { let mut bytes = Vec::with_capacity( pcm.len() + 44 ); bytes.extend_from_slice( b"RIFF" ); bytes.extend_from_slice( &( pcm.len() as u32 + 36 ).to_le_bytes() ); bytes.extend_from_slice( b"WAVEfmt " ); bytes.extend_from_slice( &16u32.to_le_bytes() ); bytes.extend_from_slice( &1u16.to_le_bytes() ); bytes.extend_from_slice( &1u16.to_le_bytes() ); bytes.extend_from_slice( &24000u32.to_le_bytes() ); bytes.extend_from_slice( &48000u32.to_le_bytes() ); bytes.extend_from_slice( &2u16.to_le_bytes() ); bytes.extend_from_slice( &16u16.to_le_bytes() ); bytes.extend_from_slice( b"data" ); bytes.extend_from_slice( &( pcm.len() as u32 ).to_le_bytes() ); bytes.extend_from_slice( pcm ); bytes }
