/*
Project Path  ->  HermesAgent :: crates/app/tests/web_management.test.cjs :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-26 02:23:30 Mon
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
function completed() { return new Response( "data: " + JSON.stringify( { type: "completed", text: "已完成" } ) + "\n\n", { headers: { "Content-Type": "text/event-stream" } } ); }
async function until( condition, label ) {
	for( let index = 0; index < 100; index++ ) { if( condition() ) { return; } await new Promise( ( resolve ) => setImmediate( resolve ) ); }
	assert.fail( "状态未完成：" + label );
}

function application( fetch, FileReader = class {} ) {
	const html = fs.readFileSync( path.resolve( __dirname, "../../../assets/web/index.html" ), "utf8" );
	const { document, window } = parseHTML( html );
	for( const dialog of document.querySelectorAll( "dialog" ) ) {
		dialog.showModal = () => { dialog.open = true; };
		dialog.close = () => { dialog.open = false; };
	}
	const source = [ "attachments.js", "app.js" ].map( file => fs.readFileSync( path.resolve( __dirname, "../../../assets/web", file ), "utf8" ) ).join( "\n" );
	const end = source.lastIndexOf( "\nstart();" );
	assert.ok( end > 0 );
	const app = vm.runInNewContext( source.slice( 0, end ) + "\n({ state, elements, sendMessage, renderMessages, renderSessions, controls });", {
		document, HTMLElement: window.HTMLElement, fetch, FileReader, AbortController, TextDecoder, Uint8Array, Error, JSON, Intl, Date, URL, setTimeout,
		AetherIsleMarkdown: createMarkdownRenderer( markdownit ), history: { replaceState() {} }, location: { hash: "" },
	} );
	app.state.ready = true;
	app.state.selected = "original";
	app.state.sessions = [ { id: "original", title: "原会话", updated_at: 1792937530477 }, { id: "other", title: "其他会话", updated_at: 1792937530476 } ];
	app.elements.title.textContent = "原会话";
	app.elements.prompt.value = "";
	app.renderSessions();
	app.controls();
	return { ...app, document, window, byId: ( id ) => document.getElementById( id ), submit: ( id ) => document.getElementById( id ).dispatchEvent( new window.Event( "submit", { cancelable: true } ) ) };
}

function usage() { return json( { requests_with_usage: 1, usage: { input_tokens: null, output_tokens: 17 }, scope: "仅供应商已回报部分" } ); }

// 独立装配个人设置，沿用真实的档案编辑器、扩展渲染和工作台渠道对话框。
function settingsPage( { profile = "first", tasks = false, plugins = [] } = {} ) {
	const load = file => fs.readFileSync( path.resolve( __dirname, "../../../assets/web", file ), "utf8" );
	const { document, window } = parseHTML( load( "index.html" ) );
	document.documentElement.dataset.mode = "personal";
	const id = name => document.getElementById( name );
	const calls = [], dialog = id( "task-link" );
	dialog.showModal = () => { dialog.open = true; dialog.setAttribute( "open", "" ); };
	dialog.close = () => { dialog.open = false; dialog.removeAttribute( "open" ); };
	const history = { replaceState( next ) { this.state = next; } };
	const panels = { available: () => tasks, onBoard: () => !id( "work-overview" ).hidden, working: () => !id( "work-overview" ).hidden };
	const api = async ( url, options = {} ) => {
		calls.push( url );
		if( url === "/api/personal/integrations" ) { return json( { plugins, servers: [] } ); }
		if( url === "/api/personal/tasks/connection" ) { return json( { profile, enabled: false } ); }
		if( url === "/api/personal/prompt-preview" ) {
			const { prompt_order } = JSON.parse( options.body );
			return json( { rows: prompt_order.map( item => ( { item, state: "active" } ) ) } );
		}
		throw Error( url );
	};
	const context = vm.createContext( {
		document, byId: id, api, history, panels, location: { pathname: "/", search: "", hash: "", port: "1234" },
		currentProfileId: profile, assistantName: "", ctrlEnter: false, elements: { scroll: id( "conversation-scroll" ), prompt: id( "prompt" ) },
		state: { selected: null, sessions: [], archived: new Set() }, resizePrompt() {},
		status: { profile: "当前", personal: { general: { images: [] }, preferences: { core_prompt: "已保存" } } },
	} );
	for( const file of [ "personal-ui.js", "profile-import.js", "general.js", "profile-prompts.js", "task-panels.js", "management.js" ] ) {
		vm.runInContext( load( file ), context );
	}
	vm.runInContext( "bindTaskLink(); management.init( status ); bindGeneral( status.personal ); bindProfilePrompts( status.personal, () => {} );", context );
	return { id, document, window, history, calls, panels };
}

test( "设置分类保留档案卡和每个真实页面，方向键跳过不可用入口并能到达插件", async () => {
	const plugin = { enabled: true, manifest: { name: "notes", page: "便签", context_hint: "摘要" } };
	const { document, id, window, calls } = settingsPage( { plugins: [ plugin ] } );
	const nav = document.querySelector( ".settings-nav nav" );
	const groups = Array.from( nav.querySelectorAll( "[role=group]" ) );
	assert.deepEqual( groups.map( group => id( group.getAttribute( "aria-labelledby" ) ).textContent ), [ "智能体", "渠道与能力", "系统" ] );
	assert.deepEqual( groups.map( group => Array.from( group.querySelectorAll( "button" ), item => item.id ) ), [
		[ "nav-preferences", "model-library", "nav-prompts", "nav-library" ],
		[ "nav-channels", "nav-plugins", "nav-mcp" ], [ "nav-general" ],
	] );
	assert.ok( id( "manage-profiles" ).contains( id( "active-profile" ) ) );
	assert.ok( groups[1].contains( id( "extension-pages" ) ) );
	for( const item of id( "management" ).querySelectorAll( "[data-page]" ) ) {
		assert.ok( id( item.dataset.page ).classList.contains( "settings-panel" ) );
	}
	// 通用设置位于扩展入口之后，加载完插件仍应能看到当前按钮。
	let positions = 0;
	const general = id( "nav-general" );
	Object.defineProperty( document, "activeElement", { value: general } );
	general.scrollIntoView = () => positions++;
	general.click();
	await until( () => id( "extension-pages" ).firstElementChild, "已启用的扩展进入导航" );
	assert.equal( positions, 2 );
	const extension = id( "extension-pages" ).firstElementChild;
	const focused = [];
	for( const item of nav.querySelectorAll( "button" ) ) { item.focus = () => focused.push( item ); }
	function press( item, key, options = {} ) {
		const event = Object.assign( new window.Event( "keydown", { bubbles: true, cancelable: true } ), { key, ...options } );
		item.dispatchEvent( event );
		return event.defaultPrevented;
	}
	assert.ok( press( id( "nav-general" ), "Home" ) );
	assert.ok( press( id( "nav-library" ), "ArrowRight" ) );
	assert.ok( press( id( "nav-mcp" ), "ArrowDown" ) );
	assert.ok( press( extension, "End" ) );
	assert.equal( press( extension, "ArrowUp", { shiftKey: true } ), false );
	assert.equal( press( extension, "ArrowLeft", { isComposing: true } ), false );
	assert.deepEqual( focused, [ id( "nav-preferences" ), id( "nav-plugins" ), extension, id( "nav-general" ) ] );
	assert.deepEqual( calls, [ "/api/personal/integrations" ] );
	assert.equal( nav.querySelector( "[aria-current]" ), id( "nav-general" ) );
	extension.click();
	assert.equal( id( "extension" ).hidden, false );
	assert.equal( nav.querySelector( "[aria-current]" ), extension );
	id( "extension" ).querySelector( "button" ).click();
	assert.ok( id( "prompt-settings" ).open );
	assert.equal( nav.querySelector( "[aria-current]" ), id( "nav-prompts" ) );
	id( "nav-preferences" ).click();
	assert.equal( nav.querySelector( "[aria-current]" ), id( "nav-preferences" ) );
} );

test( "主区可直接定位编排，返回工作台总览时焦点落在设置入口", () => {
	const { id, document } = settingsPage( { tasks: true } );
	const shell = document.querySelector( ".shell" );
	id( "work-overview" ).hidden = false;
	let returned = false;
	id( "personal-settings" ).focus = () => { returned = true; };
	id( "nav-prompts" ).click();
	assert.ok( shell.hidden );
	assert.ok( id( "prompt-settings" ).open );
	assert.equal( id( "preferences" ).hidden, false );
	id( "return-chat" ).click();
	assert.equal( shell.hidden, false );
	assert.equal( id( "work-overview" ).hidden, false );
	assert.ok( returned );
} );

test( "提示词快捷入口沿用档案编辑器，定位不覆盖草稿或绕过保存锁", () => {
	const { id, calls, history } = settingsPage();
	const section = id( "prompt-settings" ), jump = id( "nav-prompts" ), editor = id( "core-prompt" );
	let focused = 0, scrolled = 0;
	section.querySelector( "summary" ).focus = () => focused++;
	section.scrollIntoView = () => scrolled++;
	id( "nav-general" ).click();
	id( "general-fields" ).inert = true;
	jump.click();
	assert.equal( id( "preferences" ).hidden, true );
	assert.ok( !section.open );
	id( "general-fields" ).inert = false;
	jump.click();
	assert.equal( history.state.settings.page, "preferences" );
	assert.equal( editor.value, "已保存" );
	assert.ok( section.open );
	editor.value = "未保存的草稿";
	editor.oninput();
	section.open = false;
	id( "save-preferences" ).disabled = true;
	jump.click();
	assert.ok( !section.open );
	id( "save-preferences" ).disabled = false;
	jump.click();
	assert.ok( section.open );
	assert.equal( focused, 2 );
	assert.equal( scrolled, 2 );
	assert.equal( calls.filter( url => url.endsWith( "prompt-preview" ) ).length, 1 );
	id( "nav-general" ).click();
	jump.click();
	assert.equal( editor.value, "未保存的草稿" );
	assert.equal( id( "preferences-form" ).dataset.dirty, "true" );
	assert.doesNotMatch( JSON.stringify( history.state ), /草稿/ );
	assert.ok( !calls.includes( "/api/personal/preferences" ) );
} );

test( "渠道接入要求任务能力和档案编号，复用工作台对话框并保留当前页面", async () => {
	const standalone = settingsPage( { profile: null, tasks: true } );
	standalone.id( "nav-general" ).click();
	assert.ok( standalone.id( "nav-channels" ).hidden );
	assert.ok( standalone.id( "profile-create" ).hidden );
	assert.ok( standalone.id( "open-profile-import" ).hidden );
	const { id, calls, panels, history, window } = settingsPage();
	const shortcut = id( "nav-channels" ), dialog = id( "task-link" ), original = id( "link-open" );
	id( "nav-general" ).click();
	assert.ok( shortcut.hidden );
	shortcut.click();
	assert.ok( !dialog.open );
	panels.available = () => true;
	id( "nav-preferences" ).click();
	assert.equal( shortcut.hidden, false );
	assert.ok( id( "work-overview" ).contains( original ) );
	let opens = 0;
	original.addEventListener( "click", () => opens++ );
	id( "save-preferences" ).disabled = true;
	shortcut.click();
	assert.equal( opens, 0 );
	id( "save-preferences" ).disabled = false;
	shortcut.click();
	shortcut.click();
	await until( () => id( "link-config" ).value, "渠道配置由原对话框读取" );
	assert.ok( dialog.open );
	assert.equal( opens, 1 );
	assert.equal( JSON.parse( id( "link-config" ).value ).profile, "first" );
	assert.equal( calls.filter( url => url.endsWith( "/tasks/connection" ) ).length, 1 );
	dialog.dispatchEvent( Object.assign( new window.Event( "keydown", { bubbles: true } ), { key: "Escape" } ) );
	id( "link-close" ).click();
	assert.equal( history.state.settings.page, "preferences" );
	assert.equal( id( "preferences" ).hidden, false );
	panels.available = () => false;
	shortcut.click();
	assert.equal( opens, 1 );
	id( "return-chat" ).click();
	assert.ok( id( "management" ).hidden );
	original.click();
	assert.ok( dialog.open );
	assert.equal( opens, 2 );
} );

test( "加号和 Ctrl+U 直接选文件，读取期间不能重入或发送，取消选择不清草稿", async () => {
	const readers = [];
	const requests = [];
	class Reader { readAsDataURL( file ) { this.file = file; readers.push( this ); } }
	const app = application( async ( url ) => { requests.push( url ); throw new Error( "附件选择不得发出HTTP请求" ); }, Reader );
	const picker = app.byId( "attachment-files" );
	let opened = 0;
	picker.addEventListener( "click", () => opened++ );
	assert.equal( app.byId( "attachment-dialog" ), null );
	assert.ok( picker.hidden );
	app.elements.attach.click();
	assert.equal( opened, 1 );
	const key = Object.assign( new app.window.Event( "keydown", { cancelable: true } ), { ctrlKey: true, key: "u" } );
	app.document.dispatchEvent( key );
	assert.equal( opened, 2 );
	assert.ok( key.defaultPrevented );
	const select = () => picker.dispatchEvent( new app.window.Event( "change" ) );
	Object.defineProperty( picker, "files", { value: [ { name: "sample.png", size: 4 } ], writable: true } );
	select();
	select();
	assert.equal( readers.length, 1 );
	assert.equal( app.elements.send.disabled, true );
	assert.equal( app.elements.newButton.disabled, true );
	assert.equal( app.elements.attach.disabled, true );
	app.elements.prompt.value = "不能越过读取请求发送";
	await app.sendMessage( { preventDefault() {} } );
	assert.deepEqual( requests, [] );
	readers[ 0 ].result = "data:image/png;base64,cGl4ZWw=";
	readers[ 0 ].onload();
	await until( () => !app.state.attachmentLoading, "附件读取结束" );
	picker.files = [];
	select();
	assert.equal( app.state.attachments.length, 1 );
	assert.equal( app.state.attachments[ 0 ].data, "cGl4ZWw=" );
	assert.equal( app.elements.send.disabled, false );
	const strip = app.elements.attachmentSummary;
	assert.equal( strip.querySelector( "img" ).getAttribute( "src" ), "data:image/png;base64,cGl4ZWw=" );
	strip.querySelector( ".image-preview" ).click();
	assert.ok( app.byId( "image-dialog" ).open );
	assert.equal( app.byId( "full-image" ).src, strip.querySelector( "img" ).src );
	app.byId( "image-dialog" ).close();
	assert.doesNotMatch( app.elements.attachmentSummary.textContent, /cGl4ZWw/ );
	strip.querySelector( ".remove-attachment" ).click();
	assert.equal( app.state.attachments.length, 0 );
	assert.equal( strip.hidden, true );
} );

function dragEvent( app, type, transfer, target = app.document ) {
	const event = new app.window.Event( type, { bubbles: true, cancelable: true } );
	event.dataTransfer = transfer;
	target.dispatchEvent( event );
	return event.defaultPrevented;
}

test( "可在聊天内容或输入框放下多种文件，离开和取消时消除遮罩，保留普通文字拖放", async () => {
	class Reader { readAsDataURL() { this.result = "data:;base64,YQ=="; this.onload(); } }
	const app = application( () => assert.fail( "松手不直接发送" ), Reader );
	const overlay = app.byId( "file-drop" );
	const transfer = { types: [ "Files" ] };
	assert.equal( dragEvent( app, "dragover", { types: [ "text/plain" ] } ), false );
	assert.equal( dragEvent( app, "drop", { types: [ "text/uri-list" ] } ), false );
	assert.equal( dragEvent( app, "dragenter", transfer, app.elements.messages ), true );
	assert.equal( transfer.dropEffect, "copy" );
	assert.equal( overlay.hidden, false );
	dragEvent( app, "dragenter", transfer, app.elements.prompt );
	dragEvent( app, "dragleave", transfer, app.elements.messages );
	assert.equal( overlay.hidden, false );
	dragEvent( app, "dragleave", transfer, app.elements.prompt );
	assert.equal( overlay.hidden, true );
	dragEvent( app, "dragover", transfer );
	app.document.dispatchEvent( Object.assign( new app.window.Event( "keydown" ), { key: "Escape" } ) );
	assert.equal( overlay.hidden, true );
	app.elements.prompt.value = "保留原文";
	transfer.files = [ "项目.docx", "README", "星云.JPEG", "语音.mp3", "片段.mp4", "报告.pdf" ].map( name => ( { name, size: 1 } ) );
	assert.equal( dragEvent( app, "drop", transfer, app.elements.messages ), true );
	assert.equal( overlay.hidden, true );
	await until( () => !app.state.attachmentLoading, "读取拖入的文件" );
	assert.equal( app.elements.prompt.value, "保留原文" );
	assert.deepEqual( Array.from( app.state.attachments, a => a.type ), [ "text", "text", "image", "audio", "video", "document" ] );
	assert.match( app.elements.attachmentSummary.textContent, /项目\.docx/ );
	assert.equal( app.elements.attachmentSummary.querySelectorAll( "img" ).length, 1 );
	assert.equal( app.elements.attachmentSummary.querySelectorAll( ".remove-attachment" ).length, 6 );
	transfer.files = [ { name: "追加.md", size: 1 }, { name: "示例.ts", type: "video/mp2t", size: 1 } ];
	dragEvent( app, "drop", transfer, app.elements.prompt );
	await until( () => !app.state.attachmentLoading, "追加附件" );
	assert.equal( app.state.attachments[6].name, "追加.md" );
	assert.equal( app.state.attachments[7].type, "text" );
} );

test( "已选和新文件合并限额，读取失败、目录、对话框内误放均不破坏原草稿", async () => {
	const reads = [];
	class Reader {
		readAsDataURL( file ) {
			reads.push( file.name );
			if( file.name === "坏文件" ) { this.onerror(); return; }
			this.result = "data:;base64,YQ=="; this.onload();
		}
	}
	const app = application( () => assert.fail( "没有请求" ), Reader );
	const original = app.state.attachments = [ { type: "text", name: "已有", data: "YQ==" } ];
	const drop = ( files, items = [] ) => dragEvent( app, "drop", { types: [ "Files" ], files, items } );
	assert.equal( drop( [ { name: "文件夹", size: 1 } ], [ { webkitGetAsEntry: () => ( { isDirectory: true } ) } ] ), true );
	assert.match( app.elements.notice.textContent, /选择文件/ );
	assert.equal( drop( [ { name: "超限", size: 2304 * 1024 } ] ), true );
	assert.match( app.elements.notice.textContent, /2.25 MiB/ );
	assert.equal( drop( [ { name: "空的.md", size: 0 } ] ), true );
	assert.match( app.elements.notice.textContent, /为空/ );
	const dialog = app.byId( "image-dialog" );
	dialog.setAttribute( "open", "" );
	assert.equal( drop( [ { name: "误放.txt", size: 10 } ] ), true );
	dialog.removeAttribute( "open" );
	assert.deepEqual( reads, [] );
	drop( [ { name: "第一份", size: 1 }, { name: "坏文件", size: 1 } ] );
	await until( () => !app.state.attachmentLoading, "失败后解锁输入" );
	assert.deepEqual( reads, [ "第一份", "坏文件" ] );
	assert.equal( app.state.attachments, original );
	assert.equal( app.elements.attach.disabled, false );
	assert.match( app.elements.notice.textContent, /坏文件/ );
} );

test( "粘贴图片追加到原草稿，超过数量限制不改动已选附件，普通粘贴不拦截", async () => {
	class Reader { readAsDataURL() { this.result = "data:image/png;base64,YQ=="; this.onload(); } }
	const app = application( () => assert.fail( "不得发送草稿" ), Reader );
	const paste = n => {
		const event = new app.window.Event( "paste", { cancelable: true } );
		event.clipboardData = { files: Array.from( { length: n }, () => ( { name: "image.png", type: "image/png", size: 1 } ) ) };
		app.elements.prompt.dispatchEvent( event );
		return event.defaultPrevented;
	};
	assert.equal( paste( 0 ), false );
	assert.equal( paste( 2 ), true );
	await until( () => !app.state.attachmentLoading, "第一次粘贴" );
	paste( 1 );
	await until( () => !app.state.attachmentLoading, "第二次粘贴" );
	assert.equal( app.elements.attachmentSummary.querySelectorAll( "img" ).length, 3 );
	paste( 6 );
	assert.equal( app.state.attachments.length, 3 );
	assert.match( app.elements.notice.textContent, /8 个文件/ );
} );

test( "等待首段回复时显示缩略图和加载提示，出字后提示消失，重开按需取图", async () => {
	let stream;
	const file = { type: "image", mime_type: "image/png", data: "cGl4ZWw=" };
	const history = [ { role: "user_rich", content: "看图", attachments: [ { type: "image", mime_type: "image/png", tag: "v1" } ] } ];
	const requests = [];
	const app = application( async url => {
		requests.push( url );
		if( url.endsWith( "/turns" ) ) { return new Response( new ReadableStream( { start( ctrl ) { stream = ctrl; } } ) ); }
		if( url.endsWith( "/messages" ) ) { return json( { running: false, messages: history } ); }
		if( url.endsWith( "/images/0/0/v1" ) ) { return json( file ); }
		if( url === "/api/sessions" ) { return json( { sessions: app.state.sessions } ); }
		throw Error( url );
	} );
	app.elements.prompt.value = "看图";
	app.state.attachments = [ file ];
	const pending = app.sendMessage( { preventDefault() {} } );
	const emit = item => stream.enqueue( new TextEncoder().encode( "data: " + JSON.stringify( item ) + "\n\n" ) );
	const messages = app.elements.messages;
	emit( { type: "started" } );
	await until( () => messages.querySelector( ".model-wait" )?.textContent.includes( "首次加载" ), "等待首段回复" );
	assert.equal( messages.querySelector( ".user img" ).src, "data:image/png;base64,cGl4ZWw=" );
	assert.equal( messages.querySelector( ".user .message-body" ).firstElementChild.className, "attachment-strip" );
	emit( { type: "text_delta", text: "看到了" } );
	await until( () => !messages.querySelector( ".model-wait" ), "收到首段" );
	emit( { type: "completed", text: "看到了" } );
	stream.close();
	await pending;
	await until( () => messages.querySelector( ".user img" ), "恢复图片" );
	assert.ok( requests.includes( "/api/sessions/original/images/0/0/v1" ) );
	assert.equal( messages.querySelector( ".user img" ).src, "data:image/png;base64,cGl4ZWw=" );
	assert.doesNotMatch( messages.textContent, /附件：|cGl4ZWw/ );
} );

test( "attachments are posted once and are not resent with the next message", async () => {
	const response = deferred();
	const posted = [];
	const attachment = { type: "image", mime_type: "image/png", data: "private-image-data" };
	const app = application( async ( url, options ) => {
		if( url.endsWith( "/turns" ) ) { posted.push( JSON.parse( options.body ) ); return posted.length === 1 ? response.promise : completed(); }
		if( url.endsWith( "/messages" ) ) { return json( { running: false, messages: [ { role: "user_rich", content: "看附件", attachments: [ attachment ] }, { role: "assistant_rich", content: "已读取", reasoning: [ { data: "private-reasoning" } ] } ] } ); }
		if( url === "/api/sessions" ) { return json( { sessions: app.state.sessions } ); }
		throw new Error( "unexpected request: " + url );
	} );
	app.state.attachments = [ attachment ];
	app.elements.prompt.value = "看附件";
	const pending = app.sendMessage( { preventDefault() {} } );
	await until( () => posted.length === 1, "附件请求已发出" );
	assert.equal( app.elements.attach.disabled, true );
	assert.equal( app.elements.send.disabled, true );
	assert.equal( app.elements.manage.disabled, true );
	assert.equal( app.state.attachments.length, 1 );
	await app.sendMessage( { preventDefault() {} } );
	assert.equal( posted.length, 1 );
	assert.deepEqual( posted[ 0 ], { text: "看附件", attachments: [ attachment ] } );
	response.resolve( completed() );
	await pending;
	assert.doesNotMatch( app.elements.messages.textContent, /private-image-data|private-reasoning/ );
	app.elements.prompt.value = "下一条";
	await app.sendMessage( { preventDefault() {} } );
	assert.deepEqual( posted[ 1 ], { text: "下一条", attachments: [] } );
} );

test( "HTTP rejection keeps the draft for retry without phantom history or overwriting newer input", async () => {
	for( const newer of [ null, "用户等待期间写下的新输入" ] ) {
		const rejected = deferred();
		const posts = [];
		const history = [];
		const attachment = { type: "document", name: "report.pdf", mime_type: "application/pdf", data: "private-pdf-data" };
		const app = application( async ( url, options ) => {
			if( url.endsWith( "/turns" ) ) {
				const input = JSON.parse( options.body );
				posts.push( input );
				if( posts.length === 1 ) { return rejected.promise; }
				history.push( { role: "user_rich", content: input.text, attachments: input.attachments } );
				if( posts.length === 3 ) { return new Response( "data: " + JSON.stringify( { type: "failed", message: "服务执行失败，但回合已受理" } ) + "\n\n", { headers: { "Content-Type": "text/event-stream" } } ); }
				history.push( { role: "assistant", content: "已完成", tool_calls: [] } );
				return completed();
			}
			if( url.endsWith( "/messages" ) ) { return json( { running: false, messages: history } ); }
			if( url === "/api/sessions" ) { return json( { sessions: app.state.sessions } ); }
			throw new Error( "unexpected request: " + url );
		} );
		app.elements.prompt.value = "请读取这份 PDF";
		app.state.attachments = [ attachment ];
		const pending = app.sendMessage( { preventDefault() {} } );
		await until( () => posts.length === 1, "等待首次提交响应" );
		assert.ok( app.document.querySelector( ".model-wait" ) );
		if( newer !== null ) { app.elements.prompt.value = newer; app.elements.prompt.dispatchEvent( new app.window.Event( "input" ) ); }
		rejected.resolve( new Response( JSON.stringify( { error: "当前协议不支持 PDF" } ), { status: 400, headers: { "Content-Type": "application/json" } } ) );
		await pending;
		assert.equal( app.document.querySelector( ".model-wait" ), null );
		const draft = newer === null ? "请读取这份 PDF" : newer;
		assert.equal( app.elements.prompt.value, draft );
		assert.deepEqual( JSON.parse( JSON.stringify( app.state.attachments ) ), [ attachment ] );
		assert.equal( app.elements.attachmentSummary.hidden, false );
		assert.match( app.elements.attachmentSummary.textContent, /report\.pdf/ );
		assert.match( app.elements.notice.textContent, /不支持 PDF/ );
		assert.equal( app.elements.messages.querySelectorAll( ".user" ).length, 0 );
		assert.equal( app.state.loading, false );
		assert.equal( app.state.controller, null );
		assert.equal( app.elements.send.disabled, false );
		await app.sendMessage( { preventDefault() {} } );
		assert.deepEqual( posts[ 1 ], { text: draft, attachments: [ attachment ] } );
		assert.equal( app.state.attachments.length, 0 );
		assert.equal( app.elements.prompt.value, "" );
		assert.equal( app.elements.messages.querySelectorAll( ".user" ).length, 1 );
		assert.doesNotMatch( app.elements.messages.textContent, /private-pdf-data/ );
		app.elements.prompt.value = "已接受但服务执行失败的回合";
		app.state.attachments = [ attachment ];
		await app.sendMessage( { preventDefault() {} } );
		assert.equal( app.elements.prompt.value, "" );
		assert.equal( app.state.attachments.length, 0 );
		assert.equal( app.elements.messages.querySelectorAll( ".user" ).length, 2 );
		assert.match( app.elements.notice.textContent, /服务执行失败，但回合已受理/ );
	}
} );

test( "rename dialog sends one mutation and keeps management locked until refreshed", async () => {
	const renamed = deferred();
	const posts = [];
	const requests = [];
	let title = "原会话";
	const app = application( async ( url, options ) => {
		requests.push( url );
		if( url.endsWith( "/usage" ) ) { return usage(); }
		if( url.endsWith( "/rename" ) ) { posts.push( { url, body: JSON.parse( options.body ) } ); return renamed.promise; }
		if( url === "/api/sessions" ) { return json( { sessions: [ { id: "original", title, updated_at: 1792937530477 } ] } ); }
		throw new Error( "unexpected request: " + url );
	} );
	app.elements.manage.click();
	app.byId( "rename-title" ).value = "新名字";
	app.submit( "rename-form" );
	app.submit( "rename-form" );
	assert.equal( posts.length, 1 );
	assert.deepEqual( posts[ 0 ], { url: "/api/sessions/original/rename", body: { title: "新名字" } } );
	assert.ok( Array.from( app.elements.manageDialog.querySelectorAll( "button" ) ).every( ( button ) => button.disabled ) );
	assert.equal( app.elements.newButton.disabled, true );
	app.elements.prompt.value = "不能越过管理请求发送";
	await app.sendMessage( { preventDefault() {} } );
	assert.equal( posts.length, 1 );
	assert.ok( !requests.some( ( url ) => url.endsWith( "/turns" ) || url.endsWith( "/messages" ) ) );
	title = "新名字";
	renamed.resolve( json( { renamed: true } ) );
	await until( () => app.byId( "manage-notice" ).textContent === "已完成", "重命名完成" );
	assert.equal( app.elements.title.textContent, "新名字" );
	assert.match( app.elements.list.textContent, /新名字/ );
	assert.equal( app.elements.newButton.disabled, false );
} );

test( "fork dialog offers valid user boundaries and switches to the created branch", async () => {
	const posts = [];
	let branched = false;
	const app = application( async ( url, options ) => {
		if( url.endsWith( "/usage" ) ) { return usage(); }
		if( url.endsWith( "/fork" ) ) { posts.push( { url, body: JSON.parse( options.body ) } ); branched = true; return json( { id: "branch", title: "分支名称" } ); }
		if( url === "/api/sessions" ) { return json( { sessions: branched ? [ ...app.state.sessions, { id: "branch", title: "分支名称", updated_at: 1792937530478 } ] : app.state.sessions, links: [ { child: "branch", parent: "original", kind: "fork" } ] } ); }
		if( url === "/api/sessions/branch/messages" ) { return json( { running: false, messages: [ { role: "user", content: "分支历史" } ] } ); }
		throw new Error( "unexpected request: " + url );
	} );
	app.state.messages = [ { role: "user", content: "第一轮" }, { role: "assistant", content: "调用" }, { role: "tool", content: "结果" }, { role: "user_rich", content: "第二轮" }, { role: "assistant_rich", content: "回答" } ];
	app.elements.manage.click();
	assert.deepEqual( Array.from( app.byId( "fork-boundary" ).querySelectorAll( "option" ), ( option ) => option.value ), [ "0", "3", "5" ] );
	app.byId( "fork-title" ).value = "分支名称";
	Object.defineProperty( app.byId( "fork-boundary" ), "value", { value: "3", configurable: true } );
	app.submit( "fork-form" );
	await until( () => app.state.selected === "branch" && !app.state.loading, "进入新分支" );
	assert.deepEqual( posts, [ { url: "/api/sessions/original/fork", body: { title: "分支名称", through: 3 } } ] );
	assert.equal( app.elements.title.textContent, "分支名称" );
	assert.match( app.elements.messages.textContent, /分支历史/ );
	assert.equal( app.elements.manageDialog.open, false );
} );

test( "archive and restore preserve the selected history and send opposite flags", async () => {
	let archived = false;
	const posts = [];
	const app = application( async ( url, options ) => {
		if( url.endsWith( "/usage" ) ) { return usage(); }
		if( url.endsWith( "/archive" ) ) { const body = JSON.parse( options.body ); archived = body.archived; posts.push( { url, body } ); return json( { archived } ); }
		if( url === "/api/sessions" ) { return json( { sessions: app.state.sessions, archived: archived ? [ "original" ] : [] } ); }
		throw new Error( "unexpected request: " + url );
	} );
	app.renderMessages( [ { role: "user", content: "需要保留的历史" } ] );
	app.elements.manage.click();
	app.byId( "archive-session" ).click();
	await until( () => app.state.archived.has( "original" ) && !app.byId( "archive-session" ).disabled, "归档完成" );
	assert.equal( app.byId( "archive-session" ).textContent, "恢复到会话列表" );
	assert.match( app.elements.list.textContent, /已归档/ );
	assert.match( app.elements.messages.textContent, /需要保留的历史/ );
	app.byId( "archive-session" ).click();
	await until( () => !app.state.archived.has( "original" ) && !app.byId( "archive-session" ).disabled, "恢复完成" );
	assert.deepEqual( posts.map( ( item ) => item.body ), [ { archived: true }, { archived: false } ] );
	assert.ok( posts.every( ( item ) => item.url === "/api/sessions/original/archive" ) );
	assert.doesNotMatch( app.elements.list.textContent, /已归档/ );
	assert.match( app.elements.messages.textContent, /需要保留的历史/ );
} );

test( "unknown usage remains unknown and rich history renders labels without opaque data", async () => {
	const app = application( async ( url ) => { assert.ok( url.endsWith( "/usage" ) ); return usage(); } );
	app.renderMessages( [
		{ role: "user_rich", content: "请读附件", attachments: [ { type: "document", name: "报告.pdf", mime_type: "application/pdf", data: "private-document-base64" }, { type: "audio", format: "wav", data: "private-audio-base64" } ] },
		{ role: "assistant_rich", content: "**可见回答**", reasoning: [ { type: "thinking", text: "private-chain", signature: "private-signature" }, { type: "opaque", data: "private-ciphertext" } ], tool_calls: [] },
	] );
	app.elements.manage.click();
	await until( () => app.byId( "usage-report" ).textContent.includes( "未完整回报" ), "读取用量" );
	assert.match( app.byId( "usage-report" ).textContent, /输入 未完整回报，输出 17/ );
	assert.match( app.byId( "usage-report" ).textContent, /费用未知/ );
	assert.equal( app.elements.messages.querySelector( ".assistant strong" ).textContent, "可见回答" );
	assert.match( app.elements.messages.textContent, /报告\.pdf/ );
	assert.match( app.elements.messages.textContent, /音频（wav）/ );
	assert.doesNotMatch( app.elements.messages.textContent, /private-/ );
} );
