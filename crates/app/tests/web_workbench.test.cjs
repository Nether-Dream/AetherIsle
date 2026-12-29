/*
Project Path  ->  HermesAgent :: crates/app/tests/web_workbench.test.cjs :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-26 10:45:00 Mon
*/
"use strict";
const test = require( "node:test" );
const assert = require( "node:assert/strict" );
const fs = require( "node:fs" );
const path = require( "node:path" );
const vm = require( "node:vm" );
const { parseHTML } = require( "linkedom" );

async function until( condition ) { for( let count = 0; count < 100; count++ ) { if( condition() ) { return; } await new Promise( ( resolve ) => setImmediate( resolve ) ); } assert.fail( "操作未完成" ); }
function app( handler ) {
	const { document, window } = parseHTML( "<html><body><button id='open-workbench'>工作台</button></body></html>" );
	window.HTMLElement.prototype.showModal = function() { this.open = true; };
	window.HTMLElement.prototype.close = function() { this.open = false; };
	const state = { selected: "current", managing: false }, timers = [], calls = [];
	const context = { document, state, JSON, URL, Error, setTimeout: ( callback ) => timers.push( callback ), byId: ( id ) => document.getElementById( id ), busy: () => false, controls() {}, refreshSessions: async () => {}, selectSession: async ( id ) => { state.selected = id; }, createSession: async () => { state.selected = "new"; }, api: async ( url, options = {} ) => { calls.push( { url, options } ); const value = await handler( url, options ); return { json: async () => value }; } };
	vm.runInNewContext( fs.readFileSync( path.resolve( __dirname, "../../../assets/web/workbench.js" ), "utf8" ), context );
	const tab = ( key ) => document.querySelector( '[data-category="' + key + '"]' ).click();
	const button = ( text ) => [ ...document.querySelectorAll( "button" ) ].find( ( item ) => item.textContent === text );
	return { document, window, state, calls, tab, button, timers };
}

test( "queue edits preserve the original version, reorder by position and require clear confirmation", async () => {
	let pending = [ { id: "first", text: "含附件正文", mode: "queue", has_attachments: true }, { id: "second", text: "第二条", mode: "steer" } ];
	const instance = app( async ( url, options ) => {
		if( url === "/api/interactions" ) { return []; }
		if( options.method !== "POST" ) { return pending.map( ( item ) => ( { ...item } ) ); }
		const data = JSON.parse( options.body );
		if( url.endsWith( "/edit" ) ) { assert.deepEqual( data, { text: "修改后的 <b>正文</b>", expected_text: "含附件正文" } ); pending[ 0 ].text = data.text; }
		else if( url.endsWith( "/move" ) ) { assert.equal( data.position, 2 ); pending.reverse(); }
		else if( url.endsWith( "/clear" ) ) { pending = []; }
		else { throw new Error( url ); } return { saved: true };
	} );
	instance.tab( "history" ); instance.button( "查看待发消息" ).click(); await until( () => instance.document.querySelectorAll( ".queue-item" ).length === 2 && !instance.state.managing );
	assert.match( instance.document.querySelector( ".queue-item" ).textContent, /保留现有附件/ ); assert.equal( instance.button( "上移" ).disabled, true );
	instance.document.querySelector( ".queue-item textarea" ).value = "修改后的 <b>正文</b>"; instance.button( "保存正文" ).click(); await until( () => instance.calls.some( ( call ) => call.url.endsWith( "/edit" ) ) && !instance.state.managing );
	assert.equal( instance.document.querySelectorAll( "b" ).length, 0 ); assert.equal( instance.button( "上移" ).disabled, true );
	instance.button( "下移" ).click(); await until( () => instance.calls.some( ( call ) => call.url.endsWith( "/move" ) ) && !instance.state.managing );
	assert.equal( instance.document.querySelector( ".queue-item textarea" ).value, "第二条" );
	instance.button( "清空待发消息" ).click(); assert.equal( instance.calls.filter( ( call ) => call.url.endsWith( "/clear" ) ).length, 0 );
	instance.button( "确认清空" ).click(); await until( () => instance.document.querySelector( ".queue-list" ).textContent === "没有待发消息。" );
	assert.equal( instance.calls.filter( ( call ) => call.url.endsWith( "/clear" ) ).length, 1 );
} );

test( "profiles show the running identity and persist the next selection without pretending to switch live", async () => {
	let next = "default";
	const instance = app( async ( url, options ) => {
		if( url === "/api/interactions" ) { return []; }
		assert.equal( url, "/api/profiles" );
		if( options.method === "POST" ) { const data = JSON.parse( options.body ); assert.deepEqual( data, { action: "use", name: "coding" } ); next = data.name; return { next_profile: next, restart_required: true }; }
		return { current: "default", current_workspace: "D:/workspace", profiles: [ { name: "default", valid: true, default: next === "default" }, { name: "coding", valid: true, default: next === "coding" } ] };
	} );
	instance.tab( "profiles" ); await until( () => instance.button( "下次使用此配置" ) );
	const select = instance.document.querySelector( '[aria-label="已有配置"]' ); Object.defineProperty( select, "value", { value: "coding", configurable: true } );
	instance.button( "下次使用此配置" ).click(); await until( () => instance.calls.some( ( call ) => call.options.method === "POST" ) && !instance.state.managing );
	assert.match( instance.document.querySelector( ".workbench-body" ).textContent, /正在使用：default/ ); assert.match( instance.document.querySelector( ".workbench-body" ).textContent, /coding（下次默认）/ ); assert.match( instance.document.querySelector( ".workbench-body" ).textContent, /重启后生效/ );
} );

test( "checkpoint recovery stays bound to the displayed session and preserves manual changes", async () => {
	const instance = app( async ( url, options ) => {
		if( url === "/api/interactions" ) { return []; }
		assert.equal( url, "/api/sessions/current/checkpoints" );
		if( options.method === "POST" ) { assert.deepEqual( JSON.parse( options.body ), { checkpoint: "saved", force: false } ); return { complete: false, files: [ { status: "preserved_manual_change" } ] }; }
		return { scope: "文件工具检查点", checkpoints: [ { id: "saved", created_at: 1792980000000, tool: "patch", files: [ { path: "中文.txt" } ] } ] };
	} );
	instance.tab( "history" ); assert.equal( instance.document.querySelector( ".workbench-status" ).textContent, "" ); instance.button( "查看文件检查点" ).click(); await until( () => instance.button( "恢复文件并保留手改" ) && !instance.state.managing );
	instance.state.selected = "different"; instance.button( "恢复文件并保留手改" ).click(); await until( () => instance.calls.some( ( call ) => call.options.method === "POST" ) && !instance.state.managing ); assert.match( instance.document.querySelector( ".workbench-body" ).textContent, /preserved_manual_change/ );
} );

test( "profile backups default to excluding credentials and keep restore destination separate", async () => {
	const instance = app( async ( url, options ) => { if( url === "/api/interactions" ) { return []; } assert.equal( url, "/api/backups" ); return { accepted: JSON.parse( options.body ).action }; } );
	instance.tab( "history" ); const inputs = [ ...instance.document.querySelectorAll( "label" ) ]; const pathInput = inputs.find( ( item ) => item.textContent === "资料备份 ZIP 路径" ).querySelector( "input" ), homeInput = inputs.find( ( item ) => item.textContent === "恢复到新的资料目录" ).querySelector( "input" ); pathInput.value = "D:/fixture.zip"; homeInput.value = "D:/new-home";
	instance.button( "备份配置与资料" ).click(); await until( () => instance.calls.some( ( call ) => call.url === "/api/backups" ) && !instance.state.managing ); assert.deepEqual( JSON.parse( instance.calls.at( -1 ).options.body ), { action: "create", output: "D:/fixture.zip", include_credentials: false } );
	instance.button( "恢复到新资料目录" ).click(); await until( () => instance.calls.filter( ( call ) => call.url === "/api/backups" ).length === 2 && !instance.state.managing ); assert.deepEqual( JSON.parse( instance.calls.at( -1 ).options.body ), { action: "restore", source: "D:/fixture.zip", output: "D:/new-home" } );
} );

test( "profile archive restoration uses its recorded id and a separate restore name", async () => {
	let restored = false;
	const instance = app( async ( url, options ) => {
		if( url === "/api/interactions" ) { return []; }
		assert.equal( url, "/api/profiles" );
		if( options.method !== "POST" ) { return { current: "default", current_workspace: "workspace", profiles: [ { name: "default", default: true, valid: true } ] }; }
		const request = JSON.parse( options.body ); if( request.action === "archives" ) { return [ { id: "coding-archive", name: "coding" } ]; } assert.deepEqual( request, { action: "restore", archive: "coding-archive", name: "restored" } ); restored = true; return { restored: "restored" };
	} );
	instance.tab( "profiles" ); await until( () => instance.button( "查看可恢复归档" ) ); instance.button( "查看可恢复归档" ).click(); await until( () => instance.button( "恢复此配置" ) && !instance.state.managing );
	const input = [ ...instance.document.querySelectorAll( "input" ) ].find( ( input ) => input.value === "coding" ); input.value = "restored"; instance.button( "恢复此配置" ).click(); await until( () => restored && !instance.state.managing );
} );

test( "multi-question replies remain bound to the requesting session and preserve literal text", async () => {
	const request = { session: "different-session", id: "question-id", kind: "clarify", title: "选择计划", details: { questions: [ { id: "first", question: "第一项" }, { id: "second", question: "第二项", options: [ { label: "建议项" } ] } ] } };
	const instance = app( async ( url ) => url === "/api/interactions" ? [ request ] : { accepted: true } );
	await until( () => instance.document.getElementById( "interaction-dialog" ).open );
	const fields = instance.document.querySelectorAll( ".interaction-options input" ); fields[ 0 ].value = "<script>literal</script>"; fields[ 1 ].value = "第二项回答";
	instance.button( "发送回答" ).click(); await until( () => !instance.document.getElementById( "interaction-dialog" ).open );
	const sent = instance.calls.find( ( call ) => call.options.method === "POST" );
	assert.equal( sent.url, "/api/sessions/different-session/interactions/question-id" );
	assert.deepEqual( JSON.parse( sent.options.body ), { answers: { first: { answers: [ "<script>literal</script>" ] }, second: { answers: [ "第二项回答" ] } } } );
	assert.equal( instance.document.querySelectorAll( "script" ).length, 0 );
} );

test( "secret prompts mask input, submit only through the dedicated reply endpoint and clear it", async () => {
	const request = { session: "current", id: "secret-id", kind: "secret", title: "输入密码", details: {} };
	const instance = app( async ( url ) => url === "/api/interactions" ? [ request ] : { accepted: true } );
	await until( () => instance.document.getElementById( "interaction-dialog" ).open );
	const input = instance.document.querySelector( ".interaction-answer" ); assert.equal( input.type, "password" ); input.value = "fixture-secret";
	instance.button( "发送回答" ).click(); await until( () => !instance.document.getElementById( "interaction-dialog" ).open );
	assert.equal( input.value, "" ); assert.doesNotMatch( instance.document.body.textContent, /fixture-secret/ );
	const posts = instance.calls.filter( ( call ) => call.options.method === "POST" ); assert.equal( posts.length, 1 ); assert.equal( posts[ 0 ].url, "/api/sessions/current/interactions/secret-id" );
} );

test( "approval requires an explicit action and cancel never sends approval", async () => {
	const instance = app( async ( url ) => url === "/api/interactions" ? [ { session: "current", id: "approval", kind: "approval", title: "确认命令", details: { command: "literal <b>text</b>" } } ] : {} );
	await until( () => instance.document.getElementById( "interaction-dialog" ).open );
	assert.equal( instance.calls.filter( ( call ) => call.options.method === "POST" ).length, 0 );
	assert.equal( instance.document.querySelectorAll( "b" ).length, 0 );
	instance.document.getElementById( "interaction-dialog" ).dispatchEvent( new instance.window.Event( "cancel", { cancelable: true } ) );
	await until( () => !instance.document.getElementById( "interaction-dialog" ).open );
	assert.equal( instance.calls.find( ( call ) => call.options.method === "POST" ).options.body, "null" );
} );

test( "private form fields stay masked and are cleared after cancellation", async () => {
	const request = { session: "current", id: "private-form", kind: "clarify", title: "专用资料", details: { questions: [ { id: "number", question: "号码", secret: true }, { id: "expiry", question: "有效期", secret: true } ] } };
	const instance = app( async ( url ) => url === "/api/interactions" ? [ request ] : { accepted: true } );
	await until( () => instance.document.getElementById( "interaction-dialog" ).open );
	const fields = [ ...instance.document.querySelectorAll( ".interaction-options input" ) ]; assert.equal( fields.length, 2 );
	for( const field of fields ) { assert.equal( field.type, "password" ); field.value = "private-fixture"; }
	instance.document.getElementById( "interaction-dialog" ).dispatchEvent( new instance.window.Event( "cancel", { cancelable: true } ) );
	await until( () => !instance.document.getElementById( "interaction-dialog" ).open );
	assert.equal( instance.calls.find( ( call ) => call.options.method === "POST" ).options.body, "null" );
	for( const field of fields ) { assert.equal( field.value, "" ); } assert.doesNotMatch( instance.document.body.textContent, /private-fixture/ );
} );

test( "switching model submits only the model and not unrelated settings", async () => {
	const instance = app( async ( url, options ) => {
		if( url === "/api/interactions" || url === "/api/providers" ) { return []; }
		if( url === "/api/settings" && options.method === "POST" ) { return { saved: true, restart_required: false, model: "new-model" }; }
		if( url === "/api/settings" ) { return { settings: { model: "old-model", base_url: "http://localhost/v1", api_key_env: "TEST_KEY" } }; }
		throw new Error( url );
	} );
	let refreshed = 0; instance.document.addEventListener( "aetherisle-model-changed", () => refreshed++ );
	instance.tab( "settings" ); await until( () => instance.button( "立即切换模型" ) );
	instance.document.querySelector( ".workbench-body input" ).value = "new-model";
	instance.button( "立即切换模型" ).click(); await until( () => refreshed === 1 );
	const posts = instance.calls.filter( ( call ) => call.options.method === "POST" ); assert.equal( posts.length, 1 ); assert.deepEqual( JSON.parse( posts[ 0 ].options.body ), { model: "new-model" } );
} );

test( "settings save locks repeated submissions and sends only editable fields", async () => {
	let complete;
	const pending = new Promise( ( resolve ) => { complete = resolve; } );
	const instance = app( async ( url, options ) => {
		if( url === "/api/interactions" || url === "/api/providers" ) { return []; }
		if( url === "/api/settings" && options.method === "POST" ) { return pending; }
		if( url === "/api/settings" ) { return { settings: { model: "fixture", base_url: "https://example.test/v1", provider: { hidden_setting: true }, api_key_env: "FIXTURE_KEY" } }; }
		throw new Error( url );
	} );
	instance.tab( "settings" ); await until( () => instance.document.querySelector( ".workbench-body form" ) );
	const form = instance.document.querySelector( ".workbench-body form" ); form.dispatchEvent( new instance.window.Event( "submit", { cancelable: true } ) ); form.dispatchEvent( new instance.window.Event( "submit", { cancelable: true } ) );
	await until( () => instance.calls.some( ( call ) => call.options.method === "POST" ) );
	assert.equal( instance.state.managing, true );
	const posts = instance.calls.filter( ( call ) => call.options.method === "POST" ); assert.equal( posts.length, 1 );
	assert.deepEqual( JSON.parse( posts[ 0 ].options.body ), { model: "fixture", base_url: "https://example.test/v1", api_key_env: "FIXTURE_KEY", max_tool_rounds: 32, allow_shell: false } );
	complete( { saved: true, restart_required: true } ); await until( () => !instance.state.managing );
	assert.match( instance.document.querySelector( ".workbench-body" ).textContent, /restart_required/ );
} );
