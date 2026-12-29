/*
Project Path  ->  HermesAgent :: crates/app/tests/web_markdown.test.cjs :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-25 23:00:00 Sun
*/
"use strict";

const test = require( "node:test" );
const assert = require( "node:assert/strict" );
const fs = require( "node:fs" );
const path = require( "node:path" );
const vm = require( "node:vm" );
const { parseHTML } = require( "linkedom" );
const markdownit = require( "../../../assets/web/markdown-it.js" );
const createMarkdownRenderer = require( "../../../assets/web/markdown.js" );

function fixture() {
	const { document } = parseHTML( "<!doctype html><html><body><div id='message'></div></body></html>" );
	return { document, body: document.getElementById( "message" ), markdown: createMarkdownRenderer( markdownit ) };
}

test( "assistant Markdown becomes semantic DOM for paragraphs, lists, tables, quotes and code", () => {
	const { body, markdown } = fixture();
	markdown.render( body, "# 标题\n\n一段 **粗体**、*斜体*、~~删除~~ 和 `inline`。\n\n3. 三\n4. 四\n\n- 第一项\n  - 子项\n\n> 引用\n\n| 项目 | 值 |\n| :--- | ---: |\n| Rust | 1 |\n\n```rust\nfn main() {\n\tprintln!( \"中文\" );\n}\n```\n\n[文档](https://example.org/docs \"阅读文档\")" );
	assert.equal( body.querySelector( "h1" ).textContent, "标题" );
	assert.equal( body.querySelector( "strong" ).textContent, "粗体" );
	assert.equal( body.querySelector( "em" ).textContent, "斜体" );
	assert.equal( body.querySelector( "s" ).textContent, "删除" );
	assert.equal( body.querySelector( "ol" ).getAttribute( "start" ), "3" );
	assert.equal( body.querySelectorAll( "ul ul li" ).length, 1 );
	assert.equal( body.querySelector( "blockquote" ).textContent.trim(), "引用" );
	assert.equal( body.querySelector( "td.align-right" ).textContent, "1" );
	assert.equal( body.querySelector( "pre code" ).textContent, "fn main() {\n\tprintln!( \"中文\" );\n}\n" );
	const link = body.querySelector( "a" );
	assert.equal( link.getAttribute( "href" ), "https://example.org/docs" );
	assert.equal( link.getAttribute( "target" ), "_blank" );
	assert.equal( link.getAttribute( "rel" ), "noopener noreferrer" );
	assert.equal( link.getAttribute( "title" ), "阅读文档" );
} );

test( "中文紧邻带引号的粗体时不露星号，代码、转义和普通乘方不受影响", () => {
	const { body, markdown } = fixture();
	const source = '这是**“中文”**，还有**「引号」**和**普通**。';
	markdown.render( body, source );
	assert.deepEqual( Array.from( body.querySelectorAll( "strong" ), e => e.textContent ), [ "“中文”", "「引号」", "普通" ] );
	assert.equal( body.textContent.trim(), "这是“中文”，还有「引号」和普通。" );
	markdown.render( body, '代码 `是**“中文”**`，转义 \\*\\*“字”\\*\\*，2 ** 3' );
	assert.equal( body.querySelectorAll( "strong" ).length, 0 );
	assert.equal( body.querySelector( "code" ).textContent, '是**“中文”**' );
} );

test( "HTML, executable links, raw attributes and remote images never become active DOM", () => {
	const { body, markdown } = fixture();
	const hostile = "<script>alert(1)</script>\n\n<img src='https://evil.test/pixel' onerror='alert(1)'>\n\n<svg onload=alert(1)></svg>\n\n[x](javascript:alert(1)) [x](JaVaScRiPt:alert(1)) [x](jav&#x61;script:alert(1)) [x](data:text/html,evil) [x](vbscript:evil) [x](file:///C:/private) [x](//evil.test) [x](/api/sessions)\n\n![远程图片](https://evil.test/pixel)\n\n```html\n<img src=x onerror=alert(1)>\n```\n\n[安全](https://example.org \"\\\" onmouseover=\\\"alert(1)\")";
	markdown.render( body, hostile );
	assert.equal( body.querySelectorAll( "script, img, svg, iframe, object, embed, form, style" ).length, 0 );
	assert.ok( body.textContent.includes( "<script>alert(1)</script>" ) );
	assert.ok( body.textContent.includes( "[图片：远程图片]" ) );
	assert.equal( body.querySelector( "pre code" ).textContent, "<img src=x onerror=alert(1)>\n" );
	for( const node of body.querySelectorAll( "*" ) ) {
		for( const attribute of node.attributes ) { assert.ok( !/^on|^src$|^style$/i.test( attribute.name ), attribute.name ); }
	}
	for( const link of body.querySelectorAll( "a" ) ) { assert.match( link.getAttribute( "href" ), /^https?:|^mailto:/ ); }
} );

test( "every streaming boundary converges to the same DOM as restored history", () => {
	const source = "## **测试**\n\n- 一\n- 二\n\n| A | B |\n| --- | --- |\n| 中 | 文 |\n\n```js\nconst text = '<safe>';\n```\n\n[链接](https://example.org)";
	const reference = fixture();
	reference.markdown.render( reference.body, source );
	for( const size of [ 1, 2, 3, 8, 32, source.length ] ) {
		const { body, markdown } = fixture();
		const view = markdown.createView( body );
		for( let position = 0; position < source.length; position += size ) { view.append( source.slice( position, position + size ) ); view.flush(); }
		assert.equal( body.innerHTML, reference.body.innerHTML );
		view.dispose();
	}
} );

test( "streaming coalesces chunks, flushes final text and cancels stale scheduled rendering", () => {
	const source = fs.readFileSync( path.resolve( __dirname, "../../../assets/web/markdown.js" ), "utf8" );
	const timers = new Map();
	let sequence = 0;
	const factory = vm.runInNewContext( source + "\ncreateMarkdownRenderer;", {
		module: { exports: {} }, URL,
		setTimeout( callback, milliseconds ) { assert.equal( milliseconds, 80 ); const id = ++sequence; timers.set( id, callback ); return id; },
		clearTimeout( id ) { timers.delete( id ); },
	} );
	const { body } = fixture();
	let renders = 0;
	const view = factory( markdownit ).createView( body, "", () => { renders++; } );
	view.append( "**" );
	view.append( "合并" );
	view.append( "**" );
	assert.equal( timers.size, 1 );
	assert.equal( renders, 0 );
	view.flush();
	assert.equal( timers.size, 0 );
	assert.equal( renders, 1 );
	assert.equal( body.querySelector( "strong" ).textContent, "合并" );
	view.append( " 后续" );
	view.replace( "最终结果" );
	assert.equal( timers.size, 0 );
	assert.equal( body.textContent, "最终结果" );
	view.append( "不应渲染" );
	view.dispose();
	view.flush();
	assert.equal( timers.size, 0 );
	assert.equal( body.textContent, "最终结果" );
} );

test( "application history renders only assistant Markdown; users and tools stay literal", () => {
	const { document, body, markdown } = fixture();
	const app = fs.readFileSync( path.resolve( __dirname, "../../../assets/web/app.js" ), "utf8" );
	const start = app.indexOf( "function message(" );
	const end = app.indexOf( "\nfunction displayDate(", start );
	assert.ok( start >= 0 && end > start );
	const elements = { welcome: { hidden: false }, messages: body };
	const state = { assistant: null, remoteRunning: false, tools: new Map() };
	const assistantViews = new Set();
	const renderMessages = vm.runInNewContext( app.slice( start, end ) + "\nrenderMessages;", { document, elements, state, personal: false, assistantName: "Hermes", assistantViews, AetherIsleMarkdown: markdown, scrollToEnd() {} } );
	const history = [
		{ role: "user", content: "**原样** <img src=x>" },
		{ role: "assistant", content: "**完成**", tool_calls: [ { id: "one", name: "read_file", arguments: { path: "test.txt" } } ] },
		{ role: "tool", tool_call_id: "one", name: "read_file", content: "**工具原文** <script>alert(1)</script>", is_error: false },
	];
	renderMessages( history );
	assert.equal( body.querySelector( ".user .message-body" ).textContent, "**原样** <img src=x>" );
	assert.equal( body.querySelector( ".assistant strong" ).textContent, "完成" );
	assert.ok( body.querySelector( ".tool-card pre" ).textContent.includes( "**工具原文** <script>alert(1)</script>" ) );
	assert.equal( body.querySelectorAll( "img, script" ).length, 0 );
	const previous = body.innerHTML;
	renderMessages( history );
	assert.equal( body.innerHTML, previous );
	assert.equal( assistantViews.size, 1 );
} );

test( "copy code uses the original code text and never copies toolbar labels", async () => {
	const { document, body, markdown } = fixture();
	const copied = [];
	Object.defineProperty( document, "defaultView", { value: { navigator: { clipboard: { async writeText( value ) { copied.push( value ); } } } }, configurable: true } );
	markdown.render( body, "```rust\nlet text = \"中文\";\n```" );
	const button = body.querySelector( "button.copy-code" );
	button.click();
	await Promise.resolve();
	assert.deepEqual( copied, [ "let text = \"中文\";\n" ] );
	assert.equal( button.textContent, "已复制" );
} );
