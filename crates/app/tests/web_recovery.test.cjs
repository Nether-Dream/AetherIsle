/*
Project Path  ->  HermesAgent :: crates/app/tests/web_recovery.test.cjs :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-25 23:08:00 Sun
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

function deferred() {
	let resolve, reject;
	const promise = new Promise( ( accept, fail ) => { resolve = accept; reject = fail; } );
	return { promise, resolve, reject };
}

function json( value ) { return new Response( JSON.stringify( value ), { headers: { "Content-Type": "application/json" } } ); }

function application( fetch ) {
	const html = fs.readFileSync( path.resolve( __dirname, "../../../assets/web/index.html" ), "utf8" );
	const { document, window } = parseHTML( html );
	for( const dialog of document.querySelectorAll( "dialog" ) ) {
		dialog.showModal = () => { dialog.open = true; };
		dialog.close = () => { dialog.open = false; };
	}
	const source = [ "attachments.js", "app.js" ].map( file => fs.readFileSync( path.resolve( __dirname, "../../../assets/web", file ), "utf8" ) ).join( "\n" );
	const end = source.lastIndexOf( "\nstart();" );
	assert.ok( end > 0 );
	const app = vm.runInNewContext( source.slice( 0, end ) + "\n({ state, elements, sendMessage, selectSession, controls });", {
		document, HTMLElement: window.HTMLElement, fetch, AbortController, TextDecoder, Uint8Array, Error, JSON, Intl, Date,
		setTimeout, clearTimeout,
		AetherIsleMarkdown: createMarkdownRenderer( markdownit ), history: { replaceState() {} }, location: { hash: "" },
	} );
	app.state.ready = true;
	app.state.selected = "original";
	app.state.sessions = [ { id: "original", title: "原会话", updated_at: 1792937530477 }, { id: "other", title: "其他会话", updated_at: 1792937530477 } ];
	app.elements.prompt.value = "第一条";
	app.controls();
	return { ...app, document, window };
}

function turnResponse() {
	const events = [ { type: "text_delta", text: "**第一轮结果**" }, { type: "completed", text: "**第一轮结果**" } ];
	return new Response( events.map( ( event ) => "data: " + JSON.stringify( event ) + "\n\n" ).join( "" ), { headers: { "Content-Type": "text/event-stream" } } );
}

test( "slow history recovery keeps input, sending, new session and selection locked until the final state is restored", async () => {
	const recovery = deferred();
	const entered = deferred();
	const requests = [];
	const app = application( async ( url, options ) => {
		requests.push( { url, method: options.method || "GET" } );
		if( url.endsWith( "/turns" ) ) { return turnResponse(); }
		if( url.endsWith( "/messages" ) ) { entered.resolve(); return recovery.promise; }
		if( url === "/api/sessions" ) { return json( { sessions: app.state.sessions } ); }
		throw new Error( "unexpected request: " + url );
	} );
	const pending = app.sendMessage( { preventDefault() {} } );
	await entered.promise;
	assert.equal( app.state.loading, true );
	assert.equal( app.state.controller, null );
	app.elements.prompt.value = "准备下一条";
	app.elements.prompt.dispatchEvent( new app.window.Event( "input" ) );
	assert.equal( app.elements.prompt.disabled, true );
	assert.equal( app.elements.send.disabled, true );
	assert.equal( app.elements.newButton.disabled, true );
	assert.equal( app.elements.openSessions.disabled, true );
	await app.sendMessage( { preventDefault() {} } );
	await app.selectSession( "other" );
	app.elements.newButton.click();
	app.elements.newForm.dispatchEvent( new app.window.Event( "submit", { cancelable: true } ) );
	assert.ok( !app.elements.dialog.open );
	assert.equal( requests.length, 2 );
	assert.equal( app.state.selected, "original" );
	recovery.resolve( json( { running: false, messages: [ { role: "user", content: "第一条" }, { role: "assistant", content: "**第一轮已保存**", tool_calls: [] } ] } ) );
	await pending;
	assert.equal( app.state.loading, false );
	assert.equal( app.state.controller, null );
	assert.equal( app.state.remoteRunning, false );
	assert.equal( app.state.selected, "original" );
	assert.equal( app.elements.prompt.disabled, false );
	assert.equal( app.elements.send.disabled, false );
	assert.equal( app.elements.newButton.disabled, false );
	assert.equal( app.elements.prompt.value, "准备下一条" );
	assert.equal( app.elements.messages.querySelector( ".assistant strong" ).textContent, "第一轮已保存" );
	assert.equal( requests.filter( ( request ) => request.method === "POST" ).length, 1 );
} );

test( "history and session-list recovery errors release loading and leave the UI usable", async () => {
	for( const failure of [ "messages", "sessions" ] ) {
		const app = application( async ( url ) => {
			if( url.endsWith( "/turns" ) ) { return turnResponse(); }
			if( url.endsWith( "/messages" ) ) {
				if( failure === "messages" ) { throw new Error( "history recovery failed" ); }
				return json( { running: false, messages: [ { role: "assistant", content: "已保存", tool_calls: [] } ] } );
			}
			if( failure === "sessions" ) { throw new Error( "session-list recovery failed" ); }
			return json( { sessions: app.state.sessions } );
		} );
		await app.sendMessage( { preventDefault() {} } );
		assert.equal( app.state.loading, false );
		assert.equal( app.state.controller, null );
		assert.equal( app.elements.prompt.disabled, false );
		assert.equal( app.elements.newButton.disabled, false );
		assert.match( app.elements.notice.textContent, /recovery failed/ );
		app.elements.prompt.value = "可以继续";
		app.elements.prompt.dispatchEvent( new app.window.Event( "input" ) );
		assert.equal( app.elements.send.disabled, false );
	}
} );

async function waitForTurnAcceptance( app, active ) {
	// 模拟服务开始构建响应时，前端还没有收到响应头。先核实这时不能把原附件重复放入队列。
	await active.promise;
	assert.equal( app.elements.attach.disabled, true );
	assert.equal( app.elements.queue.disabled, true );
	await new Promise( resolve => setImmediate( resolve ) );
	assert.equal( app.elements.attach.disabled, false );
	assert.equal( app.elements.prompt.value, "" );
}

test( "late queue acknowledgement drains once after completion and keeps a newer draft", async () => {
	const queued = deferred(), recovery = deferred(), active = deferred(), first = deferred();
	let stream, drains = 0, lists = 0;
	const app = application( async ( url, options ) => {
		if( url.endsWith( "/turns" ) ) { const body = new ReadableStream( { start( controller ) { stream = controller; active.resolve(); } } ); return new Response( body ); }
		if( url.endsWith( "/queue" ) && options.method === "POST" ) { first.resolve( JSON.parse( options.body ) ); return queued.promise; }
		if( url.endsWith( "/queue" ) ) { lists++; return json( drains ? [] : [ { id: "queued-id", text: "排队输入" } ] ); }
		if( url.endsWith( "/queue/queued-id/run" ) ) { drains++; return turnResponse(); }
		if( url.endsWith( "/messages" ) ) { recovery.resolve(); return json( { running: false, messages: [] } ); }
		if( url === "/api/sessions" ) { return json( { sessions: app.state.sessions } ); }
		throw new Error( "unexpected request: " + url );
	} );
	const pending = app.sendMessage( { preventDefault() {} } ); await waitForTurnAcceptance( app, active );
	app.elements.prompt.value = "排队输入"; app.elements.prompt.dispatchEvent( new app.window.Event( "input" ) );
	assert.equal( app.elements.queue.hidden, false ); assert.equal( app.elements.prompt.disabled, false );
	app.elements.queue.click(); app.elements.queue.click();
	assert.equal( ( await first.promise ).mode, "queue" );
	app.elements.prompt.value = "还没发送的草稿";
	stream.enqueue( new TextEncoder().encode( 'data: {"type":"completed","text":"done"}\n\n' ) ); stream.close();
	await recovery.promise; assert.equal( drains, 0 );
	queued.resolve( json( { id: "queued-id" } ) ); await pending;
	// 已确认的唯一一项出队后，本窗口不再拉取队列，避免接手其他窗口后来排入的消息。
	assert.equal( drains, 1 ); assert.equal( lists, 1 ); assert.equal( app.elements.prompt.value, "还没发送的草稿" );
	assert.equal( app.elements.queue.hidden, true );
	assert.equal( app.elements.send.disabled, false );
} );

test( "cancelled turn leaves the saved queue pending without starting another request", async () => {
	const active = deferred(), saved = deferred(); let stream, listReads = 0;
	const app = application( async ( url, options ) => {
		if( url.endsWith( "/turns" ) ) { return new Response( new ReadableStream( { start( controller ) { stream = controller; active.resolve(); } } ) ); }
		if( url.endsWith( "/queue" ) && options.method === "POST" ) { saved.resolve(); return json( { id: "pending" } ); }
		if( url.endsWith( "/queue" ) ) { listReads++; return json( [] ); }
		if( url.endsWith( "/messages" ) ) { return json( { running: false, messages: [] } ); }
		if( url === "/api/sessions" ) { return json( { sessions: app.state.sessions } ); }
		throw new Error( "unexpected request: " + url );
	} );
	const pending = app.sendMessage( { preventDefault() {} } ); await waitForTurnAcceptance( app, active );
	app.elements.prompt.value = "下一步"; app.elements.prompt.dispatchEvent( new app.window.Event( "input" ) ); app.elements.queue.click(); await saved.promise;
	stream.enqueue( new TextEncoder().encode( 'data: {"type":"cancelled"}\n\n' ) ); stream.close(); await pending;
	assert.equal( listReads, 0 ); assert.equal( app.state.controller, null );
} );

test( "本轮排队不能触发旧消息自动发送", async () => {
	const active = deferred();
	let stream, drains = 0, reads = 0;
	const app = application( async ( url, options ) => {
		if( url.endsWith( "/turns" ) ) { return new Response( new ReadableStream( { start( controller ) { stream = controller; active.resolve(); } } ) ); }
		if( url.endsWith( "/queue" ) && options.method === "POST" ) { return json( { id: "new" } ); }
		if( url.endsWith( "/queue" ) ) { reads++; return json( [ { id: "old", text: "未确认" }, { id: "new", text: "本轮排队" } ] ); }
		if( url.endsWith( "/run" ) ) { drains++; throw Error( "不应发送" ); }
		if( url.endsWith( "/messages" ) ) { return json( { running: false, messages: [] } ); }
		if( url === "/api/sessions" ) { return json( { sessions: app.state.sessions } ); }
		throw Error( url );
	} );
	const pending = app.sendMessage( { preventDefault() {} } );
	await waitForTurnAcceptance( app, active );
	app.elements.prompt.value = "本轮排队";
	app.elements.prompt.dispatchEvent( new app.window.Event( "input" ) );
	app.elements.queue.click();
	stream.enqueue( new TextEncoder().encode( 'data: {"type":"completed","text":"done"}\n\n' ) );
	stream.close();
	await pending;
	assert.equal( reads, 1 );
	assert.equal( drains, 0 );
} );
