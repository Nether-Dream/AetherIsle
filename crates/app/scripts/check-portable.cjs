/*
Project Path  ->  AetherIsle :: crates/app/scripts/check-portable.cjs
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
const root = fs.mkdtempSync( path.join( os.tmpdir(), "aetherisle-check-" ) );
const requests = [], methods = [];
// 只含 word/document.xml 的最小 ZIP 样本。正文含实体转义，用来区分真实解析和直接转发。
const docx = { type: "text", name: "项目进展.docx", data: "UEsDBBQAAAAIAAG1mF0QKkSjmgAAAK4AAAARAAAAd29yZC9kb2N1bWVudC54bWyyKbdKyU8uzU3NK1GoyM3JK7Yqt1XKKCkpsNLXL07OSM1NLNbLL0jNq8jNScsvyk0sKdbLL0rXL88vSikoyk9OLS7OzEvPzdE3MjAw089NzMxTsrMpt0rKT6kE0QUgoghElNg9mzH/2Y71z6a1P1u4+NnW7hfrpyqoJeYWWCs4Ojnb6INUgMgiMFkAJiGm6CNcaAcAAAD//wMAUEsBAhQAFAAAAAgAAbWYXRAqRKOaAAAArgAAABEAAAAAAAAAAAAAAAAAAAAAAHdvcmQvZG9jdW1lbnQueG1sUEsFBgAAAAABAAEAPwAAAMkAAAAAAA==" };
let catalogs = 0;
const fixture = http.createServer( async ( req, res ) => {
	if( req.method === "GET" && req.url === "/v1/models" ) {
		catalogs++;
		res.setHeader( "Content-Type", "application/json" );
		res.end( JSON.stringify( { data: [ { id: "fixture" } ] } ) );
		return;
	}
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
	if( JSON.stringify( body.messages.at( -1 ) ).includes( "桌面拖入的资料" ) ) {
		await new Promise( resolve => setTimeout( resolve, 1100 ) );
	}
	const call = body.tools?.length && body.messages.at( -1 ).role === "user";
	const reply = body.messages.at( -1 ).content === "只回复这四个字：星图回声" ? "星图回声" : "完成";
	const delta = call ? { tool_calls: [ { index: 0, id: "fixture", type: "function",
		function: { name: "mcp__demo__echo", arguments: JSON.stringify( { text: "夜空" } ) } } ] } : { content: reply };
	const part = ( delta, finish_reason ) => "data: " + JSON.stringify( { choices: [ { index: 0, delta, finish_reason } ],
		usage: finish_reason ? { prompt_tokens: 12, completion_tokens: 3, total_tokens: 15 } : undefined } ) + "\n\n";
	res.setHeader( "Content-Type", "text/event-stream" );
	res.end( part( delta, null ) + part( {}, call ? "tool_calls" : "stop" ) + "data: [DONE]\n\n" );
} );
let base, profile, revision;
async function api( url, body, expected, id = profile ) {
	const headers = { "Content-Type": "application/json" };
	if( id ) { headers["x-aetherisle-profile"] = id; }
	if( revision ) { headers["x-aetherisle-revision"] = revision; }
	const response = await fetch( base + url, { headers, method: body ? "POST" : "GET", body: JSON.stringify( body ), signal: AbortSignal.timeout( 15000 ) } );
	const raw = await response.text();
	assert.ok( expected ? response.status === expected : response.ok, url + " " + response.status + " " + raw.slice( 0, 360 ) );
	if( !response.ok ) { return; }
	if( response.headers.has( "x-aetherisle-revision" ) ) { revision = response.headers.get( "x-aetherisle-revision" ); }
	if( !raw || !response.headers.get( "content-type" )?.includes( "application/json" ) ) { return raw; }
	const data = JSON.parse( raw );
	if( url === "/api/status" ) { profile = data.personal.agent_id; revision = data.personal.revision; }
	if( "revision" in data && !url.startsWith( "/api/personal/drafts/" ) ) { revision = data.revision; }
	return data;
}
const extensions = body => api( "/api/personal/integrations", body );
const profiles = body => api( "/api/personal/profiles", body );

// 仅配置本机目录，不读取远端列表也不发消息。逐个设为最高档，再逆序切回，
// 可以同时查出内嵌清单过期、协议不匹配、切服务丢设置和密钥意外持久化。
async function checkPresets( embedded ) {
	const rules = JSON.parse( fs.readFileSync( path.resolve( __dirname, "../../../assets/providers/reasoning.json" ), "utf8" ) );
	assert.deepEqual( embedded, rules );
	const cases = rules.flatMap( group => group.models.map( model => ( {
		provider: group.provider, model, effort: group.levels.at( -1 ),
	} ) ) );
	const secret = "test-only-no-network-aetherisle15";
	const seen = new Set();
	const before = requests.length;
	for( const write of [ true, false ] ) {
		for( const { provider, model, effort } of write ? cases : [ ...cases ].reverse() ) {
			const source = { provider };
			if( !seen.has( provider ) ) { source.api_key = secret; seen.add( provider ); }
			const options = write ? { effort, reasoning: { enabled: true } } : undefined;
			const result = await api( "/api/personal/connect", { source, model, options, revision, confirm: true } );
			assert.ok( !JSON.stringify( result ).includes( secret ) );
			const active = result.services[0];
			assert.equal( active.provider, provider );
			assert.equal( active.models[0].id, model );
			assert.equal( active.models[0].effort, effort );
			assert.equal( active.models[0].reasoning.enabled, true );
		}
	}
	assert.equal( requests.length, before );
	const saved = fs.readdirSync( root, { recursive: true } ).filter( file => path.basename( file ) === "personal.json" );
	assert.ok( saved.length && saved.every( file => !fs.readFileSync( path.join( root, file ), "utf8" ).includes( secret ) ) );
	console.log( "通过：" + seen.size + " 家服务的 " + cases.length + " 个预设逐个保存、逆序读回，测试密钥未落入配置" );
}

// 可选的第三个参数为 cargo test --no-run 构建的桌面测试程序。使用新目录，保留预览供人工核对。
async function runDesktop( binary, folder, port, name ) {
	const env = { ...process.env, AETHERISLE_DESKTOP_CHECK_DIR: folder, WEBVIEW2_USER_DATA_FOLDER: path.join( folder, "webview" ) };
	delete env.AETHERISLE_ATTACHMENT_TEST_PORT;
	delete env.AETHERISLE_LIVE_TEST_PORT;
	env[ name === "desktop_attachments" ? "AETHERISLE_ATTACHMENT_TEST_PORT" : "AETHERISLE_LIVE_TEST_PORT" ] = String( port );
	const { stdout } = await require( "node:util" ).promisify( execFile )( fs.realpathSync( binary ),
		[ "--ignored", "--exact", "tests::" + name, "--nocapture" ], { windowsHide: true, encoding: "utf8", timeout: 105000, env } );
	assert.match( stdout, /test result: ok\. 1 passed/ );
	console.log( "通过", name );
}

// 仅保存隔离窗口返回的测试图，便于核对桌面程序真正渲染的页面。
function savePreviews( folder, names ) {
	for( const name of names ) {
		const file = path.join( folder, "preview-" + name );
		const image = Buffer.from( fs.readFileSync( file + ".b64", "utf8" ), "base64" );
		assert.ok( image.subarray( 0, 8 ).equals( Buffer.from( "89504e470d0a1a0a", "hex" ) ), name + " 预览缺少 PNG 文件头" );
		fs.writeFileSync( file + ".png", image );
	}
}

async function checkLive( binary, port ) {
	const folder = fs.mkdtempSync( path.join( os.tmpdir(), "aetherisle-desktop-live-" ) );
	console.log( "桌面恢复测试目录", folder );
	fs.copyFileSync( exe, path.join( folder, "AetherIsle.exe" ) );
	const before = requests.length, reads = catalogs;
	await runDesktop( binary, folder, port, "desktop_live" );
	assert.ok( catalogs >= reads + 2, "获取列表和检测连接均应访问模拟服务" );
	assert.equal( requests.length, before + 1 );
	assert.equal( requests.at( -1 ).model, "fixture" );
	assert.equal( requests.at( -1 ).messages.at( -1 ).content, "只回复这四个字：星图回声" );
	await runDesktop( binary, folder, port, "desktop_reopen" );
	assert.equal( requests.length, before + 1, "重开、发布任务和往返面板不得重发消息" );
	savePreviews( folder, [ "setup", "models", "welcome", "settings", "chat", "workbench", "linked" ] );
	console.log( "通过：重开恢复会话、日常发布任务、关联卡片往返和草稿隔离，未追加模型请求" );
}

async function checkDesktop( binary, port ) {
	await checkLive( binary, port );
	const folder = fs.mkdtempSync( path.join( os.tmpdir(), "aetherisle-desktop-drop-" ) );
	console.log( "桌面测试目录", folder );
	fs.copyFileSync( exe, path.join( folder, "AetherIsle.exe" ) );
	fs.mkdirSync( path.join( folder, "config" ) );
	fs.copyFileSync( path.resolve( __dirname, "../../../assets/backgrounds/N90-FHD.jpg" ), path.join( folder, "config/N90-FHD.jpg" ) );
	fs.writeFileSync( path.join( folder, docx.name ), Buffer.from( docx.data, "base64" ) );
	fs.writeFileSync( path.join( folder, "观测笔记.md" ), "桌面拖入的资料" );
	const before = requests.length;
	await runDesktop( binary, folder, port, "desktop_attachments" );
	const reopened = spawn( exe, [ "--portable", "--home", folder, "web", "--desktop-stdio", "--port", "0" ],
		{ windowsHide: true, stdio: [ "pipe", "pipe", "inherit" ] } );
	const stopped = once( reopened, "exit" );
	try {
		const [ output ] = await Promise.race( [ once( reopened.stdout, "data" ), stopped.then( () => { throw Error( "重启失败" ); } ) ] );
		base = "http://127.0.0.1:" + Number( output.toString().trim() );
		assert.equal( ( await api( "/api/status" ) ).profile, "第二份" );
		assert.equal( ( await api( "/api/personal/drafts/new" ) ).text, "刚打完就关窗" );
		const primary = ( await profiles() ).profiles.find( item => item.name === "default" );
		await profiles( { action: "use", ...primary } );
		const original = await api( "/api/status" );
		assert.equal( ( await api( "/api/personal/drafts/" + original.selected ) ).text, "只留在第一份档案的未发草稿" );
	} finally {
		reopened.stdin.end();
		assert.equal( ( await stopped )[0], 0 );
	}
	console.log( "通过：隐藏桌面关窗前最后一笔输入落盘，重启服务后找回两个档案的不同草稿" );
	assert.equal( requests.length, before + 1 );
	assert.equal( requests.at( -1 ).reasoning_effort, "high" );
	assert.deepEqual( requests.at( -1 ).thinking, { type: "enabled" } );
	assert.equal( requests.at( -1 ).messages[0].content, "桌面验收的自定义提示" );
	const files = requests.at( -1 ).messages.at( -1 ).content;
	assert.match( files[0].text, /桌面拖入的资料/ );
	assert.match( files[0].text, /星港文档测试 & ABC/ );
	assert.ok( !files[0].text.includes( docx.data ) );
	assert.equal( files.length, 2 );
	assert.equal( files[1].image_url.url, "data:image/jpeg;base64," + fs.readFileSync( path.join( folder, "config/N90-FHD.jpg" ), "base64" ) );
	savePreviews( folder, [ "settings", "effort", "mapping", "drop", "draft", "chat", "profiles" ] );
	console.log( "通过：隐藏 WebView2 启用推理、切换并重载强度、模拟拖放、DOCX 与图片混合、坏文档重试、等待提示、档案菜单和切换" );
}
async function check() {
	fixture.listen( 0, "127.0.0.1" );
	await once( fixture, "listening" );
	const port = fixture.address().port;
	if( process.argv[4] === "--desktop-only" ) { return checkDesktop( process.argv[3], port ); }
	const child = spawn( exe, [ "--portable", "--home", root, "web", "--desktop-stdio", "--port", "0" ],
		{ windowsHide: true, stdio: [ "pipe", "pipe", "inherit" ] } );
	const exited = once( child, "exit" );
	try {
		const [ output ] = await Promise.race( [ once( child.stdout, "data" ), exited.then( () => { throw Error( "启动失败" ); } ) ] );
		base = "http://127.0.0.1:" + Number( output.toString().trim() );
		// 从入口读取资源清单，新增的脚本或样式也必须随便携包一起更新。
		const html = fs.readFileSync( path.resolve( __dirname, "../../../assets/web/index.html" ), "utf8" );
		const assets = new Set( [ "index.html" ] );
		for( const match of html.matchAll( /(?:src|href)="\/([\w.-]+\.(?:js|css))"/g ) ) {
			if( match[1] !== "markdown-it.js" ) { assets.add( match[1] ); }
		}
		for( const file of assets ) {
			const embedded = await api( file === "index.html" ? "/" : "/" + file );
			const source = fs.readFileSync( path.join( __dirname, "../../../assets/web", file ), "utf8" );
			const expected = file === "index.html" ? source.replace( 'data-mode="full"', 'data-mode="personal"' ) : source;
			assert.ok( embedded === expected, "程序内的界面与源码不符 " + file );
		}
		// 从实际运行的程序读取脚本，核对发布清单，避免换行转换或误打包旧文件。
		const vendor = require( "../../../assets/web/third-party.json" )["markdown-it"];
		const renderer = await api( "/markdown-it.js" );
		assert.equal( require( "node:crypto" ).createHash( "sha256" ).update( renderer ).digest( "hex" ), vendor.sha256, "嵌入的 Markdown 脚本与清单不符" );
		console.log( "通过：程序内 " + assets.size + " 份界面资源与源码一致，Markdown 脚本哈希与清单相符" );
		await api( "/api/status" );
		const first = profile;
		assert.ok( first );
		const totals = "/api/personal/usage";
		assert.equal( ( await api( totals ) ).requests_with_usage, 0 );
		await api( totals, undefined, 409, null );
		const blank = "/api/personal/drafts/new";
		const seed = await api( blank, { text: "不要发送的测试内容", attachments: [ docx ] } );
		const saved = await api( blank, { text: "第一份私人草稿", revision: seed.revision } );
		assert.ok( saved.revision && seed.revision !== saved.revision );
		await api( blank, { revision: seed.revision, text: "另一页不应覆盖新内容" }, 409 );
		assert.equal( ( await api( blank ) ).attachments[0].data, docx.data );
		assert.equal( ( await api( "/api/sessions" ) ).sessions.length, 0 );
		assert.equal( requests.length, 0 );
		await api( "/api/sessions", undefined, 409, null );
		const a = await api( "/api/sessions", { title: "第一份" } );
		const b = await api( "/api/sessions", { title: "未接入工具" } );
		await api( "/api/personal/preferences", { plain: true, ctrl_enter: true, identity: { agent: "甲" } } );
		const manifest = JSON.parse( fs.readFileSync( path.join( __dirname, "../../../docs/examples/star-note/plugin.json" ), "utf8" ) );
		for( const scope of [ "profile", "global" ] ) {
			manifest.name = "note-" + scope;
			manifest.extensions["aetherisle.scope"] = scope;
			manifest.extensions["aetherisle.page"] = scope;
			await extensions( { action: "install", document: JSON.stringify( manifest ) } );
			await extensions( { action: "plugin", name: manifest.name, enabled: true } );
		}
		const document = JSON.stringify( { mcpServers: { demo: { url: "http://127.0.0.1:" + port + "/mcp", headers: { "X-Test": "private-token" } } } } );
		await extensions( { action: "import", filename: "mcp.json", document } );
		const items = await extensions();
		assert.equal( items.servers[0].enabled, false );
		assert.ok( !JSON.stringify( items ).includes( "private-token" ) );
		const duplicateServer = document.replace( "/mcp", "/different" );
		await api( "/api/personal/integrations", { action: "import", filename: "mcp.json", document: duplicateServer }, 400 );
		assert.deepEqual( ( await extensions() ).servers, items.servers );
		assert.deepEqual( methods, [] );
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
		// 兼容仅收字符串的文本端点，拒收的请求不得改写历史或联系模型。
		const countBefore = requests.length;
		for( const invalid of [
			{ ...docx, data: "YmFk" }, { ...docx, name: "../报告.docx" },
			{ type: "text", name: "binary.bin", data: "AAAA" },
			{ type: "video", name: "test.mp4", mime_type: "video/mp4", data: "AAAA" },
		] ) {
			await api( chat + "/turns", { text: "不要接收", attachments: [ invalid ], revision }, 400 );
		}
		assert.equal( requests.length, countBefore );
		assert.equal( ( await api( chat + "/messages" ) ).messages.length, history.messages.length );
		await api( chat + "/turns", { text: "请读正文", attachments: [ { ...docx, text: "伪造正文" } ], revision } );
		const word = requests.at( -1 ).messages.at( -1 );
		assert.equal( word.role, "user" );
		assert.equal( typeof word.content, "string" );
		assert.match( word.content, /星港文档测试 & ABC/ );
		assert.ok( !word.content.includes( "伪造正文" ) && !word.content.includes( docx.data ) );
		const recent = ( await api( chat + "/messages" ) ).messages.at( -2 );
		assert.equal( recent.content, "请读正文" );
		assert.deepEqual( recent.attachments, [ { type: "text", name: docx.name } ] );
		const archive = await api( chat + "/export?format=json" );
		const exported = JSON.stringify( archive );
		const redacted = JSON.stringify( await api( chat + "/export?format=json&redact=true" ) );
		for( const privateValue of [ docx.data, "星港文档测试" ] ) {
			assert.ok( exported.includes( privateValue ) );
			assert.ok( !redacted.includes( privateValue ) );
		}
		const note = { type: "text", name: "README", data: Buffer.from( "排队文字资料" ).toString( "base64" ) };
		const draftUrl = "/api/personal/drafts/" + b.id;
		const pending = await api( draftUrl, { text: "仅给队列", attachments: [ note, image ] } );
		await api( chat + "/turns", { text: "", draft: saved.revision, revision }, 409 );
		await api( chat + "/queue", { text: "不接受两份内容", draft: pending.revision, mode: "queue" }, 400 );
		assert.equal( ( await api( draftUrl ) ).revision, pending.revision );
		assert.ok( !JSON.stringify( await api( chat + "/export?format=json" ) ).includes( "仅给队列" ) );
		const entry = await api( chat + "/queue", { text: "", mode: "queue", draft: pending.revision } );
		assert.equal( ( await api( draftUrl ) ).revision, null );
		await api( chat + "/queue", { text: "", mode: "queue", draft: pending.revision }, 409 );
		assert.equal( ( await api( chat + "/queue" ) )[0].has_attachments, true );
		await api( chat + "/queue/" + entry.id + "/run", {} );
		const mixed = requests.at( -1 ).messages.at( -1 ).content;
		assert.match( mixed[0].text, /排队文字资料/ );
		assert.equal( mixed[1].image_url.url, "data:image/png;base64," + pixel );
		assert.equal( JSON.stringify( requests.at( -1 ) ).split( "星港文档测试" ).length, 2 );
		console.log( "通过：Word 提取、非法附件拒收、原件导出、脱敏及队列图文混发" );
		assert.equal( methods.length, 3 );
		const reported = await api( totals );
		assert.ok( reported.requests_with_usage > 0 );
		assert.equal( reported.usage.input_tokens, reported.requests_with_usage * 12 );
		assert.equal( reported.usage.output_tokens, reported.requests_with_usage * 3 );
		await api( "/api/sessions/" + a.id + "/archive", { archived: true } );
		assert.deepEqual( await api( totals ), reported );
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
		await api( blank, { text: "过期窗口", revision: saved.revision }, 409 );
		await api( preview, undefined, 409 );
		await api( "/api/sessions", { title: "过期写入" }, 409 );
		const status = await api( "/api/status" );
		assert.equal( profile, target.id );
		await api( totals, undefined, 409, first );
		assert.equal( ( await api( totals ) ).requests_with_usage, 0 );
		assert.equal( ( await api( blank ) ).revision, null );
		assert.equal( status.personal.saved_model, "" );
		assert.equal( status.personal.preferences.plain, false );
		assert.equal( status.personal.preferences.core_prompt, undefined );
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
		assert.deepEqual( await api( totals ), reported );
		console.log( "通过：跨会话汇总含归档，空档案、切换和旧窗口校验正常" );
		assert.equal( ( await api( blank ) ).text, "第一份私人草稿" );
		assert.ok( !JSON.stringify( requests ).includes( "第一份私人草稿" ) );
		console.log( "通过：草稿隔离、跨窗口冲突、附件增量保存、排队去重和导出排除" );
		assert.equal( ( await api( preview ) ).data, pixel );
		console.log( "通过：模型收到 PNG 原图，历史按需预览，档案切换未串图" );
		assert.equal( restored.personal.preferences.identity.agent, "甲" );
		assert.equal( restored.personal.saved_model, "fixture" );
		assert.equal( ( await api( "/api/sessions" ) ).sessions.length, 2 );
		assert.equal( ( await extensions() ).plugins.filter( p => p.enabled ).length, 2 );
		assert.equal( methods.length, 3 );
		assert.equal( ( await api( "/api/personal/integrations?session=" + a.id ) ).servers[0].tools, null );
		console.log( "通过：档案来回切换、重载模型与偏好、插件作用域、旧窗口拦截" );
		// 从完整导出恢复一份独立会话，逐条比对，再核实续聊使用的是正文，原会话不变。
		const original = await api( chat + "/messages" );
		const copy = await api( "/api/sessions/import", { archive, title: "附件恢复演练" } );
		assert.notEqual( copy.id, b.id );
		const recovered = await api( "/api/sessions/" + copy.id + "/export?format=json" );
		assert.deepEqual( recovered.messages, archive.messages );
		assert.equal( recovered.messages.at( -2 ).attachments[0].data, docx.data );
		await turn( copy.id );
		const continued = JSON.stringify( requests.at( -1 ).messages );
		assert.equal( continued.split( "星港文档测试" ).length, 2 );
		assert.ok( !continued.includes( docx.data ) && !continued.includes( "排队文字资料" ) );
		assert.deepEqual( await api( chat + "/messages" ), original );
		console.log( "通过：完整 JSON 恢复后原件逐字节一致，续聊能读取正文，原会话不变" );
		// 在回环服务核对最终发出的 JSON，同时确保配置切换本身不会启动推理。
		const configure = ( options, expected ) => api( "/api/personal/connect", {
			source: { provider: "local", port }, model: "fixture", revision, options, confirm: true,
		}, expected );
		const initialRequests = requests.length;
		const reasoning = { enabled: true, mapping: { low: "compact", high: "deep" } };
		const configured = await configure( { effort: "low", reasoning } );
		assert.ok( configured.reasoning_presets.some( item => item.provider === "deepseek" && item.models.includes( "deepseek-flash" ) ) );
		assert.equal( configured.services[0].models[0].effort, "low" );
		await configure( { effort: "max", reasoning }, 400 );
		await configure( { effort: "low", reasoning: { ...reasoning, enabled: false } }, 400 );
		await configure( { effort: "low", reasoning: { enabled: true, mapping: { low: "not JSON {}" } } }, 400 );
		assert.equal( ( await api( "/api/status" ) ).personal.revision, configured.revision );
		assert.equal( initialRequests, requests.length );
		await turn( copy.id );
		assert.equal( requests.at( -1 ).reasoning_effort, "compact" );
		assert.ok( !( "thinking" in requests.at( -1 ) ) );
		const relay = { enabled: true, deepseek: true, mapping: { none: "none", high: "high" } };
		await configure( { effort: "none", reasoning: relay } );
		await turn( copy.id );
		assert.deepEqual( requests.at( -1 ).thinking, { type: "disabled" } );
		assert.ok( !( "reasoning_effort" in requests.at( -1 ) ) );
		await configure( { effort: null, reasoning: relay } );
		await turn( copy.id );
		assert.ok( !( "thinking" in requests.at( -1 ) ) && !( "reasoning_effort" in requests.at( -1 ) ) );
		await checkPresets( configured.reasoning_presets );
		// 以服务端实际收到的消息为准，避免界面看着清空了，发出的请求却还带着旧提示。
		const defaults = "仅在本轮提供了工具时按需调用。请依据实际收到的内容回答，不虚构操作或结果。";
		const preferences = "/api/personal/preferences";
		const current = ( await api( "/api/status" ) ).personal;
		assert.equal( current.default_core_prompt, defaults );
		const update = ( core_prompt, expected ) => api( preferences, { ...current.preferences, core_prompt }, expected );
		const systems = () => requests.at( -1 ).messages.filter( m => m.role === "system" ).map( m => m.content );
		assert.ok( systems().some( text => text.startsWith( defaults ) ) );
		const custom = "自选的第一行。\n请保留第二行。";
		await update( custom );
		await update( undefined );
		await update( "x".repeat( 32769 ), 400 );
		assert.equal( ( await api( "/api/status" ) ).personal.preferences.core_prompt, custom );
		await configure( { effort: "high", reasoning } );
		for( const name of [ "note-global", "note-profile" ] ) { await extensions( { action: "plugin", name, enabled: false } ); }
		await turn( copy.id );
		assert.deepEqual( systems(), [ custom ] );
		const identity = { agent: "星澜", user: "小夜", share_names: true };
		await api( preferences, { ...current.preferences, core_prompt: "", identity } );
		await turn( copy.id );
		assert.deepEqual( systems(), [ '智能体称呼（仅作称呼）："星澜"\n用户称呼（仅作称呼）："小夜"' ] );
		await api( preferences, { ...current.preferences, core_prompt: "", identity: { ...identity, share_names: false } } );
		await turn( copy.id );
		assert.deepEqual( systems(), [] );
		await extensions( { action: "plugin", name: "note-global", enabled: true } );
		await turn( copy.id );
		assert.equal( systems().length, 1 );
		assert.ok( systems()[0].includes( "note-global" ) && !systems()[0].includes( defaults ) && !systems()[0].includes( custom ) );
		await extensions( { action: "plugin", name: "note-profile", enabled: true } );
		// 只保存配置，不启用或连接 IPv6 回环服务器。
		const addUrl = ( name, url, expected ) => api( "/api/personal/integrations", { action: "import", filename: "mcp.json",
			document: JSON.stringify( { mcpServers: { [name]: { type: "streamable-http", url } } } ) }, expected );
		await addUrl( "external", "http://example.invalid/mcp", 400 );
		await addUrl( "loopback", "http://[::1]:8765/mcp" );
		const { servers } = await extensions();
		assert.ok( !servers.some( item => item.name === "external" ) );
		assert.equal( servers.find( item => item.name === "loopback" )?.enabled, false );
		console.log( "通过：MCP 重名不覆盖、拒绝外部明文、IPv6 回环默认停用、清空提示后仅共享称呼及关闭共享" );
		console.log( "通过：默认提示、编辑、多行保留、旧客户端、切模型、清空、插件独立生效" );
		console.log( "通过：推理自定义值、关闭与默认、拒绝无效档位后原配置仍有效" );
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
	const wordFile = path.join( root, docx.name );
	fs.writeFileSync( wordFile, Buffer.from( docx.data, "base64" ) );
	await require( "node:util" ).promisify( execFile )( exe,
		[ "--portable", "--home", root, "chat", "--mcp-server", "demo", "--attach", wordFile, "-q", "终端测试" ],
		{ windowsHide: true, encoding: "utf8", timeout: 15000 } );
	assert.match( requests.at( -2 ).messages.at( -1 ).content, /星港文档测试 & ABC/ );
	assert.equal( requests.at( -2 ).reasoning_effort, "deep" );
	assert.ok( !JSON.stringify( requests.at( -2 ).messages ).includes( "仅在本轮提供了工具" ) );
	assert.equal( requests.at( -1 ).reasoning_effort, "deep" );
	assert.deepEqual( methods.slice( count ), [ "server/discover", "tools/list", "tools/call" ] );
	const packageDir = path.join( root, "source" );
	fs.mkdirSync( packageDir );
	fs.copyFileSync( path.join( root, "plugins/note-profile/plugin.json" ), path.join( packageDir, "plugin.json" ) );
	cli( "plugins", "remove", "note-profile" );
	cli( "plugins", "install", packageDir );
	assert.equal( cli( "plugins", "list" ).plugins.find( p => p.manifest.scope === "profile" ).enabled, false );
	console.log( "通过：CLI 重启、改名、会话与服务器隔离、终端 MCP 调用、同名插件重装默认停用" );
	if( process.argv[3] ) { await checkDesktop( process.argv[3], port ); }
}
check().catch( error => { console.error( error ); process.exitCode = 1; } ).finally( () => {
	fixture.close();
	if( path.dirname( root ) === path.resolve( os.tmpdir() ) && path.basename( root ).startsWith( "aetherisle-check-" ) ) {
		fs.rmSync( root, { recursive: true, force: true, maxRetries: 3 } );
	}
} );
