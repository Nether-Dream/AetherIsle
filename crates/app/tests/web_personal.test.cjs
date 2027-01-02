/*
Project Path  ->  AetherIsle :: crates/app/tests/web_personal.test.cjs
Created User  ->  ND-Astralan
Created Time  ->  2026-12-18
*/
"use strict";
const test = require( "node:test" );
const assert = require( "node:assert/strict" );
const fs = require( "node:fs" );
const path = require( "node:path" );
const vm = require( "node:vm" );
const { parseHTML } = require( "linkedom" );
const load = file => fs.readFileSync( path.join( __dirname, "../../../assets/web", file ), "utf8" );
const json = data => new Response( JSON.stringify( data ), { headers: { "Content-Type": "application/json" } } );
const tick = () => new Promise( resolve => setImmediate( resolve ) );
const info = { preferences: { plain: false, ctrl_enter: false }, photo: true, saved_model: "", services: [] };

async function startPage( override = {}, handler = () => {} ) {
	const { document, window } = parseHTML( load( "index.html" ).replace( 'data-mode="full"', 'data-mode="personal"' ) );
	const id = name => document.getElementById( name );
	const ipc = [];
	if( override.desktop ) { window.ipc = { postMessage: value => ipc.push( value ) }; }
	// linkedom 没有原生表单重置行为。
	const serverForm = id( "server-form" );
	serverForm.reset = () => {
		for( const field of serverForm.querySelectorAll( "input, textarea" ) ) { field.value = ""; }
		id( "server-type" ).value = "stdio";
	};
	for( const dialog of document.querySelectorAll( "dialog" ) ) {
		dialog.showModal = () => { dialog.open = true; dialog.setAttribute( "open", "" ); };
		dialog.close = () => { dialog.open = false; dialog.removeAttribute( "open" ); dialog.onclose?.(); };
	}
	for( const field of document.querySelectorAll( "input" ) ) { Object.defineProperty( field, "validity", { value: { valid: true } } ); }
	for( const field of document.querySelectorAll( "select" ) ) {
		Object.defineProperty( field, "value", {
			get() { return Array.from( field.children ).find( option => option.selected )?.value || ""; },
			set( value ) {
				// linkedom 将后续选项设为 false 时也会取消当前选项，先清空再单独选中目标。
				for( const option of field.children ) { option.removeAttribute( "selected" ); }
				const choice = Array.from( field.children ).find( option => option.value === String( value ) );
				if( choice ) { choice.selected = true; }
			},
		} );
	}
	const calls = [];
	const fetch = async ( url, opts ) => {
		calls.push( url );
		const result = handler( url, opts.body && JSON.parse( opts.body ), opts.headers, opts.method || "GET" );
		if( result ) { return result; }
		if( url === "/api/status" ) { return json( { profile: "星澜", workspace: "D:/AetherIsle", personal: { ...info, ...override } } ); }
		if( url.startsWith( "/api/personal/integrations" ) ) { return json( { plugins: [], servers: [] } ); }
		if( url === "/api/personal/prompt-preview" ) {
			const { prompt_order, core_prompt } = JSON.parse( opts.body );
			return json( { rows: prompt_order.map( item => ( { item, state: item.enabled ? "active" : "off" } ) ), text: core_prompt } );
		}
		if( url === "/api/sessions" ) { return json( { sessions: [ { id: "test", title: "留在本机", updated_at: 12 } ] } ); }
		if( url.endsWith( "/select" ) ) { return json( { messages: [ { role: "user", content: "内容" } ] } ); }
		if( url.endsWith( "/usage" ) ) { return json( { requests_with_usage: 1, usage: { input_tokens: 30, output_tokens: 4 } } ); }
		if( url.endsWith( "/providers" ) ) { return json( [ { name: "deepseek", endpoint: "https://example.invalid", protocol: "chat_completions", key_env: "DEEPSEEK_API_KEY" } ] ); }
		throw Error( url );
	};
	class FileReader { readAsDataURL() { this.result = "data:;base64,YQ=="; this.onload(); } }
	// 每个页面使用独立的模拟剪贴板，不访问系统剪贴板。
	const navigator = window.navigator;
	const ctx = vm.createContext( { document, window, navigator, HTMLElement: window.HTMLElement, Event: window.Event, fetch, FileReader, AbortController,
		JSON, Intl, Date, URL, TextEncoder, TextDecoder, setTimeout, clearTimeout, history: { state: override.history || null, replaceState( next ) { this.state = next; } }, location: { hash: "", pathname: "/", search: "", reload() { this.reloaded = true; } } } );
	vm.runInContext( load( "model-picker.js" ), ctx );
	vm.runInContext( load( "personal-ui.js" ), ctx );
	vm.runInContext( load( "profile-import.js" ), ctx );
	vm.runInContext( load( "general.js" ), ctx );
	vm.runInContext( load( "profile-prompts.js" ), ctx );
	vm.runInContext( load( "management.js" ), ctx );
	vm.runInContext( load( "attachments.js" ), ctx );
	vm.runInContext( load( "drafts.js" ), ctx );
	vm.runInContext( load( "workspaces.js" ), ctx );
	vm.runInContext( load( "task-panels.js" ), ctx );
	vm.runInContext( load( "sidebar.js" ), ctx );
	vm.runInContext( load( "composer-actions.js" ), ctx );
	const result = vm.runInContext( load( "app.js" ).split( "\nstart();" )[0] + "\n({ start, selectSession, sendMessage, stopTurn, state, elements, get drafts() { return drafts; } });", ctx );
	ctx.location.hash = override.hash || "";
	await result.start();
	assert.equal( result.state.ready, true, result.elements.notice.textContent );
	return { ...result, calls, id, document, window, navigator, ipc, history: ctx.history, location: ctx.location };
}

// linkedom 没有原生键盘事件。沿真实事件路径冒泡，检查默认行为是否被接管。
function press( page, key, options = {}, target = page.elements.prompt ) {
	const event = new page.window.Event( "keydown", { bubbles: true, cancelable: true } );
	target.dispatchEvent( Object.assign( event, { key, getModifierState: () => false }, options ) );
	return event.defaultPrevented;
}

function typePrompt( page, value, composing = false ) {
	page.elements.prompt.value = value;
	page.elements.prompt.dispatchEvent( Object.assign( new page.window.Event( "input", { bubbles: true } ), { isComposing: composing } ) );
}

test( "加号按当前能力显示操作，文件和 Ctrl+U 各打开一次选择器，保留文字与附件", async () => {
	const page = await startPage();
	const { id, elements, state, calls } = page;
	const menu = id( "composer-menu" );
	let picks = 0;
	id( "attachment-files" ).click = () => { picks++; };
	typePrompt( page, "正在写的正文" );
	state.attachments = [ { name: "星图.png" } ];
	elements.attach.click();
	assert.equal( picks, 0 );
	assert.equal( menu.hidden, false );
	assert.deepEqual( Array.from( menu.querySelectorAll( "[data-command]:not([disabled])" ), item => item.dataset.command ).sort(), [ "file", "model", "tools" ] );
	menu.querySelector( '[data-command="file"]' ).click();
	assert.equal( picks, 1 );
	assert.ok( menu.hidden );
	assert.ok( press( page, "u", { ctrlKey: true } ) );
	assert.equal( picks, 2 );
	assert.ok( menu.hidden );
	elements.attach.click();
	menu.querySelector( '[data-command="tools"]' ).click();
	await tick();
	assert.equal( id( "mcp" ).hidden, false );
	id( "return-chat" ).click();
	assert.equal( elements.prompt.value, "正在写的正文" );
	assert.equal( state.attachments[0].name, "星图.png" );
	assert.ok( !calls.some( url => /turns|queue/.test( url ) ) );
} );

test( "斜杠支持中英文过滤、键盘选择和取消，输入法确认和路径不触发命令", async () => {
	const page = await strengthPage( "deepseek", { id: "deepseek-flash" } );
	const { elements, id, calls } = page;
	const menu = id( "composer-menu" ), dialog = id( "quick-models" );
	const selected = () => menu.querySelector( '[aria-selected="true"]' )?.dataset.command;
	let submits = 0;
	elements.form.requestSubmit = () => { submits++; };
	typePrompt( page, "/" );
	assert.equal( menu.hidden, false );
	const first = selected();
	assert.ok( first );
	assert.ok( press( page, "ArrowDown" ) );
	assert.notEqual( selected(), first );
	assert.ok( press( page, "ArrowUp" ) );
	assert.equal( selected(), first );
	elements.prompt.dispatchEvent( new page.window.Event( "compositionstart" ) );
	typePrompt( page, "/模型", true );
	assert.ok( menu.hidden );
	elements.prompt.dispatchEvent( new page.window.Event( "compositionend" ) );
	assert.equal( selected(), "model" );
	assert.ok( elements.send.disabled );
	press( page, "Enter", { isComposing: true } );
	assert.equal( elements.prompt.value, "/模型" );
	assert.ok( !dialog.open );
	press( page, "Escape" );
	assert.ok( menu.hidden );
	assert.equal( elements.prompt.value, "/模型" );
	assert.equal( submits, 0 );
	assert.ok( !elements.send.disabled );
	press( page, "Enter" );
	assert.equal( submits, 1 );
	submits = 0;
	typePrompt( page, "/export" );
	assert.ok( menu.hidden && elements.send.disabled );
	assert.ok( press( page, "Enter" ) );
	assert.match( elements.notice.textContent, /Esc/ );
	typePrompt( page, "/model" );
	page.document.body.dispatchEvent( new page.window.Event( "pointerdown", { bubbles: true } ) );
	assert.ok( menu.hidden && elements.send.disabled );
	assert.ok( press( page, "Enter" ) );
	assert.equal( submits, 0 );
	assert.equal( elements.prompt.value, "/model" );
	typePrompt( page, "/mo" );
	assert.equal( selected(), "model" );
	assert.ok( press( page, "Enter" ) );
	assert.ok( dialog.open && !id( "quick-search" ).hidden && menu.hidden );
	assert.equal( elements.prompt.value, "" );
	dialog.close();
	typePrompt( page, "保留这个草稿" );
	elements.attach.click();
	menu.querySelector( '[data-command="effort"]' ).click();
	assert.ok( dialog.open && id( "quick-search" ).hidden );
	assert.equal( elements.prompt.value, "保留这个草稿" );
	dialog.close();
	for( const text of [ "/tmp/a", "请阅读 /model", "/model 后面还有正文" ] ) {
		typePrompt( page, text );
		assert.ok( menu.hidden, text );
		assert.equal( elements.prompt.value, text );
	}
	assert.equal( submits, 0 );
	assert.ok( !calls.some( url => /turns|queue/.test( url ) ) );
	// 正文仍走原来的发送入口，防止全部吞掉 Enter 也能通过测试。
	press( page, "Enter" );
	assert.equal( submits, 1 );
} );

test( "已有会话的输入菜单只打开上下文、导出或待发队列，不提交草稿", async () => {
	const writes = [];
	const page = await startPage( {}, ( url, body ) => {
		if( body && !url.endsWith( "/select" ) ) { writes.push( url ); }
		if( url === "/api/sessions/test/context" ) { return json( { messages: 1, system_messages: [], raw_estimated_tokens: 7, tool_count: 0 } ); }
		if( url === "/api/sessions/test/queue" ) { return json( [] ); }
	} );
	await page.selectSession( "test" );
	typePrompt( page, "留在原会话" );
	for( const [ command, label ] of [ [ "context", "上下文" ], [ "export", "导出" ], [ "queue", "待发队列" ] ] ) {
		page.elements.attach.click();
		page.id( "composer-menu" ).querySelector( '[data-command="' + command + '"]' ).click();
		await tick();
		assert.ok( page.id( "session-action" ).open );
		assert.ok( page.id( "action-title" ).textContent.includes( label ) );
		assert.equal( page.id( "action-note" ).textContent, "" );
		assert.ok( page.id( "action-body" ).childElementCount );
		assert.equal( page.elements.prompt.value, "留在原会话" );
		page.id( "session-action" ).close();
	}
	assert.deepEqual( writes, [] );
} );

test( "会话行和当前菜单分别复制对应 ID，失败可手动复制，不切换会话", async () => {
	const sessions = [ { id: "test", title: "当前", updated_at: 12 }, { id: "b", title: "另一条", updated_at: 4 } ];
	const page = await startPage( {}, url => url === "/api/sessions" && json( { sessions } ) );
	const { id, elements, state, document, navigator } = page;
	await page.selectSession( "test" );
	typePrompt( page, "当前会话草稿" );
	const copied = [];
	navigator.clipboard = { writeText: async text => { copied.push( text ); } };
	async function copy( trigger ) {
		trigger.getBoundingClientRect = () => ( { right: 70, bottom: 90 } );
		trigger.click();
		const buttons = document.querySelectorAll( ".session-popup button" );
		Array.from( buttons ).find( item => /复制会话\s*ID/.test( item.textContent ) ).click();
		await tick();
		assert.equal( document.querySelector( ".session-popup" ), null );
	}
	await copy( elements.list.querySelectorAll( ".session-more" )[1] );
	await copy( id( "current-actions" ) );
	assert.deepEqual( copied, [ "b", "test" ] );
	navigator.clipboard.writeText = async () => { throw Error( "无法访问剪贴板" ); };
	await copy( id( "current-actions" ) );
	assert.ok( id( "session-action" ).open );
	const field = id( "action-body" ).querySelector( "input, textarea" );
	assert.ok( field.readOnly );
	assert.equal( field.value, "test" );
	assert.equal( state.selected, "test" );
	assert.equal( elements.prompt.value, "当前会话草稿" );
} );

test( "会话组合键只打开操作，避开输入法、重复按键、菜单、弹窗和管理页", async () => {
	const page = await startPage( {}, url => url.endsWith( "/messages" ) && json( { messages: [ { role: "user", content: "历史" } ] } ) );
	const { id, state, elements, calls } = page;
	await page.selectSession( "test" );
	typePrompt( page, "一份草稿" );
	const combo = { ctrlKey: true, altKey: true }, dialog = id( "session-action" );
	for( const extra of [ { repeat: true }, { isComposing: true }, { shiftKey: true }, { getModifierState: key => key === "AltGraph" } ] ) {
		press( page, "g", { ...combo, ...extra } );
		assert.ok( !dialog.open );
	}
	elements.attach.click();
	press( page, "g", combo );
	assert.ok( !dialog.open );
	press( page, "Escape" );
	assert.ok( press( page, "g", combo ) );
	assert.ok( dialog.open );
	assert.match( id( "action-title" ).textContent, /重命名/ );
	press( page, "n", combo, id( "action-body" ).querySelector( "input" ) );
	assert.equal( state.selected, "test" );
	dialog.close();
	assert.ok( press( page, "F", { ctrlKey: true, shiftKey: true } ) );
	await tick();
	assert.ok( dialog.open && id( "action-body" ).querySelector( "select" ) );
	assert.match( id( "action-title" ).textContent, /分支/ );
	dialog.close();
	id( "personal-settings" ).click();
	press( page, "n", combo );
	assert.equal( state.selected, "test" );
	id( "return-chat" ).click();
	assert.ok( press( page, "n", combo ) );
	assert.equal( state.selected, null );
	assert.equal( elements.prompt.value, "" );
	await page.selectSession( "test" );
	assert.equal( elements.prompt.value, "一份草稿" );
	assert.ok( !calls.some( url => /\/(fork|rename|turns|queue)$/.test( url ) ) );
} );

test( "侧栏键盘调宽有边界，折叠再展开保留宽度，复位不影响草稿", async () => {
	const page = await startPage();
	const toggle = page.id( "sidebar-toggle" ), handle = page.id( "sidebar-resize" );
	const width = () => Number( handle.getAttribute( "aria-valuenow" ) );
	const initial = width();
	typePrompt( page, "侧栏测试草稿" );
	assert.ok( press( page, "ArrowRight", {}, handle ) );
	const wider = width();
	assert.ok( wider > initial );
	toggle.click();
	assert.equal( toggle.getAttribute( "aria-expanded" ), "false" );
	assert.ok( handle.hidden );
	toggle.click();
	assert.equal( toggle.getAttribute( "aria-expanded" ), "true" );
	assert.equal( handle.hidden, false );
	assert.equal( width(), wider );
	for( const [ key, limit ] of [ [ "End", "max" ], [ "Home", "min" ] ] ) {
		press( page, key, {}, handle );
		assert.equal( width(), Number( handle.getAttribute( "aria-value" + limit ) ) );
	}
	press( page, "Enter", {}, handle );
	assert.equal( width(), initial );
	// 仅模拟当前页面的可用宽度，不改 Node 全局窗口或读写真实浏览器存储。
	const shell = page.document.querySelector( ".shell" );
	function resize( pixels ) {
		Object.defineProperty( page.document.documentElement, "clientWidth", { configurable: true, value: pixels } );
		page.window.dispatchEvent( new page.window.Event( "resize" ) );
	}
	resize( 650 );
	assert.equal( shell.dataset.sidebar, "narrow" );
	assert.ok( !toggle.hidden && handle.hidden );
	toggle.click();
	assert.equal( shell.dataset.sidebar, "drawer" );
	assert.equal( toggle.getAttribute( "aria-expanded" ), "true" );
	assert.ok( shell.querySelector( ".main-panel" ).inert );
	page.id( "sidebar-close" ).click();
	assert.equal( shell.dataset.sidebar, "narrow" );
	assert.equal( shell.querySelector( ".main-panel" ).inert, false );
	resize( 651 );
	assert.equal( shell.dataset.sidebar, "expanded" );
	assert.equal( toggle.hidden, false );
	toggle.click();
	resize( 600 );
	resize( 1100 );
	assert.equal( shell.dataset.sidebar, "collapsed" );
	assert.equal( page.elements.prompt.value, "侧栏测试草稿" );
} );

function draftService() {
	const slots = new Map(), writes = [];
	function handler( url, body ) {
		if( url === "/api/sessions" && body?.title === "草稿副本" ) { return json( { id: "copy", title: body.title } ); }
		if( !url.startsWith( "/api/personal/drafts/" ) ) { return; }
		const key = url.split( "/" ).at( -1 );
		const old = slots.get( key ) || { revision: null, text: "", attachments: [] };
		if( !body ) { return json( old ); }
		if( old.revision !== body.revision ) { return new Response( "草稿版次不符", { status: 409 } ); }
		writes.push( body );
		const next = { ...old, ...body, revision: String( writes.length ) };
		slots.set( key, next );
		return json( { revision: next.revision } );
	}
	return { slots, writes, handler };
}

test( "草稿含附件可重开，只改文字不重传，切换会话不触发模型", async () => {
	const { handler, writes, slots } = draftService();
	const app = await startPage( { drafts: true }, handler );
	const drop = new app.window.Event( "drop", { bubbles: true, cancelable: true } );
	drop.dataTransfer = { types: [ "Files" ], files: [ { name: "资料.docx", size: 1 } ] };
	app.document.dispatchEvent( drop );
	await app.state.attachmentRead;
	await app.drafts.flush();
	app.elements.prompt.value = "查看这份资料";
	app.elements.prompt.dispatchEvent( new app.window.Event( "input" ) );
	await app.selectSession( "test" );
	assert.equal( writes.length, 2 );
	assert.equal( writes[1].attachments, undefined );
	assert.equal( app.state.attachments.length, 0 );
	assert.equal( app.id( "new-draft" ).hidden, false );
	app.elements.prompt.value = "会话中";
	app.elements.newButton.click();
	await tick();
	assert.equal( slots.get( "test" ).text, "会话中" );
	assert.equal( app.elements.prompt.value, "查看这份资料" );
	const next = await startPage( { drafts: true }, handler );
	assert.equal( next.elements.prompt.value, "查看这份资料" );
	assert.equal( next.state.attachments[0].name, "资料.docx" );
	assert.ok( !app.calls.concat( next.calls ).some( url => /turns|queue/.test( url ) ) );
} );

test( "另一窗口抢先保存后，阻止旧草稿覆盖，可另存为独立会话", async () => {
	const { handler, slots } = draftService();
	const one = await startPage( { drafts: true }, handler );
	const two = await startPage( { drafts: true }, handler );
	one.elements.prompt.value = "新版";
	await one.drafts.flush();
	two.elements.prompt.value = "另一版";
	await assert.rejects( two.selectSession( "test" ), /409/ );
	assert.equal( two.state.selected, null );
	assert.equal( two.elements.prompt.value, "另一版" );
	assert.equal( two.id( "draft-copy" ).hidden, false );
	two.id( "draft-copy" ).click();
	await tick();
	assert.equal( slots.get( "new" ).text, "新版" );
	assert.equal( slots.get( "copy" ).text, "另一版" );
	assert.equal( two.id( "draft-warning" ).hidden, true );
} );

test( "关窗前完成最后一次写入，旧宿主输入不能覆盖当前档案", async () => {
	const { handler, slots } = draftService();
	const app = await startPage( { drafts: true, desktop: true }, handler );
	app.elements.prompt.value = "关窗前最后一个字";
	app.elements.prompt.dispatchEvent( new app.window.Event( "input" ) );
	assert.equal( app.ipc.at( -1 ), "draft-pending" );
	await app.window.aetherisleBeforeClose();
	assert.equal( slots.get( "new" ).text, "关窗前最后一个字" );
	assert.equal( app.ipc.at( -1 ), "close-ready" );
	const next = await startPage( { drafts: true, desktop: true }, handler );
	next.window.restoreDraft( "过期输入", null );
	assert.equal( next.elements.prompt.value, "关窗前最后一个字" );
} );

test( "保存未完成时继续输入，串行补写新内容，旧请求不会抢回输入框", async () => {
	const { handler, slots, writes } = draftService();
	let resume;
	const app = await startPage( { drafts: true }, ( url, body ) => {
		if( body?.text === "甲" ) { return new Promise( resolve => { resume = () => resolve( handler( url, body ) ); } ); }
		return handler( url, body );
	} );
	app.elements.prompt.value = "甲";
	const saving = app.drafts.flush();
	app.elements.prompt.value = "甲乙";
	const changing = app.selectSession( "test" );
	resume();
	await Promise.all( [ saving, changing ] );
	assert.equal( writes.length, 2 );
	assert.equal( writes[1].revision, "1" );
	assert.equal( slots.get( "new" ).text, "甲乙" );
	assert.equal( app.elements.prompt.value, "" );
} );

test( "草稿读取失败时仍可浏览会话，保存失败时桌面保留未发输入", async () => {
	const app = await startPage( { drafts: true, desktop: true }, url => {
		if( url.endsWith( "/drafts/new" ) ) { return new Response( "读取失败", { status: 500 } ); }
		if( url.endsWith( "/drafts/test" ) ) { return new Response( "写入失败", { status: 500 } ); }
	} );
	assert.equal( app.id( "draft-warning" ).hidden, false );
	await app.selectSession( "test" );
	assert.equal( app.state.selected, "test" );
	app.elements.prompt.value = "未落盘";
	app.elements.prompt.dispatchEvent( new app.window.Event( "input" ) );
	await app.window.aetherisleBeforeClose();
	assert.equal( app.ipc.at( -1 ), "close-blocked" );
	assert.equal( app.elements.prompt.value, "未落盘" );
	assert.equal( app.elements.prompt.disabled, false );
	assert.equal( app.id( "draft-warning" ).hidden, false );
} );

test( "无模型可进入，切换历史与空白草稿相互隔离，统计使用真实接口", async () => {
	const { calls, id, document, elements, selectSession } = await startPage();
	assert.deepEqual( calls, [ "/api/status", "/api/sessions" ] );
	assert.ok( elements.send.disabled );
	assert.equal( elements.manage.parentElement, id( "personal-nav" ) );
	assert.equal( id( "personal-settings" ).parentElement, id( "personal-nav" ) );
	assert.equal( document.querySelector( ".welcome h1" ).textContent, "星澜" );
	assert.ok( elements.form.contains( id( "model-name" ) ) );
	elements.prompt.value = "空白页的草稿";
	await selectSession( "test" );
	await tick();
	assert.equal( elements.prompt.value, "" );
	assert.match( id( "session-usage" ).textContent, /34 tok/ );
	elements.prompt.value = "旧会话的草稿";
	elements.newButton.click();
	assert.equal( elements.prompt.value, "空白页的草稿" );
	assert.equal( id( "session-usage" ).hidden, true );
	assert.equal( calls.filter( url => url === "/api/sessions" ).length, 1 );
	await selectSession( "test" );
	assert.equal( elements.prompt.value, "旧会话的草稿" );
} );

test( "离线拖入只进当前草稿，设置页误放不会修改附件，切换会话后能找回", async () => {
	const { calls, id, window, document, elements, state, selectSession } = await startPage();
	const drag = ( type, name ) => {
		const event = new window.Event( type, { bubbles: true, cancelable: true } );
		event.dataTransfer = { types: [ "Files" ], files: [ { name, size: 1 } ] };
		document.dispatchEvent( event );
		assert.ok( event.defaultPrevented );
		return event.dataTransfer.dropEffect;
	};
	assert.equal( document.querySelector( ".composer-toolbar button" ), elements.attach );
	drag( "drop", "读书笔记.docx" );
	await tick();
	assert.equal( state.attachments[0].name, "读书笔记.docx" );
	assert.match( elements.attachmentSummary.textContent, /发送时提取文字/ );
	assert.deepEqual( calls, [ "/api/status", "/api/sessions" ] );
	id( "personal-settings" ).click();
	assert.equal( drag( "dragover", "误放.md" ), "none" );
	assert.ok( id( "file-drop" ).hidden );
	drag( "drop", "误放.md" );
	await tick();
	id( "return-chat" ).click();
	await selectSession( "test" );
	assert.equal( state.attachments.length, 0 );
	assert.ok( elements.attachmentSummary.hidden );
	elements.newButton.click();
	assert.deepEqual( Array.from( state.attachments, file => file.name ), [ "读书笔记.docx" ] );
	assert.ok( !elements.attachmentSummary.hidden );
} );

test( "预设支持直接输入密钥，读取列表后选用，无额外勾选，切换保留草稿", async () => {
	let request;
	const { id, elements, document } = await startPage( {}, ( url, body ) => {
		if( url.endsWith( "/models" ) ) { request = body; return json( { models: [ "alpha", "beta" ] } ); }
		if( url.endsWith( "/connect" ) ) { request = body; return json( { saved_model: body.model, revision: "r1" } ); }
	} );
	elements.prompt.value = "不传送这段草稿";
	await id( "model-library" ).onclick();
	const button = Array.from( id( "provider-list" ).children ).find( el => el.textContent === "DeepSeek" );
	button.click();
	id( "service-key" ).value = "fictional-key";
	await id( "fetch-models" ).onclick();
	assert.deepEqual( request, { provider: "deepseek", api_key: "fictional-key" } );
	id( "model-list" ).querySelector( "button" ).click();
	id( "compression-mode" ).value = "review";
	id( "compression-mode" ).onchange();
	assert.equal( id( "compression-options" ).hidden, false );
	id( "compression-budget" ).value = "6000";
	id( "compression-trigger" ).value = "4800";
	await id( "use-model" ).onclick();
	assert.equal( request.model, "alpha" );
	assert.deepEqual( request.options.compression, { budget: 6000, trigger: 4800, keep: 2, self_review: true } );
	assert.equal( request.confirm, true );
	assert.equal( document.getElementById( "allow-service" ), null );
	assert.equal( id( "service-key" ).value, "" );
	assert.equal( elements.prompt.value, "不传送这段草稿" );
	assert.equal( elements.send.disabled, false );
} );

// ND-Astralan · 同名模型必须按服务区分，档案与会话分别校验版本。
test( "已选会话快捷切换同名模型和强度，设置页仅改默认，切换会话不串版本", async () => {
	const service = ( port, label ) => ( { provider: "local", endpoint: "http://127.0.0.1:" + port + "/v1", protocol: "chat_completions",
		models: [ { id: "fixture", label, effort: "high", reasoning: { enabled: true, mapping: { high: "high", none: "none" } } } ] } );
	const a = service( 32101, "甲" ), b = service( 32102, "乙" );
	const defaults = { services: [ a, b ], saved_model: "fixture", endpoint: a.endpoint, revision: "r0" };
	const writes = [], versions = [ "48111470-c172-40e3-98ff-1c2946856091", "48111470-c172-40e3-98ff-1c2946856092" ];
	let binding = null, settings;
	const page = await startPage( defaults, ( url, body ) => {
		if( url.endsWith( "/select" ) ) {
			return json( { messages: [ { role: "user", content: "历史" } ], selection: url.includes( "/test/" ) ? binding : null } );
		}
		if( url === "/api/sessions/test/model" ) {
			writes.push( body );
			binding = { ...body.selection, version: versions[writes.length - 1], problem: null };
			return json( { selection: binding } );
		}
		if( url.endsWith( "/connect" ) ) {
			settings = body;
			return json( { ...defaults, revision: "r1", saved_model: "new", services: [ { ...a, models: [ { id: "new" } ] }, b ] } );
		}
	} );
	const { id, document, state } = page;
	await page.selectSession( "test" );
	document.querySelector( ".model-pill" ).click();
	const buttons = Array.from( id( "quick-list" ).querySelectorAll( "button" ) );
	buttons.find( item => item.textContent.startsWith( "乙" ) ).click();
	await tick();
	const choice = { provider: b.provider, protocol: b.protocol, endpoint: b.endpoint, model: "fixture", effort: "high" };
	assert.deepEqual( writes[0], { revision: "r0", version: null, selection: choice } );
	assert.equal( id( "model-name" ).textContent, "乙" );
	assert.equal( settings, undefined );
	await id( "model-library" ).onclick();
	id( "model-id" ).value = "new";
	id( "model-id" ).dispatchEvent( new page.window.Event( "input" ) );
	await id( "use-model" ).onclick();
	assert.equal( settings.revision, "r0" );
	assert.equal( settings.model, "new" );
	assert.equal( id( "model-name" ).textContent, "乙" );
	id( "quick-effort" ).click();
	id( "quick-list" ).querySelector( '[data-level="none"]' ).click();
	await tick();
	assert.deepEqual( writes[1], { revision: "r1", version: versions[0], selection: { ...choice, effort: "none" } } );
	await page.selectSession( "other" );
	assert.equal( state.selection, null );
	assert.equal( id( "model-name" ).textContent, "new" );
	await page.selectSession( "test" );
	assert.equal( state.selection.version, versions[1] );
	assert.equal( id( "model-name" ).textContent, "乙" );
	binding.problem = "模型已移除";
	await page.selectSession( "test" );
	typePrompt( page, "不可回退到默认" );
	assert.ok( id( "messages" ).textContent.includes( "历史" ) && id( "send" ).disabled );
	assert.equal( writes.length, 2 );
} );

test( "首发绑定档案版本，直发使用独立会话版本，409 后不自动重投", async () => {
	const endpoint = "http://127.0.0.1:32101/v1", version = "48111470-c172-40e3-98ff-1c2946856093";
	const service = { provider: "local", endpoint, protocol: "chat_completions" };
	let create;
	const sent = [];
	const page = await startPage( { services: [ { ...service, models: [ { id: "fixture" } ] } ], saved_model: "fixture", revision: "profile" }, ( url, body, headers ) => {
		if( url === "/api/sessions" && body ) {
			create = body;
			return json( { id: "test", title: "新会话", selection: { ...service, model: "fixture", effort: null, version, problem: null } } );
		}
		if( url.endsWith( "/turns" ) ) {
			sent.push( { url, body, headers } );
			return new Response( "版本已变化", { status: 409 } );
		}
		if( url.endsWith( "/messages" ) ) { return json( { messages: [], running: false } ); }
	} );
	typePrompt( page, "首发" );
	page.elements.form.dispatchEvent( new page.window.Event( "submit", { cancelable: true } ) );
	await tick();
	await tick();
	assert.equal( create.pin, true );
	assert.equal( create.revision, "profile" );
	assert.equal( sent.length, 1 );
	assert.equal( sent[0].url, "/api/sessions/test/turns" );
	assert.equal( sent[0].headers["x-aetherisle-selection"], version );
	assert.equal( sent[0].body.revision, "profile" );
	assert.equal( page.elements.prompt.value, "首发" );
} );

async function strengthPage( provider, model, protocol = "chat_completions" ) {
	const changes = [];
	const service = { provider, protocol, endpoint: "https://example.invalid/v1", models: [ model ] };
	const page = await startPage( { services: [ service ], saved_model: model.id, revision: "r0",
		reasoning_presets: JSON.parse( load( "../providers/reasoning.json" ) ) }, ( url, body ) => {
		if( !url.endsWith( "/connect" ) ) { return; }
		changes.push( body );
		return json( { revision: "r" + changes.length, saved_model: body.model,
			services: [ { ...service, models: [ { ...body.options, id: body.model } ] } ] } );
	} );
	const id = page.id;
	async function choose( level ) {
		id( "quick-effort" ).click();
		assert.ok( id( "quick-models" ).open && id( "quick-search" ).hidden );
		const item = id( "quick-list" ).querySelector( '[data-level="' + level + '"]' );
		assert.ok( item, "应包含档位 " + level );
		item.click();
		await tick();
		assert.equal( id( "quick-models" ).open, false );
	}
	return { ...page, changes, choose };
}

test( "内置档位可从默认直接切换，保留草稿和输出设置，模型菜单独立", async () => {
	const model = { id: "deepseek-flash", label: "日常", max_output_tokens: 1500, compression: { keep: 2, budget: 8000, trigger: 6000 } };
	const { id, changes, choose, calls, elements, state, document } = await strengthPage( "deepseek", model );
	elements.prompt.value = "私人草稿";
	state.attachments = [ { name: "未发送的附件" } ];
	assert.equal( id( "quick-effort" ).hidden, false );
	await choose( "high" );
	assert.deepEqual( Array.from( id( "quick-list" ).children, row => row.dataset.level ), [ "default", "none", "low", "high", "max" ] );
	await choose( "default" );
	assert.equal( id( "quick-effort" ).hidden, false );
	assert.equal( changes[1].options.effort, null );
	await choose( "none" );
	assert.equal( changes[2].options.effort, "none" );
	assert.deepEqual( changes.map( r => r.revision ), [ "r0", "r1", "r2" ] );
	assert.equal( changes[2].options.max_output_tokens, 1500 );
	assert.deepEqual( changes[2].options.compression, model.compression );
	assert.equal( elements.prompt.value, "私人草稿" );
	assert.equal( state.attachments[0].name, "未发送的附件" );
	assert.doesNotMatch( JSON.stringify( changes ), /未发送的附件|私人草稿/ );
	assert.ok( !calls.some( url => /\/(models|turns)$/.test( url ) ) );
	document.querySelector( ".model-pill" ).click();
	assert.equal( id( "quick-search" ).hidden, false );
	assert.equal( id( "quick-list" ).querySelector( "[data-level]" ), null );
} );

test( "关闭调节会清空强度，官方模型未列入预设也不会显示其他型号的档位", async () => {
	const { id, changes } = await strengthPage( "deepseek", { id: "deepseek-flash", effort: "high" } );
	await id( "model-library" ).onclick();
	assert.ok( id( "reasoning" ).checked && id( "reasoning-custom" ).hidden );
	id( "reasoning" ).checked = false;
	id( "reasoning" ).onchange();
	await id( "use-model" ).onclick();
	assert.deepEqual( changes[0].options.reasoning, { enabled: false } );
	assert.equal( changes[0].options.effort, null );
	assert.equal( id( "quick-effort" ).hidden, true );
	const unknown = await strengthPage( "deepseek", { id: "deepseek-flash-new" } );
	assert.ok( unknown.id( "quick-effort" ).hidden );
	await unknown.id( "model-library" ).onclick();
	assert.ok( unknown.id( "reasoning" ).disabled );
	const gemini = await strengthPage( "gemini", { id: "models/gemini-3-pro-preview" }, "gemini" );
	await gemini.choose( "low" );
	assert.deepEqual( Array.from( gemini.id( "quick-list" ).children, row => row.dataset.level ), [ "default", "low", "high" ] );
} );

test( "同名中转模型独立设置映射，改变地址不复用旧映射", async () => {
	const { id, choose, changes } = await strengthPage( "custom", { id: "deepseek-flash" }, "responses" );
	assert.ok( id( "quick-effort" ).hidden );
	await id( "model-library" ).onclick();
	id( "reasoning" ).checked = true;
	id( "reasoning" ).onchange();
	assert.ok( id( "deepseek-format" ).hidden );
	const field = id( "reasoning-mapping" ).querySelector( '[aria-label="高档 API 参数值"]' );
	field.value = "custom_high";
	field.oninput();
	await id( "use-model" ).onclick();
	assert.equal( changes[0].options.reasoning.mapping.high, "custom_high" );
	await choose( "high" );
	assert.equal( changes[1].options.effort, "high" );
	assert.equal( changes[1].options.reasoning.mapping.high, "custom_high" );
	await id( "model-library" ).onclick();
	id( "service-url" ).value = "https://another.invalid/v1";
	id( "service-url" ).oninput();
	id( "model-id" ).value = "deepseek-flash";
	id( "model-id" ).oninput();
	assert.equal( id( "reasoning" ).checked, false );
} );

test( "只存过强度的旧版模型在切回默认后仍可调节", async () => {
	const { id, choose, changes } = await strengthPage( "custom", { id: "old", effort: "medium" } );
	await choose( "default" );
	assert.ok( !id( "quick-effort" ).hidden );
	await choose( "medium" );
	assert.deepEqual( changes[1].options.reasoning.mapping, { medium: "medium" } );
} );

test( "快捷模型在本地分组搜索，点击即切换，不重新读取目录", async () => {
	const service = { name: "试验服", provider: "custom", protocol: "responses", endpoint: "https://example.invalid/v1",
		models: [ { id: "a" }, { id: "b", effort: "high" } ] };
	let request;
	const { id, calls, document } = await startPage( { services: [ service ], saved_model: "a" }, ( url, body ) => {
		if( url.endsWith( "/connect" ) ) { request = body; return json( { saved_model: body.model, revision: "r2" } ); }
	} );
	document.querySelector( ".model-pill" ).click();
	id( "quick-search" ).value = "b";
	id( "quick-search" ).oninput();
	const buttons = id( "quick-list" ).querySelectorAll( "button" );
	assert.equal( buttons.length, 1 );
	buttons[0].click();
	await tick();
	assert.equal( request.model, "b" );
	assert.equal( request.source.protocol, "responses" );
	assert.equal( request.options.effort, "high" );
	assert.equal( calls.some( url => url.endsWith( "/models" ) ), false );
	assert.equal( id( "quick-models" ).open, false );
} );

test( "更改自定义服务会清除旧密钥，迟到的模型列表不得覆盖新地址", async () => {
	let resolve;
	const pending = new Promise( done => { resolve = done; } );
	const { id } = await startPage( {}, url => url.endsWith( "/models" ) ? pending : null );
	await id( "model-library" ).onclick();
	id( "provider-list" ).children[1].click();
	const url = id( "service-url" );
	url.value = "https://example.invalid/v1";
	url.oninput();
	id( "service-key" ).value = "test";
	const loading = id( "fetch-models" ).onclick();
	url.value = "https://other.invalid/v1";
	url.oninput();
	resolve( json( { models: [ "stale" ] } ) );
	await loading;
	assert.equal( id( "service-key" ).value, "" );
	assert.equal( id( "model-list" ).children.length, 0 );
	assert.equal( id( "use-model" ).disabled, true );
} );

test( "离线管理可从空白页进入，操作另一行不会切换会话或丢失草稿", async () => {
	const sessions = [ { id: "test", title: "当前", updated_at: 12 }, { id: "b", title: "另一条", updated_at: 4 } ];
	let archived = [];
	const { id, elements, selectSession, document, state } = await startPage( {}, ( url, body ) => {
		if( url === "/api/sessions" ) { return json( { sessions, archived } ); }
		if( url === "/api/sessions/b/archive" ) { archived = body.archived ? [ "b" ] : []; return json( {} ); }
	} );
	elements.manage.click();
	assert.equal( id( "library" ).hidden, false );
	assert.equal( id( "library-list" ).childElementCount, 2 );
	id( "return-chat" ).click();
	await selectSession( "test" );
	await tick();
	id( "session-usage" ).click();
	assert.equal( id( "usage-dialog" ).hidden, false );
	assert.notEqual( id( "usage-dialog" ).tagName, "DIALOG" );
	elements.prompt.value = "正在编辑";
	const other = elements.list.querySelectorAll( ".session-more" )[1];
	other.getBoundingClientRect = () => ( { right: 70, bottom: 90 } );
	other.click();
	document.querySelector( ".session-popup" ).lastElementChild.click();
	await tick();
	assert.equal( state.archived.has( "b" ), true );
	assert.equal( state.selected, "test" );
	assert.equal( elements.prompt.value, "正在编辑" );
} );

// 将统计请求留给测试按指定顺序完成，模拟慢请求跨越收起、重新展开和退出管理页。
async function profileUsagePage() {
	const requests = [];
	const page = await startPage( { agent_id: "first" }, ( url, body, headers, method ) => {
		if( url !== "/api/personal/usage" ) { return; }
		return new Promise( resolve => { requests.push( { resolve, method, body, profile: headers["x-aetherisle-profile"] } ); } );
	} );
	page.elements.manage.click();
	await tick();
	const { id } = page;
	return { ...page, requests, toggle: id( "profile-usage-toggle" ), panel: id( "profile-usage-panel" ),
		details: id( "profile-usage-details" ), note: id( "profile-usage-note" ) };
}

test( "档案用量按需读取，统计不受会话筛选影响，也不覆盖单会话用量", async () => {
	const { id, elements, requests, toggle, panel, details, note } = await profileUsagePage();
	assert.ok( id( "library" ).contains( panel ) && panel.hidden );
	const scope = id( "library-scope" );
	scope.value = "archive";
	assert.equal( scope.value, "archive" );
	scope.onchange();
	assert.equal( id( "library-list" ).querySelector( ".library-open" ), null );
	assert.equal( requests.length, 0 );
	toggle.click();
	assert.equal( requests.length, 1 );
	assert.equal( requests[0].method, "GET" );
	assert.equal( requests[0].body, undefined );
	assert.equal( requests[0].profile, "first" );
	requests[0].resolve( json( { requests_with_usage: 17, scope: "当前档案所有会话，含归档及摘要",
		usage: { input_tokens: 731, output_tokens: 47, cached_input_tokens: 91, cache_creation_input_tokens: 38, reasoning_tokens: 13,
			cost: { status: "known", amount_usd: "0.123456789012345678" } } } ) );
	await tick();
	assert.equal( panel.hidden, false );
	const values = Array.from( details.querySelectorAll( "dd" ), item => item.textContent );
	for( const value of [ "17", "731", "47", "91", "38", "13", "$0.123456789012345678" ] ) {
		assert.ok( values.includes( value ), "未显示 " + value );
	}
	assert.match( note.textContent, /含归档及摘要/ );
	assert.equal( scope.value, "archive" );
	assert.equal( id( "session-usage" ).hidden, true );
	assert.equal( elements.title.textContent, "新会话" );
	toggle.click();
	assert.ok( panel.hidden );
	assert.equal( requests.length, 1 );
} );

test( "收起或离开管理页后，较早的档案用量和错误都不能覆盖新结果", async () => {
	const { id, elements, requests, toggle, panel, details, note } = await profileUsagePage();
	toggle.click();
	toggle.click();
	assert.ok( panel.hidden );
	toggle.click();
	requests[1].resolve( json( { requests_with_usage: 2, usage: { input_tokens: 41, output_tokens: 7 }, scope: "第二次统计" } ) );
	await tick();
	const current = details.textContent;
	assert.match( current, /41/ );
	requests[0].resolve( json( { requests_with_usage: 9, usage: { input_tokens: 998, output_tokens: 8 }, scope: "旧统计" } ) );
	await tick();
	assert.equal( details.textContent, current );
	assert.match( note.textContent, /第二次统计/ );
	toggle.click();
	toggle.click();
	id( "return-chat" ).click();
	assert.ok( id( "management" ).hidden );
	elements.manage.click();
	assert.ok( panel.hidden );
	toggle.click();
	requests[3].resolve( json( { requests_with_usage: 0, usage: {}, scope: "新统计" } ) );
	await tick();
	const empty = note.textContent;
	assert.match( empty, /暂无|没有|尚无|尚未|未记录|无记录/ );
	assert.doesNotMatch( details.textContent, /41|998/ );
	requests[2].resolve( new Response( "过期错误", { status: 503 } ) );
	await tick();
	assert.equal( note.textContent, empty );
	assert.equal( panel.hidden, false );
} );

test( "单会话分项都能精确显示，合计超出安全整数时不显示舍入值", async () => {
	const { selectSession, id } = await startPage( {}, url => {
		if( url === "/api/sessions/test/usage" ) {
			return json( { requests_with_usage: 1, usage: { input_tokens: Number.MAX_SAFE_INTEGER, output_tokens: 2 } } );
		}
	} );
	await selectSession( "test" );
	await tick();
	const button = id( "session-usage" );
	assert.equal( button.hidden, false );
	assert.doesNotMatch( button.textContent.replace( /,/g, "" ), /9007199254740992|NaN|Infinity/ );
	button.click();
	assert.match( id( "usage-details" ).textContent.replace( /,/g, "" ), /9007199254740991/ );
} );

test( "不显示超出安全整数的错误合计，用量失败仍可打开原会话", async () => {
	const { id, requests, toggle, details, note, state } = await profileUsagePage();
	toggle.click();
	// 两个分项均安全，合计却会被 Number 舍入为 9007199254740992。
	requests[0].resolve( json( { requests_with_usage: 1, usage: { input_tokens: Number.MAX_SAFE_INTEGER, output_tokens: 2 } } ) );
	await tick();
	const numbers = details.textContent.replace( /[,，\s]/g, "" );
	assert.match( numbers, /9007199254740991/ );
	assert.doesNotMatch( numbers, /9007199254740992|NaN|Infinity/ );
	id( "library-refresh" ).click();
	assert.equal( requests.length, 2 );
	requests[1].resolve( new Response( "测试用量读取失败", { status: 503 } ) );
	await tick();
	assert.match( note.textContent, /失败|错误|无法/ );
	assert.doesNotMatch( details.textContent.replace( /,/g, "" ), /9007199254740991/ );
	assert.doesNotMatch( id( "library-note" ).textContent, /失败|错误/ );
	id( "library-list" ).querySelector( ".library-open" ).click();
	await tick();
	assert.equal( state.selected, "test" );
	assert.match( id( "session-usage" ).textContent, /34 tok/ );
	assert.equal( requests.length, 2 );
} );

test( "全选只覆盖当前结果，混选只提交需要变更的会话", async () => {
	const sessions = [ "a", "b", "c" ].map( id => ( { id, title: id, updated_at: 1 } ) );
	const posts = [];
	const { id, elements } = await startPage( {}, ( url, body ) => {
		if( url === "/api/sessions" ) { return json( { sessions, archived: [ "b" ] } ); }
		if( url === "/api/sessions/search" ) { return json( sessions.slice( 0, 2 ) ); }
		if( url.endsWith( "/archive" ) ) { posts.push( [ url, body.archived ] ); return json( {} ); }
	} );
	elements.manage.click();
	const all = id( "library-all" ), scope = id( "library-scope" ), query = id( "library-query" );
	const pick = value => { all.checked = value; all.onchange( { target: all } ); };
	const first = id( "library-list" ).querySelector( "input" );
	first.checked = true;
	first.onchange();
	assert.equal( all.indeterminate, true );
	assert.equal( id( "batch-restore" ).disabled, true );
	pick( true );
	assert.equal( all.indeterminate, false );
	assert.match( id( "batch-archive" ).textContent, /2/ );
	assert.match( id( "batch-restore" ).textContent, /1/ );
	query.value = "关键词";
	query.oninput();
	assert.equal( all.disabled, true );
	await id( "batch-archive" ).onclick();
	assert.deepEqual( posts, [] );
	await id( "library-refresh" ).onclick();
	pick( true );
	await id( "batch-archive" ).onclick();
	assert.deepEqual( posts, [ [ "/api/sessions/a/archive", true ] ] );
	pick( true );
	scope.value = "archive";
	await scope.onchange();
	assert.equal( all.checked, false );
	assert.equal( id( "batch-restore" ).disabled, true );
	pick( true );
	await id( "batch-restore" ).onclick();
	assert.deepEqual( posts[1], [ "/api/sessions/b/archive", false ] );
} );

test( "搜索晚到不能复活旧勾选，批量失败仅保留刷新后仍需重试的项", async () => {
	const sessions = [ "a", "b", "c" ].map( id => ( { id, title: id, updated_at: 1 } ) );
	let resolve, archived = [];
	const { id, elements } = await startPage( {}, ( url ) => {
		if( url === "/api/sessions" ) { return json( { sessions, archived } ); }
		if( url === "/api/sessions/search" ) { return new Promise( done => { resolve = done; } ); }
		if( url.endsWith( "/archive" ) ) {
			archived = [ "a", "c" ];
			if( !url.endsWith( "/a/archive" ) ) { throw Error( "网络中断" ); }
			return json( {} );
		}
	} );
	elements.manage.click();
	const all = id( "library-all" ), scope = id( "library-scope" ), query = id( "library-query" );
	query.value = "旧条件";
	const previous = scope.onchange();
	query.value = "";
	await scope.onchange();
	all.checked = true;
	all.onchange( { target: all } );
	resolve( json( [] ) );
	await previous;
	assert.equal( all.checked, true );
	await id( "batch-archive" ).onclick();
	const checks = Array.from( id( "library-list" ).querySelectorAll( "input" ) );
	assert.deepEqual( checks.filter( check => check.checked ).map( check => check.getAttribute( "aria-label" ) ), [ "选择 b" ] );
	assert.equal( all.indeterminate, true );
	assert.match( id( "library-note" ).textContent, /1 \/ 3/ );
	assert.equal( id( "batch-restore" ).disabled, true );
} );

test( "核心提示用档案值，明确清空后不回填，恢复默认也要保存才生效", async () => {
	const saved = [];
	const { id } = await startPage( { default_core_prompt: "来自运行时的两句默认提示" }, ( url, body ) => {
		if( url === "/api/personal/preferences" ) { saved.push( body.core_prompt ); return new Response( null, { status: 204 } ); }
	} );
	const open = () => id( "nav-preferences" ).click();
	const save = () => id( "preferences-form" ).onsubmit( { preventDefault() {} } );
	open();
	const core = id( "core-prompt" );
	assert.equal( core.value, "来自运行时的两句默认提示" );
	core.value = "用户的提示";
	await save();
	id( "clear-core-prompt" ).click();
	assert.deepEqual( saved, [ "用户的提示" ] );
	await save();
	open();
	assert.equal( core.value, "" );
	id( "reset-core-prompt" ).click();
	assert.equal( core.value, "来自运行时的两句默认提示" );
	assert.deepEqual( saved, [ "用户的提示", "" ] );
	await save();
	assert.equal( saved[2], core.value );
} );

test( "默认档案没有预设名字，保存本地称呼不会自动开启共享", async () => {
	let preferences;
	const { id, document, selectSession } = await startPage( {}, ( url, body ) => {
		if( url === "/api/status" ) { return json( { profile: "default", workspace: "D:/AetherIsle", personal: info } ); }
		if( url === "/api/personal/preferences" ) { preferences = body; return new Response( null, { status: 204 } ); }
	} );
	assert.equal( document.querySelector( ".welcome h1" ).textContent, "新会话" );
	await selectSession( "test" );
	id( "nav-preferences" ).click();
	id( "agent-name" ).value = "星澜";
	id( "user-name" ).value = "梦";
	await id( "preferences-form" ).onsubmit( { preventDefault() {} } );
	assert.equal( preferences.identity.share_names, false );
	assert.equal( document.querySelector( ".welcome h1" ).textContent, "星澜" );
	assert.match( document.querySelector( ".user .message-heading" ).textContent, /梦/ );
} );

test( "设置是独立页面，模型只有一份表单，切换页面清空密钥并保留聊天位置和草稿", async () => {
	const { id, document, elements } = await startPage();
	elements.scroll.scrollTop = 417;
	elements.prompt.value = "仍未发出的内容";
	id( "personal-settings" ).click();
	assert.equal( document.querySelector( ".shell" ).hidden, true );
	assert.equal( id( "general" ).hidden, false );
	id( "nav-preferences" ).click();
	assert.equal( id( "general" ).hidden, true );
	assert.equal( id( "preferences" ).hidden, false );
	assert.equal( id( "preferences" ).closest( "dialog" ), null );
	assert.ok( !id( "personal-nav" ).contains( id( "model-library" ) ) );
	assert.ok( id( "model-picker" ).contains( id( "probe-model" ) ) );
	await id( "model-library" ).onclick();
	assert.equal( id( "model-picker" ).hidden, false );
	assert.equal( id( "preferences" ).hidden, true );
	id( "service-key" ).value = "sample";
	id( "nav-plugins" ).click();
	assert.equal( id( "service-key" ).value, "" );
	elements.scroll.scrollTop = 0;
	id( "return-chat" ).click();
	assert.equal( elements.scroll.scrollTop, 417 );
	assert.equal( elements.prompt.value, "仍未发出的内容" );
	assert.equal( document.querySelector( ".shell" ).hidden, false );
} );

test( "聊天侧栏只在便携模式提供快切，先落盘草稿，重复点击仅切一次", async () => {
	const single = await startPage();
	assert.equal( single.id( "profile-switcher" ).hidden, true );
	const service = draftService(), requests = [];
	const { id, elements, window, document } = await startPage( { agent_id: "first", drafts: true }, ( url, body, headers ) => {
		if( url !== "/api/personal/profiles" ) { return service.handler( url, body ); }
		assert.equal( headers["x-aetherisle-profile"], "first" );
		if( body ) { requests.push( { body, draft: service.writes.at( -1 )?.text } ); }
		return json( { current: "first", profiles: [ { name: "default", id: "first" }, { name: "乙", id: "second" } ] } );
	} );
	const trigger = id( "profile-switcher" ), popup = id( "quick-profiles" );
	assert.equal( trigger.hidden, false );
	elements.prompt.value = "留在原档案";
	elements.prompt.dispatchEvent( new window.Event( "input" ) );
	await trigger.onclick();
	const first = document.querySelector( "#quick-profile-list [aria-current]" );
	assert.match( first.textContent, /默认档案/ );
	first.click();
	assert.equal( popup.open, false );
	assert.equal( id( "management" ).hidden, true );
	await trigger.onclick();
	const next = id( "quick-profile-list" ).querySelectorAll( "button" )[1];
	const switching = next.onclick();
	next.click();
	await switching;
	assert.deepEqual( requests, [ { body: { action: "use", name: "乙", id: "second" }, draft: "留在原档案" } ] );
} );

test( "档案列表请求晚到不覆盖新列表，忙碌和保存冲突均留在原档案", async () => {
	const service = draftService();
	let answer, count = 0, switched = false;
	const list = name => json( { current: "one", profiles: [ { name, id: "other" } ] } );
	const { id, elements, window, state } = await startPage( { agent_id: "one", drafts: true }, ( url, body ) => {
		if( url.startsWith( "/api/personal/drafts/" ) && body ) { return new Response( "草稿版次不符", { status: 409 } ); }
		if( url !== "/api/personal/profiles" ) { return service.handler( url, body ); }
		if( body ) { switched = true; }
		if( !count++ ) { return new Promise( resolve => { answer = resolve; } ); }
		return list( "新的名称" );
	} );
	const trigger = id( "profile-switcher" ), popup = id( "quick-profiles" );
	const old = trigger.onclick();
	popup.querySelector( ".close-dialog" ).click();
	await trigger.onclick();
	answer( list( "过时的名称" ) );
	await old;
	const next = id( "quick-profile-list" ).querySelector( "button" );
	assert.equal( next.textContent, "新的名称" );
	state.remoteRunning = true;
	next.click();
	assert.match( id( "quick-profile-note" ).textContent, /任务结束/ );
	state.remoteRunning = false;
	elements.prompt.value = "保留这句";
	elements.prompt.dispatchEvent( new window.Event( "input" ) );
	await next.onclick();
	assert.equal( switched, false );
	assert.equal( popup.open, true );
	assert.equal( elements.prompt.value, "保留这句" );
	assert.equal( id( "quick-profile-note" ).hidden, false );
	id( "quick-profile-manage" ).click();
	await tick();
	assert.equal( popup.open, false );
	assert.equal( id( "profiles" ).hidden, false );
} );

test( "左键切换档案，右键打开档案菜单，当前档案不会重复切换", async () => {
	const posts = [];
	const { id, document, window } = await startPage( { agent_id: "first" }, ( url, body ) => {
		if( url === "/api/personal/profiles" ) {
			if( body ) { posts.push( body ); }
			return json( { current: "first", profiles: [ { name: "甲", id: "first" }, { name: "乙", id: "second" } ] } );
		}
	} );
	assert.ok( !id( "save-state" ).textContent.includes( "草稿" ) );
	id( "personal-settings" ).click();
	id( "manage-profiles" ).click();
	await tick();
	const [ first, second ] = id( "profile-list" ).querySelectorAll( ".profile-select" );
	first.click();
	const rightClick = new window.Event( "contextmenu", { bubbles: true, cancelable: true } );
	second.parentElement.oncontextmenu( rightClick );
	assert.ok( rightClick.defaultPrevented );
	assert.match( document.querySelector( ".session-popup" ).textContent, /复制档案 ID/ );
	assert.deepEqual( posts, [] );
	document.dispatchEvent( Object.assign( new window.Event( "keydown" ), { key: "Escape" } ) );
	assert.equal( document.querySelector( ".session-popup" ), null );
	second.click();
	await tick();
	assert.deepEqual( posts, [ { action: "use", name: "乙", id: "second" } ] );
} );

test( "档案改名先核对，取消不写入，可连续改名且不切换会话", async () => {
	const writes = [];
	const item = { id: "first", name: "default" };
	const { id, document, elements } = await startPage( { agent_id: item.id }, ( url, body ) => {
		if( url !== "/api/personal/profiles" ) { return; }
		if( !body ) { return json( { current: item.id, profiles: [ item ] } ); }
		writes.push( body );
		item.name = body.new_name;
		return json( { renamed: item.id, name: item.name } );
	} );
	elements.prompt.value = "保留未发送的内容";
	id( "personal-settings" ).click();
	id( "manage-profiles" ).click();
	await tick();
	const open = () => {
		id( "profile-list" ).querySelector( ".session-more" ).click();
		Array.from( document.querySelectorAll( ".session-popup button" ) ).find( b => b.textContent === "重命名" ).click();
	};
	const submit = () => id( "profile-rename-form" ).onsubmit( { preventDefault() {} } );
	open();
	id( "profile-new-name" ).value = "放弃";
	await submit();
	id( "profile-rename-back" ).click();
	id( "profile-rename-back" ).click();
	assert.deepEqual( writes, [] );
	for( const name of [ "甲", "乙", "甲" ] ) {
		const old = item.name, count = writes.length;
		open();
		id( "profile-new-name" ).value = name;
		await submit();
		assert.equal( writes.length, count );
		assert.match( id( "profile-rename-review" ).textContent, new RegExp( "改为「" + name + "」" ) );
		await submit();
		assert.deepEqual( writes.at( -1 ), { action: "rename", id: "first", name: old, new_name: name, confirmed: true } );
		assert.equal( id( "active-profile" ).textContent, name );
		assert.equal( id( "workspace-name" ).textContent, name );
		assert.equal( elements.prompt.value, "保留未发送的内容" );
	}
} );

test( "导入旧档案时只使用最后一次预览，已存在的 ID 不能重导，不自动切换", async () => {
	const imports = [];
	let finish;
	const { id } = await startPage( { agent_id: "first" }, ( url, body ) => {
		if( url === "/api/personal/profiles" ) { return json( { current: "first", profiles: [ { id: "first", name: "甲" } ] } ); }
		if( url !== "/api/personal/profiles/import" ) { return; }
		if( !body ) { return json( { locations: [ "D:/old" ] } ); }
		if( body.action === "preview" ) {
			if( body.source === "D:/old" ) { return new Promise( resolve => { finish = resolve; } ); }
			return json( { profiles: [
				{ name: "甲", id: "first", bytes: 900, imported: true, suggestion: "甲-2" },
				{ name: "乙", id: "second", bytes: 900, imported: false, suggestion: "乙" },
			] } );
		}
		imports.push( body );
		return json( { id: "second", name: body.new_name, sessions: 1, messages: 3 } );
	} );
	id( "personal-settings" ).click();
	id( "manage-profiles" ).click();
	await tick();
	await id( "open-profile-import" ).onclick();
	const near = id( "import-nearby" ), path = id( "import-path" ), select = id( "import-source-profile" );
	near.value = "D:/old";
	near.onchange();
	path.value = '"E:/other"';
	path.oninput();
	await id( "import-preview" ).onclick();
	finish( json( { profiles: [] } ) );
	await tick();
	assert.equal( select.value, "second" );
	assert.equal( id( "profile-import-error" ).textContent, "" );
	select.value = "first";
	select.onchange();
	assert.equal( id( "import-submit" ).disabled, true );
	select.value = "second";
	select.onchange();
	assert.equal( id( "import-submit" ).disabled, false );
	assert.deepEqual( imports, [] );
	await id( "profile-import-form" ).onsubmit( { preventDefault() {} } );
	assert.deepEqual( imports, [ { action: "copy", source: "E:/other", id: "second", name: "乙", new_name: "乙", confirmed: true } ] );
	assert.equal( id( "active-profile" ).textContent, "甲" );
	assert.equal( id( "profile-import" ).open, false );
} );

test( "本机服务正常时不显示灯，断开可重试，档案过期有单独提示", async () => {
	let mode = "down";
	const { id, calls } = await startPage( { agent_id: "a" }, ( url, body, headers ) => {
		if( url !== "/api/health" ) { return; }
		assert.equal( headers["x-aetherisle-profile"], "a" );
		if( mode === "down" ) { throw Error( "offline" ); }
		if( mode === "stale" ) { return new Response( "", { status: 409 } ); }
		return json( { running: true } );
	} );
	assert.equal( id( "service-alert" ).hidden, true );
	assert.equal( id( "connection-dot" ).hidden, true );
	const count = calls.length;
	for( const state of [ "down", "stale", "ok" ] ) {
		mode = state;
		await id( "service-check" ).onclick();
		assert.equal( id( "service-alert" ).hidden, state === "ok" );
		if( state === "down" ) { assert.match( id( "service-label" ).textContent, /未连接.*重试/ ); }
		if( state === "stale" ) { assert.match( id( "service-label" ).textContent, /档案已切换/ ); }
	}
	assert.deepEqual( calls.slice( count ), Array( 3 ).fill( "/api/health" ) );
} );

test( "未提供草稿服务时快捷入口保护文字和附件，不提供直接丢弃按钮", async () => {
	const posts = [];
	const { id, state, elements } = await startPage( { agent_id: "a" }, ( url, body ) => {
		if( url !== "/api/personal/profiles" ) { return; }
		if( body ) { posts.push( body ); }
		return json( { current: "a", profiles: [ { name: "乙", id: "b" } ] } );
	} );
	await id( "profile-switcher" ).onclick();
	const list = id( "quick-profile-list" ), next = list.querySelector( "button" );
	elements.prompt.value = "未发内容";
	await next.onclick();
	assert.match( id( "quick-profile-note" ).textContent, /未发送/ );
	elements.prompt.value = "";
	state.attachments = [ { name: "未发文件" } ];
	await next.onclick();
	assert.deepEqual( posts, [] );
	assert.equal( list.querySelector( ".discard-drafts" ), null );
	assert.equal( state.attachments[0].name, "未发文件" );
} );

test( "便携请求绑定档案，未发送附件阻止直接切换", async () => {
	const posts = [];
	const { id, state, elements } = await startPage( { agent_id: "first" }, ( url, body, headers ) => {
		if( url !== "/api/status" ) { assert.equal( headers["x-aetherisle-profile"], "first" ); }
		if( url === "/api/personal/profiles" ) {
			if( body ) { posts.push( body ); }
			return json( { current: "first", profiles: [ { name: "甲", id: "first" }, { name: "乙", id: "second" } ] } );
		}
	} );
	state.attachments = [ { name: "笔记" } ];
	id( "personal-settings" ).click();
	id( "manage-profiles" ).click();
	await tick();
	id( "profile-list" ).querySelectorAll( ".profile-select" )[1].click();
	assert.ok( id( "profile-list" ).querySelector( ".discard-drafts" ) );
	assert.deepEqual( posts, [] );
	id( "return-chat" ).click();
	assert.equal( state.attachments[0].name, "笔记" );
	assert.equal( elements.prompt.value, "" );
} );

test( "插件只在启用后注册独立页面，插件文字不会作为 HTML 渲染", async () => {
	let enabled = false;
	const { id } = await startPage( {}, ( url, body ) => {
		if( url !== "/api/personal/integrations" ) { return; }
		if( body ) { enabled = body.enabled; return json( { revision: "updated" } ); }
		return json( { servers: [], plugins: [ { enabled, channel: "development",
			manifest: { name: "star", scope: "profile", page: "便签", context_hint: "<b>星空</b>" } } ] } );
	} );
	id( "personal-settings" ).click();
	id( "nav-plugins" ).click();
	await tick();
	assert.equal( id( "extension-pages" ).childElementCount, 0 );
	const toggle = id( "plugin-list" ).querySelector( "input.switch" );
	toggle.checked = true;
	await toggle.onchange();
	assert.ok( enabled );
	id( "extension-pages" ).querySelector( "button" ).click();
	assert.equal( id( "extension" ).hidden, false );
	assert.match( id( "extension" ).textContent, /<b>星空<\/b>/ );
	assert.equal( id( "extension" ).querySelector( "b" ), null );
} );

async function openServers( failFirst = false ) {
	const writes = [];
	const { id, window } = await startPage( { agent_id: "first", revision: "r1" }, ( url, body, headers, method ) => {
		if( url === "/api/personal/integrations" && !body ) { return json( { plugins: [], servers: [ { name: "existing", enabled: false } ] } ); }
		if( url !== "/api/personal/integrations" || !body ) { return; }
		writes.push( { method, profile: headers["x-aetherisle-profile"], revision: headers["x-aetherisle-revision"], body } );
		if( failFirst && writes.length === 1 ) { return new Response( "服务重名", { status: 400 } ); }
		return json( { revision: "r2" } );
	} );
	id( "personal-settings" ).click();
	id( "nav-mcp" ).click();
	await tick();
	function create( name, type ) {
		id( "new-server" ).click();
		assert.equal( id( "server-form" ).hidden, false );
		id( "server-name" ).value = name;
		id( "server-type" ).value = type;
		id( "server-type" ).onchange();
	}
	// linkedom 不会在点击提交按钮时自动提交表单。
	async function save() {
		assert.equal( id( "server-save" ).getAttribute( "type" ), "submit" );
		await id( "server-form" ).onsubmit( new window.Event( "submit", { cancelable: true } ) );
	}
	return { id, writes, create, save };
}

test( "新建 MCP 只导入当前档案，stdio 保留整行参数，HTTP 保留请求头中的冒号和等号", async () => {
	const { id, writes, create, save } = await openServers();
	const local = { command: "D:/Demo Tools/node.exe", args: [ "my server.js", "--label=a b" ], cwd: "D:/Demo Tools",
		env: { HOME_DIR: "${HOME}", LABEL: "a=b c" } };
	const remote = { url: "https://example.invalid/mcp", headers: { Authorization: "Bearer ${DEMO_KEY}", "X-Tag": "id:a=b" } };
	create( "local", "stdio" );
	id( "server-command" ).value = local.command;
	id( "server-args" ).value = local.args.join( "\n" );
	id( "server-cwd" ).value = local.cwd;
	id( "server-env" ).value = "HOME_DIR=${HOME}\nLABEL=a=b c";
	await save();
	assert.equal( id( "server-form" ).hidden, true );
	create( "remote", "streamable-http" );
	id( "server-url" ).value = remote.url;
	id( "server-headers" ).value = "Authorization=Bearer ${DEMO_KEY}\nX-Tag=id:a=b";
	await save();
	assert.equal( writes.length, 2 );
	for( const [ i, name, type, entry ] of [ [ 0, "local", "stdio", local ], [ 1, "remote", "streamable-http", remote ] ] ) {
		const { body, ...request } = writes[i];
		assert.deepEqual( request, { method: "POST", profile: "first", revision: i ? "r2" : "r1" } );
		const { document, ...action } = body;
		assert.deepEqual( action, { action: "import", filename: "mcp.json" } );
		// 后端也允许由 command 或 url 推断协议，默认停用。
		const servers = JSON.parse( document ).mcpServers;
		assert.deepEqual( { type, enabled: false, ...servers[name] }, { type, enabled: false, ...entry } );
		assert.deepEqual( Object.keys( servers ), [ name ] );
	}
} );

test( "MCP 拒绝重名和外部明文地址，切换协议后连续提交只写一次 HTTP 配置", async () => {
	const { id, create, save, writes } = await openServers();
	create( "EXISTING", "stdio" );
	id( "server-command" ).value = "node";
	id( "server-env" ).value = "LOCAL=only";
	await save();
	assert.equal( writes.length, 0 );
	id( "server-name" ).value = "loopback";
	id( "server-type" ).value = "streamable-http";
	id( "server-type" ).onchange();
	id( "server-url" ).value = "http://example.invalid/mcp";
	await save();
	assert.equal( writes.length, 0 );
	const url = "http://[::1]:8765/mcp";
	id( "server-url" ).value = url;
	await Promise.all( [ save(), save() ] );
	assert.equal( writes.length, 1 );
	assert.deepEqual( JSON.parse( writes[0].body.document ), { mcpServers: { loopback: { type: "streamable-http", url } } } );
} );

test( "MCP 新建失败保留输入，取消不提交，仍可导入原文件", async () => {
	const { id, writes, create, save } = await openServers( true );
	create( "demo", "stdio" );
	id( "server-command" ).value = "node";
	id( "server-args" ).value = "demo server.js";
	await save();
	assert.equal( writes.length, 1 );
	assert.equal( id( "server-form" ).hidden, false );
	assert.equal( id( "server-name" ).value, "demo" );
	assert.equal( id( "server-command" ).value, "node" );
	assert.equal( id( "server-args" ).value, "demo server.js" );
	id( "server-cancel" ).click();
	await tick();
	assert.equal( id( "server-form" ).hidden, true );
	assert.equal( writes.length, 1 );
	const file = id( "server-file" ), document = '{"mcpServers":{"other":{"command":"node"}}}';
	let opened = false;
	file.onclick = () => { opened = true; };
	id( "import-server" ).click();
	assert.ok( opened );
	file.files = [ { name: "other.json", size: document.length, text: async () => document } ];
	await file.onchange();
	assert.equal( writes.length, 2 );
	assert.deepEqual( writes[1].body, { action: "import", filename: "other.json", document } );
} );

test( "接入新会话需明确选择，创建会话不会发送草稿", async () => {
	const mutations = [];
	const { id, elements, state } = await startPage( {}, ( url, body ) => {
		if( body ) { mutations.push( [ url, body ] ); }
		if( url === "/api/sessions" && body ) { return json( { id: "test", title: "工具测试" } ); }
		if( url.startsWith( "/api/personal/integrations" ) ) {
			if( body ) { return json( { revision: "new" } ); }
			return json( { plugins: [], servers: [ { name: "demo", enabled: true, transport: "stdio", tools: url.includes( "session=" ) ? [ "echo" ] : null } ] } );
		}
	} );
	elements.prompt.value = "只是草稿";
	id( "session-tools" ).click();
	await tick();
	id( "server-list" ).querySelector( "button" ).click();
	assert.equal( mutations.length, 0 );
	await id( "server-list" ).querySelector( ".trust button" ).onclick();
	assert.equal( state.selected, "test" );
	assert.equal( mutations.length, 2 );
	assert.deepEqual( mutations[1][1], { action: "connect", name: "demo", session: "test" } );
	assert.equal( id( "session-tools" ).textContent, "工具 · 1" );
	assert.equal( elements.prompt.value, "只是草稿" );
} );

function globalSettings( extra = {} ) {
	return { revision: "first", use_background: true, ctrl_enter: false, return_to_chat: false, images: [], selected: null, ...extra };
}

test( "切换档案默认保留所在管理页，全局开关可以选择回到聊天", async () => {
	for( const returnToChat of [ false, true ] ) {
		const { id, history, location } = await startPage( { agent_id: "a", general: globalSettings() }, ( path, body ) => {
			if( path === "/api/personal/profiles" ) {
				return json( { current: "a", profiles: [ { id: "a", name: "甲" }, { id: "b", name: "乙" } ] } );
			}
			if( path === "/api/personal/general" ) {
				assert.equal( body.revision, "first" );
				assert.equal( body.return_to_chat, true );
				assert.ok( !Object.hasOwn( body, "identity" ) );
				return json( globalSettings( body ) );
			}
		} );
		id( "personal-settings" ).click();
		const control = id( "return-to-chat" );
		assert.equal( control.checked, false );
		if( returnToChat ) { control.checked = true; await control.onchange(); }
		id( "manage-profiles" ).click();
		await tick();
		await id( "profile-list" ).querySelectorAll( ".profile-select" )[1].onclick();
		assert.equal( location.reloaded, true );
		assert.equal( history.state?.settings?.page, returnToChat ? undefined : "profiles" );
		if( !returnToChat ) {
			const next = await startPage( { history: history.state } );
			assert.equal( next.id( "profiles" ).hidden, false );
		}
	}
} );

test( "快捷切换可显示停用档案，恢复前不能切换，当前档案没有可操作的停用开关", async () => {
	let enabled = false;
	const requests = [];
	const { id } = await startPage( { agent_id: "a" }, ( path, body ) => {
		if( path !== "/api/personal/profiles" ) { return; }
		if( body ) { requests.push( body ); enabled = body.enabled; }
		return json( { current: "a", profiles: [ { id: "a", name: "甲" }, { id: "b", name: "乙", enabled } ] } );
	} );
	await id( "profile-switcher" ).onclick();
	const list = id( "quick-profile-list" );
	assert.equal( list.childElementCount, 1 );
	id( "show-inactive" ).checked = true;
	await id( "show-inactive" ).onchange();
	assert.equal( list.childElementCount, 2 );
	assert.ok( list.lastElementChild.querySelector( "button" ).disabled );
	const toggle = list.lastElementChild.querySelector( ".switch" );
	toggle.checked = true;
	await toggle.onchange();
	assert.deepEqual( requests, [ { action: "enable", name: "乙", id: "b", enabled: true } ] );
	assert.equal( list.lastElementChild.querySelector( "button" ).disabled, false );
	id( "quick-profile-manage" ).click();
	await tick();
	assert.ok( id( "profile-list" ).querySelector( ".switch" ).disabled );
} );

test( "背景和发送快捷键以通用设置为准，保存失败恢复选择，不影响称呼", async () => {
	const digest = "a".repeat( 64 );
	const general = globalSettings( { ctrl_enter: true, selected: digest, images: [ { id: digest, name: "自定义.png" } ] } );
	const { id, document } = await startPage( { general, preferences: { plain: true, ctrl_enter: false, identity: { agent: "甲" } } }, path => {
		if( path === "/api/personal/general" ) { return new Response( "版本已变化", { status: 409 } ); }
	} );
	id( "personal-settings" ).click();
	assert.ok( id( "ctrl-enter" ).checked && id( "sky" ).checked );
	assert.ok( document.querySelector( ".main-panel" ).style.getPropertyValue( "--sky" ).includes( digest ) );
	assert.equal( id( "background-list" ).childElementCount, 2 );
	id( "sky" ).checked = false;
	await id( "sky" ).onchange();
	assert.ok( id( "sky" ).checked );
	assert.match( id( "general-result" ).textContent, /版本已变化/ );
	id( "nav-preferences" ).click();
	assert.equal( id( "agent-name" ).value, "甲" );
} );

test( "右键插入、移动、关闭和保存提示，保留正文与未提交编辑", async () => {
	let saved;
	const { id, document, window } = await startPage( { default_core_prompt: "核心" }, ( url, body ) => {
		if( url === "/api/personal/preferences" ) { saved = body; return new Response( null, { status: 204 } ); }
	} );
	await id( "nav-preferences" ).onclick();
	const list = id( "prompt-list" );
	const event = new window.Event( "contextmenu", { bubbles: true, cancelable: true } );
	list.firstElementChild.dispatchEvent( event );
	assert.ok( event.defaultPrevented );
	document.querySelector( ".session-popup" ).lastElementChild.click();
	id( "prompt-title" ).value = "插入";
	id( "prompt-text" ).value = "内容";
	id( "prompt-edit-form" ).onsubmit( { preventDefault() {} } );
	list.lastElementChild.querySelector( "[data-icon=up]" ).click();
	const toggle = list.lastElementChild.querySelector( ".switch" );
	toggle.checked = false;
	toggle.onchange();
	id( "nav-plugins" ).click();
	await id( "nav-preferences" ).onclick();
	assert.equal( list.childElementCount, 2 );
	await id( "preferences-form" ).onsubmit( { preventDefault() {} } );
	assert.equal( saved.core_prompt, "核心" );
	assert.deepEqual( saved.prompt_order, [ { kind: "custom", name: "插入", text: "内容", enabled: true }, { kind: "core", enabled: false } ] );
	assert.equal( id( "preferences-form" ).dataset.dirty, undefined );
} );

test( "注入顺序可收起，单击移动一格，Shift 点击直达首尾，编辑文字不拦截选区", async () => {
	const prompt_order = [ { kind: "core", enabled: true }, ...[ "甲", "乙", "丙", "丁" ].map( name =>
		( { kind: "custom", name, text: name, enabled: true } ) ) ];
	const { id, window } = await startPage( { preferences: { ...info.preferences, prompt_order } } );
	await id( "nav-preferences" ).onclick();
	assert.ok( id( "prompt-settings" ).contains( id( "prompt-list" ) ) );
	assert.equal( id( "prompt-settings" ).hasAttribute( "open" ), false );
	const at = index => id( "prompt-list" ).children[index];
	const arrow = ( i, dir ) => at( i ).querySelector( "[data-icon=" + dir + "]" );
	arrow( 2, "down" ).click();
	assert.match( at( 3 ).textContent, /乙/ );
	arrow( 3, "up" ).onclick( { shiftKey: true } );
	assert.match( at( 0 ).textContent, /乙/ );
	arrow( 0, "down" ).onclick( { shiftKey: true } );
	assert.match( at( 4 ).textContent, /乙/ );
	const key = () => Object.assign( new window.Event( "keydown", { bubbles: true, cancelable: true } ), { key: "ArrowUp", shiftKey: true } );
	arrow( 4, "up" ).dispatchEvent( key() );
	assert.match( at( 0 ).textContent, /乙/ );
	const selection = key();
	id( "core-prompt" ).dispatchEvent( selection );
	assert.equal( selection.defaultPrevented, false );
	assert.match( at( 0 ).textContent, /乙/ );
} );

test( "停用插件的注入开关只提示，不改变档案、不授权插件", async () => {
	const { id, window, calls } = await startPage( {}, ( path, body ) => {
		if( path !== "/api/personal/prompt-preview" ) { return; }
		return json( { rows: [ { item: body.prompt_order[0], state: "active" },
			{ item: { kind: "plugin", name: "lab-notes", enabled: true }, state: "inactive", content: "实验" } ] } );
	} );
	await id( "nav-preferences" ).onclick();
	const toggle = id( "prompt-list" ).lastElementChild.querySelector( ".switch" );
	assert.equal( toggle.checked, false );
	const before = calls.length;
	const click = new window.Event( "click", { cancelable: true, bubbles: true } );
	toggle.dispatchEvent( click );
	assert.ok( click.defaultPrevented );
	assert.equal( id( "prompt-notice" ).textContent, "开启注入需要同时开启插件。" );
	assert.equal( id( "prompt-notice" ).hidden, false );
	assert.equal( id( "preferences-form" ).dataset.dirty, undefined );
	assert.equal( calls.length, before );
} );

test( "提示预览按真实来源区分重复正文，发送原文保留运行时格式且不执行插件标签", async () => {
	const rows = [
		{ item: { kind: "core" }, content: "相同正文", state: "active" },
		{ item: { kind: "custom", name: "我的规则" }, content: "相同正文", state: "active" },
		{ item: { kind: "plugin", name: "lab-notes" }, plugin: { page: "<b>实验</b>", bundled: true, version: "1.0", scope: "profile" }, content: "保持单位", state: "active" },
		{ item: { kind: "plugin", name: "off" }, state: "inactive", content: "不应显示" }
	];
	const text = "相同正文\n\n相同正文\n\n[随包插件 · lab-notes]（当前档案 · 静态提示）\n保持单位";
	const { id } = await startPage( {}, path => path === "/api/personal/prompt-preview" ? json( { rows, text } ) : undefined );
	await id( "nav-preferences" ).onclick();
	await id( "preview-prompt" ).onclick();
	const cards = id( "prompt-sources" );
	assert.equal( cards.childElementCount, 3 );
	assert.match( cards.textContent, /核心提示.*自定义 · 我的规则.*随包插件 · <b>实验<\/b>.*lab-notes.*当前档案/ );
	assert.equal( cards.querySelector( "b" ), null );
	assert.equal( id( "prompt-preview-text" ).hidden, true );
	id( "prompt-raw" ).checked = true;
	id( "prompt-raw" ).onchange();
	assert.equal( cards.hidden, true );
	assert.equal( id( "prompt-preview-text" ).textContent, text );
} );

test( "前缀只比较同次编辑的两份预览原文，按完整字符计字节，不会改设置或调模型", async () => {
	const previews = [ "星🌠甲", "星🌠乙", "", "第三次" ];
	let explicitPreview = false;
	const writes = [];
	const { id } = await startPage( {}, ( url, body ) => {
		if( body ) { writes.push( url ); }
		if( url === "/api/personal/prompt-preview" ) {
			return json( { rows: [], text: explicitPreview ? previews.shift() : "自动刷新" } );
		}
	} );
	await id( "nav-preferences" ).onclick();
	const preview = async () => {
		explicitPreview = true;
		await id( "preview-prompt" ).onclick();
		id( "prompt-preview-close" ).click();
		explicitPreview = false;
		return id( "prefix-result" ).textContent;
	};
	assert.match( await preview(), /10 B.*再次预览/ );
	assert.ok( !id( "prompt-prefix" ).open );
	assert.match( await preview(), /10 B.*相同开头 7 B/ );
	assert.match( await preview(), /当前全文 0 B.*相同开头 0 B/ );
	id( "return-chat" ).click();
	await id( "nav-preferences" ).onclick();
	assert.match( await preview(), /再次预览/ );
	assert.ok( writes.every( url => url === "/api/personal/prompt-preview" ) );
} );

// 不调用模型。让第一个窗口的事件和“停止”回执迟到，确认它们不会污染第二个窗口。
test( "工作回合切回日常后继续接收事件，失败和停止回执都归原任务", async () => {
	const service = { provider: "local", endpoint: "http://127.0.0.1:32101/v1", protocol: "chat_completions" };
	const tasks = [ { id: "job", channel: "chat", origin: "chat", status: "pending" } ];
	const sessions = [ { id: "job", title: "工作", updated_at: 2 }, { id: "chat", title: "闲聊", updated_at: 1 } ];
	let stop, stream;
	const page = await startPage( { services: [ { ...service, models: [ { id: "fixture" } ] } ], saved_model: "fixture", revision: "profile" }, url => {
		if( url === "/api/sessions" ) { return json( { sessions, tasks } ); }
		if( url.endsWith( "/turns" ) ) { return new Response( new ReadableStream( { start( controller ) { stream = controller; } } ) ); }
		if( url.endsWith( "/cancel" ) ) { return new Promise( resolve => { stop = resolve; } ); }
		if( url.endsWith( "/select" ) ) { return json( { running: false, messages: [] } ); }
	} );
	await page.selectSession( "chat" );
	typePrompt( page, "日常草稿" );
	await page.selectSession( "job" );
	typePrompt( page, "任务输入" );
	const sending = page.sendMessage( { preventDefault() {} } );
	await tick();
	assert.ok( stream, page.elements.notice.textContent );
	const controller = page.state.controller;
	const stopping = page.stopTurn();
	page.id( "open-daily" ).click();
	await tick();
	assert.equal( page.state.selected, "chat" );
	assert.equal( page.elements.prompt.value, "日常草稿" );
	assert.equal( controller.signal.aborted, false );
	const incoming = new AbortController();
	page.state.controller = incoming;
	stop( new Response( "上个窗口的停止请求失败", { status: 503 } ) );
	await stopping;
	assert.equal( incoming.signal.aborted, false );
	stream.enqueue( new TextEncoder().encode( 'data: {"type":"text_delta","text":"工作区内容"}\n\ndata: {"type":"failed","message":"模拟任务失败"}\n\n' ) );
	stream.close();
	await sending;
	assert.equal( page.state.controller, incoming );
	assert.equal( page.elements.prompt.value, "日常草稿" );
	assert.doesNotMatch( page.elements.messages.textContent + page.elements.notice.textContent, /工作区内容|模拟任务失败|上个窗口/ );
	page.state.controller = null;
	await page.selectSession( "job" );
	assert.match( page.elements.notice.textContent, /模拟任务失败/ );
} );

const dualPage = {
	sessions: [ { id: "chat", title: "日常", updated_at: 10 }, { id: "work", title: "工作", updated_at: 20 } ],
	tasks: [ { id: "work", channel: "chat", origin: "chat", status: "pending", message_seq: 0 } ]
};

test( "社交来信仅显式链接后进入工作区，共用会话且解除保留草稿", async () => {
	const peer = { id: "chat", channel: "example", label: "访客", message_seq: 1 };
	const page = await startPage( {}, ( path, data ) => {
		if( path === "/api/sessions" ) { return json( { ...dualPage, tasks: [], social: [ peer ] } ); }
		if( path === "/api/personal/workspaces" ) {
			assert.equal( data.session, "chat" );
			if( data.action === "link" ) { assert.equal( data.workspace_id, "default" ); peer.link_id = "v1"; }
			else { assert.equal( data.link_id, "v1" ); peer.link_id = null; }
			return json( {} );
		}
	} );
	const { id, elements } = page;
	assert.doesNotMatch( elements.list.textContent, /example/ );
	await page.selectSession( "chat" );
	typePrompt( page, "草稿" );
	id( "link-conversation" ).click();
	id( "assign-select" ).value = "default";
	id( "assign-select" ).onchange();
	await id( "assign-form" ).onsubmit( { preventDefault() {} } );
	id( "open-work" ).click();
	await tick();
	assert.match( elements.list.textContent, /已链接 · example/ );
	assert.equal( id( "work-strip" ).hidden, true );
	await id( "unlink-conversation" ).onclick();
	assert.equal( id( "open-daily" ).getAttribute( "aria-pressed" ), "true" );
	assert.equal( page.state.selected, "chat" );
	assert.equal( elements.prompt.value, "草稿" );
	assert.equal( peer.link_id, null );
} );

test( "默认进工作台，切回上次会话才读取，设置返回、发布任务均保留草稿", async () => {
	const page = await startPage( {}, path => {
		if( path === "/api/status" ) { return json( { workspace: "D:/workspace", personal: info, selected: "chat" } ); }
		if( path === "/api/sessions" ) { return json( dualPage ); }
	} );
	const { id, elements, calls } = page;
	assert.ok( !id( "work-overview" ).hidden && id( "open-work" ).getAttribute( "aria-pressed" ) === "true" );
	assert.equal( calls.some( path => path.endsWith( "/select" ) ), false );
	assert.deepEqual( [...id( "panel-switch" ).children].map( node => node.id ), [ "open-work", "open-daily" ] );
	assert.equal( id( "personal-settings" ).parentElement, id( "personal-nav" ) );
	id( "personal-settings" ).click();
	assert.equal( id( "return-chat" ).textContent, "返回工作台" );
	id( "return-chat" ).click();
	assert.ok( !id( "work-overview" ).hidden );
	id( "open-daily" ).click();
	await tick();
	assert.equal( page.state.selected, "chat" );
	typePrompt( page, "草稿不作为任务正文" );
	elements.scroll.scrollTop = 35;
	id( "personal-settings" ).click();
	assert.equal( id( "return-chat" ).textContent, "返回社交" );
	id( "return-chat" ).click();
	assert.equal( elements.scroll.scrollTop, 35 );
	elements.attach.click();
	id( "composer-command-task" ).click();
	assert.ok( id( "publish-dialog" ).open );
	assert.equal( id( "task-body" ).value, "" );
	assert.equal( elements.prompt.value, "草稿不作为任务正文" );
	id( "publish-close" ).click();
	await page.selectSession( "work" );
	elements.attach.click();
	assert.equal( id( "composer-command-task" ), null );
	assert.equal( calls.some( path => path === "/api/personal/tasks" ), false );
} );

test( "指定会话链接和新草稿优先于默认工作台，工作任务可以直接续接", async () => {
	const handler = path => {
		if( path === "/api/status" ) { return json( { workspace: "D:/workspace", personal: info, selected: "work" } ); }
		if( path === "/api/sessions" ) { return json( dualPage ); }
	};
	for( const [ hash, expected ] of [ [ "#chat", "chat" ], [ "#new", null ], [ "", "work" ] ] ) {
		const page = await startPage( { hash }, handler );
		assert.equal( page.state.selected, expected );
		assert.ok( page.id( "work-overview" ).hidden );
	}
} );

test( "切到总览先保存草稿，冲突时保留原输入和恢复入口", async () => {
	const fixture = draftService();
	const page = await startPage( { drafts: true }, ( path, body ) => {
		if( path === "/api/sessions" ) { return json( dualPage ); }
		return fixture.handler( path, body );
	} );
	page.id( "open-daily" ).click();
	typePrompt( page, "还没保存的内容" );
	fixture.slots.set( "new", { revision: "other", text: "另一窗口", attachments: [] } );
	page.id( "open-work" ).click();
	await tick();
	assert.equal( page.id( "work-overview" ).hidden, true );
	assert.equal( page.id( "draft-warning" ).hidden, false );
	assert.equal( page.elements.prompt.value, "还没保存的内容" );
	assert.equal( fixture.slots.get( "new" ).text, "另一窗口" );
} );

test( "停止请求获准但消息刷新失败时保持运行标记，不提前解锁发送", async () => {
	const page = await startPage( {}, path => {
		if( path === "/api/sessions" ) { return json( dualPage ); }
		if( path.endsWith( "/select" ) ) { return json( { messages: [], running: true } ); }
		if( path.endsWith( "/cancel" ) ) { return json( { cancel_requested: true } ); }
		if( path.endsWith( "/messages" ) ) { return new Response( "暂时不可用", { status: 503 } ); }
	} );
	await page.selectSession( "work" );
	await page.stopTurn();
	assert.equal( page.state.remoteRunning, true );
	assert.equal( page.elements.stop.hidden, false );
	assert.match( page.elements.notice.textContent, /暂时不可用/ );
} );

test( "跨面板后台续发只提交本窗口排入的原会话消息，沿用原模型版本", async () => {
	let stream, runHeaders;
	const service = { provider: "local", endpoint: "http://127.0.0.1:32101/v1", protocol: "chat_completions", models: [ { id: "fixture" } ] };
	const page = await startPage( { services: [ service ], saved_model: "fixture", revision: "profile" }, ( path, body, headers ) => {
		if( path === "/api/sessions" ) { return json( dualPage ); }
		if( path.endsWith( "/select" ) ) { return json( { messages: [], running: false } ); }
		if( path.endsWith( "/turns" ) ) { return new Response( new ReadableStream( { start( ctrl ) { stream = ctrl; } } ) ); }
		if( path === "/api/sessions/chat/queue" ) { return json( body ? { id: "extra" } : [ { id: "extra", text: "下一条" } ] ); }
		if( path === "/api/sessions/chat/queue/extra/run" ) {
			runHeaders = headers;
			return new Response( 'data: {"type":"completed","text":"第二条回答"}\n\n' );
		}
	} );
	await page.selectSession( "chat" );
	page.state.selection = { version: "chat-v1" };
	typePrompt( page, "第一条" );
	const sending = page.sendMessage( { preventDefault() {} } );
	await tick();
	typePrompt( page, "下一条" );
	page.elements.queue.click();
	await tick();
	await page.selectSession( "work" );
	typePrompt( page, "工作草稿" );
	page.state.selection = { version: "work-v2" };
	stream.enqueue( new TextEncoder().encode( 'data: {"type":"completed","text":"第一条回答"}\n\n' ) );
	stream.close();
	await sending;
	assert.equal( runHeaders?.["x-aetherisle-selection"], "chat-v1" );
	assert.equal( runHeaders?.["x-aetherisle-revision"], "profile" );
	assert.equal( page.elements.prompt.value, "工作草稿" );
	assert.equal( page.state.selected, "work" );
	assert.doesNotMatch( page.elements.messages.textContent, /条回答/ );
	assert.equal( page.calls.filter( url => url.endsWith( "/run" ) ).length, 1 );
} );

const projectA = { id: "root-1", name: "观测记录", path: "D:\\projects\\N90", revision: "one", archived: false };
const projectPage = {
	...dualPage, workspaces: [ projectA ],
	tasks: [ { ...dualPage.tasks[0], workspace_id: projectA.id } ]
};

test( "工作区给任务分组，可按目录搜索，归档后不泄漏上次选中的项目", async () => {
	let body = projectPage;
	const page = await startPage( {}, path => {
		if( path === "/api/sessions" ) { return json( body ); }
	} );
	const list = page.elements.list;
	page.id( "open-daily" ).click();
	assert.equal( list.querySelector( '.project-group[data-workspace="' + projectA.id + '"]' ), null );
	await page.selectSession( "work" );
	assert.equal( list.querySelector( '.project-group[data-workspace="' + projectA.id + '"] strong' ).textContent, projectA.name );
	assert.equal( page.id( "task-folder" ).hidden, false );
	page.elements.search.value = "n90";
	page.elements.search.dispatchEvent( new page.window.Event( "input" ) );
	assert.ok( list.querySelector( ".session-item" ) );
	const toggle = list.querySelector( "[aria-expanded]" );
	toggle.click();
	assert.equal( toggle.getAttribute( "aria-expanded" ), "false" );
	body = { ...projectPage, workspaces: [ { ...projectA, archived: true } ] };
	page.id( "work-all" ).click();
	await tick();
	assert.equal( list.querySelector( '.project-group[data-workspace="' + projectA.id + '"]' ), null );
	assert.equal( page.id( "work-pending" ).hidden, true );
	assert.equal( page.id( "task-folder" ).hidden, true );
	page.id( "workspace-filter" ).value = projectA.id;
	page.id( "workspace-filter" ).onchange();
	assert.equal( page.id( "work-rows" ).querySelectorAll( "button" ).length, 1 );
} );

test( "日常与任务按实际来源往返，同名工作区不会串任务或自动读取文件", async () => {
	const sessions = [ ...projectPage.sessions,
		{ id: "peer", title: "同组任务" }, { id: "other", title: "同名目录的任务" }, { id: "past", title: "旧任务" } ];
	const tasks = [ ...projectPage.tasks,
		{ id: "peer", workspace_id: projectA.id, channel: "work", phase: "working" },
		{ id: "other", workspace_id: "root-2", channel: "work" },
		{ id: "past", workspace_id: projectA.id, channel: "work", archived: true } ];
	const workspaces = [ projectA, { ...projectA, id: "root-2", path: "D:\\other" } ];
	const page = await startPage( {}, path => path === "/api/sessions" ? json( { sessions, tasks, workspaces } ) : undefined );
	const { id, elements, state, calls } = page;
	await page.selectSession( "chat" );
	typePrompt( page, "观测记录，同名不自动派发" );
	assert.equal( id( "linked-title" ).textContent, "工作" );
	id( "linked-open" ).click();
	await tick();
	assert.equal( state.selected, "work" );
	assert.equal( id( "task-links" ).hidden, true );
	assert.equal( elements.prompt.value, "" );
	typePrompt( page, "工作草稿" );
	id( "inspect-toggle" ).click();
	const list = id( "inspect-rows" );
	assert.equal( list.querySelector( "[aria-current]" ).querySelector( "strong" ).textContent, "工作" );
	assert.deepEqual( [...list.querySelectorAll( "strong" )].map( item => item.textContent ), [ "工作", "同组任务" ] );
	list.lastElementChild.click();
	await tick();
	assert.equal( state.selected, "peer" );
	assert.ok( id( "task-inspector" ).hidden && id( "task-origin" ).hidden );
	await page.selectSession( "work" );
	assert.equal( elements.prompt.value, "工作草稿" );
	id( "task-origin" ).click();
	await tick();
	assert.equal( state.selected, "chat" );
	assert.equal( elements.prompt.value, "观测记录，同名不自动派发" );
	assert.equal( id( "inspect-rows" ).childElementCount, 0 );
	assert.ok( !calls.some( path => /\/(files|turns|tasks)$/.test( path ) ) );
} );

test( "关联任务仍能查归档记录，快捷打开优先选择可继续的任务", async () => {
	const data = {
		sessions: [ ...projectPage.sessions, { id: "past", title: "已归档任务" } ],
		tasks: [ { ...projectPage.tasks[0], id: "past", archived: true }, ...projectPage.tasks ],
		workspaces: [ projectA ],
	};
	const page = await startPage( {}, path => path === "/api/sessions" ? json( data ) : undefined );
	await page.selectSession( "chat" );
	assert.equal( page.id( "linked-count" ).textContent, "2 项关联任务" );
	assert.equal( page.id( "linked-title" ).textContent, "工作" );
	page.id( "linked-open" ).click();
	await tick();
	assert.equal( page.state.selected, "work" );
} );

test( "两侧抽屉和总览不把文件或会话快捷键交给背后的草稿", async () => {
	const page = await startPage( {}, path => path === "/api/sessions" ? json( projectPage ) : undefined );
	const { id, document, window, elements } = page;
	Object.defineProperty( document.documentElement, "clientWidth", { configurable: true, value: 360 } );
	window.dispatchEvent( new window.Event( "resize" ) );
	await page.selectSession( "work" );
	typePrompt( page, "只属于当前任务" );
	let picks = 0;
	id( "attachment-files" ).click = () => { picks++; };
	function check( target ) {
		press( page, "u", { ctrlKey: true }, target );
		press( page, "g", { ctrlKey: true, altKey: true }, target );
		press( page, "n", { ctrlKey: true, altKey: true }, target );
		const dataTransfer = { types: [ "Files" ], files: [ { name: "图.png", type: "image/png", size: 1 } ] };
		for( const name of [ "dragover", "drop" ] ) {
			const event = new window.Event( name, { bubbles: true, cancelable: true } );
			target.dispatchEvent( Object.assign( event, { dataTransfer } ) );
			assert.ok( event.defaultPrevented && id( "file-drop" ).hidden );
		}
		assert.equal( dataTransfer.dropEffect, "none" );
		assert.equal( picks, 0 );
		assert.ok( !id( "session-action" ).open && !id( "publish-dialog" ).open );
		assert.equal( page.state.attachments.length, 0 );
		assert.equal( elements.prompt.value, "只属于当前任务" );
	}
	id( "inspect-toggle" ).click();
	check( id( "files-close" ) );
	id( "files-close" ).click();
	id( "sidebar-toggle" ).click();
	check( id( "sidebar-close" ) );
	id( "sidebar-close" ).click();
	id( "work-all" ).click();
	await tick();
	assert.ok( !id( "work-overview" ).hidden );
	check( id( "board-create" ) );
	await page.selectSession( "work" );
	assert.ok( press( page, "u", { ctrlKey: true } ) );
	assert.equal( picks, 1 );
} );

test( "详情抽屉的标签互斥，离开文件页不接收迟到的原文，Esc 与提示词入口都释放主区", async () => {
	let release;
	const page = await startPage( {}, path => {
		if( path === "/api/sessions" ) { return json( projectPage ); }
		if( path.endsWith( "/select" ) ) { return json( { messages: [], tool_count: 3 } ); }
		if( path.endsWith( "/files" ) ) { return new Promise( resolve => { release = resolve; } ); }
	} );
	const { id, document } = page;
	const drawer = id( "task-inspector" ), main = document.querySelector( ".main-panel" );
	const tab = name => drawer.querySelector( '[aria-controls="' + name + '"]' );
	await page.selectSession( "work" );
	id( "inspect-toggle" ).click();
	assert.equal( drawer.getAttribute( "aria-modal" ), "true" );
	assert.ok( main.inert && document.querySelector( ".sidebar" ).inert );
	tab( "project-files" ).click();
	assert.equal( id( "task-folder" ).getAttribute( "aria-expanded" ), "true" );
	tab( "inspect-context" ).click();
	assert.equal( tab( "inspect-context" ).getAttribute( "aria-pressed" ), "true" );
	assert.equal( tab( "project-files" ).getAttribute( "aria-pressed" ), "false" );
	assert.ok( id( "project-files" ).hidden );
	release( json( { text: "过时的文件内容" } ) );
	await tick();
	assert.equal( id( "file-text" ).textContent, "" );
	assert.match( id( "inspect-fields" ).textContent, /观测记录.*社交对话.*模型未选择.*可用工具3.*已载入消息0/ );
	assert.ok( press( page, "Escape", {}, tab( "inspect-context" ) ) );
	assert.ok( drawer.hidden && id( "inspector-shade" ).hidden && !main.inert );
	id( "inspect-toggle" ).click();
	id( "inspect-prompts" ).click();
	await tick();
	assert.ok( id( "prompt-settings" ).open && !id( "preferences" ).hidden );
	assert.ok( drawer.hidden && !main.inert );
	id( "return-chat" ).click();
	assert.equal( page.state.selected, "work" );
	assert.equal( page.calls.filter( path => path.endsWith( "/files" ) ).length, 1 );
} );

test( "左右栏改变宽度时模型和推理按钮固定在输入栏，缩放不会重读目录", async () => {
	const page = await startPage( {}, path => {
		if( path === "/api/sessions" ) { return json( projectPage ); }
		if( path.endsWith( "/files" ) ) { return json( { entries: [] } ); }
	} );
	const { id, document, window } = page;
	const header = document.querySelector( ".topbar" ), sidebar = document.querySelector( ".sidebar" );
	const toolbar = document.querySelector( ".composer-toolbar" ), pill = document.querySelector( ".model-pill" );
	function resize( width, left, center ) {
		Object.defineProperty( document.documentElement, "clientWidth", { configurable: true, value: width } );
		Object.defineProperty( header, "clientWidth", { configurable: true, value: center } );
		sidebar.getBoundingClientRect = () => ( { width: left } );
		window.dispatchEvent( new window.Event( "resize" ) );
	}
	await page.selectSession( "work" );
	resize( 1280, 256, 728 );
	assert.ok( !id( "task-inspector" ).hidden && !id( "task-inspector" ).hasAttribute( "aria-modal" ) );
	assert.ok( toolbar.contains( pill ) && toolbar.contains( id( "quick-effort" ) ) );
	assert.ok( !header.contains( pill ) && !header.contains( id( "personal-settings" ) ) );
	id( "task-folder" ).click();
	await tick();
	assert.equal( id( "project-files" ).hidden, false );
	resize( 1280, 420, 860 );
	assert.ok( id( "task-inspector" ).hidden );
	resize( 860, 70, 790 );
	assert.ok( toolbar.contains( pill ) && toolbar.contains( id( "quick-effort" ) ) );
	resize( 1280, 256, 728 );
	assert.equal( id( "inspect-tasks" ).hidden, false );
	assert.equal( page.calls.filter( path => path.endsWith( "/files" ) ).length, 1 );
	id( "inspect-toggle" ).click();
	resize( 360, 0, 360 );
	resize( 1440, 256, 1184 );
	assert.equal( document.querySelectorAll( ".model-pill" ).length, 1 );
	assert.ok( id( "task-inspector" ).hidden && toolbar.contains( pill ) && toolbar.contains( id( "quick-effort" ) ) );
} );

test( "任务切回日常，迟到的文件结果和草稿引用不能跟着过来", async () => {
	let release;
	const page = await startPage( {}, path => {
		if( path === "/api/sessions" ) { return json( projectPage ); }
		if( path.endsWith( "/files" ) ) { return new Promise( resolve => { release = resolve; } ); }
	} );
	await page.selectSession( "work" );
	assert.equal( page.calls.filter( path => path.endsWith( "/files" ) ).length, 0 );
	page.id( "task-folder" ).click();
	assert.equal( page.id( "project-files" ).hidden, false );
	await page.selectSession( "chat" );
	typePrompt( page, "日常输入" );
	release( json( { text: "迟到的原文" } ) );
	await tick();
	assert.equal( page.id( "project-files" ).hidden, true );
	assert.equal( page.id( "file-text" ).textContent, "" );
	page.id( "insert-text" ).click();
	assert.equal( page.elements.prompt.value, "日常输入" );
	assert.equal( page.calls.some( path => path.endsWith( "/turns" ) ), false );
} );

test( "按任务目录接入 MCP 由用户勾选，普通会话沿用原连接方式", async () => {
	const writes = [];
	const page = await startPage( {}, ( path, body ) => {
		if( path === "/api/sessions" ) { return json( projectPage ); }
		if( path.startsWith( "/api/personal/integrations" ) ) {
			if( body ) { writes.push( body ); return json( { revision: "v2" } ); }
			return json( { plugins: [], servers: [ { name: "local", transport: "stdio", enabled: true, can_use_workspace: true } ] } );
		}
	} );
	await page.selectSession( "work" );
	page.id( "session-tools" ).click();
	await tick();
	const list = page.id( "server-list" );
	list.querySelector( "button" ).click();
	const choice = list.querySelector( ".trust input" );
	assert.ok( choice && !choice.checked );
	assert.match( list.textContent, /D:\\projects\\N90/ );
	choice.checked = true;
	await list.querySelector( ".trust button" ).onclick();
	assert.deepEqual( writes, [ { action: "connect", name: "local", session: "work", use_workspace: true } ] );
} );
