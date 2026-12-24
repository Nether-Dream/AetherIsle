/*
Project Path  ->  AiWS :: crates/app/scripts/check-portable.cjs
Created User  ->  ND-Astralan
Created Time  ->  2026-12-20
*/
// 启动打包后的真实程序，只访问测试自己在本机启动的 HTTP 模型和 MCP 服务。
"use strict";
const assert = require( "node:assert/strict" );
const fs = require( "node:fs" );
const path = require( "node:path" );
const os = require( "node:os" );
const { once } = require( "node:events" );
const { spawn, execFile, execFileSync } = require( "node:child_process" );
const http = require( "node:http" );
const exe = fs.realpathSync( process.argv[2] );
const root = fs.mkdtempSync( path.join( os.tmpdir(), "aiws-check-" ) );
const requests = [], methods = [];
const fixture = http.createServer( async ( req, res ) => {
	const chunks = [];
	for await ( const chunk of req ) { chunks.push( chunk ); }
	const body = JSON.parse( Buffer.concat( chunks ) );
	if( req.url === "/mcp" ) {
		methods.push( body.method );
		const result = {
			"server/discover": { supportedVersions: [ "2026-07-28" ] },
			"tools/list": { tools: [ { name: "echo", description: "回显", inputSchema: { type: "object" } } ] },
			"tools/call": { content: [ { type: "text", text: "返回值-" + body.params?.arguments?.text } ] },
		};
		res.setHeader( "Content-Type", "application/json" );
		res.end( JSON.stringify( { jsonrpc: "2.0", id: body.id, result: result[ body.method ] } ) );
		return;
	}
	requests.push( body );
	const call = body.tools?.length && body.messages.at( -1 ).role === "user";
	const delta = call ? { tool_calls: [ { index: 0, id: "fixture", type: "function",
		function: { name: "mcp__demo__echo", arguments: JSON.stringify( { text: "夜空" } ) } } ] } : { content: "完成" };
	const part = ( delta, finish_reason ) => "data: " + JSON.stringify( { choices: [ { index: 0, delta, finish_reason } ] } ) + "\n\n";
	res.setHeader( "Content-Type", "text/event-stream" );
	res.end( part( delta, null ) + part( {}, call ? "tool_calls" : "stop" ) + "data: [DONE]\n\n" );
} );
let base, profile, revision;
async function api( url, body, expected, id = profile ) {
	const headers = { "Content-Type": "application/json" };
	if( id ) { headers["x-aiws-profile"] = id; }
	if( revision ) { headers["x-aiws-revision"] = revision; }
	const response = await fetch( base + url, { headers, method: body ? "POST" : "GET", body: JSON.stringify( body ), signal: AbortSignal.timeout( 15000 ) } );
	const raw = await response.text();
	assert.ok( expected ? response.status === expected : response.ok, url + " " + response.status + " " + raw.slice( 0, 360 ) );
	if( !response.ok ) { return; }
	if( response.headers.has( "x-aiws-revision" ) ) { revision = response.headers.get( "x-aiws-revision" ); }
	if( !raw || !response.headers.get( "content-type" )?.includes( "application/json" ) ) { return raw; }
	const data = JSON.parse( raw );
	if( url === "/api/status" ) { profile = data.personal.agent_id; revision = data.personal.revision; }
	if( "revision" in data ) { revision = data.revision; }
	return data;
}
const extensions = body => api( "/api/personal/integrations", body );
const profiles = body => api( "/api/personal/profiles", body );
async function check() {
	fixture.listen( 0, "127.0.0.1" );
	await once( fixture, "listening" );
	const port = fixture.address().port;
	const child = spawn( exe, [ "--portable", "--home", root, "web", "--desktop-stdio", "--port", "0" ],
		{ windowsHide: true, stdio: [ "pipe", "pipe", "inherit" ] } );
	const exited = once( child, "exit" );
	try {
		const [ output ] = await Promise.race( [ once( child.stdout, "data" ), exited.then( () => { throw Error( "启动失败" ); } ) ] );
		base = "http://127.0.0.1:" + Number( output.toString().trim() );
		for( const file of [ "index.html", "app.js", "app.css", "model-picker.js", "personal-ui.js", "management.js", "markdown.js" ] ) {
			const embedded = await api( file === "index.html" ? "/" : "/" + file );
			const source = fs.readFileSync( path.join( __dirname, "../../../assets/web", file ), "utf8" );
			const expected = file === "index.html" ? source.replace( 'data-mode="full"', 'data-mode="personal"' ) : source;
			assert.ok( embedded === expected, "程序内的界面与源码不符 " + file );
		}
		console.log( "通过：程序内七份界面资源与源码一致" );
		await api( "/api/status" );
		const first = profile;
		assert.ok( first );
		await api( "/api/sessions", undefined, 409, null );
		const a = await api( "/api/sessions", { title: "第一份" } );
		const b = await api( "/api/sessions", { title: "未接入工具" } );
		await api( "/api/personal/preferences", { plain: true, ctrl_enter: true, identity: { agent: "甲" } } );
		const manifest = JSON.parse( fs.readFileSync( path.join( __dirname, "../../../docs/examples/star-note/plugin.json" ), "utf8" ) );
		for( const scope of [ "profile", "global" ] ) {
			manifest.name = "note-" + scope;
			manifest.extensions["aiws.scope"] = scope;
			manifest.extensions["aiws.page"] = scope;
			await extensions( { action: "install", document: JSON.stringify( manifest ) } );
			await extensions( { action: "plugin", name: manifest.name, enabled: true } );
		}
		const document = JSON.stringify( { mcpServers: { demo: { url: "http://127.0.0.1:" + port + "/mcp", headers: { "X-Test": "private-token" } } } } );
		await extensions( { action: "import", filename: "demo.json", document } );
		const items = await extensions();
		assert.equal( items.servers[0].enabled, false );
		assert.ok( !JSON.stringify( items ).includes( "private-token" ) );
		await extensions( { action: "server", name: "demo", enabled: true } );
		assert.deepEqual( methods, [] );
		await extensions( { action: "connect", name: "demo", session: a.id } );
		assert.deepEqual( methods, [ "server/discover", "tools/list" ] );
		await api( "/api/personal/connect", { source: { provider: "local", port }, model: "fixture", revision, confirm: true } );
		const turn = id => api( "/api/sessions/" + id + "/turns", { text: "仅供验收", revision } );
		const result = await turn( a.id );
		assert.match( result, /完成/, result );
		assert.equal( methods.at( -1 ), "tools/call" );
		assert.match( JSON.stringify( requests[1].messages ), /返回值-夜空/ );
		assert.match( requests[0].messages[0].content, /note-profile/ );
		assert.match( requests[0].messages[0].content, /note-global/ );
		await turn( b.id );
		assert.ok( !requests.at( -1 ).tools?.length );
		// 用一像素 PNG 核对从发送到恢复的完整链路，不读取用户档案或照片。
		const pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
		const image = { type: "image", mime_type: "image/png", data: pixel };
		const chat = "/api/sessions/" + b.id;
		const reply = await api( chat + "/turns", { text: "看图", attachments: [ image ], revision } );
		assert.match( reply, /完成/ );
		const sent = requests.at( -1 ).messages.at( -1 ).content;
		assert.equal( sent.find( part => part.type === "image_url" )?.image_url?.url, "data:image/png;base64," + pixel );
		const history = await api( chat + "/messages" );
		assert.ok( !JSON.stringify( history ).includes( pixel ) );
		const index = history.messages.findIndex( row => row.role === "user_rich" );
		const preview = chat + "/images/" + index + "/0/" + history.messages[index].attachments[0].tag;
		assert.equal( ( await api( preview ) ).data, pixel );
		assert.equal( methods.length, 3 );
		await api( "/api/sessions/" + a.id + "/archive", { archived: true } );
		await api( "/api/personal/integrations", { action: "connect", name: "demo", session: a.id }, 400 );
		assert.equal( ( await api( "/api/personal/integrations?session=" + a.id ) ).servers[0].tools, null );
		await api( "/api/sessions/" + a.id + "/archive", { archived: false } );
		console.log( "通过：真实程序收发、提示注入、模型调用 MCP、会话工具隔离及归档断开" );
		await profiles( { action: "create", name: "第二份" } );
		const target = ( await profiles() ).profiles.find( item => item.name === "第二份" );
		await api( "/api/personal/profiles", { action: "use", name: target.name, id: first }, 409 );
		assert.equal( ( await profiles() ).current, first );
		await profiles( { action: "create", name: "坏配置" } );
		const broken = ( await profiles() ).profiles.find( item => item.name === "坏配置" );
		const config = path.join( root, "profiles", broken.name, "config" );
		fs.mkdirSync( config );
		fs.writeFileSync( path.join( config, "personal.json" ), "invalid" );
		await api( "/api/personal/profiles", { action: "use", ...broken }, 400 );
		assert.equal( ( await profiles() ).current, first );
		assert.equal( fs.readFileSync( path.join( config, "personal.json" ), "utf8" ), "invalid" );
		await profiles( { action: "use", ...target } );
		await api( preview, undefined, 409 );
		await api( "/api/sessions", { title: "过期写入" }, 409 );
		const status = await api( "/api/status" );
		assert.equal( profile, target.id );
		assert.equal( status.personal.saved_model, "" );
		assert.equal( status.personal.preferences.plain, false );
		assert.equal( status.personal.preferences.identity.agent, "" );
		assert.equal( ( await api( "/api/sessions" ) ).sessions.length, 0 );
		const isolated = await extensions();
		assert.equal( isolated.servers.length, 0 );
		assert.equal( isolated.plugins.find( p => p.manifest.scope === "global" ).enabled, true );
		assert.equal( isolated.plugins.find( p => p.manifest.scope === "profile" ).enabled, false );
		await api( "/api/sessions", { title: "仅第二份" } );
		await profiles( { action: "use", id: first, name: "default" } );
		const restored = await api( "/api/status" );
		assert.equal( profile, first );
		assert.equal( ( await api( preview ) ).data, pixel );
		console.log( "通过：模型收到 PNG 原图，历史按需预览，档案切换未串图" );
		assert.equal( restored.personal.preferences.identity.agent, "甲" );
		assert.equal( restored.personal.saved_model, "fixture" );
		assert.equal( ( await api( "/api/sessions" ) ).sessions.length, 2 );
		assert.equal( ( await extensions() ).plugins.filter( p => p.enabled ).length, 2 );
		assert.equal( methods.length, 3 );
		assert.equal( ( await api( "/api/personal/integrations?session=" + a.id ) ).servers[0].tools, null );
		console.log( "通过：档案来回切换、重载模型与偏好、插件作用域、旧窗口拦截" );
	} finally {
		child.stdin.end();
		const [ code ] = await exited;
		assert.equal( code, 0 );
	}
	const cli = ( ...args ) => JSON.parse( execFileSync( exe, [ "--portable", "--home", root, ...args ], { windowsHide: true, encoding: "utf8" } ) );
	assert.equal( cli( "profile", "list" ).current, "default" );
	cli( "profile", "rename", "第二份", "重命名" );
	cli( "profile", "use", "重命名" );
	assert.equal( cli( "sessions" ).sessions[0].title, "仅第二份" );
	assert.equal( cli( "mcp", "list" ).servers.length, 0 );
	assert.equal( cli( "plugins", "list" ).plugins.filter( p => p.enabled ).length, 1 );
	cli( "profile", "use", "default" );
	const count = methods.length;
	await require( "node:util" ).promisify( execFile )( exe,
		[ "--portable", "--home", root, "chat", "--mcp-server", "demo", "-q", "终端测试" ],
		{ windowsHide: true, encoding: "utf8", timeout: 15000 } );
	assert.deepEqual( methods.slice( count ), [ "server/discover", "tools/list", "tools/call" ] );
	const packageDir = path.join( root, "source" );
	fs.mkdirSync( packageDir );
	fs.copyFileSync( path.join( root, "plugins/note-profile/plugin.json" ), path.join( packageDir, "plugin.json" ) );
	cli( "plugins", "remove", "note-profile" );
	cli( "plugins", "install", packageDir );
	assert.equal( cli( "plugins", "list" ).plugins.find( p => p.manifest.scope === "profile" ).enabled, false );
	console.log( "通过：CLI 重启、改名、会话与服务器隔离、终端 MCP 调用、同名插件重装默认停用" );
}
check().catch( error => { console.error( error ); process.exitCode = 1; } ).finally( () => {
	fixture.close();
	if( path.dirname( root ) === path.resolve( os.tmpdir() ) && path.basename( root ).startsWith( "aiws-check-" ) ) {
		fs.rmSync( root, { recursive: true, force: true, maxRetries: 3 } );
	}
} );
