/*
Project Path  ->  AiWS :: crates/app/tests/web_personal.test.cjs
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
	for( const dialog of document.querySelectorAll( "dialog" ) ) {
		dialog.showModal = () => { dialog.open = true; };
		dialog.close = () => { dialog.open = false; dialog.onclose?.(); };
	}
	for( const field of document.querySelectorAll( "input" ) ) { Object.defineProperty( field, "validity", { value: { valid: true } } ); }
	for( const field of document.querySelectorAll( "select" ) ) {
		Object.defineProperty( field, "value", {
			get() { return Array.from( field.children ).find( option => option.selected )?.value || ""; },
			set( value ) { for( const option of field.children ) { option.selected = option.value === value; } },
		} );
	}
	const calls = [];
	const fetch = async ( url, opts ) => {
		calls.push( url );
		const result = handler( url, opts.body && JSON.parse( opts.body ), opts.headers );
		if( result ) { return result; }
		if( url === "/api/status" ) { return json( { profile: "星澜", workspace: "D:/AiWS", personal: { ...info, ...override } } ); }
		if( url.startsWith( "/api/personal/integrations" ) ) { return json( { plugins: [], servers: [] } ); }
		if( url === "/api/sessions" ) { return json( { sessions: [ { id: "test", title: "留在本机", updated_at: 12 } ] } ); }
		if( url.endsWith( "/select" ) ) { return json( { messages: [ { role: "user", content: "内容" } ] } ); }
		if( url.endsWith( "/usage" ) ) { return json( { requests_with_usage: 1, usage: { input_tokens: 30, output_tokens: 4 } } ); }
		if( url.endsWith( "/providers" ) ) { return json( [ { name: "deepseek", endpoint: "https://example.invalid", protocol: "chat_completions", key_env: "DEEPSEEK_API_KEY" } ] ); }
		throw Error( url );
	};
	class FileReader { readAsDataURL() { this.result = "data:;base64,YQ=="; this.onload(); } }
	const ctx = vm.createContext( { document, window, HTMLElement: window.HTMLElement, Event: window.Event, fetch, FileReader, AbortController,
		JSON, Intl, Date, URL, setTimeout, clearTimeout, history: { replaceState() {} }, location: { hash: "", pathname: "/", search: "" } } );
	vm.runInContext( load( "model-picker.js" ), ctx );
	vm.runInContext( load( "personal-ui.js" ), ctx );
	vm.runInContext( load( "management.js" ), ctx );
	vm.runInContext( load( "attachments.js" ), ctx );
	const result = vm.runInContext( load( "app.js" ).split( "\nstart();" )[0] + "\n({ start, selectSession, state, elements });", ctx );
	await result.start();
	assert.equal( result.state.ready, true, result.elements.notice.textContent );
	return { ...result, calls, id, document, window };
}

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

test( "默认档案没有预设名字，保存本地称呼不会自动开启共享", async () => {
	let preferences;
	const { id, document, selectSession } = await startPage( {}, ( url, body ) => {
		if( url === "/api/status" ) { return json( { profile: "default", workspace: "D:/AiWS", personal: info } ); }
		if( url === "/api/personal/preferences" ) { preferences = body; return new Response( null, { status: 204 } ); }
	} );
	assert.equal( document.querySelector( ".welcome h1" ).textContent, "新会话" );
	await selectSession( "test" );
	id( "personal-settings" ).click();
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

test( "便携请求绑定档案，未发送附件阻止直接切换", async () => {
	const posts = [];
	const { id, state, elements } = await startPage( { agent_id: "first" }, ( url, body, headers ) => {
		if( url !== "/api/status" ) { assert.equal( headers["x-aiws-profile"], "first" ); }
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
	await id( "plugin-list" ).querySelector( "button" ).onclick();
	assert.ok( enabled );
	id( "extension-pages" ).querySelector( "button" ).click();
	assert.equal( id( "extension" ).hidden, false );
	assert.match( id( "extension" ).textContent, /<b>星空<\/b>/ );
	assert.equal( id( "extension" ).querySelector( "b" ), null );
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
