//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/media.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:41:17 Mon

use std::{ io::Cursor, path::{ Path, PathBuf }, time::Duration };
use base64::Engine;
use futures_util::StreamExt;
use hermes_core::{ AgentError, ToolCall, ToolOutput, ToolSpec };
use serde::Deserialize;
use serde_json::{ Value, json };
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;
use super::{ files, output, spec };

#[ derive( Clone, Default, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct MediaConfig {
	pub vision: Option< MediaServiceConfig >,
	pub image: Option< MediaServiceConfig >,
	pub speech: Option< MediaServiceConfig >,
	pub local_speech: Option< crate::LocalSpeechConfig >,
	pub video: Option< MediaServiceConfig >,
	pub x_search: Option< MediaServiceConfig >,
	pub ffmpeg: Option< PathBuf >,
	pub tesseract: Option< PathBuf >,
	pub libreoffice: Option< PathBuf >,
	pub pdftoppm: Option< PathBuf >,
}

#[ derive( Clone, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct MediaServiceConfig { pub endpoint: String, pub model: String, pub api_key_env: Option< String >, pub protocol: MediaProtocol, pub voice: Option< String >, #[ serde( default ) ] pub options: serde_json::Map< String, Value > }

#[ derive( Clone, Copy, Deserialize, PartialEq ) ]
#[ serde( rename_all = "snake_case" ) ]
pub enum MediaProtocol { ChatCompletions, OpenaiImage, XaiImage, CodexImage, ChatImage, KreaImage, OpenaiSpeech, ElevenlabsSpeech, MinimaxSpeech, MistralSpeech, GeminiSpeech, XaiSpeech, EdgeSpeech, OpenaiVideo, XaiVideo, FalQueue, XaiResponses }

pub struct MediaTools { pub(super) workspace: PathBuf, pub(super) config: MediaConfig, #[ cfg( feature = "native-speech" ) ] native_speech: Option< crate::native_speech::NativeSpeech > }

impl MediaTools {
	pub fn new( workspace: PathBuf, config: MediaConfig ) -> Result< Self, AgentError > {
		if config.speech.is_some() && config.local_speech.is_some() { return Err( AgentError::InvalidInput( "speech与local_speech只能配置一种，避免隐式网络回退".into() ) ); }
		for service in [ &config.vision, &config.image, &config.speech, &config.video, &config.x_search ].into_iter().flatten() {
			if service.protocol == MediaProtocol::EdgeSpeech && ( service.endpoint.trim_end_matches( '/' ) != "https://speech.platform.bing.com" || service.api_key_env.is_some() ) { return Err( AgentError::InvalidInput( "edge_speech使用固定的https://speech.platform.bing.com服务，不接收API密钥".into() ) ); }
			let url = match reqwest::Url::parse( &service.endpoint ) { Ok( url ) => url, Err( error ) => return Err( AgentError::InvalidInput( format!( "媒体endpoint无效：{error}" ) ) ) };
			if !matches!( url.scheme(), "http" | "https" ) || !url.username().is_empty() || url.password().is_some() || url.query().is_some() { return Err( AgentError::InvalidInput( "媒体endpoint须为HTTP(S)，不允许URL凭据或查询字符串".into() ) ); }
			if service.model.trim().is_empty() { return Err( AgentError::InvalidInput( "媒体服务model不能为空".into() ) ); }
		}
		// 不把原本仅供本地合成的文字改发给云服务。
		#[ cfg( not( feature = "native-speech" ) ) ]
		if config.local_speech.is_some() { return Err( AgentError::InvalidInput( "当前构建未启用 native-speech，请使用完整版或移除 tools.media.local_speech 配置。不会自动切换至在线服务。".into() ) ); }
		#[ cfg( feature = "native-speech" ) ]
		let native_speech = match &config.local_speech { Some( config ) => match crate::native_speech::NativeSpeech::new( config.clone() ) { Ok( value ) => Some( value ), Err( error ) => return Err( error ) }, None => None };
		Ok( Self { workspace, config, #[ cfg( feature = "native-speech" ) ] native_speech } )
	}
	pub async fn shutdown( &self ) -> Result< (), AgentError > {
		#[ cfg( feature = "native-speech" ) ]
		if let Some( native ) = &self.native_speech { return native.shutdown().await; }
		Ok( () )
	}
	pub fn specifications( &self ) -> Vec< ToolSpec > {
		let mut tools = Vec::new();
		if self.config.vision.is_some() { tools.push( spec( "vision_analyze", "从工作区文件、data URL或公开图片URL读取图像，通过用户已配置视觉模型回答问题。region为原图像素[x1,y1,x2,y2]，Rust有界解码裁剪。", json!( { "image_url": { "type": "string" }, "question": { "type": "string" }, "region": { "type": "array", "items": { "type": "integer" }, "minItems": 4, "maxItems": 4 } } ), &[ "image_url", "question" ] ) ); }
		if self.config.image.is_some() { tools.push( spec( "image_generate", "调用显式配置的图像服务生成图片并保存到工作区。模型由配置决定，服务未接受参数时返回失败。", json!( { "prompt": { "type": "string" }, "aspect_ratio": { "type": "string" }, "image_url": { "type": "string" }, "reference_image_urls": { "type": "array", "items": { "type": "string" }, "maxItems": 4 }, "upscale": { "type": "boolean" } } ), &[ "prompt" ] ) ); }
		if self.config.speech.is_some() { tools.push( spec( "text_to_speech", "通过已配置语音服务合成并保存音频，返回文件路径。长文本最多32768字符，按4096字符上限分段；配置ffmpeg可合并。", json!( { "text": { "type": "string" }, "output_path": { "type": "string" }, "speed": { "type": "number", "minimum": 0.25, "maximum": 4 }, "instructions": { "type": "string" } } ), &[ "text" ] ) ); }
		#[ cfg( feature = "native-speech" ) ]
		if self.native_speech.is_some() { tools.push( spec( "text_to_speech", "使用配置的本地Piper、KittenTTS或NeuTTS模型合成WAV，Rust原生推理，不上传文本。最多4096字符；模型短时复用，空闲60秒释放。NeuTTS仅支持speed=1。", json!( { "text": { "type": "string" }, "output_path": { "type": "string" }, "speed": { "type": "number", "minimum": 0.25, "maximum": 4 } } ), &[ "text" ] ) ); }
		if let Some( video ) = &self.config.video {
			tools.push( spec( "video_generate", "通过已配置服务创建视频，Rust轮询有界任务；取消轮询不保证远端已取消。模型由配置决定。", json!( { "prompt": { "type": "string" }, "duration": { "type": "integer", "minimum": 1, "maximum": 30 }, "aspect_ratio": { "type": "string" }, "resolution": { "type": "string" }, "image_url": { "type": "string" }, "reference_image_urls": { "type": "array", "items": { "type": "string" } }, "negative_prompt": { "type": "string" }, "audio": { "type": "boolean" }, "seed": { "type": "integer" } } ), &[ "prompt" ] ) );
			if video.protocol == MediaProtocol::XaiVideo { for name in [ "xai_video_edit", "xai_video_extend" ] { tools.push( spec( name, "通过已配置xAI视频协议编辑或延长公开视频；原请求ID随状态返回，避免因等待超时重复创建。", json!( { "prompt": { "type": "string" }, "video_url": { "type": "string" }, "duration": { "type": "integer" } } ), &[ "prompt", "video_url" ] ) ); } }
		}
		if self.config.ffmpeg.is_some() && self.config.vision.is_some() { tools.push( spec( "video_analyze", "使用已配置ffmpeg提取最多8帧，通过配置的视觉模型分析。仅检查采样帧，不声称读取全部动作或音轨。", json!( { "video_url": { "type": "string" }, "question": { "type": "string" }, "frames": { "type": "integer", "minimum": 1, "maximum": 8 } } ), &[ "video_url", "question" ] ) ); }
		if self.config.tesseract.is_some() { tools.push( spec( "ocr_document", "调用显式配置的原生tesseract读取工作区图片；PDF另需pdftoppm，最多10页。返回识别文字与来源。", json!( { "path": { "type": "string" }, "language": { "type": "string" }, "pages": { "type": "integer", "minimum": 1, "maximum": 10 } } ), &[ "path" ] ) ); }
		if self.config.libreoffice.is_some() { tools.push( spec( "convert_document", "通过显式配置LibreOffice无界面进程转换旧DOC/XLS/PPT/RTF为现代文档，保存后由read_file读取；不更改源文件。", json!( { "path": { "type": "string" } } ), &[ "path" ] ) ); }
		if self.config.x_search.is_some() { tools.push( spec( "x_search", "通过显式配置xAI Responses服务执行X检索，返回服务引用；非通用网页搜索替代。", json!( { "query": { "type": "string" }, "from_date": { "type": "string" }, "to_date": { "type": "string" }, "allowed_x_handles": { "type": "array", "items": { "type": "string" } }, "excluded_x_handles": { "type": "array", "items": { "type": "string" } } } ), &[ "query" ] ) ); }
		tools
	}
	pub async fn execute( &self, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let value = match call.name.as_str() {
			"vision_analyze" => self.vision( &call.arguments, cancel ).await,
			"image_generate" => self.image( &call.arguments, cancel ).await,
			"text_to_speech" => self.speech( &call.arguments, cancel ).await,
			"video_generate" | "xai_video_edit" | "xai_video_extend" => self.video( &call.name, &call.arguments, cancel ).await,
			"video_analyze" => self.video_analyze( &call.arguments, cancel ).await,
			"ocr_document" => self.ocr( &call.arguments, cancel ).await,
			"convert_document" => self.convert( &call.arguments, cancel ).await,
			"x_search" => self.x_search( &call.arguments, cancel ).await,
			_ => Err( AgentError::Tool( "未知媒体工具".into() ) ),
		};
		match value { Ok( value ) => output( &value ), Err( error ) => Err( error ) }
	}
	pub(super) async fn load( &self, source: &str, maximum: usize, cancel: &CancellationToken ) -> Result< Vec< u8 >, AgentError > {
		if source.starts_with( "https://" ) || source.starts_with( "http://" ) { return match super::extended::network::download( source, maximum, cancel ).await { Ok( ( bytes, _ ) ) => Ok( bytes ), Err( error ) => Err( error ) }; }
		if source.starts_with( "data:" ) {
			if source.len() > maximum * 2 { return Err( AgentError::LimitExceeded( "data URL过大".into() ) ); }
			let ( header, data ) = match source.split_once( ',' ) { Some( parts ) if parts.0.ends_with( ";base64" ) => parts, _ => return Err( AgentError::Tool( "仅支持base64 data URL".into() ) ) };
			if !header.starts_with( "data:image/" ) { return Err( AgentError::Tool( "仅接受图片data URL".into() ) ); }
			return match base64::engine::general_purpose::STANDARD.decode( data ) { Ok( bytes ) if bytes.len() <= maximum => Ok( bytes ), Ok( _ ) => Err( AgentError::LimitExceeded( "图像过大".into() ) ), Err( error ) => Err( AgentError::Tool( error.to_string() ) ) };
		}
		let path = match files::existing( &self.workspace, source ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
		let file = match tokio::fs::File::open( path ).await { Ok( file ) => file, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
		let mut bytes = Vec::new();
		let mut reader = file.take( maximum as u64 + 1 );
		let result = tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Cancelled ), result = reader.read_to_end( &mut bytes ) => result };
		if let Err( error ) = result { return Err( AgentError::Tool( error.to_string() ) ); }
		if bytes.len() > maximum { return Err( AgentError::LimitExceeded( format!( "媒体输入超过{maximum}字节" ) ) ); }
		Ok( bytes )
	}
	pub(super) async fn image_data( &self, source: &str, region: Option< Vec< u32 > >, cancel: &CancellationToken ) -> Result< String, AgentError > {
		let bytes = match self.load( source, 16 * 1024 * 1024, cancel ).await { Ok( bytes ) => bytes, Err( error ) => return Err( error ) };
		let worker_cancel = cancel.clone();
		let result = tokio::task::spawn_blocking( move || {
			if worker_cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
			let mut reader = match image::ImageReader::new( Cursor::new( bytes ) ).with_guessed_format() { Ok( reader ) => reader, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
			let mut limits = image::Limits::default();
			limits.max_image_width = Some( 16000 ); limits.max_image_height = Some( 16000 ); limits.max_alloc = Some( 128 * 1024 * 1024 ); reader.limits( limits );
			let mut image = match reader.decode() { Ok( image ) => image, Err( error ) => return Err( AgentError::Tool( format!( "图像解码失败：{error}" ) ) ) };
			if let Some( region ) = region { match region.as_slice() { [ x1, y1, x2, y2 ] if x1 < x2 && y1 < y2 && *x2 <= image.width() && *y2 <= image.height() => image = image.crop_imm( *x1, *y1, x2 - x1, y2 - y1 ), _ => return Err( AgentError::Tool( "region超出原图或顺序无效".into() ) ) } }
			if worker_cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
			let mut bytes = Cursor::new( Vec::new() );
			if let Err( error ) = image.write_to( &mut bytes, image::ImageFormat::Png ) { return Err( AgentError::Tool( error.to_string() ) ); }
			if bytes.get_ref().len() > 16 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "解码图像输出超过16 MiB".into() ) ); }
			Ok( format!( "data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode( bytes.into_inner() ) ) )
		} ).await;
		match result { Ok( result ) => result, Err( error ) => Err( AgentError::Tool( format!( "图像任务失败：{error}" ) ) ) }
	}
	async fn vision( &self, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let service = match &self.config.vision { Some( service ) if service.protocol == MediaProtocol::ChatCompletions => service, _ => return Err( AgentError::Tool( "视觉服务需要chat_completions配置".into() ) ) };
		let source = match required( args, "image_url" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let question = match required( args, "question" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let region = match args.get( "region" ) { Some( value ) if !value.is_null() => match serde_json::from_value::< Vec< u32 > >( value.clone() ) { Ok( region ) => Some( region ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) }, _ => None };
		let data = match self.image_data( source, region, cancel ).await { Ok( data ) => data, Err( error ) => return Err( error ) };
		let body = json!( { "model": service.model, "messages": [ { "role": "user", "content": [ { "type": "text", "text": question }, { "type": "image_url", "image_url": { "url": data } } ] } ], "max_tokens": 2048 } );
		let result = match service_json( service, &service.endpoint, Some( body ), cancel ).await { Ok( result ) => result, Err( error ) => return Err( error ) };
		match result[ "choices" ][ 0 ][ "message" ][ "content" ].as_str() { Some( text ) => Ok( json!( { "analysis": text, "source": source, "usage": result[ "usage" ] } ) ), None => Err( AgentError::Tool( "视觉服务未返回回答".into() ) ) }
	}
	async fn image( &self, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let service = match &self.config.image { Some( service ) => service, None => return Err( AgentError::Tool( "未配置图片服务".into() ) ) };
		let result = match self.image_request( service, args, cancel ).await { Ok( result ) => result, Err( error ) => return Err( error ) };
		let images = match result[ "data" ].as_array() { Some( images ) => images, None => match result[ "images" ].as_array() { Some( images ) => images, None => return Err( AgentError::Tool( "图像服务没有返回data/images".into() ) ) } };
		let mut paths = Vec::new();
		for image in images.iter().take( 4 ) {
			let bytes = if let Some( data ) = image[ "b64_json" ].as_str() { match base64::engine::general_purpose::STANDARD.decode( data ) { Ok( bytes ) if bytes.len() <= 32 * 1024 * 1024 => bytes, Ok( _ ) => return Err( AgentError::LimitExceeded( "生成图片超过32 MiB".into() ) ), Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) } } else if let Some( url ) = image[ "url" ].as_str() { match self.load( url, 32 * 1024 * 1024, cancel ).await { Ok( bytes ) => bytes, Err( error ) => return Err( error ) } } else { return Err( AgentError::Tool( "图像条目没有url/b64_json".into() ) ); };
			let extension = match image::guess_format( &bytes ) { Ok( image::ImageFormat::Jpeg ) => "jpg", Ok( image::ImageFormat::WebP ) => "webp", Ok( image::ImageFormat::Png ) => "png", Ok( _ ) => "img", Err( error ) => return Err( AgentError::Tool( format!( "服务响应不是图像：{error}" ) ) ) };
			match self.save( &bytes, None, extension, cancel ).await { Ok( path ) => paths.push( path ), Err( error ) => return Err( error ) }
		}
		if paths.is_empty() { return Err( AgentError::Tool( "图像服务返回空结果".into() ) ); }
		Ok( json!( { "images": paths, "upscaled": result[ "upscaled" ], "upscale_error": result[ "upscale_error" ] } ) )
	}
	async fn speech( &self, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		#[ cfg( feature = "native-speech" ) ]
		if let Some( native ) = &self.native_speech {
			let text = match required( args, "text" ) { Ok( value ) => value, Err( error ) => return Err( error ) };
			if args.get( "instructions" ).is_some() { return Err( AgentError::InvalidInput( "本地语音模型不接受instructions，未忽略该参数".into() ) ); }
			let speed = match args.get( "speed" ) { Some( value ) => match value.as_f64() { Some( value ) => value as f32, None => return Err( AgentError::InvalidInput( "speed必须是数字".into() ) ) }, None => 1.0 };
			let bytes = match native.synthesize( text, speed, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let path = match self.save( &bytes, args[ "output_path" ].as_str(), "wav", cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			return Ok( json!( { "audio": path, "format": "wav", "complete": true, "local": true } ) );
		}
		let service = match &self.config.speech { Some( service ) => service, None => return Err( AgentError::Tool( "未配置语音服务".into() ) ) };
		let text = match required( args, "text" ) { Ok( text ) if text.chars().count() <= 32_768 => text, Ok( _ ) => return Err( AgentError::LimitExceeded( "语音文本最多32768字符".into() ) ), Err( error ) => return Err( error ) };
		let speed = match args[ "speed" ].as_f64() { Some( speed ) if ( 0.25..=4.0 ).contains( &speed ) => speed, None => 1.0, _ => return Err( AgentError::Tool( "speed为0.25..4".into() ) ) };
		let mut chunks = Vec::new(); let mut chunk = String::new(); let mut count = 0;
		let maximum = if service.protocol == MediaProtocol::EdgeSpeech { 512 } else { 4096 };
		for ch in text.chars() { chunk.push( ch ); count += 1; if count >= maximum * 4 / 5 && matches!( ch, '\n' | '.' | '。' | '!' | '！' | '?' | '？' ) || count >= maximum { chunks.push( std::mem::take( &mut chunk ) ); count = 0; } }
		if !chunk.is_empty() { chunks.push( chunk ); }
		let mut segments = Vec::new();
		for chunk in &chunks { let ( bytes, extension ) = match self.speech_request( service, chunk, speed, args[ "instructions" ].as_str(), cancel ).await { Ok( result ) => result, Err( error ) => return Err( AgentError::Tool( format!( "语音分段失败（已保存{}段）：{error}", segments.len() ) ) ) }; let requested = if chunks.len() == 1 { args[ "output_path" ].as_str() } else { None }; let path = match self.save( &bytes, requested, extension, cancel ).await { Ok( path ) => path, Err( error ) => return Err( error ) }; segments.push( path ); }
		if segments.len() == 1 { return Ok( json!( { "audio": segments[ 0 ], "segments": segments, "complete": true } ) ); }
		if let Some( ffmpeg ) = &self.config.ffmpeg {
			let destination = match args[ "output_path" ].as_str() { Some( path ) => path.to_string(), None => format!( ".hermes-media/{}.mp3", uuid::Uuid::new_v4() ) };
			let output = match files::ensure_parent( &self.workspace, &destination ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
			if output.exists() { return Err( AgentError::Tool( "合并音频目标已存在，未覆盖".into() ) ); }
			let mut argv = vec![ "-nostdin".into(), "-v".into(), "error".into(), "-n".into() ];
			for path in &segments { argv.push( "-i".into() ); argv.push( path.to_string_lossy().into_owned() ); }
			let inputs: String = ( 0..segments.len() ).map( |index| format!( "[{index}:a]" ) ).collect();
			argv.extend( [ "-filter_complex".into(), format!( "{inputs}concat=n={}:v=0:a=1[out]", segments.len() ), "-map".into(), "[out]".into(), output.to_string_lossy().into_owned() ] );
			if let Err( error ) = run_program( ffmpeg, &argv, &self.workspace, 120, cancel ).await { return Err( error ); }
			return Ok( json!( { "audio": output, "segments": segments, "complete": true } ) );
		}
		Ok( json!( { "segments": segments, "complete": true, "combined": false, "notice": "长文本已按顺序完整生成分段；配置ffmpeg可合并为单文件" } ) )
	}
	async fn video( &self, name: &str, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let service = match &self.config.video { Some( service ) => service, None => return Err( AgentError::Tool( "未配置视频服务".into() ) ) };
		if let Err( error ) = required( args, "prompt" ) { return Err( error ); }
		if service.protocol == MediaProtocol::OpenaiVideo { return self.openai_video( service, args, cancel ).await; }
		let mut body = args.clone();
		body[ "model" ] = json!( service.model );
		if service.protocol == MediaProtocol::XaiVideo {
			if let Some( image ) = args[ "image_url" ].as_str() { body.as_object_mut().map( |map| map.remove( "image_url" ) ); body[ "image" ] = json!( { "url": image } ); }
			let mut service = service.clone();
			let base = service.endpoint.trim_end_matches( '/' );
			let operation = match name { "xai_video_edit" => "edits", "xai_video_extend" => "extensions", _ => "generations" };
			service.endpoint = format!( "{base}/{operation}" );
			if name != "video_generate" { let url = match required( args, "video_url" ) { Ok( url ) => url, Err( error ) => return Err( error ) }; body.as_object_mut().map( |map| map.remove( "video_url" ) ); body[ "video" ] = json!( { "url": url } ); }
			let created = match service_json( &service, &service.endpoint, Some( body ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let request = match created[ "request_id" ].as_str() { Some( request ) if request.chars().all( |value| value.is_ascii_alphanumeric() || value == '-' || value == '_' ) => request.to_string(), _ => return Err( AgentError::Tool( "视频服务未返回安全request_id".into() ) ) };
			let base = match service.endpoint.rsplit_once( '/' ) { Some( ( base, _ ) ) => base, None => return Err( AgentError::Tool( "视频endpoint缺少基础路径".into() ) ) };
			for _ in 0..60 {
				let response = match service_json( &service, &format!( "{base}/{request}" ), None, cancel ).await { Ok( response ) => response, Err( error ) => return Err( AgentError::Tool( format!( "任务{request}等待失败：{error}；不要重新提交生成" ) ) ) };
				if response[ "video" ][ "url" ].is_string() { return Ok( json!( { "request_id": request, "video": response[ "video" ], "status": "completed" } ) ); }
				if matches!( response[ "status" ].as_str(), Some( "failed" | "expired" | "cancelled" ) ) { return Err( AgentError::Tool( format!( "视频任务{request}状态{}", response[ "status" ] ) ) ); }
				tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Tool( format!( "已停止等待视频任务{request}，远端可能仍在运行" ) ) ), _ = tokio::time::sleep( Duration::from_secs( 2 ) ) => {} }
			}
			return Ok( json!( { "request_id": request, "status": "pending", "poll_url": format!( "{base}/{request}" ), "warning": "等待期限已到，远端未确认完成，不应重复创建" } ) );
		}
		if service.protocol != MediaProtocol::FalQueue { return Err( AgentError::Tool( "视频服务协议应为xai_video/fal_queue".into() ) ); }
		self.generate( service, body, cancel ).await
	}
	pub(super) async fn generate( &self, service: &MediaServiceConfig, body: Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let created = match service_json( service, &service.endpoint, Some( body ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if service.protocol != MediaProtocol::FalQueue { return Ok( created ); }
		let status = match created[ "status_url" ].as_str() { Some( url ) => url, None => return Err( AgentError::Tool( "FAL未返回status_url".into() ) ) };
		let response_url = match created[ "response_url" ].as_str() { Some( url ) => url, None => return Err( AgentError::Tool( "FAL未返回response_url".into() ) ) };
		for _ in 0..60 {
			let status_value = match service_json( service, status, None, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			if status_value[ "status" ] == "COMPLETED" { return service_json( service, response_url, None, cancel ).await; }
			if matches!( status_value[ "status" ].as_str(), Some( "FAILED" | "CANCELLED" ) ) { return Err( AgentError::Tool( "FAL任务失败或已取消".into() ) ); }
			tokio::select! { biased; _ = cancel.cancelled() => return Err( AgentError::Tool( format!( "已停止等待FAL任务{}，远端可能仍在运行", created[ "request_id" ] ) ) ), _ = tokio::time::sleep( Duration::from_secs( 2 ) ) => {} }
		}
		Err( AgentError::Tool( format!( "FAL任务{}仍未完成，请勿重复提交；状态地址{status}", created[ "request_id" ] ) ) )
	}
	async fn video_analyze( &self, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let executable = match &self.config.ffmpeg { Some( path ) => path, None => return Err( AgentError::Tool( "未配置ffmpeg".into() ) ) };
		let source = match required( args, "video_url" ) { Ok( source ) => source, Err( error ) => return Err( error ) };
		let question = match required( args, "question" ) { Ok( question ) => question, Err( error ) => return Err( error ) };
		let count = match args[ "frames" ].as_u64() { Some( count ) if ( 1..=8 ).contains( &count ) => count, None => 6, _ => return Err( AgentError::Tool( "frames为1..8".into() ) ) };
		let bytes = match self.load( source, 64 * 1024 * 1024, cancel ).await { Ok( bytes ) => bytes, Err( error ) => return Err( error ) };
		let source_path = match self.save( &bytes, None, "mp4", cancel ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
		let directory = self.workspace.join( ".hermes-media" ).join( uuid::Uuid::new_v4().to_string() );
		if let Err( error ) = tokio::fs::create_dir( &directory ).await { return Err( AgentError::Tool( error.to_string() ) ); }
		let pattern = directory.join( "frame-%02d.jpg" );
		let argv = vec![ "-nostdin".into(), "-v".into(), "error".into(), "-i".into(), source_path.to_string_lossy().into_owned(), "-vf".into(), "fps=1/5,scale=1280:-2".into(), "-frames:v".into(), count.to_string(), pattern.to_string_lossy().into_owned() ];
		if let Err( error ) = run_program( executable, &argv, &self.workspace, 60, cancel ).await { return Err( error ); }
		let mut analyses = Vec::new();
		for frame in 1..=count { let path = directory.join( format!( "frame-{frame:02}.jpg" ) ); if !path.exists() { break; } let value = match self.vision( &json!( { "image_url": path, "question": format!( "视频采样帧{frame}（约每5秒一帧）。{question}" ) } ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; analyses.push( value ); }
		if analyses.is_empty() { return Err( AgentError::Tool( "ffmpeg未提取任何帧".into() ) ); }
		Ok( json!( { "frames": analyses, "sample_interval_seconds": 5, "audio_analyzed": false, "coverage": "前40秒内最多8个采样帧" } ) )
	}
	async fn ocr( &self, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let executable = match &self.config.tesseract { Some( path ) => path, None => return Err( AgentError::Tool( "未配置tesseract".into() ) ) };
		let source = match required( args, "path" ) { Ok( source ) => source, Err( error ) => return Err( error ) };
		let path = match files::existing( &self.workspace, source ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
		let language = match args[ "language" ].as_str() { Some( value ) if value.len() <= 100 && value.chars().all( |c| c.is_ascii_alphanumeric() || c == '_' || c == '+' ) => value, None => "eng", _ => return Err( AgentError::Tool( "OCR language无效".into() ) ) };
		let mut images = vec![ path.clone() ];
		if path.extension().is_some_and( |value| value.eq_ignore_ascii_case( "pdf" ) ) {
			let renderer = match &self.config.pdftoppm { Some( renderer ) => renderer, None => return Err( AgentError::Tool( "扫描PDF OCR需要显式配置pdftoppm".into() ) ) };
			let pages = match args[ "pages" ].as_u64() { Some( value ) if ( 1..=10 ).contains( &value ) => value, None => 5, _ => return Err( AgentError::Tool( "OCR pages为1..10".into() ) ) };
			let prefix = match files::ensure_parent( &self.workspace, &format!( ".hermes-media/{}/page", uuid::Uuid::new_v4() ) ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
			if let Err( error ) = run_program( renderer, &[ "-f".into(), "1".into(), "-l".into(), pages.to_string(), "-scale-to".into(), "2400".into(), "-png".into(), path.to_string_lossy().into_owned(), prefix.to_string_lossy().into_owned() ], &self.workspace, 60, cancel ).await { return Err( error ); }
			images.clear();
			let parent = match prefix.parent() { Some( parent ) => parent, None => return Err( AgentError::Tool( "OCR临时目录无效".into() ) ) };
			let mut directory = match tokio::fs::read_dir( parent ).await { Ok( directory ) => directory, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) };
			loop { match directory.next_entry().await { Ok( Some( entry ) ) if images.len() < 10 => images.push( entry.path() ), Ok( Some( _ ) ) | Ok( None ) => break, Err( error ) => return Err( AgentError::Tool( error.to_string() ) ) } }
			images.sort();
		}
		let mut pages = Vec::new();
		for image in images { let text = match run_program( executable, &[ image.to_string_lossy().into_owned(), "stdout".into(), "-l".into(), language.into() ], &self.workspace, 60, cancel ).await { Ok( text ) => text, Err( error ) => return Err( error ) }; pages.push( json!( { "image": image, "text": text } ) ); }
		if pages.is_empty() { return Err( AgentError::Tool( "OCR未取得任何页面".into() ) ); }
		Ok( json!( { "source": source, "pages": pages, "method": "tesseract", "notice": "OCR结果可能误识别，请结合原图核对" } ) )
	}
	async fn convert( &self, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let executable = match &self.config.libreoffice { Some( path ) => path, None => return Err( AgentError::Tool( "未配置LibreOffice".into() ) ) };
		let source = match required( args, "path" ) { Ok( source ) => source, Err( error ) => return Err( error ) };
		let path = match files::existing( &self.workspace, source ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
		let extension = match path.extension().and_then( |value| value.to_str() ) { Some( extension ) => extension.to_ascii_lowercase(), None => String::new() };
		let format = match extension.as_str() { "doc" | "rtf" => "docx", "xls" => "xlsx", "ppt" => "pptx", _ => return Err( AgentError::Tool( "convert_document接受DOC/XLS/PPT/RTF".into() ) ) };
		let destination = match files::ensure_parent( &self.workspace, &format!( ".hermes-media/{}/converted.{format}", uuid::Uuid::new_v4() ) ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
		let directory = match destination.parent() { Some( directory ) => directory, None => return Err( AgentError::Tool( "转换目录无效".into() ) ) };
		let profile = match reqwest::Url::from_directory_path( directory.join( "lo-profile" ) ) { Ok( url ) => url.to_string(), Err( _ ) => return Err( AgentError::Tool( "LibreOffice独立配置路径无效".into() ) ) };
		if let Err( error ) = run_program( executable, &[ format!( "-env:UserInstallation={profile}" ), "--headless".into(), "--nologo".into(), "--nodefault".into(), "--nolockcheck".into(), "--convert-to".into(), format.into(), "--outdir".into(), directory.to_string_lossy().into_owned(), path.to_string_lossy().into_owned() ], &self.workspace, 60, cancel ).await { return Err( error ); }
		let stem = match path.file_stem() { Some( stem ) => stem, None => return Err( AgentError::Tool( "源文件名无效".into() ) ) };
		let converted = directory.join( stem ).with_extension( format );
		if !converted.is_file() { return Err( AgentError::Tool( "LibreOffice未产出目标文档".into() ) ); }
		Ok( json!( { "source": source, "converted_path": converted, "format": format } ) )
	}
	async fn x_search( &self, args: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let service = match &self.config.x_search { Some( service ) if service.protocol == MediaProtocol::XaiResponses => service, _ => return Err( AgentError::Tool( "X搜索需要xai_responses配置".into() ) ) };
		let query = match required( args, "query" ) { Ok( query ) => query, Err( error ) => return Err( error ) };
		let mut tool = json!( { "type": "x_search" } );
		for name in [ "from_date", "to_date", "allowed_x_handles", "excluded_x_handles" ] { if let Some( value ) = args.get( name ) { tool[ name ] = value.clone(); } }
		service_json( service, &service.endpoint, Some( json!( { "model": service.model, "input": query, "tools": [ tool ] } ) ), cancel ).await
	}
	pub(super) async fn save( &self, bytes: &[ u8 ], requested: Option< &str >, extension: &str, cancel: &CancellationToken ) -> Result< PathBuf, AgentError > {
		if bytes.is_empty() { return Err( AgentError::Tool( "媒体服务返回空内容".into() ) ); }
		let relative = match requested { Some( path ) => path.to_string(), None => format!( ".hermes-media/{}.{extension}", uuid::Uuid::new_v4() ) };
		let path = match files::ensure_parent( &self.workspace, &relative ).await { Ok( path ) => path, Err( error ) => return Err( error ) };
		if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
		use tokio::io::AsyncWriteExt;
		let mut file = match tokio::fs::OpenOptions::new().write( true ).create_new( true ).open( &path ).await { Ok( file ) => file, Err( error ) => return Err( AgentError::Tool( format!( "媒体文件创建失败，不覆盖已有文件：{error}" ) ) ) };
		if let Err( error ) = file.write_all( bytes ).await { return Err( AgentError::Tool( error.to_string() ) ); }
		if let Err( error ) = file.sync_all().await { return Err( AgentError::Tool( error.to_string() ) ); }
		Ok( path )
	}
}

pub(super) fn required< 'a >( value: &'a Value, field: &str ) -> Result< &'a str, AgentError > { match value[ field ].as_str() { Some( value ) if !value.trim().is_empty() && value.len() <= 128 * 1024 => Ok( value ), _ => Err( AgentError::Tool( format!( "{field}须为非空字符串且不超过128 KiB" ) ) ) } }

pub(super) async fn service_json( service: &MediaServiceConfig, url: &str, body: Option< Value >, cancel: &CancellationToken ) -> Result< Value, AgentError > { let bytes = match service_request( service, url, body, cancel ).await { Ok( bytes ) => bytes, Err( error ) => return Err( error ) }; match serde_json::from_slice( &bytes ) { Ok( value ) => Ok( value ), Err( _ ) => Err( AgentError::Tool( "媒体服务未返回有效JSON，未输出可能包含凭据的原始响应".into() ) ) } }

pub(super) async fn service_request( service: &MediaServiceConfig, url: &str, body: Option< Value >, cancel: &CancellationToken ) -> Result< Vec< u8 >, AgentError > {
	service_bytes( service, url, body.map( |body| ( "application/json".to_string(), body.to_string().into_bytes() ) ), cancel ).await
}

pub(super) async fn service_bytes( service: &MediaServiceConfig, url: &str, body: Option< ( String, Vec< u8 > ) >, cancel: &CancellationToken ) -> Result< Vec< u8 >, AgentError > {
	let origin = match reqwest::Url::parse( &service.endpoint ) { Ok( url ) => url.origin(), Err( _ ) => return Err( AgentError::Tool( "配置endpoint无效".into() ) ) };
	let url = match reqwest::Url::parse( url ) { Ok( url ) if url.origin() == origin && url.username().is_empty() && url.password().is_none() => url, _ => return Err( AgentError::Tool( "拒绝向配置服务以外的源发送认证请求".into() ) ) };
	let client = match reqwest::Client::builder().redirect( reqwest::redirect::Policy::none() ).timeout( Duration::from_secs( 90 ) ).connect_timeout( Duration::from_secs( 10 ) ).build() { Ok( client ) => client, Err( _ ) => return Err( AgentError::Tool( "创建媒体客户端失败".into() ) ) };
	let mut request = match body { Some( ( content_type, body ) ) => client.post( url ).header( "Content-Type", content_type ).body( body ), None => client.get( url ) };
	if let Some( name ) = &service.api_key_env {
		let key = match std::env::var( name ) { Ok( key ) if !key.trim().is_empty() => key, _ => return Err( AgentError::Tool( format!( "媒体密钥环境变量{name}未设置" ) ) ) };
		request = match service.protocol { MediaProtocol::FalQueue => request.header( "Authorization", format!( "Key {key}" ) ), MediaProtocol::ElevenlabsSpeech => request.header( "xi-api-key", key ), MediaProtocol::GeminiSpeech => request.header( "x-goog-api-key", key ), _ => request.bearer_auth( key ) };
	}
	if service.protocol == MediaProtocol::CodexImage { request = request.header( "x-codex-image-turn-id", uuid::Uuid::new_v4().to_string() ); }
	let work = async {
		let response = match request.send().await { Ok( response ) if response.status().is_success() => response, Ok( response ) => return Err( AgentError::Tool( format!( "媒体服务HTTP{}，不返回凭据或错误正文", response.status().as_u16() ) ) ), Err( _ ) => return Err( AgentError::Tool( "媒体请求失败或超时".into() ) ) };
		if let Some( size ) = response.content_length() && size > 48 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "媒体响应超过48 MiB".into() ) ); }
		let mut bytes = Vec::new();
		let mut stream = response.bytes_stream();
		while let Some( chunk ) = stream.next().await { let chunk = match chunk { Ok( chunk ) => chunk, Err( _ ) => return Err( AgentError::Tool( "媒体响应中断".into() ) ) }; if bytes.len() + chunk.len() > 48 * 1024 * 1024 { return Err( AgentError::LimitExceeded( "媒体响应超过48 MiB".into() ) ); } bytes.extend_from_slice( &chunk ); }
		Ok( bytes )
	};
	tokio::select! { biased; _ = cancel.cancelled() => Err( AgentError::Cancelled ), result = work => result }
}

async fn run_program( executable: &Path, args: &[ String ], workspace: &Path, timeout: u64, cancel: &CancellationToken ) -> Result< String, AgentError > { super::process::run_argv( executable, args, workspace, timeout, cancel ).await }
