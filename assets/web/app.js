/*
Project Path  ->  AetherIsle :: assets/web/app.js :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-25 21:50:00 Sun
*/
"use strict";

const personal = document.documentElement.dataset.mode === "personal";
let ctrlEnter = false;
let modelSelected = !personal;
let modelRevision = null;
let renderChatModel = null;

// 档案修订号和会话版本独立校验，旧会话没有会话版本。
function modelHeaders() {
	const headers = personal && modelRevision ? { "x-aetherisle-revision": modelRevision } : {};
	if( personal && state.selection ) { headers["x-aetherisle-selection"] = state.selection.version; }
	return headers;
}

function setSelection( selection ) {
	state.selection = selection ?? null;
	renderChatModel?.();
}
let currentProfileId = null;
let drafts = null;
let desktop = false;
// 不给智能体预设名字。切换档案或保存本地称呼时，由 personal-ui.js 同步更新。
let assistantName = "";
const byId = ( id ) => document.getElementById( id );
const elements = {
	main: document.querySelector( ".main-panel" ),
	list: byId( "session-list" ), count: byId( "session-count" ), search: byId( "search-sessions" ), title: byId( "session-title" ),
	welcome: byId( "welcome" ), messages: byId( "messages" ), scroll: byId( "conversation-scroll" ), form: byId( "composer" ),
	prompt: byId( "prompt" ), send: byId( "send" ), stop: byId( "stop" ), status: byId( "turn-status" ), notice: byId( "notice" ),
	newButton: byId( "new-session" ), dialog: byId( "new-dialog" ), newForm: byId( "new-session-form" ), newTitle: byId( "new-title" ),
	openSessions: byId( "open-sessions" ), sessionsDialog: byId( "sessions-dialog" ), mobileSearch: byId( "search-mobile-sessions" ), mobileList: byId( "mobile-session-list" ),
	manage: byId( "manage-session" ), manageDialog: byId( "manage-dialog" ), showArchived: byId( "show-archived" ), attach: byId( "attach-files" ), attachmentSummary: byId( "attachment-summary" ), queue: byId( "queue-input" ), steer: byId( "steer-input" ),
};
const state = { sessions: [], archived: new Set(), links: [], messages: [], attachments: [], attachmentLoading: false, managing: false, selected: null, selection: null, controller: null, remoteRunning: false, ready: false, loading: false, assistant: null, tools: new Map() };
const assistantViews = new Set();
const queuedSessions = new Map();
let queuePosting = false;
let submitting = false;
let queueInFlight = Promise.resolve();
const panels = personal ? createTaskPanels() : null;

function busy() { return state.controller !== null || state.remoteRunning; }

// 切到总览或拉开抽屉后，之前的会话仍在后台。文档级快捷键和文件拖放也要遵守这一层边界。
function conversationVisible() {
	return !personal || ( byId( "management" ).hidden && !elements.main.inert && !panels.onBoard() );
}

function notice( text, informational = false ) {
	elements.notice.textContent = text;
	elements.notice.classList.toggle( "info", informational );
	elements.notice.hidden = !text;
}

function controls() {
	const running = busy();
	const locked = state.loading || state.managing || state.attachmentLoading || Boolean( state.closing );
	elements.send.disabled = !modelSelected || !state.ready || locked || running || queuePosting || ( !elements.prompt.value.trim() && !state.attachments.length );
	elements.send.hidden = running;
	elements.stop.hidden = !running;
	elements.stop.disabled = !state.selected;
	elements.newButton.disabled = !state.ready || locked || running;
	elements.openSessions.disabled = !state.ready || locked || running;
	elements.prompt.disabled = locked || !state.ready || Boolean( drafts && ( submitting || queuePosting ) );
	elements.manage.disabled = !state.ready || locked || running || ( !personal && !state.selected );
	if( personal ) {
		byId( "current-actions" ).hidden = !state.selected;
		byId( "current-actions" ).disabled = locked || running;
		byId( "quick-effort" ).disabled = locked || running || !state.ready || queuePosting;
	}
	// 服务端确认收件后，模型生成期间也能给下一条消息准备附件。
	elements.attach.disabled = !state.ready || locked || submitting || queuePosting;
	for( const button of [ elements.queue, elements.steer ] ) { button.hidden = !running; button.disabled = !modelSelected || submitting || queuePosting || locked || !state.selected || ( !elements.prompt.value.trim() && !state.attachments.length ); }
	for( const list of [ elements.list, elements.mobileList ] ) {
		for( const button of list.querySelectorAll( "button" ) ) { button.disabled = running || locked; }
	}
	if( personal ) { syncComposerActions(); panels.controlsChanged(); }
}

// 正常时不显示指示灯。只检查本地对话服务，窗口隐藏时暂停，不占模型额度。
const serviceStatus = ( () => {
	let timer, checking = false, version = 0;
	const labels = { connected: "已连接", failed: "未连接", stopping: "正在停止", stale: "档案已切换", checking: "检查中" };
	function show( state ) {
		const healthy = state === "connected";
		const detail = state === "stale" ? "档案已切换，请刷新" : "本机服务 · " + labels[state];
		byId( "service-alert" ).hidden = healthy;
		for( const dot of document.querySelectorAll( ".connection-dot" ) ) {
			dot.hidden = healthy;
			dot.dataset.state = state;
			dot.title = detail;
		}
		byId( "service-label" ).textContent = state === "failed" ? "本机服务未连接 · 重试" : detail;
		byId( "service-check" ).title = state === "stale" ? "其他窗口已切换档案，请保留未发送的内容后刷新。" : "重新检查本机对话服务";
		if( personal ) {
			byId( "workspace-path" ).hidden = healthy;
			byId( "workspace-path" ).textContent = healthy ? "" : detail;
			byId( "workspace-path" ).removeAttribute( "title" );
		}
	}
	function schedule( wait ) {
		clearTimeout( timer );
		if( document.visibilityState === "visible" ) { timer = setTimeout( check, wait ); }
	}
	function failed() {
		version++;
		show( "failed" );
		schedule( 5000 );
	}
	async function check( manual = false ) {
		if( checking ) { return; }
		checking = true;
		const token = ++version;
		const controller = new AbortController();
		const deadline = setTimeout( () => controller.abort(), 4000 );
		if( manual ) { show( "checking" ); }
		let state = "failed";
		try {
			const data = await ( await api( "/api/health", { signal: controller.signal, cache: "no-store" } ) ).json();
			if( typeof data.running === "boolean" ) { state = data.running ? "connected" : "stopping"; }
		} catch( error ) {
			if( error.status === 409 ) { state = "stale"; }
		} finally {
			clearTimeout( deadline );
			checking = false;
			if( token === version ) {
				show( state );
				schedule( state === "failed" ? 5000 : 30000 );
			}
		}
	}
	function start( running ) {
		show( running ? "connected" : "stopping" );
		byId( "service-check" ).onclick = () => check( true );
		document.addEventListener( "visibilitychange", () => schedule( 0 ) );
		window.addEventListener( "focus", () => schedule( 250 ) );
		schedule( 30000 );
	}
	return { start, failed };
} )();

async function api( path, options = {} ) {
	let response;
	try {
		response = await fetch( path, { ...options, headers: { "Content-Type": "application/json", ...( currentProfileId ? { "x-aetherisle-profile": currentProfileId } : {} ), ...options.headers }, credentials: "same-origin" } );
	} catch( error ) {
		if( path !== "/api/health" && !options.signal?.aborted ) { serviceStatus.failed(); }
		throw error;
	}
	if( !response.ok ) {
		if( path === "/api/status" && response.status >= 500 ) { serviceStatus.failed(); }
		let message = "请求失败（" + response.status + "）";
		const contentType = response.headers.get( "content-type" ) || "";
		if( contentType.includes( "application/json" ) ) {
			const body = await response.json();
			if( typeof body.error === "string" ) { message = body.error; }
		} else {
			const detail = await response.text();
			if( detail ) { message += "：" + detail.slice( 0, 300 ); }
		}
		throw Object.assign( new Error( message ), { status: response.status } );
	}
	return response;
}

function scrollToEnd() { elements.scroll.scrollTop = elements.scroll.scrollHeight; }

function message( role, text, attachments = [], index = null ) {
	elements.welcome.hidden = true;
	const article = document.createElement( "article" );
	article.className = "message " + role;
	const heading = document.createElement( "div" );
	heading.className = "message-heading";
	const avatar = document.createElement( "span" );
	avatar.className = "message-avatar";
	if( !personal ) { avatar.dataset.icon = role === "user" ? "user" : "star"; }
	const label = document.createElement( "span" );
	label.textContent = role === "user" ? "你" : role === "system" ? "会话提示" : assistantName;
	heading.append( avatar, label );
	if( personal ) { personalUI.heading( heading, role ); }
	const body = document.createElement( "div" );
	body.className = "message-body";
	if( role === "user" && attachments.length ) { renderAttachments( body, attachments, index ); }
	if( role !== "assistant" && text ) { body.append( document.createTextNode( text ) ); }
	article.append( heading, body );
	elements.messages.append( article );
	if( role === "assistant" ) {
		const view = AetherIsleMarkdown.createView( body, text, scrollToEnd );
		assistantViews.add( view );
		return view;
	}
	return body;
}

// ND-Astralan · 只预览用户主动添加的本地位图。历史列表保留描述，接近可视区再取原图。
let imageObserver;
function renderAttachments( parent, attachments, index = null, start = 0 ) {
	const draft = parent === elements.attachmentSummary;
	const strip = document.createElement( "div" );
	strip.className = "attachment-strip";
	parent.append( strip );
	attachments.forEach( ( file, offset ) => {
		const slot = start + offset;
		const tile = document.createElement( "div" );
		tile.className = "attachment-tile";
		strip.append( tile );
		const label = file.type === "image" ? "图片 " + ( slot + 1 ) : file.type === "audio" ? "音频（" + file.format + "）" : file.name || "附件";
		if( file.type === "image" && /^image\/(png|jpeg|gif|webp)$/.test( file.mime_type ) ) {
			const button = document.createElement( "button" );
			button.type = "button";
			button.className = "image-preview";
			button.textContent = label;
			button.setAttribute( "aria-label", "放大查看" + label );
			button.disabled = true;
			tile.append( button );
			const unavailable = () => {
				button.disabled = true;
				button.textContent = "图片不可用";
			};
			const load = async () => {
				try {
					let source = file;
					if( index !== null ) {
						if( !file.tag || !state.selected ) { unavailable(); return; }
						const path = "/api/sessions/" + encodeURIComponent( state.selected ) + "/images/" + index + "/" + slot + "/" + encodeURIComponent( file.tag );
						source = await ( await api( path ) ).json();
						if( !button.isConnected ) { return; }
					}
					if( !source.data || source.mime_type !== file.mime_type ) { unavailable(); return; }
					const image = document.createElement( "img" );
					image.alt = label;
					image.decoding = "async";
					image.onerror = unavailable;
					image.src = "data:" + file.mime_type + ";base64," + source.data;
					button.replaceChildren( image );
					button.disabled = false;
					button.onclick = () => {
						const dialog = byId( "image-dialog" ), full = byId( "full-image" );
						full.src = image.src;
						full.alt = label;
						dialog.onclose = () => full.removeAttribute( "src" );
						dialog.showModal();
					};
				} catch { unavailable(); }
			};
			if( index !== null && typeof IntersectionObserver === "function" ) {
				imageObserver ??= new IntersectionObserver( ( entries, observer ) => {
					for( const entry of entries ) {
						if( !entry.isIntersecting || !entry.target.isConnected ) { continue; }
						observer.unobserve( entry.target );
						entry.target.dispatchEvent( new Event( "load-preview" ) );
					}
				}, { root: elements.scroll, rootMargin: "320px" } );
				button.addEventListener( "load-preview", load, { once: true } );
				imageObserver.observe( button );
			} else { load(); }
		} else {
			const title = document.createElement( "span" );
			title.className = "attachment-name";
			title.title = title.textContent = label;
			tile.append( title );
			const kind = document.createElement( "small" );
			kind.textContent = ( { text: draft ? "发送时提取文字" : "已提取文字", video: "视频", document: "PDF", audio: "音频" } )[file.type] || "附件";
			tile.append( kind );
		}
		if( draft ) {
			const remove = document.createElement( "button" );
			remove.type = "button";
			remove.className = "remove-attachment";
			remove.setAttribute( "aria-label", "移除" + label );
			remove.dataset.icon = "close";
			remove.onclick = () => {
				if( elements.attach.disabled || state.attachments !== attachments ) { return; }
				state.attachments = attachments.filter( ( _, i ) => i !== slot );
				updateAttachmentSummary();
				drafts?.changed( true );
			};
			tile.append( remove );
		}
	} );
}

function toolStarted( call ) {
	if( state.assistant ) { state.assistant.flush(); }
	state.assistant = null;
	elements.welcome.hidden = true;
	const detail = document.createElement( "details" );
	detail.className = "tool-card";
	const summary = document.createElement( "summary" );
	const name = document.createElement( "span" );
	name.className = "tool-name";
	name.textContent = call.name;
	const status = document.createElement( "span" );
	status.className = "tool-status";
	status.textContent = "执行中";
	summary.append( name, status );
	const content = document.createElement( "pre" );
	content.textContent = "参数\n" + JSON.stringify( call.arguments, null, 2 );
	detail.append( summary, content );
	elements.messages.append( detail );
	const key = call.id;
	state.tools.set( key, { detail, status, content } );
}

function toolFinished( id, name, output, isError, parts, index = null ) {
	let tool = state.tools.get( id );
	if( !tool ) {
		toolStarted( { id, name, arguments: {} } );
		tool = state.tools.get( id );
	}
	tool.status.textContent = isError ? "执行失败" : "已完成";
	tool.detail.classList.toggle( "error", isError );
	if( !parts?.length ) { tool.content.textContent += "\n\n结果\n" + output; return; }
	// 工具正文按纯文本显示，图片沿用聊天附件的懒加载和放大预览。序号只计算图片。
	let slot = 0;
	for( const part of parts ) {
		if( part.type === "image" ) {
			renderAttachments( tool.detail, [ part ], index, slot++ );
		} else if( part.type === "text" && part.text ) {
			const text = document.createElement( "pre" );
			text.textContent = part.text;
			tool.detail.append( text );
		}
	}
	if( slot ) { tool.status.textContent += " · " + slot + " 张图片"; }
}

function renderMessages( messages ) {
	imageObserver?.disconnect();
	state.messages = messages;
	for( const view of assistantViews ) { view.dispose(); }
	assistantViews.clear();
	elements.messages.replaceChildren();
	state.tools.clear();
	state.assistant = null;
	elements.welcome.hidden = messages.length > 0;
	for( const [index,item] of messages.entries() ) {
		if( item.role === "user" || item.role === "user_rich" || item.role === "system" ) {
			message( item.role === "user_rich" ? "user" : item.role, item.content, item.attachments || [], index );
			if( personal && item.role !== "system" && index > 0 ) { personalUI.branch( elements.messages.lastElementChild, index ); }
		} else if( item.role === "assistant" || item.role === "assistant_rich" ) {
			if( item.content ) { message( "assistant", item.content ); }
			for( const call of item.tool_calls || [] ) { toolStarted( call ); }
		} else if( item.role === "tool" ) {
			toolFinished( item.tool_call_id, item.name, item.content, item.is_error, item.parts, index );
		}
	}
	for( const tool of state.tools.values() ) {
		if( tool.status.textContent === "执行中" ) { tool.status.textContent = state.remoteRunning ? "执行中" : "未完成"; }
	}
	scrollToEnd();
	if( personal ) { refreshUsage(); }
}

function displayDate( milliseconds ) {
	const date = new Date( milliseconds );
	if( Number.isNaN( date.getTime() ) ) { return ""; }
	return new Intl.DateTimeFormat( "zh-CN", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" } ).format( date );
}

function renderSessions() {
	panels?.paint();
	if( personal && !elements.welcome.hidden ) { management.welcome(); }
	const filter = elements.search.value.trim().toLocaleLowerCase();
	elements.count.textContent = String( state.sessions.length );
	for( const list of [ elements.list, elements.mobileList ] ) {
		list.replaceChildren();
		const group = panels?.groups( list, filter );
		let count = 0;
		for( const session of state.sessions ) {
			if( panels && !panels.inPanel( session.id ) ) { continue; }
			if( state.archived.has( session.id ) && !elements.showArchived.checked && session.id !== state.selected ) { continue; }
			if( filter && !session.title.toLocaleLowerCase().includes( filter ) && !session.id.includes( filter ) && !panels?.matches( session.id, filter ) ) { continue; }
			count++;
			const button = document.createElement( "button" );
			button.type = "button";
			button.className = "session-item";
			const current = !panels?.onBoard() && session.id === state.selected;
			button.classList.toggle( "active", current );
			button.setAttribute( "aria-current", current ? "page" : "false" );
			button.title = session.title + "\n" + session.id;
			const title = document.createElement( "strong" );
			title.textContent = session.title + ( state.archived.has( session.id ) ? " · 已归档" : "" );
			drafts?.badge( session.id, title );
			const time = document.createElement( "small" );
			time.textContent = ( panels?.subtitle( session.id ) || "" ) + displayDate( session.updated_at );
			button.append( title, time );
			button.addEventListener( "click", async () => {
				try {
					await selectSession( session.id );
					if( elements.sessionsDialog.open ) { elements.sessionsDialog.close(); elements.prompt.focus(); }
				} catch( error ) {
					if( elements.sessionsDialog.open ) { elements.sessionsDialog.close(); }
					showError( error );
				}
			} );
			const node = personal ? personalUI.row( session, button ) : button;
			if( group ) { group( session.id, node ); } else { list.append( node ); }
		}
		if( personal ) { elements.count.textContent = String( count ); }
		if( !count && !list.childElementCount ) {
			const empty = document.createElement( "p" );
			empty.className = "sidebar-empty";
			empty.textContent = filter ? "没有匹配的会话" : panels?.working() ? "暂无任务" : personal ? "发送第一条消息后，会话会出现在这里。" : "新想法，从第一条消息开始";
			list.append( empty );
		}
	}
	controls();
}

let listRequest = 0, lastList = 0;
async function refreshSessions( options ) {
	const ticket = ++listRequest;
	const response = await api( "/api/sessions", options );
	const body = await response.json();
	if( ticket < lastList ) { return; }
	lastList = ticket;
	state.sessions = body.sessions.slice().sort( ( left, right ) => right.updated_at - left.updated_at );
	state.archived = new Set( body.archived || [] );
	state.links = body.links || [];
	panels?.setItems( body.tasks, body.workspaces );
	drafts?.list( body.drafts );
	renderSessions();
}

async function selectSession( id, fromManagement = false ) {
	if( ( busy() && ( !panels?.available() || submitting || queuePosting || ( state.controller && id === state.selected ) ) ) || state.loading || state.attachmentLoading || ( state.managing && !fromManagement ) ) { return; }
	state.loading = true;
	controls();
	try {
		// 主动选择才更新便携档案的续聊位置。刷新消息仍使用只读接口。
		const record = drafts && id !== state.selected ? await drafts.read( id ) : null;
		const path = "/api/sessions/" + encodeURIComponent( id );
		const response = personal ? await api( path + "/select", { method: "POST", body: "{}" } ) : await api( path + "/messages" );
		const body = await response.json();
		if( personal ) { switchDraft( id, record ); }
		// 旧连接继续消费事件，只有当前窗口仍在看的那一轮可以改动消息和输入框。
		state.controller = null;
		panels?.selected( id );
		state.selected = id;
		if( personal ) { setSelection( body.selection ); management.toolsLabel( body.tool_count ); }
		state.remoteRunning = body.running;
		const session = state.sessions.find( ( item ) => item.id === id );
		elements.title.textContent = session ? session.title : "会话";
		history.replaceState( null, "", "#" + id );
		renderMessages( body.messages );
		if( personal && readingBySession.get( id ) != null ) { elements.scroll.scrollTop = readingBySession.get( id ); }
		renderSessions();
		notice( body.running ? "此会话正在另一个连接中运行。可等待完成后刷新，或点击停止。" : "", true );
		elements.status.textContent = body.running ? "会话运行中" :
			panels?.working() && !body.messages.length ? "草稿就绪" : "已恢复会话";
		if( panels?.lastError( id ) ) { notice( panels.lastError( id ) ); }
		if( body.running ) { panels?.schedule(); }
	} finally {
		state.loading = false;
		controls();
	}
}

async function createSession( title, duplicate = false ) {
	if( drafts && !duplicate ) { await drafts.flush(); }
	if( state.selected && !duplicate ) { await api( "/api/sessions/" + encodeURIComponent( state.selected ) + "/close", { method: "POST", body: "{}" } ); }
	const draft = !state.selected && !duplicate ? drafts?.revision() : undefined;
	const request = personal ? { title, draft, pin: true, revision: modelRevision } : { title, draft };
	const response = await api( "/api/sessions", { method: "POST", body: JSON.stringify( request ) } );
	const session = await response.json();
	if( personal && !state.selected ) { draftBySession.delete( null ); draftAttachments.delete( null ); }
	state.selected = session.id;
	panels?.selected( session.id );
	drafts?.created( duplicate );
	if( personal ) { setSelection( session.selection ); management.toolsLabel(); }
	state.remoteRunning = false;
	elements.title.textContent = session.title;
	history.replaceState( null, "", "#" + session.id );
	renderMessages( [] );
	await refreshSessions();
	notice( "" );
	return session;
}

function showError( error ) {
	notice( error instanceof Error ? error.message : String( error ) );
	elements.status.textContent = "需要处理";
	controls();
}

async function consumeEvents( response, onEvent ) {
	if( !response.body ) { throw new Error( "浏览器没有提供流式响应" ); }
	const reader = response.body.getReader();
	const decoder = new TextDecoder( "utf-8", { fatal: true } );
	let pending = "";
	let data = [];
	const acceptLine = ( line ) => {
		if( line.endsWith( "\r" ) ) { line = line.slice( 0, -1 ); }
		if( line === "" ) {
			if( data.length ) { onEvent( JSON.parse( data.join( "\n" ) ) ); data = []; }
		} else if( line.startsWith( "data:" ) ) {
			let value = line.slice( 5 );
			if( value.startsWith( " " ) ) { value = value.slice( 1 ); }
			data.push( value );
		}
	};
	try {
		while( true ) {
			const chunk = await reader.read();
			pending += decoder.decode( chunk.value || new Uint8Array(), { stream: !chunk.done } );
			let boundary = pending.indexOf( "\n" );
			while( boundary !== -1 ) {
				acceptLine( pending.slice( 0, boundary ) );
				pending = pending.slice( boundary + 1 );
				boundary = pending.indexOf( "\n" );
			}
			if( chunk.done ) { break; }
		}
		if( pending ) { acceptLine( pending ); }
		acceptLine( "" );
	} finally {
		reader.releaseLock();
	}
}

function clearAccepted( text, attachments ) {
	if( elements.prompt.value === text ) {
		elements.prompt.value = "";
		if( personal ) { resizePrompt(); }
		if( desktop && !drafts ) { window.ipc.postMessage( "draft:" ); }
	}
	if( state.attachments === attachments ) { state.attachments = []; }
	drafts?.accepted();
	updateAttachmentSummary();
}

async function sendMessage( event, queued = null, chain = null ) {
	event.preventDefault();
	if( panels?.onBoard() ) { return; }
	if( personal && !queued && isComposerCommand() ) { return; }
	if( busy() || state.loading || state.managing || state.attachmentLoading || queuePosting || !state.ready ) { return; }
	if( !modelSelected ) { document.querySelector( ".model-pill" ).click(); return; }
	const text = queued ? queued.text : elements.prompt.value;
	const attachments = queued ? [] : state.attachments;
	if( !text.trim() && !attachments.length && !( queued && queued.has_attachments ) ) { return; }
	state.loading = true;
	controls();
	let owner = null;
	let terminal = false;
	let completed = false;
	let selected = state.selected;
	const revision = modelRevision;
	let selection = state.selection;
	// 服务端的 started 表示回合已开始，不能据此断言模型已经加载完毕。
	const waiting = document.createElement( "div" );
	waiting.className = "model-wait";
	waiting.setAttribute( "role", "status" );
	waiting.textContent = "正在提交请求…";
	elements.form.prepend( waiting );
	try {
		const input = queued ? {} : drafts ? await drafts.submit() : { text, attachments };
		if( !selected ) {
			selected = ( await createSession( text.trim().slice( 0, 40 ) || "附件会话" ) ).id;
			selection = state.selection;
		}
		if( selected !== state.selected || selection !== state.selection || revision !== modelRevision || !modelSelected ) { throw Error( "请确认当前会话模型后再发送。" ); }
		const controller = new AbortController();
		state.controller = controller;
		owner = controller;
		chain ||= { profile: currentProfileId, revision, selection: selection?.version, headers: modelHeaders(), entries: new Set() };
		queuedSessions.set( selected, chain );
		submitting = true;
		panels?.clearError( selected );
		state.loading = false;
		state.assistant = null;
		state.tools.clear();
		notice( "" );
		updateAttachmentSummary();
		elements.status.textContent = "正在请求模型…";
		controls();
		scrollToEnd();
		const endpoint = queued ? "/queue/" + encodeURIComponent( queued.id ) + "/run" : "/turns";
		const response = await api( "/api/sessions/" + encodeURIComponent( selected ) + endpoint, { method: "POST", headers: modelHeaders(), body: JSON.stringify( queued ? {} : { ...input, revision: personal ? modelRevision : undefined } ), signal: controller.signal } );
		function accepted() {
			submitting = false;
			if( !queued ) { clearAccepted( text, attachments ); } else { controls(); }
			message( "user", text, attachments );
			waiting.textContent = "等待模型回复…";
			elements.messages.append( waiting );
			scrollToEnd();
		}
		// HTTP 成功仅代表流已建立。草稿要等 started，确认用户消息已落库。
		if( !input.draft ) { accepted(); }
		await consumeEvents( response, ( item ) => {
			if( owner !== state.controller ) {
				if( [ "completed", "failed", "cancelled", "transport_error" ].includes( item.type ) ) { terminal = true; completed = item.type === "completed"; }
				if( item.type === "failed" || item.type === "transport_error" ) { panels?.failed( selected, item.message ); }
				return;
			}
			switch( item.type ) {
				case "started":
					if( submitting ) { accepted(); }
					waiting.textContent = "正在等待模型响应，首次加载可能需要一些时间…";
					elements.status.textContent = "等待模型响应…";
					break;
				case "text_delta":
					if( !item.text ) { break; }
					waiting.remove();
					elements.status.textContent = "正在生成回答…";
					if( !state.assistant ) { state.assistant = message( "assistant", "" ); }
					state.assistant.append( item.text );
					break;
				case "tool_started":
					waiting.remove();
					toolStarted( item.call );
					elements.status.textContent = "正在使用 " + item.call.name;
					break;
				case "input_applied":
					if( state.assistant ) { state.assistant.flush(); } state.assistant = null;
					message( "user", item.message.content, item.message.attachments || [] );
					waiting.textContent = "等待模型继续回复…";
					elements.messages.append( waiting );
					break;
				case "tool_finished":
					toolFinished( item.call_id, item.name, item.output.content, item.output.is_error, item.output.parts );
					elements.status.textContent = "继续处理…";
					waiting.textContent = "等待模型继续回复…";
					elements.messages.append( waiting );
					break;
				case "completed":
					terminal = true;
					completed = true;
					if( item.text ) {
						if( !state.assistant ) { state.assistant = message( "assistant", "" ); }
						state.assistant.replace( item.text );
					}
					elements.status.textContent = "本轮已完成";
					break;
				case "cancelled":
					terminal = true;
					elements.status.textContent = "已停止";
					notice( "本轮已停止，可在此会话继续。", true );
					break;
				case "failed":
				case "transport_error":
					terminal = true;
					if( submitting && drafts ) { drafts.checkConflict(); }
					elements.status.textContent = "本轮未完成";
					notice( item.message );
					break;
			}
			if( terminal ) { waiting.remove(); }
			scrollToEnd();
		} );
		if( owner !== state.controller ) { if( !terminal ) { panels?.failed( selected ); } }
		else if( !terminal ) { throw new Error( "连接在本轮结束前断开，已请求停止。请检查已保存的记录后再继续。" ); }
	} catch( error ) {
		completed = false;
		if( owner && owner !== state.controller ) { panels?.failed( selected, error.message ); return; }
		if( state.controller ) { state.controller.abort(); }
		if( submitting && drafts && error.status === 409 ) { drafts.checkConflict(); }
		if( error && error.name === "AbortError" ) {
			notice( "连接已停止，请检查会话记录。", true );
			elements.status.textContent = "已停止";
		} else {
			showError( error );
		}
	} finally {
		if( owner && owner !== state.controller ) {
			waiting.remove();
			panels?.changed( selected );
			if( !completed && queuedSessions.get( selected ) === chain ) { queuedSessions.delete( selected ); }
		} else {
			submitting = false;
			waiting.remove();
			if( state.assistant ) { state.assistant.flush(); }
			state.controller = null;
			state.loading = true;
			state.remoteRunning = false;
			controls();
			try {
				if( selected ) {
					try {
						const response = await api( "/api/sessions/" + encodeURIComponent( selected ) + "/messages" );
						const body = await response.json();
						if( selected === state.selected ) {
							state.remoteRunning = body.running;
							renderMessages( body.messages );
						}
					} catch( error ) {
						showError( error );
					}
				}
				try { await refreshSessions(); } catch( error ) { showError( error ); }
			} finally {
				state.loading = false;
				controls();
				if( !busy() ) { elements.prompt.focus(); }
			}
		}
	}
	await continueQueue( selected, chain, completed );
}

// 同一个回合链只接续本窗口明确排入的消息。换面板不借用当前会话的模型、草稿或工具权限。
async function continueQueue( id, chain, completed ) {
	if( !chain || queuedSessions.get( id ) !== chain ) { return; }
	const path = "/api/sessions/" + encodeURIComponent( id ) + "/queue";
	try {
		while( completed ) {
			await queueInFlight;
			if( !chain.entries.size || queuedSessions.get( id ) !== chain || state.closing ) { return; }
			if( currentProfileId !== chain.profile || modelRevision !== chain.revision ) {
				throw Error( "档案配置已变化，待发消息留在原会话队列。" );
			}
			const pending = await ( await api( path ) ).json();
			if( !pending.length || queuedSessions.get( id ) !== chain ) { return; }
			if( !chain.entries.has( pending[0].id ) ) {
				throw Error( "还有之前的待发消息，请在会话菜单中查看队列。" );
			}
			if( currentProfileId !== chain.profile || modelRevision !== chain.revision || state.closing ) {
				throw Error( "配置或窗口状态已变化，请在原会话继续发送。" );
			}
			const next = pending[0];
			chain.entries.delete( next.id );
			if( id === state.selected && !panels?.onBoard() && !state.remoteRunning && !state.loading ) {
				if( busy() || state.managing || state.attachmentLoading || queuePosting ||
					( personal && byId( "quick-models" ).open ) ||
					state.selection?.version !== chain.selection ) {
					throw Error( "请确认会话和模型设置后手动继续队列。" );
				}
				await sendMessage( { preventDefault() {} }, next, chain );
				return;
			}
			// 切走后只消费原会话的事件，服务端会再次核对会话与模型版本。
			const response = await api( path + "/" + encodeURIComponent( next.id ) + "/run",
				{ method: "POST", headers: chain.headers, body: "{}" } );
			completed = false;
			let terminal = false;
			panels?.schedule();
			await consumeEvents( response, item => {
				if( item.type === "completed" ) { terminal = completed = true; }
				else if( [ "failed", "transport_error", "cancelled" ].includes( item.type ) ) {
					terminal = true;
					panels?.failed( id, item.message || "原会话的待发消息已停止。" );
				}
			} );
			if( !terminal ) { throw Error( "待发消息连接中断，请核对原会话记录。" ); }
			panels?.changed( id );
		}
	} catch( error ) {
		if( panels?.available() ) { panels.failed( id, error.message ); }
		else { showError( error ); }
	} finally {
		if( queuedSessions.get( id ) === chain ) { queuedSessions.delete( id ); }
	}
}

async function queueMessage( mode ) {
	if( personal && isComposerCommand() ) { return; }
	if( !modelSelected || submitting || queuePosting || !busy() || state.loading || state.managing || state.attachmentLoading || !state.selected ) { return; }
	const text = elements.prompt.value, attachments = state.attachments, session = state.selected;
	const headers = modelHeaders(), chain = queuedSessions.get( session );
	if( !text.trim() && !attachments.length ) { return; } queuePosting = true; controls();
	try {
		const input = drafts ? await drafts.submit() : { text, attachments };
		const response = await api( "/api/sessions/" + encodeURIComponent( session ) + "/queue", {
			method: "POST", headers,
			body: JSON.stringify( { ...input, mode } ),
		} );
		const entry = await response.json();
		const local = chain && queuedSessions.get( session ) === chain;
		if( local ) { chain.entries.add( entry.id ); }
		if( session !== state.selected ) { return; }
		clearAccepted( text, attachments );
		if( !local ) { notice( "已保存到此会话队列，其他窗口的回合结束后可手动发送。", true ); return; }
		notice( mode === "steer" ? "已保存追加要求，未被本轮读取时将排队。" : "已加入队列，当前回合成功结束后继续。", true );
	} catch( error ) {
		if( drafts && error.status === 409 ) { drafts.checkConflict(); }
		showError( error );
	} finally { queuePosting = false; controls(); }
}
for( const [ button, mode ] of [ [ elements.queue, "queue" ], [ elements.steer, "steer" ] ] ) {
	button.addEventListener( "click", () => {
		// 不能用第二次点击的空结果替换第一次仍在等待的入队请求。
		if( !button.disabled ) { queueInFlight = queueMessage( mode ); }
	} );
}

async function stopTurn() {
	if( !state.selected ) { return; }
	const id = state.selected, owner = state.controller;
	elements.stop.disabled = true;
	try {
		const response = await api( "/api/sessions/" + encodeURIComponent( state.selected ) + "/cancel", { method: "POST", body: "{}" } );
		const result = await response.json();
		if( id !== state.selected || owner !== state.controller ) { return; }
		elements.status.textContent = result.cancel_requested ? "正在停止…" : "当前没有运行中的回合";
		const waiting = document.querySelector( ".model-wait" );
		if( waiting && result.cancel_requested ) { waiting.textContent = "正在停止…"; }
		if( !state.controller ) {
			// 请求停止不代表已经停止。刷新失败时保留运行标记，由下一次同步核实。
			if( panels?.available() ) { await panels.refreshCurrent( id ); }
			else { await selectSession( id ); }
		}
	} catch( error ) {
		// 停止请求可能在切换后才失败，不能误关另一会话的连接。
		if( id !== state.selected || owner !== state.controller ) { panels?.failed( id, error.message ); return; }
		showError( error );
	} finally {
		controls();
	}
}

function updateAttachmentSummary() {
	elements.attachmentSummary.hidden = !state.attachments.length;
	elements.attachmentSummary.replaceChildren();
	if( state.attachments.length ) { renderAttachments( elements.attachmentSummary, state.attachments ); }
	controls();
}

bindAttachmentInput();

async function manageAction( operation ) {
	if( state.managing || state.loading || busy() || !state.selected ) { return; }
	state.managing = true;
	controls();
	const buttons = Array.from( elements.manageDialog.querySelectorAll( "button" ) );
	for( const button of buttons ) { button.disabled = true; }
	try { await operation(); byId( "manage-notice" ).textContent = "已完成"; }
	catch( error ) { byId( "manage-notice" ).textContent = error.message; }
	finally { state.managing = false; for( const button of buttons ) { button.disabled = false; } controls(); }
}

function sessionPath( operation ) { return "/api/sessions/" + encodeURIComponent( state.selected ) + "/" + operation; }

elements.manage.addEventListener( "click", async () => {
	if( personal ) { personalUI.library(); return; }
	if( busy() || state.loading || !state.selected ) { return; }
	byId( "rename-title" ).value = elements.title.textContent;
	byId( "fork-title" ).value = elements.title.textContent.slice( 0, 110 ) + " · 分支";
	byId( "archive-session" ).textContent = state.archived.has( state.selected ) ? "恢复到会话列表" : "归档（保留记录）";
	byId( "manage-notice" ).textContent = "";
	const boundary = byId( "fork-boundary" );
	boundary.replaceChildren();
	for( let index = 0; index <= state.messages.length; index++ ) {
		if( index !== state.messages.length && ![ "user", "user_rich" ].includes( state.messages[ index ].role ) ) { continue; }
		const option = document.createElement( "option" );
		option.value = String( index );
		option.textContent = index === state.messages.length ? "当前会话末尾" : index === 0 ? "不复制消息" : "第 " + ( index + 1 ) + " 条消息之前：" + state.messages[ index ].content.slice( 0, 35 );
		option.selected = index === state.messages.length;
		boundary.append( option );
	}
	const links = byId( "session-links" );
	links.replaceChildren();
	for( const link of state.links.filter( ( link ) => link.child === state.selected || link.parent === state.selected ) ) {
		const id = link.child === state.selected ? link.parent : link.child;
		const linked = state.sessions.find( ( session ) => session.id === id );
		const button = document.createElement( "button" );
		button.type = "button";
		button.className = "secondary-button";
		button.textContent = ( link.child === state.selected ? "来源：" : "后续：" ) + ( linked ? linked.title : id ) + ( link.kind === "compression" ? "（旧版压缩延续）" : "" );
		button.addEventListener( "click", () => { elements.manageDialog.close(); selectSession( id ).catch( showError ); } );
		links.append( button );
	}
	byId( "usage-report" ).textContent = "正在读取用量…";
	elements.manageDialog.showModal();
	try {
		const usage = await ( await api( sessionPath( "usage" ) ) ).json();
		const tokens = ( value ) => Number.isSafeInteger( value ) ? String( value ) : "未完整回报";
		const cost = usage.usage.cost;
		const costText = cost && cost.amount_usd != null ? "费用" + ( cost.status === "known" ? "估算" : "已知部分" ) + "：$" + cost.amount_usd + "（" + cost.source + "）。" : "费用未知。";
		byId( "usage-report" ).textContent = "已回报用量的请求：" + usage.requests_with_usage + "；输入 " + tokens( usage.usage.input_tokens ) + "，输出 " + tokens( usage.usage.output_tokens ) + " tokens。" + usage.scope + "。" + costText;
	} catch( error ) { byId( "usage-report" ).textContent = error.message; }
} );
byId( "close-manage" ).addEventListener( "click", () => elements.manageDialog.close() );
elements.showArchived.addEventListener( "change", () => { byId( "show-mobile-archived" ).checked = elements.showArchived.checked; renderSessions(); } );
byId( "show-mobile-archived" ).addEventListener( "change", () => { elements.showArchived.checked = byId( "show-mobile-archived" ).checked; renderSessions(); } );
byId( "rename-form" ).addEventListener( "submit", ( event ) => {
	event.preventDefault();
	manageAction( async () => {
		const title = byId( "rename-title" ).value;
		await api( sessionPath( "rename" ), { method: "POST", body: JSON.stringify( { title } ) } );
		elements.title.textContent = title.trim();
		await refreshSessions();
	} );
} );
byId( "fork-form" ).addEventListener( "submit", ( event ) => {
	event.preventDefault();
	manageAction( async () => {
		const response = await api( sessionPath( "fork" ), { method: "POST", body: JSON.stringify( { title: byId( "fork-title" ).value, through: Number( byId( "fork-boundary" ).value ) } ) } );
		const session = await response.json();
		await refreshSessions();
		elements.manageDialog.close();
		await selectSession( session.id, true );
	} );
} );
byId( "archive-session" ).addEventListener( "click", () => manageAction( async () => {
	await api( sessionPath( "archive" ), { method: "POST", body: JSON.stringify( { archived: !state.archived.has( state.selected ) } ) } );
	await refreshSessions();
	byId( "archive-session" ).textContent = state.archived.has( state.selected ) ? "恢复到会话列表" : "归档（保留记录）";
} ) );
byId( "export-session" ).addEventListener( "click", () => manageAction( () => exportChat( state.selected, byId( "export-format" ).value, byId( "export-redact" ).checked ) ) );
async function exportChat( id, format, redact ) {
	const response = await api( "/api/sessions/" + encodeURIComponent( id ) + "/export?format=" + encodeURIComponent( format ) + "&redact=" + redact );
	const url = URL.createObjectURL( await response.blob() );
	const link = document.createElement( "a" );
	link.href = url;
	link.download = "AetherIsle-" + id + "." + format;
	link.click();
	setTimeout( () => URL.revokeObjectURL( url ), 1000 );
}

elements.form.addEventListener( "submit", sendMessage );
elements.prompt.addEventListener( "input", controls );
elements.prompt.addEventListener( "keydown", ( event ) => {
	if( event.defaultPrevented || ( personal && handleComposerKey( event ) ) ) { return; }
	if( event.key === "Enter" && !event.shiftKey && !event.isComposing && ( !ctrlEnter || event.ctrlKey ) ) {
		event.preventDefault();
		if( !elements.send.disabled && !busy() ) { elements.form.requestSubmit(); }
	}
} );
elements.search.addEventListener( "input", () => { elements.mobileSearch.value = elements.search.value; renderSessions(); } );
elements.mobileSearch.addEventListener( "input", () => { elements.search.value = elements.mobileSearch.value; renderSessions(); } );
elements.openSessions.addEventListener( "click", () => {
	renderSessions();
	elements.sessionsDialog.showModal();
	elements.mobileSearch.focus();
} );
byId( "close-sessions" ).addEventListener( "click", () => elements.sessionsDialog.close() );
byId( "back-to-chat" ).addEventListener( "click", () => { elements.sessionsDialog.close(); elements.prompt.focus(); } );
elements.stop.addEventListener( "click", () => { stopTurn().catch( showError ); } );
async function openBlankChat() {
	// 用户可以先写草稿或试选模型，首次真正发送再建立会话。
	if( drafts && state.selected ) {
		state.loading = true;
		controls();
		try { switchDraft( null, await drafts.read( null ) ); }
		catch( error ) { showError( error ); return; }
		finally { state.loading = false; controls(); }
	} else { switchDraft( null ); }
	state.selected = null;
	state.controller = null;
	state.remoteRunning = false;
	panels?.selected( null );
	setSelection( null );
	management.toolsLabel();
	elements.title.textContent = "新会话";
	history.replaceState( null, "", location.pathname + location.search + ( drafts ? "#new" : "" ) );
	renderMessages( [] );
	renderSessions();
	notice( "" );
	elements.status.textContent = "准备就绪";
	elements.prompt.focus();
}
elements.newButton.addEventListener( "click", async () => {
	if( panels?.working() ) { panels.create(); return; }
	if( busy() || state.loading || state.attachmentLoading || !state.ready ) { return; }
	if( personal ) { await openBlankChat(); return; }
	elements.newTitle.value = "";
	elements.dialog.showModal();
	elements.newTitle.focus();
} );
byId( "close-dialog" ).addEventListener( "click", () => elements.dialog.close() );
byId( "cancel-dialog" ).addEventListener( "click", () => elements.dialog.close() );
elements.newForm.addEventListener( "submit", async ( event ) => {
	event.preventDefault();
	if( busy() || state.loading || !state.ready ) { return; }
	const button = byId( "create-session" );
	button.disabled = true;
	try {
		await createSession( elements.newTitle.value );
		elements.dialog.close();
		elements.prompt.focus();
	} catch( error ) {
		elements.dialog.close();
		showError( error );
	} finally {
		button.disabled = false;
	}
} );
for( const button of document.querySelectorAll( "[data-prompt]" ) ) {
	button.addEventListener( "click", () => {
		if( personal && elements.prompt.value.trim() ) { elements.prompt.focus(); return; }
		elements.prompt.value = button.dataset.prompt;
		if( personal ) { elements.prompt.dispatchEvent( new Event( "input" ) ); }
		elements.prompt.focus();
		controls();
	} );
}
document.addEventListener( "keydown", ( event ) => {
	if( event.defaultPrevented || event.isComposing || elements.main.inert || ( personal && !byId( "management" ).hidden ) ) { return; }
	const target = event.target;
	if( event.key.toLowerCase() === "n" && !event.ctrlKey && !event.metaKey && !event.altKey && target instanceof HTMLElement && ![ "INPUT", "TEXTAREA", "SELECT" ].includes( target.tagName ) && !document.querySelector( "dialog[open]" ) && !elements.newButton.disabled ) {
		event.preventDefault();
		elements.newButton.click();
	}
} );

// ND-Astralan · 连接未提供草稿接口时保留旧版的窗口内切换能力。
const draftBySession = new Map();
const draftAttachments = new Map();
const readingBySession = new Map();
function switchDraft( next, record ) {
	if( !personal || next === state.selected ) { return; }
	const box = elements.scroll;
	if( state.selected ) {
		const atBottom = box.scrollHeight - box.clientHeight - box.scrollTop <= 4;
		readingBySession.set( state.selected, atBottom ? null : box.scrollTop );
	}
	if( drafts ) { drafts.restore( next, record ); return; }
	if( elements.prompt.value ) { draftBySession.set( state.selected, elements.prompt.value ); }
	else { draftBySession.delete( state.selected ); }
	elements.prompt.value = draftBySession.get( next ) || "";
	if( state.attachments.length ) { draftAttachments.set( state.selected, state.attachments ); }
	else { draftAttachments.delete( state.selected ); }
	state.attachments = draftAttachments.get( next ) || [];
	draftAttachments.delete( next );
	byId( "attachment-files" ).value = "";
	updateAttachmentSummary();
	if( desktop ) { window.ipc.postMessage( "draft:" + elements.prompt.value ); }
	resizePrompt();
}
function resizePrompt() {
	const field = elements.prompt;
	const box = elements.scroll;
	const bottom = box.scrollHeight - box.clientHeight - box.scrollTop < 4;
	field.style.height = "auto";
	field.style.height = Math.max( 52, field.scrollHeight ) + "px";
	if( bottom && state.selected ) { scrollToEnd(); }
}

// 仅展示存储层记录的实际用量。累计请求量不能代替当前上下文占用。
function usageNumber( number ) {
	return Number.isSafeInteger( number ) && number >= 0 ? number.toLocaleString( "zh-CN" ) : "未报告";
}
function renderUsage( detail, data, rounds = null ) {
	const usage = data.usage;
	detail.replaceChildren();
	const add = ( name, content ) => {
		const label = document.createElement( "dt" ), number = document.createElement( "dd" );
		label.textContent = name;
		number.textContent = content;
		if( rounds != null ) { detail.append( label, number ); return; }
		const group = document.createElement( "div" );
		group.append( label, number );
		detail.append( group );
	};
	if( rounds != null ) { add( "用户消息", usageNumber( rounds ) ); }
	add( "已报告用量的请求", usageNumber( data.requests_with_usage ) );
	add( "输入 tokens", usageNumber( usage.input_tokens ) );
	add( "输出 tokens", usageNumber( usage.output_tokens ) );
	if( usage.cached_input_tokens != null ) { add( "其中缓存输入", usageNumber( usage.cached_input_tokens ) ); }
	if( usage.cache_creation_input_tokens != null ) { add( "其中写入缓存", usageNumber( usage.cache_creation_input_tokens ) ); }
	if( usage.reasoning_tokens != null ) { add( "其中推理", usageNumber( usage.reasoning_tokens ) ); }
	if( usage.cost?.amount_usd != null ) { add( usage.cost.status === "known" ? "估算费用" : "已知部分费用", "$" + usage.cost.amount_usd ); }
}

// 档案用量只在主动打开时读取。离开管理页、收起或刷新均令上一次请求失效。
let usageRequest = null;
async function profileUsage( show ) {
	const panel = byId( "profile-usage-panel" ), toggle = byId( "profile-usage-toggle" );
	const note = byId( "profile-usage-note" ), detail = byId( "profile-usage-details" );
	usageRequest?.abort();
	usageRequest = null;
	toggle.setAttribute( "aria-expanded", String( show ) );
	panel.hidden = !show;
	detail.replaceChildren();
	note.textContent = "";
	if( !show ) { return; }
	const request = new AbortController();
	usageRequest = request;
	note.textContent = "正在统计当前档案…";
	try {
		const data = await ( await api( "/api/personal/usage", { signal: request.signal } ) ).json();
		if( request.signal.aborted ) { return; }
		if( data.requests_with_usage === 0 ) {
			note.textContent = "当前档案暂无模型回报的用量记录。";
			return;
		}
		renderUsage( detail, data );
		note.textContent = data.scope || "统计当前档案的全部会话，含已归档会话。";
	} catch( error ) {
		if( !request.signal.aborted ) { note.textContent = "统计失败，请刷新重试。" + error.message; }
	} finally {
		if( usageRequest === request ) { usageRequest = null; }
	}
}

let usageVersion = 0;
async function refreshUsage() {
	const version = ++usageVersion;
	const button = byId( "session-usage" );
	personalUI.hideUsage();
	button.hidden = true;
	if( drafts ) { drafts.status(); }
	else { byId( "save-state" ).textContent = state.selected ? "本机会话" : ""; }
	if( !state.selected || !state.messages.length ) { return; }
	const rounds = state.messages.filter( item => item.role === "user" || item.role === "user_rich" ).length;
	try {
		const data = await ( await api( sessionPath( "usage" ) ) ).json();
		if( version !== usageVersion ) { return; }
		const usage = data.usage;
		renderUsage( byId( "usage-details" ), data, rounds );
		byId( "usage-scope" ).textContent = data.scope || "只统计模型服务返回的数据";
		const total = data.requests_with_usage && Number.isSafeInteger( usage.input_tokens ) && Number.isSafeInteger( usage.output_tokens )
			&& Number.isSafeInteger( usage.input_tokens + usage.output_tokens )
			? "累计 " + usageNumber( usage.input_tokens + usage.output_tokens ) + " tok" : "会话用量";
		button.textContent = rounds + " 轮  ·  " + total;
		button.hidden = false;
	} catch {
		if( version === usageVersion ) { button.hidden = true; }
	}
}

// 输入框在欢迎页居中、对话时贴底。浮层不参与排版，窗口变窄时按实际剩余空间滚动。
function positionComposerMenu() {
	const menu = byId( "composer-menu" );
	if( menu.hidden ) { return; }
	const rect = elements.form.getBoundingClientRect();
	if( !rect.width || !window.innerHeight ) { return; }
	const gap = 8, above = rect.top - gap * 2, below = window.innerHeight - rect.bottom - gap * 2;
	const down = above < 160 && below > above;
	menu.style.left = rect.left + "px";
	menu.style.width = rect.width + "px";
	menu.style.maxHeight = Math.max( 48, Math.min( 354, Math.floor( down ? below : above ) ) ) + "px";
	menu.style.top = down ? ( rect.bottom + gap ) + "px" : "auto";
	menu.style.bottom = down ? "auto" : Math.max( gap, window.innerHeight - rect.top + gap ) + "px";
}

function personalPage() {
	document.title = "AetherIsle · 个人智能体";
	const find = selector => document.querySelector( selector );
	find( ".brand" ).setAttribute( "aria-label", "AetherIsle · 新会话" );
	find( ".brand" ).onclick = event => { event.preventDefault(); elements.newButton.click(); };
	find( ".brand > :last-child" ).textContent = "AetherIsle";
	find( ".star-orbit" ).removeAttribute( "hidden" );
	find( ".welcome-emblem" ).hidden = true;
	find( ".eyebrow" ).hidden = true;
	find( ".workspace-label" ).textContent = "个人档案";
	find( "label[for=prompt]" ).textContent = "发送消息";
	elements.prompt.rows = 1;
	elements.prompt.addEventListener( "input", resizePrompt );
	window.addEventListener( "resize", resizePrompt );
	// 搜索只过滤导航列表，不会离开正在阅读的消息。Esc 清除过滤并回到草稿。
	elements.search.placeholder = "搜索会话    Ctrl + K";
	document.addEventListener( "keydown", event => {
		if( event.defaultPrevented || event.isComposing || !byId( "management" ).hidden || !byId( "inspector-shade" ).hidden ) { return; }
		if( event.key === "Escape" && ( event.target === elements.search || event.target === elements.mobileSearch ) ) {
			event.preventDefault();
			elements.search.value = elements.mobileSearch.value = "";
			renderSessions();
			if( elements.sessionsDialog.open ) { elements.sessionsDialog.close(); }
			elements.prompt.focus();
		} else if( ( event.ctrlKey || event.metaKey ) && event.key.toLowerCase() === "k" && !document.querySelector( "dialog[open]" ) ) {
			event.preventDefault();
			if( elements.search.getClientRects().length ) { elements.search.focus(); elements.search.select(); }
			else { elements.openSessions.click(); }
		}
	} );
	personalUI.init();
	byId( "open-workbench" ).hidden = true;

	// 窄屏和桌面共用同一套操作，避免复制控件导致状态不一致。
	const nav = byId( "personal-nav" );
	nav.hidden = false;
	nav.prepend( elements.manage );
	elements.manage.removeAttribute( "aria-haspopup" );
	byId( "personal-settings" ).removeAttribute( "aria-haspopup" );
	nav.append( byId( "personal-settings" ) );
	find( ".topbar-actions" ).hidden = true;
	elements.attach.after( find( ".keyboard-hint" ), find( ".model-pill" ) );
	const stage = document.createElement( "div" );
	stage.className = "chat-stage";
	elements.scroll.before( stage );
	stage.append( elements.scroll, elements.welcome, find( ".composer-area" ), find( ".suggestions" ) );
	bindSidebar();
	elements.attach.setAttribute( "aria-label", "添加文件与快捷操作" );
	elements.attach.setAttribute( "aria-haspopup", "listbox" );
	elements.attach.setAttribute( "aria-controls", "composer-menu" );
	elements.attach.title = "快捷操作 (/) · 添加文件 (Ctrl+U)";
	bindComposerActions();
	window.addEventListener( "resize", positionComposerMenu );
	stage.addEventListener( "scroll", positionComposerMenu, { passive: true } );
	if( typeof ResizeObserver === "function" ) {
		const layout = new ResizeObserver( positionComposerMenu );
		layout.observe( stage );
		layout.observe( elements.form );
	}
	const footer = byId( "personal-status" );
	footer.hidden = false;
	footer.prepend( elements.status );
	find( ".bottom-note" ).hidden = true;
	refreshUsage();
	const examples = [
		[ "一起想点子", "我有一个还没想清楚的点子。请先问我一个问题，帮我把它说清楚。" ],
		[ "整理笔记", "请帮我整理接下来发给你的笔记，保留原意，单独列出还需要确认的地方。" ],
		[ "规划下一步", "请帮我把接下来要做的事拆成几个能验证的步骤。先问问我的目标和时间安排。" ],
	];
	find( ".suggestions" ).querySelectorAll( "button" ).forEach( ( button, i ) => {
		const [ title, prompt ] = examples[ i ];
		button.textContent = title;
		button.dataset.icon = [ "idea", "notes", "plan" ][i];
		button.dataset.prompt = prompt;
	} );
}

// 个人入口共用同一个设置文件，保存界面偏好时不改变绑定的模型和档案。
function connectionSettings( status ) {
	const info = status.personal;
	const pill = document.querySelector( ".model-pill" );
	const dot = document.querySelector( ".model-dot" );
	management.init( status );
	pill.setAttribute( "role", "button" );
	pill.setAttribute( "aria-haspopup", "dialog" );
	pill.tabIndex = 0;
	function quick( strengthOnly ) {
		if( byId( "quick-effort" ).disabled || state.closing ) { return; }
		const id = state.selected, selection = state.selection, revision = modelRevision;
		async function save( choice ) {
			const current = () => id === state.selected && selection === state.selection && revision === modelRevision;
			if( !current() || busy() || state.loading || state.managing || queuePosting ) { throw Error( "请重新打开模型列表。" ); }
			state.loading = true;
			controls();
			try {
				const previous = chatModel( info, selection ).endpoint;
				const body = JSON.stringify( { revision, version: selection?.version ?? null, selection: choice } );
				const response = await api( sessionPath( "model" ), { method: "POST", body } );
				const next = await response.json();
				if( !current() ) { return; }
				setSelection( next.selection );
				const endpoint = chatModel( info, state.selection ).endpoint;
				if( previous && endpoint && previous !== endpoint && state.messages.length ) {
					notice( "已切换至 " + endpoint + "。继续发送会附带本会话历史。", true );
				}
			} finally { state.loading = false; controls(); }
		}
		quickModels( info, changed, strengthOnly, id ? { selection, save } : null );
	}
	pill.onclick = () => quick( false );
	const strength = byId( "quick-effort" );
	pill.after( strength );
	// 始终只有一套模型和强度控件。左右面板变化也会改变实际可用宽度。
	const actions = document.querySelector( ".topbar-actions" );
	const hint = document.querySelector( ".keyboard-hint" );
	const header = document.querySelector( ".topbar" );
	function placeModel() {
		const width = header.clientWidth;
		if( !width ) { return; }
		const atTop = width >= 720 && ( document.documentElement.clientWidth || window.innerWidth ) > 860;
		if( atTop !== actions.contains( pill ) ) {
			const focused = document.activeElement;
			if( atTop ) { actions.append( pill, strength ); }
			else { hint.after( pill, strength ); }
			actions.hidden = !atTop;
			if( focused === pill || focused === strength ) { focused.focus( { preventScroll: true } ); }
		}
		positionQuickModels();
	}
	if( typeof ResizeObserver === "function" ) { new ResizeObserver( placeModel ).observe( header ); }
	window.addEventListener( "resize", placeModel );
	placeModel();
	strength.onclick = () => { if( !strength.hidden && !strength.disabled ) { quick( true ); } };
	pill.onkeydown = ( event ) => {
		if( event.key === "Enter" || event.key === " " ) { event.preventDefault(); pill.click(); }
	};
	const probe = byId( "probe-model" );
	const result = byId( "probe-result" );
	const apply = ( next ) => {
		info.preferences = next;
		personalUI.identity( next.identity || {} );
	};
	apply( info.preferences );
	bindGeneral( info );
	// 聊天区显示会话实际选型，设置页和连接检测始终读取档案默认。
	renderChatModel = () => {
		const { id, label, effort, rule, endpoint, problem } = chatModel( info, state.selection );
		modelSelected = Boolean( id && !problem );
		const scope = state.selection ? "本会话固定" : state.selected ? "跟随档案默认" : "档案默认";
		strength.hidden = !modelSelected || !rule?.enabled;
		strength.dataset.level = effortNames[effort] || "默认";
		strength.textContent = "推理 · " + strength.dataset.level;
		strength.title = ( state.selected ? "仅本会话" : "档案默认" ) + " · 调整 " + label + " 的推理强度";
		const name = byId( "model-name" );
		name.textContent = label || ( problem ? "检查模型设置" : "选择模型" );
		name.dataset.label = label || ( problem ? "配置异常" : "未选择" );
		if( problem ) { dot.dataset.icon = "warning"; } else { delete dot.dataset.icon; }
		pill.title = [ scope, endpoint, id, problem ].filter( Boolean ).join( " · " );
		byId( "model-name" ).title = pill.title;
		dot.dataset.probe = problem ? "warning" : state.selection ? "" : probeState;
		dot.title = problem || ( state.selection ? pill.title : result.textContent || "尚未检测连接" );
		elements.prompt.placeholder = "写下你的想法…";
		elements.send.title = problem || ( modelSelected ? "发送" : "请先选择模型" );
		controls();
	};
	let probeState = "";
	function displayModel() {
		modelRevision = info.revision ?? null;
		const { label, id, rule, effort } = chatModel( info, null );
		const level = rule?.enabled ? " · 推理 · " + ( effortNames[effort] || "默认" ) : "";
		byId( "saved-model" ).textContent = label ? label + level : "尚未配置模型";
		byId( "saved-model" ).title = id;
		byId( "saved-url" ).textContent = info.problem || info.endpoint || "";
		probe.hidden = !info.local_url || Boolean( info.services?.[0]?.needs_key );
		result.textContent = "";
		probeState = "";
		renderChatModel();
	}
	displayModel();
	function changed( next ) {
		Object.assign( info, next );
		displayModel();
	}
	byId( "model-library" ).onclick = () => openModelPicker( info, changed );
	probe.onclick = async () => {
		probe.disabled = true;
		const revision = modelRevision;
		if( !state.selection ) { dot.dataset.probe = "pending"; }
		result.textContent = "正在读取本机模型列表…";
		try {
			const data = await ( await api( "/api/personal/probe", { method: "POST" } ) ).json();
			if( modelRevision !== revision ) { return; }
			probeState = data.matches ? "ok" : "warning";
			result.textContent = data.matches ? "连接正常，模型与配置一致。" : "服务正常，但列表中没有当前模型，请重新选择。";
		} catch( error ) { if( revision === modelRevision ) { result.textContent = error.message; probeState = "warning"; } }
		finally { probe.disabled = false; if( revision === modelRevision ) { renderChatModel(); } }
	};
	const settings = byId( "personal-settings" );
	settings.hidden = false;
	bindProfilePrompts( info, apply );
	settings.onclick = () => byId( "nav-general" ).click();
}

// 重建页面时以当前档案的已存草稿为准，旧宿主的未分档案输入不能覆盖它。
function bindWindow() {
	window.restoreDraft = ( text, position ) => {
		if( !drafts ) { elements.prompt.value = text; resizePrompt(); }
		if( position && position.id === state.selected && position.y !== null && !state.remoteRunning ) {
			elements.scroll.scrollTop = position.y;
		}
		controls();
	};
	if( !drafts ) { elements.prompt.addEventListener( "input", () => window.ipc.postMessage( "draft:" + elements.prompt.value ) ); }
	window.ipc.postMessage( "ready" );
	elements.scroll.addEventListener( "scroll", () => {
		if( !busy() && state.selected && !state.loading ) {
			const box = elements.scroll;
			const atEnd = box.scrollHeight - box.clientHeight - box.scrollTop < 3;
			window.ipc.postMessage( "position:" + JSON.stringify( { id: state.selected, y: atEnd ? null : Math.max( 0, Math.round( box.scrollTop ) ) } ) );
		}
	}, { passive: true } );
	if( state.remoteRunning && !panels?.available() ) {
		const session = state.selected;
		notice( "已恢复窗口，正在等待原来的回复。", true );
		const refresh = async () => {
			if( !state.remoteRunning || state.selected !== session ) { return; }
			try {
				const status = await ( await api( "/api/status" ) ).json();
				if( !state.remoteRunning || state.selected !== session ) { return; }
				if( status.active_sessions.includes( session ) ) { setTimeout( refresh, 1000 ); return; }
				state.remoteRunning = false;
				await selectSession( session );
			} catch( error ) { showError( error ); }
		};
		setTimeout( refresh, 500 );
	}
}

async function start() {
	const previousPanel = personal ? history.state?.settings : null;
	if( personal ) { personalPage(); }
	try {
		const response = await api( "/api/status" );
		const status = await response.json();
		byId( "model-name" ).textContent = status.model;
		byId( "model-name" ).title = status.model;
		const workspaceParts = status.workspace.split( /[\\/]/ ).filter( Boolean );
		byId( "workspace-name" ).textContent = workspaceParts.length ? workspaceParts[ workspaceParts.length - 1 ] : "本地工作空间";
		byId( "workspace-path" ).textContent = status.workspace;
		byId( "workspace-path" ).title = status.workspace;
		if( personal ) {
			if( status.personal ) {
				currentProfileId = status.personal.agent_id || null;
				connectionSettings( status );
				desktop = Boolean( status.personal.desktop && window.ipc );
				if( status.personal.drafts ) { drafts = createDrafts(); }
			}
		}
		serviceStatus.start( !status.shutting_down );
		if( !personal ) { state.ready = !status.shutting_down; }
		await refreshSessions();
		const requested = location.hash.slice( 1 ) || ( personal && status.selected );
		if( requested && state.sessions.some( ( session ) => session.id === requested ) ) { await selectSession( requested ); }
		else if( drafts ) { drafts.restore( null, await drafts.read( null ) ); }
		state.ready = !status.shutting_down;
		if( desktop ) { bindWindow(); }
		controls();
		if( personal && previousPanel ) { management.restore( previousPanel ); }
	} catch( error ) {
		state.ready = false;
		byId( "model-name" ).textContent = "未连接";
		showError( error );
	}
}
document.addEventListener( "aetherisle-model-changed", async () => {
	if( personal ) { return; }
	try { const response = await api( "/api/status" ); const status = await response.json(); byId( "model-name" ).textContent = status.model; } catch( error ) { showError( error ); }
} );
start();
