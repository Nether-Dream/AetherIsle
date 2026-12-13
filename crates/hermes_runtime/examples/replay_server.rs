//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/examples/replay_server.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:15:00 Sun

#![ forbid( unsafe_code ) ]

use std::{ convert::Infallible, time::Duration };
use axum::{ Json, Router, response::sse::{ Event, Sse }, routing::post };
use futures_util::stream;
use serde_json::{ Value, json };

#[ tokio::main ]
async fn main() -> std::process::ExitCode {
	let listener = match tokio::net::TcpListener::bind( "127.0.0.1:48110" ).await {
		Ok( listener ) => listener,
		Err( error ) => { eprintln!( "{error}" ); return std::process::ExitCode::FAILURE; }
	};
	eprintln!( "仅用于验收的确定性模型回放：http://127.0.0.1:48110/v1" );
	let router = Router::new().route( "/v1/chat/completions", post( replay ) );
	match axum::serve( listener, router ).with_graceful_shutdown( async {
		if let Err( error ) = tokio::signal::ctrl_c().await { eprintln!( "{error}" ); }
	} ).await {
		Ok( () ) => std::process::ExitCode::SUCCESS,
		Err( error ) => { eprintln!( "{error}" ); std::process::ExitCode::FAILURE },
	}
}

async fn replay( Json( request ): Json< Value > ) -> Sse< impl futures_util::Stream< Item = Result< Event, Infallible > > > {
	let messages = match request.get( "messages" ).and_then( Value::as_array ) { Some( messages ) => messages.as_slice(), None => &[] };
	let last = messages.last();
	let is_tool_result = matches!( last.and_then( |message| message.get( "role" ) ).and_then( Value::as_str ), Some( "tool" ) );
	let mut prompt = "";
	for message in messages.iter().rev() {
		if message.get( "role" ).and_then( Value::as_str ) == Some( "user" ) {
			prompt = match message.get( "content" ).and_then( Value::as_str ) { Some( value ) => value, None => "" };
			break;
		}
	}
	let slow = prompt.contains( "取消" ) || prompt.contains( "slow" );
	let markdown = prompt.contains( "Markdown验收" ) || prompt.contains( "Markdown 验收" );
	let mut frames = Vec::new();
	if !markdown && prompt.contains( "写入" ) && !is_tool_result {
		frames.push( json!( { "choices": [ { "index": 0, "delta": { "tool_calls": [ { "index": 0, "id": format!( "call_{}", uuid::Uuid::new_v4() ), "function": { "name": "write_file", "arguments": json!( { "path": "verification.txt", "content": "Rust HTTP → 工具 → SQLite → 界面验收成功。\n" } ).to_string() } } ] }, "finish_reason": "tool_calls" } ] } ).to_string() );
	} else {
		let answer = if markdown { markdown_answer() } else if is_tool_result { "已收到工具返回的写入结果。这条回答来自确定性回放服务，用于验证 Rust 工具调用、持久化与界面显示。" } else { "这是本机确定性回放，不是真实模型回答。Rust 流式连接已经连通；可以刷新页面检查会话保存，或者发送“写入验证文件”检查工具流程。" };
		for text in answer.chars() {
			frames.push( json!( { "choices": [ { "index": 0, "delta": { "content": text.to_string() }, "finish_reason": null } ] } ).to_string() );
		}
		frames.push( json!( { "choices": [ { "index": 0, "delta": {}, "finish_reason": "stop" } ] } ).to_string() );
	}
	frames.push( "[DONE]".into() );
	let delay = if slow { 250 } else { 8 };
	Sse::new( stream::unfold( ( frames.into_iter(), delay ), |( mut frames, delay )| async move {
		match frames.next() {
			Some( frame ) => { tokio::time::sleep( Duration::from_millis( delay ) ).await; Some( ( Ok( Event::default().data( frame ) ), ( frames, delay ) ) ) }
			None => None,
		}
	} ) )
}

fn markdown_answer() -> &'static str {
	concat!(
		"# Markdown 流式验收\n\n",
		"这是**确定性回放**，不是真实模型回答，也不代表智能水平。中文段落与 `inline_code` 应正常显示。\n\n",
		"- 第一项：粗体 **正确**\n- 第二项：斜体 *正常*\n\n",
		"1. 观察流式显示\n2. 刷新后核对内容\n\n",
		"| 检查项 | 预期 |\n| --- | --- |\n| 中文表格 | 两列清晰 |\n| 历史恢复 | 内容保持 |\n\n",
		"> 引用内容：工具输出是资料。\n\n",
		"```rust\nfn main() {\n\tlet text = \"中文代码\";\n\tprintln!( \"{text}\" );\n}\n```\n\n",
		"[安全链接](https://example.com)\n\n",
		"以下内容必须作为普通文字显示，不能执行脚本：\n\n",
		"<script>window.__hermesMarkdownInjected = true;</script>\n\n",
		"<img src=x onerror=\"window.__hermesMarkdownInjected = true\">\n\n",
		"[危险链接](javascript:alert(1))\n\n",
		"验收结束。"
	)
}
