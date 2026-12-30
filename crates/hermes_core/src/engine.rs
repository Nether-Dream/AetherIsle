//! ::  Project Path  ->  HermesAgent :: crates/hermes_core/src/engine.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:55:00 Sun

use std::{ collections::HashSet, sync::Arc, time::Duration };
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use crate::{ AgentError, AgentEvent, ContextProvider, Message, ModelProvider, ModelResponse, SessionId, SessionStore, ToolCall, ToolExecutor, ToolOutput, TurnId, TurnOutcome, TurnStatus, render_blocks };
use crate::{ CompressionOptions, CompressionStore, ContextCompressor, compression::Compression };
use crate::{ SessionEndReason, SessionLifecycle, lifecycle::EngineSessions };

#[ path = "engine_model.rs" ]
mod model;
pub use model::EngineModel;
use model::ModelRegistry;

type PreparedRequest = ( Vec< Message >, Option< Box< dyn crate::RequestObserver > > );

#[ derive( Debug, Clone ) ]
pub struct EngineOptions {
	pub system_prompt: String,
	pub max_tool_rounds: usize,
}

impl Default for EngineOptions {
	fn default() -> Self {
		// 身份和提示由档案或运行时提供。未指定时引擎本身不追加任何身份。
		Self { system_prompt: String::new(), max_tool_rounds: 32 }
	}
}

pub struct Engine {
	models: ModelRegistry,
	tools: Option< Arc< dyn ToolExecutor > >,
	store: Arc< dyn SessionStore >,
	lifecycle: Option< Arc< dyn SessionLifecycle > >,
	sessions: EngineSessions,
}

impl Engine {
	pub async fn shutdown( &self ) -> Result< (), AgentError > {
		let sessions = match self.sessions.stop() { Ok( sessions ) => sessions, Err( error ) => return Err( error ) };
		let mut failures = Vec::new();
		for session in sessions { if let Err( error ) = self.close_session( session, SessionEndReason::Shutdown ).await { failures.push( error.to_string() ); } }
		if let Err( error ) = self.models.release( None ).await { failures.push( error.to_string() ); }
		if let Some( tools ) = &self.tools && let Err( error ) = tools.shutdown().await { failures.push( error.to_string() ); }
		if failures.is_empty() { Ok( () ) } else { Err( AgentError::Storage( failures.join( "；" ) ) ) }
	}

	pub fn with_lifecycle( mut self, lifecycle: Arc< dyn SessionLifecycle > ) -> Self { self.lifecycle = Some( lifecycle ); self }

	pub async fn close_session( &self, session: SessionId, reason: SessionEndReason ) -> Result< (), AgentError > {
		let _guard = match self.sessions.enter( session, true ) { Ok( guard ) => guard, Err( error ) => return Err( error ) };
		let result = match self.store.load_messages( session ).await {
			Ok( messages ) => match &self.lifecycle { Some( lifecycle ) => lifecycle.session_end( session, &messages, reason ).await, None => Ok( () ) },
			Err( error ) => Err( error ),
		};
		let tools_release = match &self.tools { Some( tools ) => tools.release_session( session ).await, None => Ok( () ) };
		let model_release = self.models.release( Some( session ) ).await;
		let released = match ( tools_release, model_release ) { ( Ok( () ), Ok( () ) ) => Ok( () ), ( Err( error ), Ok( () ) ) | ( Ok( () ), Err( error ) ) => Err( error ), ( Err( tools ), Err( model ) ) => Err( AgentError::Tool( format!( "工具清理：{tools}；模型连接清理：{model}" ) ) ) };
		match ( result, released ) {
			( Ok( () ), Ok( () ) ) => self.sessions.closed( session ),
			( Err( error ), Ok( () ) ) | ( Ok( () ), Err( error ) ) => Err( error ),
			( Err( error ), Err( release ) ) => Err( AgentError::Storage( format!( "{error}；会话资源释放失败：{release}" ) ) ),
		}
	}

	pub async fn notifications( &self, session: SessionId ) -> Result< Vec< serde_json::Value >, AgentError > { match &self.tools { Some( tools ) => tools.notifications( session ).await, None => Ok( Vec::new() ) } }
	pub fn tool_specifications( &self ) -> Vec< crate::ToolSpec > { match &self.tools { Some( tools ) => tools.specifications(), None => Vec::new() } }

	pub fn session_tools( &self, session: SessionId ) -> Vec< crate::ToolSpec > { match &self.tools { Some( tools ) => tools.specifications_for( session ), None => Vec::new() } }

	pub fn with_tools( mut self, tools: Arc< dyn ToolExecutor > ) -> Self { self.tools = Some( tools ); self }

	pub async fn execute_tool( &self, session: SessionId, call: &ToolCall, cancel: &CancellationToken ) -> Result< ToolOutput, AgentError > {
		let _guard = match self.sessions.enter( session, false ) { Ok( guard ) => guard, Err( error ) => return Err( error ) };
		if !self.session_tools( session ).iter().any( |specification| specification.name == call.name ) { return Err( AgentError::NotFound( "工具未启用".into() ) ); }
		if let Err( error ) = self.store.load_messages( session ).await { return Err( error ); }
		if let Err( error ) = self.sessions.touch( session ) { return Err( error ); }
		match &self.tools { Some( tools ) => tools.execute( session, call, cancel ).await, None => Err( AgentError::NotFound( "工具未启用".into() ) ) }
	}

	pub async fn inspect_context( &self, session: SessionId ) -> Result< serde_json::Value, AgentError > {
		let model = match self.models.snapshot() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let messages = match self.store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
		let ( prefix, _ ) = match model.context_prefix( session, &messages, &CancellationToken::new() ).await { Ok( prefix ) => prefix, Err( error ) => return Err( error ) };
		let mut request = prefix.clone(); request.extend_from_slice( &messages );
		let tools = self.session_tools( session );
		let raw_estimate = match crate::compression::estimate_request( &request, &tools ) { Ok( count ) => count, Err( error ) => return Err( error ) };
		let ( checkpoint, budget, threshold ) = match &model.compression {
			Some( compression ) => {
				let checkpoint = match compression.store.load_checkpoint( session ).await { Ok( checkpoint ) => checkpoint, Err( error ) => return Err( error ) };
				( checkpoint, Some( compression.options.max_estimated_tokens ), Some( compression.options.trigger_estimated_tokens ) )
			},
			None => ( None, None, None ),
		};
		Ok( serde_json::json!( { "messages": messages.len(), "raw_estimated_tokens": raw_estimate, "budget": budget, "trigger": threshold, "checkpoint": checkpoint, "system_messages": prefix, "tool_count": tools.len(), "estimate_notice": "本地保守估算，不是服务端用量；原文估算尚未扣除摘要覆盖部分。" } ) )
	}

	pub async fn compact( &self, session: SessionId, cancel: &CancellationToken ) -> Result< serde_json::Value, AgentError > {
		let _guard = match self.sessions.enter( session, false ) { Ok( guard ) => guard, Err( error ) => return Err( error ) };
		let model = match self.models.snapshot() { Ok( value ) => value, Err( error ) => return Err( error ) };
		let Some( compression ) = &model.compression else { return Err( AgentError::InvalidInput( "当前配置未启用上下文压缩".into() ) ); };
		let messages = match self.store.load_messages( session ).await { Ok( messages ) => messages, Err( error ) => return Err( error ) };
		let ( prefix, _ ) = match model.context_prefix( session, &messages, cancel ).await { Ok( prefix ) => prefix, Err( error ) => return Err( error ) };
		let view = match compression.compact( session, &messages, &prefix, &self.session_tools( session ), cancel ).await { Ok( view ) => view, Err( error ) => return Err( error ) };
		let checkpoint = match compression.store.load_checkpoint( session ).await { Ok( checkpoint ) => checkpoint, Err( error ) => return Err( error ) };
		Ok( serde_json::json!( { "checkpoint": checkpoint, "retained_messages": messages.len(), "request_messages": view.len() } ) )
	}

	pub fn new( provider: Arc< dyn ModelProvider >, tools: Arc< dyn ToolExecutor >, store: Arc< dyn SessionStore >, options: EngineOptions ) -> Self {
		Self { tools: Some( tools ), ..Self::text( provider, store, options ) }
	}

	// ND-Astralan：纯文本引擎无需构造占位工具执行器。扩展仍可独立提供上下文。
	pub fn text( provider: Arc< dyn ModelProvider >, store: Arc< dyn SessionStore >, options: EngineOptions ) -> Self {
		Self::text_model( EngineModel::new( provider, options ), store )
	}

	// ND-Astralan · 初次打开和运行中切换共用同一份模型装配。
	pub fn text_model( model: EngineModel, store: Arc< dyn SessionStore > ) -> Self {
		Self { models: ModelRegistry::new( model ), tools: None, store, lifecycle: None, sessions: EngineSessions::default() }
	}

	// ND-Astralan · 临时选择模型时只隔离模型配置，继续共用会话互斥、存储和工具。
	// 调用者只在主引擎上执行 shutdown，避免关闭其它会话共用的工具。
	pub fn for_model( &self, model: EngineModel ) -> Self {
		Self {
			models: ModelRegistry::new( model ), tools: self.tools.clone(), store: self.store.clone(),
			lifecycle: self.lifecycle.clone(), sessions: self.sessions.clone(),
		}
	}

	pub fn with_context_provider( mut self, context: Arc< dyn ContextProvider > ) -> Self {
		self.models.initial_mut().context = Some( context );
		self
	}

	pub fn with_compression( mut self, compressor: Arc< dyn ContextCompressor >, store: Arc< dyn CompressionStore >, options: CompressionOptions ) -> Result< Self, AgentError > {
		if let Err( error ) = options.validate() { return Err( error ); }
		self.models.initial_mut().compression = Some( Compression { compressor, store, options } );
		Ok( self )
	}

	pub async fn run_turn( &self, session: SessionId, input: &str, events: mpsc::Sender< AgentEvent >, cancel: CancellationToken ) -> Result< TurnOutcome, AgentError > {
		self.run_rich_turn( session, input, &[], events, cancel ).await
	}

	pub fn validate_input( &self, input: &str, attachments: &[ crate::InputAttachment ] ) -> Result< (), AgentError > {
		match self.models.snapshot() { Ok( model ) => model.validate_input( input, attachments ), Err( error ) => Err( error ) }
	}

	pub async fn run_rich_turn( &self, session: SessionId, input: &str, attachments: &[ crate::InputAttachment ], events: mpsc::Sender< AgentEvent >, cancel: CancellationToken ) -> Result< TurnOutcome, AgentError > {
		self.run_input( session, input, attachments, None, events, cancel ).await
	}

	pub async fn run_input( &self, session: SessionId, input: &str, attachments: &[ crate::InputAttachment ], draft: Option< uuid::Uuid >, events: mpsc::Sender< AgentEvent >, cancel: CancellationToken ) -> Result< TurnOutcome, AgentError > {
		let turn = TurnId::new();
		let _guard = match self.sessions.enter( session, false ) {
			Ok( guard ) => guard,
			Err( error ) => { publish_terminal( &events, AgentEvent::Failed { session_id: session, turn_id: turn, message: error.to_string() } ).await; return Err( error ); },
		};
		let model = match self.models.snapshot() { Ok( value ) => value, Err( error ) => { publish_terminal( &events, AgentEvent::Failed { session_id: session, turn_id: turn, message: error.to_string() } ).await; return Err( error ); } };
		if let Err( error ) = model.validate_input( input, attachments ) {
			publish_terminal( &events, AgentEvent::Failed { session_id: session, turn_id: turn, message: error.to_string() } ).await;
			return Err( error );
		}
		if cancel.is_cancelled() {
			publish_terminal( &events, AgentEvent::Cancelled { session_id: session, turn_id: turn } ).await;
			return Err( AgentError::Cancelled );
		}
		let mut messages = match self.store.begin_input( session, turn, input, attachments, draft ).await {
			Ok( messages ) => messages,
			Err( error ) => {
				publish_terminal( &events, AgentEvent::Failed { session_id: session, turn_id: turn, message: error.to_string() } ).await;
				return Err( error );
			}
		};
		self.run_started( &model, session, turn, &mut messages, &events, &cancel ).await
	}

	pub async fn run_queued_turn( &self, session: SessionId, queue_id: &str, events: mpsc::Sender< AgentEvent >, cancel: CancellationToken ) -> Result< TurnOutcome, AgentError > {
		let turn = TurnId::new();
		let model = match self.models.snapshot() { Ok( value ) => value, Err( error ) => { publish_terminal( &events, AgentEvent::Failed { session_id: session, turn_id: turn, message: error.to_string() } ).await; return Err( error ); } };
		let _guard = match self.sessions.enter( session, false ) { Ok( value ) => value, Err( error ) => { publish_terminal( &events, AgentEvent::Failed { session_id: session, turn_id: turn, message: error.to_string() } ).await; return Err( error ); } };
		let prepare = async {
			let input = match self.store.queued_input( session, queue_id ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
			let ( text, attachments ) = match &input { Message::User { content } => ( content.as_str(), &[] as &[ crate::InputAttachment ] ), Message::UserRich { content, attachments } => ( content.as_str(), attachments.as_slice() ), _ => return Err( AgentError::InvalidInput( "排队输入不是用户消息".into() ) ) };
			if let Err( error ) = model.validate_input( text, attachments ) { return Err( error ); }
			if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
			self.store.begin_queued_turn( session, turn, queue_id, &input ).await
		}.await;
		let mut messages = match prepare { Ok( value ) => value, Err( error ) => { let terminal = match error { AgentError::Cancelled => AgentEvent::Cancelled { session_id: session, turn_id: turn }, _ => AgentEvent::Failed { session_id: session, turn_id: turn, message: error.to_string() } }; publish_terminal( &events, terminal ).await; return Err( error ); } };
		self.run_started( &model, session, turn, &mut messages, &events, &cancel ).await
	}

	#[ allow( clippy::too_many_arguments ) ]
	async fn run_started( &self, model: &EngineModel, session: SessionId, turn: TurnId, messages: &mut Vec< Message >, events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken ) -> Result< TurnOutcome, AgentError > {
		let result = match self.sessions.touch( session ) {
			Ok( () ) => match publish( events, AgentEvent::Started { session_id: session, turn_id: turn }, cancel ).await { Ok( () ) => self.run_active( model, session, turn, messages, events, cancel ).await, Err( error ) => Err( error ) },
			Err( error ) => Err( error ),
		};
		let status = match &result {
			Ok( _ ) => TurnStatus::Completed,
			Err( AgentError::Cancelled ) => TurnStatus::Cancelled,
			Err( _ ) => TurnStatus::Failed,
		};
		let result = match self.store.finish_turn( session, turn, status ).await {
			Ok( () ) => result,
			Err( finish_error ) => {
				let reason = match result {
					Ok( _ ) => format!( "回合终态未提交：{finish_error}" ),
					Err( error ) => format!( "{error}；回合终态未提交：{finish_error}" ),
				};
				Err( AgentError::Storage( reason ) )
			}
		};
		let terminal = match &result {
			Ok( outcome ) => AgentEvent::Completed { session_id: session, turn_id: turn, text: outcome.text.clone() },
			Err( AgentError::Cancelled ) => AgentEvent::Cancelled { session_id: session, turn_id: turn },
			Err( error ) => AgentEvent::Failed { session_id: session, turn_id: turn, message: error.to_string() },
		};
		publish_terminal( events, terminal ).await;
		result
	}

	#[ allow( clippy::too_many_arguments ) ]
	async fn run_active( &self, model: &EngineModel, session: SessionId, turn: TurnId, messages: &mut Vec< Message >, events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken ) -> Result< TurnOutcome, AgentError > {
		let specs = self.session_tools( session );
		let mut calls_seen: HashSet< String > = messages.iter().flat_map( |message| {
			match message {
				Message::Assistant { tool_calls, .. } | Message::AssistantRich { tool_calls, .. } => tool_calls.iter().map( |call| call.id.clone() ).collect::< Vec< _ > >(),
				_ => Vec::new(),
			}
		} ).collect();
		let mut tool_rounds = 0;
		let mut steering_rounds = 0;
		loop {
			if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
			if steering_rounds < 16 && let Some( additional ) = self.steering( session, turn, messages, events, cancel ).await { match additional { Ok( () ) => steering_rounds += 1, Err( error ) => return Err( error ) } }
			let prepared = {
				let preparation = model.request_messages( session, messages, &specs, cancel );
				tokio::pin!( preparation );
				tokio::select! {
					biased;
					_ = cancel.cancelled() => preparation.await,
					_ = events.closed() => { cancel.cancel(); preparation.await },
					result = &mut preparation => result,
				}
			};
			let ( mut request_messages, mut observer ) = match prepared {
				Ok( request ) => request,
				Err( error ) => return Err( error ),
			};
			let mut recovered_context = false;
			let response = loop {
				// 首次请求及超窗重试都从本轮副本展开，原始历史仍可导出和恢复。
				model::expand_text_files( &mut request_messages );
				let usage = crate::UsageCapture::default();
				let response = tokio::select! {
					biased;
					_ = cancel.cancelled() => Err( AgentError::Cancelled ),
					_ = events.closed() => { cancel.cancel(); Err( AgentError::Cancelled ) }
					response = model.provider.complete_for_session( session, Some( turn ), &request_messages, &specs, events, cancel, &usage ) => {
						if let Some( observer ) = &observer {
							let outcome = match &response {
								Ok( _ ) => crate::AdapterOutcome::Returned,
								Err( AgentError::ContextWindowExceeded ) => crate::AdapterOutcome::ContextExceeded,
								Err( AgentError::Cancelled ) => crate::AdapterOutcome::Cancelled,
								Err( _ ) => crate::AdapterOutcome::Failed,
							};
							let estimate = crate::compression::estimate_request( &request_messages, &specs ).ok();
							// 辅助诊断失败不重发请求，避免重复计费或重复执行工具。
							if observer.observe( turn, &request_messages, estimate, recovered_context, outcome ).await.is_err() {
								eprintln!( "请求诊断未保存，本次响应仍将正常处理" );
							}
						}
						response
					},
				};
				match usage.snapshot() {
					Ok( Some( usage ) ) => {
						if let Err( error ) = self.store.record_usage( session, turn, &usage ).await { return Err( error ); }
						if !cancel.is_cancelled() && !events.is_closed() && let Err( error ) = publish( events, AgentEvent::Usage { usage }, cancel ).await { return Err( error ); }
					},
					Ok( None ) => {},
					Err( error ) => return Err( error ),
				}
				if matches!( response, Err( AgentError::ContextWindowExceeded ) ) && !recovered_context && let Some( compression ) = &model.compression {
					let ( prefix, next_observer ) = match model.context_prefix( session, messages, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
					let compacted = match compression.compact( session, messages, &prefix, &specs, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
					let before = match crate::compression::estimate_request( &request_messages, &specs ) { Ok( value ) => value, Err( error ) => return Err( error ) }; let after = match crate::compression::estimate_request( &compacted, &specs ) { Ok( value ) => value, Err( error ) => return Err( error ) };
					if after >= before { return Err( AgentError::ContextWindowExceeded ); }
					observer = next_observer; request_messages = compacted; recovered_context = true; continue;
				}
				break response;
			};
			let response = match response {
				Ok( response ) => response,
				Err( error ) => return Err( error ),
			};
			if cancel.is_cancelled() { return Err( AgentError::Cancelled ); }
			if self.tools.is_none() && !response.tool_calls.is_empty() { return Err( AgentError::Provider( "当前未挂载工具，模型却返回了工具调用".into() ) ); }
			if let Err( error ) = validate_response( &response, &calls_seen ) { return Err( error ); }
			if !response.tool_calls.is_empty() && tool_rounds >= model.options.max_tool_rounds { return Err( AgentError::LimitExceeded( format!( "工具循环最多 {} 轮", model.options.max_tool_rounds ) ) ); }
			let assistant = if response.reasoning.is_empty() { Message::Assistant { content: response.content.clone(), tool_calls: response.tool_calls.clone() } } else { Message::AssistantRich { content: response.content.clone(), tool_calls: response.tool_calls.clone(), reasoning: response.reasoning.clone() } };
			if let Err( error ) = self.store.append_messages( session, turn, std::slice::from_ref( &assistant ) ).await { return Err( error ); }
			messages.push( assistant );
			if response.tool_calls.is_empty() {
				if steering_rounds < 16 && let Some( additional ) = self.steering( session, turn, messages, events, cancel ).await { match additional { Ok( () ) => { steering_rounds += 1; continue; }, Err( error ) => return Err( error ) } }
				return Ok( TurnOutcome { session_id: session, turn_id: turn, text: response.content } );
			}
			for call in &response.tool_calls { calls_seen.insert( call.id.clone() ); }
			tool_rounds += 1;
			for ( index, call ) in response.tool_calls.iter().enumerate() {
				if cancel.is_cancelled() {
					return self.interrupt_pending( session, turn, &response.tool_calls[ index.. ], messages ).await;
				}
				if let Err( error ) = publish( events, AgentEvent::ToolStarted { call: call.clone() }, cancel ).await {
					return match self.interrupt_pending( session, turn, &response.tool_calls[ index.. ], messages ).await {
						Err( AgentError::Cancelled ) => Err( error ),
						result => result,
					};
				}
				if cancel.is_cancelled() { return self.interrupt_pending( session, turn, &response.tool_calls[ index.. ], messages ).await; }
				let Some( tools ) = &self.tools else { return Err( AgentError::Tool( "工具未挂载".into() ) ); };
				let execution = tools.execute( session, call, cancel );
				tokio::pin!( execution );
				let execution = tokio::select! {
					biased;
					result = &mut execution => result,
					_ = cancel.cancelled() => execution.await,
					_ = events.closed() => { cancel.cancel(); execution.await }
				};
				let output = match execution {
					Ok( output ) => output,
					Err( AgentError::Cancelled ) => return self.interrupt_pending( session, turn, &response.tool_calls[ index.. ], messages ).await,
					Err( AgentError::Storage( error ) ) => return Err( AgentError::Storage( error ) ),
					Err( error ) => ToolOutput { content: error.to_string(), is_error: true },
				};
				let message = Message::Tool { tool_call_id: call.id.clone(), name: call.name.clone(), content: output.content.clone(), is_error: output.is_error };
				if let Err( error ) = self.store.append_messages( session, turn, std::slice::from_ref( &message ) ).await { return Err( error ); }
				messages.push( message );
				if let Err( error ) = publish( events, AgentEvent::ToolFinished { call_id: call.id.clone(), name: call.name.clone(), output }, cancel ).await {
					return match self.interrupt_pending( session, turn, &response.tool_calls[ index + 1.. ], messages ).await {
						Err( AgentError::Cancelled ) => Err( error ),
						result => result,
					};
				}
			}
		}
	}

	async fn steering( &self, session: SessionId, turn: TurnId, messages: &mut Vec< Message >, events: &mpsc::Sender< AgentEvent >, cancel: &CancellationToken ) -> Option< Result< (), AgentError > > {
		let incoming = match self.store.take_steering( session, turn ).await { Ok( incoming ) if incoming.is_empty() => return None, Ok( incoming ) => incoming, Err( error ) => return Some( Err( error ) ) };
		for message in incoming { messages.push( message.clone() ); if let Err( error ) = publish( events, AgentEvent::InputApplied { message }, cancel ).await { return Some( Err( error ) ); } }
		Some( Ok( () ) )
	}

	async fn interrupt_pending( &self, session: SessionId, turn: TurnId, pending: &[ ToolCall ], messages: &mut Vec< Message > ) -> Result< TurnOutcome, AgentError > {
		let interrupted: Vec< Message > = pending.iter().map( |call| Message::Tool {
			tool_call_id: call.id.clone(), name: call.name.clone(), content: "回合已中断；此工具没有已提交的完成结果，可能尚未执行或执行状态未知。不会自动重新执行。".to_owned(), is_error: true,
		} ).collect();
		if !interrupted.is_empty() {
			if let Err( error ) = self.store.append_messages( session, turn, &interrupted ).await { return Err( error ); }
			messages.extend( interrupted );
		}
		Err( AgentError::Cancelled )
	}
}

impl EngineModel {
	async fn request_messages( &self, session: SessionId, messages: &[ Message ], tools: &[ crate::ToolSpec ], cancel: &CancellationToken ) -> Result< PreparedRequest, AgentError > {
		let ( mut request, observer ) = match self.context_prefix( session, messages, cancel ).await { Ok( request ) => request, Err( error ) => return Err( error ) };
		if let Some( compression ) = &self.compression { return match compression.prepare( session, messages, &request, tools, cancel ).await {
			Ok( prepared ) => Ok( ( prepared, observer ) ),
			Err( error ) => Err( error ),
		}; }
		request.extend_from_slice( messages );
		Ok( ( request, observer ) )
	}

	async fn context_prefix( &self, session: SessionId, messages: &[ Message ], cancel: &CancellationToken ) -> Result< PreparedRequest, AgentError > {
		let mut request = Vec::with_capacity( messages.len() + 2 );
		let mut observer = None;
		if !self.options.system_prompt.trim().is_empty() { request.push( Message::System { content: self.options.system_prompt.clone() } ); }
		if let Some( context ) = &self.context {
			let blocks = tokio::select! {
				biased;
				_ = cancel.cancelled() => return Err( AgentError::Cancelled ),
				result = context.prepare_context( session, messages ) => result,
			};
			match blocks {
				Ok( crate::PreparedContext { blocks, observer: receipt } ) => {
					observer = receipt;
					let content = render_blocks( &blocks );
					if !content.is_empty() { request.push( Message::System { content } ); }
				}
				Err( error ) => return Err( error ),
			}
		}
		Ok( ( request, observer ) )
	}

}

fn validate_response( response: &ModelResponse, previous: &HashSet< String > ) -> Result< (), AgentError > {
	if response.content.is_empty() && response.tool_calls.is_empty() { return Err( AgentError::Provider( "模型返回了空响应".to_owned() ) ); }
	if response.tool_calls.len() > 128 { return Err( AgentError::LimitExceeded( "单次模型响应最多 128 个工具调用".to_owned() ) ); }
	let mut current = HashSet::new();
	for call in &response.tool_calls {
		if call.id.trim().is_empty() || call.name.trim().is_empty() { return Err( AgentError::Provider( "工具调用的 ID 和名称不能为空".to_owned() ) ); }
		if previous.contains( &call.id ) || !current.insert( &call.id ) { return Err( AgentError::Provider( format!( "重复工具调用 ID：{}", call.id ) ) ); }
	}
	Ok( () )
}

async fn publish( events: &mpsc::Sender< AgentEvent >, event: AgentEvent, cancel: &CancellationToken ) -> Result< (), AgentError > {
	tokio::select! {
		biased;
		_ = cancel.cancelled() => Err( AgentError::Cancelled ),
		result = events.send( event ) => match result {
			Ok( () ) => Ok( () ),
			Err( _ ) => { cancel.cancel(); Err( AgentError::Cancelled ) }
		},
	}
}

async fn publish_terminal( events: &mpsc::Sender< AgentEvent >, event: AgentEvent ) {
	match tokio::time::timeout( Duration::from_secs( 1 ), events.send( event ) ).await {
		Ok( Ok( () ) ) | Ok( Err( _ ) ) | Err( _ ) => {}
	}
}
