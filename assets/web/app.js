/*
Project Path  ->  HermesAgent :: assets/web/app.js :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-25 21:50:00 Sun
*/
"use strict";

const personal = document.documentElement.dataset.mode === "personal";
let ctrlEnter = false;
let modelSelected = !personal;
let modelRevision = null;
let currentProfileId = null;
let desktop = false;
let assistantName = personal ? "" : "Hermes";
const byId = ( id ) => document.getElementById( id );
const elements = {
	list: byId( "session-list" ), count: byId( "session-count" ), search: byId( "search-sessions" ), title: byId( "session-title" ),
	welcome: byId( "welcome" ), messages: byId( "messages" ), scroll: byId( "conversation-scroll" ), form: byId( "composer" ),
	prompt: byId( "prompt" ), send: byId( "send" ), stop: byId( "stop" ), status: byId( "turn-status" ), notice: byId( "notice" ),
	newButton: byId( "new-session" ), dialog: byId( "new-dialog" ), newForm: byId( "new-session-form" ), newTitle: byId( "new-title" ),
	openSessions: byId( "open-sessions" ), sessionsDialog: byId( "sessions-dialog" ), mobileSearch: byId( "search-mobile-sessions" ), mobileList: byId( "mobile-session-list" ),
	manage: byId( "manage-session" ), manageDialog: byId( "manage-dialog" ), showArchived: byId( "show-archived" ), attachments: byId( "attachment-dialog" ), attach: byId( "attach-files" ), attachmentSummary: byId( "attachment-summary" ), queue: byId( "queue-input" ), steer: byId( "steer-input" ),
};
const state = { sessions: [], archived: new Set(), links: [], messages: [], attachments: [], attachmentLoading: false, managing: false, selected: null, controller: null, remoteRunning: false, ready: false, loading: false, assistant: null, tools: new Map() };
const assistantViews = new Set();
const queuedSessions = new Map();
let queuePosting = false;
let queueInFlight = Promise.resolve();

function busy() { return state.controller !== null || state.remoteRunning; }

function notice( text, informational = false ) {
	elements.notice.textContent = text;
	elements.notice.classList.toggle( "info", informational );
	elements.notice.hidden = !text;
}

function controls() {
	const running = busy();
	const locked = state.loading || state.managing || state.attachmentLoading;
	elements.send.disabled = !modelSelected || !state.ready || locked || running || ( !elements.prompt.value.trim() && !state.attachments.length );
	elements.send.hidden = running;
	elements.stop.hidden = !running;
	elements.stop.disabled = !state.selected;
	elements.newButton.disabled = !state.ready || locked || running;
	elements.openSessions.disabled = !state.ready || locked || running;
	elements.prompt.disabled = locked || !state.ready;
	elements.manage.disabled = !state.ready || locked || running || ( !personal && !state.selected );
	if( personal ) { byId( "current-actions" ).hidden = !state.selected; byId( "current-actions" ).disabled = locked || running; }
	elements.attach.disabled = !state.ready || locked || running;
	for( const button of [ elements.queue, elements.steer ] ) { button.hidden = !running; button.disabled = queuePosting || locked || !state.selected || ( !elements.prompt.value.trim() && !state.attachments.length ); }
	for( const list of [ elements.list, elements.mobileList ] ) {
		for( const button of list.querySelectorAll( "button" ) ) { button.disabled = running || locked; }
	}
}

async function api( path, options = {} ) {
	const response = await fetch( path, { ...options, headers: { "Content-Type": "application/json", ...( currentProfileId ? { "x-aiws-profile": currentProfileId } : {} ), ...options.headers }, credentials: "same-origin" } );
	if( !response.ok ) {
		let message = "请求失败（" + response.status + "）";
		const contentType = response.headers.get( "content-type" ) || "";
		if( contentType.includes( "application/json" ) ) {
			const body = await response.json();
			if( typeof body.error === "string" ) { message = body.error; }
		} else {
			const detail = await response.text();
			if( detail ) { message += "：" + detail.slice( 0, 300 ); }
		}
		throw new Error( message );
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
	avatar.textContent = role === "user" ? ( personal ? "" : "你" ) : personal ? "✦" : "H";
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
		const view = HermesMarkdown.createView( body, text, scrollToEnd );
		assistantViews.add( view );
		return view;
	}
	return body;
}

// ND-Astralan · 只预览用户主动添加的本地位图。历史列表保留描述，接近可视区再取原图。
let imageObserver;
function renderAttachments( parent, attachments, index = null ) {
	const draft = parent === elements.attachmentSummary;
	const strip = document.createElement( "div" );
	strip.className = "attachment-strip";
	parent.append( strip );
	attachments.forEach( ( file, slot ) => {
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
		} else { tile.textContent = label; }
		if( draft ) {
			const remove = document.createElement( "button" );
			remove.type = "button";
			remove.className = "remove-attachment";
			remove.setAttribute( "aria-label", "移除" + label );
			remove.textContent = "×";
			remove.onclick = () => {
				if( state.loading || state.attachmentLoading || busy() || state.attachments !== attachments ) { return; }
				state.attachments = attachments.filter( ( _, i ) => i !== slot );
				updateAttachmentSummary();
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

function toolFinished( id, name, output, isError ) {
	let tool = state.tools.get( id );
	if( !tool ) {
		toolStarted( { id, name, arguments: {} } );
		tool = state.tools.get( id );
	}
	tool.status.textContent = isError ? "执行失败" : "已完成";
	tool.detail.classList.toggle( "error", isError );
	tool.content.textContent += "\n\n结果\n" + output;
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
			toolFinished( item.tool_call_id, item.name, item.content, item.is_error );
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
	const filter = elements.search.value.trim().toLocaleLowerCase();
	elements.count.textContent = String( state.sessions.length );
	for( const list of [ elements.list, elements.mobileList ] ) {
		list.replaceChildren();
		let count = 0;
		for( const session of state.sessions ) {
			if( state.archived.has( session.id ) && !elements.showArchived.checked && session.id !== state.selected ) { continue; }
			if( filter && !session.title.toLocaleLowerCase().includes( filter ) && !session.id.includes( filter ) ) { continue; }
			count++;
			const button = document.createElement( "button" );
			button.type = "button";
			button.className = "session-item";
			button.classList.toggle( "active", session.id === state.selected );
			button.setAttribute( "aria-current", session.id === state.selected ? "page" : "false" );
			button.title = session.title + "\n" + session.id;
			const title = document.createElement( "strong" );
			title.textContent = session.title + ( state.archived.has( session.id ) ? " · 已归档" : "" );
			const time = document.createElement( "small" );
			time.textContent = displayDate( session.updated_at );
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
			list.append( personal ? personalUI.row( session, button ) : button );
		}
		if( personal ) { elements.count.textContent = String( count ); }
		if( !count ) {
			const empty = document.createElement( "p" );
			empty.className = "sidebar-empty";
			empty.textContent = filter ? "没有匹配的会话" : personal ? "发送第一条消息后，会话会出现在这里。" : "新想法，从第一条消息开始";
			list.append( empty );
		}
	}
	controls();
}

async function refreshSessions() {
	const response = await api( "/api/sessions" );
	const body = await response.json();
	state.sessions = body.sessions.slice().sort( ( left, right ) => right.updated_at - left.updated_at );
	state.archived = new Set( body.archived || [] );
	state.links = body.links || [];
	renderSessions();
}

async function selectSession( id, fromManagement = false ) {
	if( busy() || state.loading || state.attachmentLoading || ( state.managing && !fromManagement ) ) { return; }
	state.loading = true;
	controls();
	try {
		// 主动选择才更新便携档案的续聊位置。刷新消息仍使用只读接口。
		const path = "/api/sessions/" + encodeURIComponent( id );
		const response = personal ? await api( path + "/select", { method: "POST", body: "{}" } ) : await api( path + "/messages" );
		const body = await response.json();
		if( personal ) { switchDraft( id ); }
		state.selected = id;
		if( personal ) { management.toolsLabel( body.tool_count ); }
		state.remoteRunning = body.running;
		const session = state.sessions.find( ( item ) => item.id === id );
		elements.title.textContent = session ? session.title : "会话";
		history.replaceState( null, "", "#" + id );
		renderMessages( body.messages );
		if( personal && readingBySession.get( id ) != null ) { elements.scroll.scrollTop = readingBySession.get( id ); }
		renderSessions();
		notice( body.running ? "此会话正在另一个连接中运行。可等待完成后刷新，或点击停止。" : "", true );
		elements.status.textContent = body.running ? "会话运行中" : "已恢复会话";
	} finally {
		state.loading = false;
		controls();
	}
}

async function createSession( title ) {
	if( state.selected ) { await api( "/api/sessions/" + encodeURIComponent( state.selected ) + "/close", { method: "POST", body: "{}" } ); }
	const response = await api( "/api/sessions", { method: "POST", body: JSON.stringify( { title } ) } );
	const session = await response.json();
	await refreshSessions();
	if( personal && !state.selected ) { draftBySession.delete( null ); draftAttachments.delete( null ); }
	state.selected = session.id;
	if( personal ) { management.toolsLabel(); }
	state.remoteRunning = false;
	elements.title.textContent = session.title;
	history.replaceState( null, "", "#" + session.id );
	renderMessages( [] );
	renderSessions();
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

async function sendMessage( event, queued = null ) {
	event.preventDefault();
	if( busy() || state.loading || state.managing || state.attachmentLoading || !state.ready ) { return; }
	if( !modelSelected ) { byId( "choose-model" ).click(); return; }
	const text = queued ? queued.text : elements.prompt.value;
	const attachments = queued ? [] : state.attachments;
	if( !text.trim() && !attachments.length && !( queued && queued.has_attachments ) ) { return; }
	state.loading = true;
	controls();
	let terminal = false;
	let completed = false;
	let selected = state.selected;
	const revision = modelRevision;
	// 服务端的 started 表示回合已开始，不能据此断言模型已经加载完毕。
	const waiting = document.createElement( "div" );
	waiting.className = "model-wait";
	waiting.setAttribute( "role", "status" );
	waiting.textContent = "正在提交请求…";
	elements.form.prepend( waiting );
	try {
		if( !selected ) { selected = ( await createSession( text.trim().slice( 0, 40 ) || "附件会话" ) ).id; }
		const controller = new AbortController();
		state.controller = controller;
		state.loading = false;
		state.assistant = null;
		state.tools.clear();
		notice( "" );
		updateAttachmentSummary();
		elements.status.textContent = "正在请求模型…";
		controls();
		scrollToEnd();
		const endpoint = queued ? "/queue/" + encodeURIComponent( queued.id ) + "/run" : "/turns";
		const response = await api( "/api/sessions/" + encodeURIComponent( selected ) + endpoint, { method: "POST", headers: personal && modelRevision ? { "x-aiws-revision": modelRevision } : {}, body: JSON.stringify( queued ? {} : { text, attachments, revision: personal ? modelRevision : undefined } ), signal: controller.signal } );
		if( !queued && elements.prompt.value === text ) {
			elements.prompt.value = "";
			if( personal ) { resizePrompt(); }
			if( desktop ) { window.ipc.postMessage( "draft:" ); }
		}
		if( !queued && state.attachments === attachments ) { state.attachments = []; }
		updateAttachmentSummary();
		message( "user", text, attachments );
		waiting.textContent = "等待模型回复…";
		elements.messages.append( waiting );
		scrollToEnd();
		await consumeEvents( response, ( item ) => {
			switch( item.type ) {
				case "started":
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
					toolFinished( item.call_id, item.name, item.output.content, item.output.is_error );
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
					elements.status.textContent = "本轮未完成";
					notice( item.message );
					break;
			}
			if( terminal ) { waiting.remove(); }
			scrollToEnd();
		} );
		if( !terminal ) { throw new Error( "连接在本轮结束前断开，已请求停止。请检查已保存的记录后再继续。" ); }
	} catch( error ) {
		if( state.controller ) { state.controller.abort(); }
		if( error && error.name === "AbortError" ) {
			notice( "连接已停止，请检查会话记录。", true );
			elements.status.textContent = "已停止";
		} else {
			showError( error );
		}
	} finally {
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
					state.remoteRunning = body.running;
					renderMessages( body.messages );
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
	// 本轮取消、切换模型或队首有早先留下的消息时，保留队列，等用户手动发送。
	await queueInFlight;
	const batch = queuedSessions.get( selected );
	if( !batch ) { return; }
	try {
		if( !completed || busy() || selected !== state.selected ) { return; }
		const pending = await ( await api( "/api/sessions/" + encodeURIComponent( selected ) + "/queue" ) ).json();
		if( !pending.length || selected !== state.selected || revision !== modelRevision || busy() || state.loading || state.managing ) { return; }
		if( !batch.has( pending[0].id ) ) {
			notice( "还有之前的待发消息，请在会话菜单中查看队列。", true );
			return;
		}
		await sendMessage( { preventDefault() {} }, pending[0] );
	} catch( error ) { showError( error ); }
	finally { if( queuedSessions.get( selected ) === batch ) { queuedSessions.delete( selected ); } }
}

async function queueMessage( mode ) {
	if( queuePosting || !busy() || state.loading || state.managing || !state.selected ) { return; }
	const text = elements.prompt.value, attachments = state.attachments, session = state.selected;
	if( !text.trim() && !attachments.length ) { return; } queuePosting = true; controls();
	try {
		const response = await api( "/api/sessions/" + encodeURIComponent( session ) + "/queue", {
			method: "POST", headers: personal && modelRevision ? { "x-aiws-revision": modelRevision } : {},
			body: JSON.stringify( { text, attachments, mode } ),
		} );
		const entry = await response.json();
		if( !queuedSessions.has( session ) ) { queuedSessions.set( session, new Set() ); }
		queuedSessions.get( session ).add( entry.id );
		if( session !== state.selected ) { return; }
		if( elements.prompt.value === text ) { elements.prompt.value = ""; resizePrompt(); }
		if( state.attachments === attachments ) { state.attachments = []; }
		updateAttachmentSummary();
		notice( mode === "steer" ? "已保存追加要求，未被本轮读取时将排队。" : "已加入队列，当前回合成功结束后继续。", true );
	} catch( error ) { showError( error ); }
	finally { queuePosting = false; controls(); }
}
elements.queue.addEventListener( "click", () => { queueInFlight = queueMessage( "queue" ); } );
elements.steer.addEventListener( "click", () => { queueInFlight = queueMessage( "steer" ); } );

async function stopTurn() {
	if( !state.selected ) { return; }
	elements.stop.disabled = true;
	try {
		const response = await api( "/api/sessions/" + encodeURIComponent( state.selected ) + "/cancel", { method: "POST", body: "{}" } );
		const result = await response.json();
		elements.status.textContent = result.cancel_requested ? "正在停止…" : "当前没有运行中的回合";
		const waiting = document.querySelector( ".model-wait" );
		if( waiting && result.cancel_requested ) { waiting.textContent = "正在停止…"; }
		if( !state.controller ) {
			state.remoteRunning = false;
			await selectSession( state.selected );
		}
	} catch( error ) {
		if( state.controller ) { state.controller.abort(); }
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

function encodedFile( file ) {
	return new Promise( ( resolve, reject ) => {
		const reader = new FileReader();
		reader.onerror = () => reject( new Error( "无法读取附件：" + file.name ) );
		reader.onload = () => resolve( String( reader.result ).split( "," )[ 1 ] );
		reader.readAsDataURL( file );
	} );
}

elements.prompt.before( elements.attachmentSummary );
elements.attach.addEventListener( "click", () => {
	byId( "attachment-files" ).value = "";
	byId( "attachment-notice" ).textContent = "";
	elements.attachments.showModal();
} );
byId( "close-attachments" ).addEventListener( "click", () => { if( !state.attachmentLoading ) { elements.attachments.close(); } } );
elements.attachments.addEventListener( "cancel", ( event ) => { if( state.attachmentLoading ) { event.preventDefault(); } } );
byId( "clear-attachments" ).addEventListener( "click", () => { if( state.attachmentLoading ) { return; } state.attachments = []; byId( "attachment-files" ).value = ""; updateAttachmentSummary(); elements.attachments.close(); } );
byId( "attachment-form" ).addEventListener( "submit", async ( event ) => {
	event.preventDefault();
	await addAttachments( Array.from( byId( "attachment-files" ).files || [] ) );
} );
elements.prompt.addEventListener( "paste", event => {
	const files = Array.from( event.clipboardData?.files || [] ).filter( file => file.type.startsWith( "image/" ) );
	if( !files.length || elements.attach.disabled ) { return; }
	event.preventDefault();
	addAttachments( files );
} );
async function addAttachments( files ) {
	if( state.attachmentLoading || busy() || state.loading || state.managing ) { return; }
	state.attachmentLoading = true;
	controls();
	const button = byId( "confirm-attachments" );
	button.disabled = true;
	for( const id of [ "close-attachments", "clear-attachments", "attachment-files" ] ) { byId( id ).disabled = true; }
	try {
		if( !files.length || state.attachments.length + files.length > 8 || files.reduce( ( total, file ) => total + file.size, 0 ) > 2304 * 1024 ) { throw new Error( "请选择 1～8 个文件，合计不超过 2.25 MiB。" ); }
		// 全部文件成功读取后再更新草稿，保留之前已经选好的附件。
		const attachments = [ ...state.attachments ];
		for( const file of files ) {
			if( !file.size ) { throw new Error( "附件不能为空：" + file.name ); }
			const extension = file.name.split( "." ).pop().toLowerCase();
			if( ![ "png", "jpg", "jpeg", "webp", "gif", "wav", "mp3", "pdf" ].includes( extension ) ) { throw new Error( "不支持的附件格式：" + file.name ); }
			const data = await encodedFile( file );
			if( extension === "pdf" ) { attachments.push( { type: "document", mime_type: "application/pdf", name: file.name, data } ); }
			else if( [ "wav", "mp3" ].includes( extension ) ) { attachments.push( { type: "audio", format: extension, data } ); }
			else { attachments.push( { type: "image", mime_type: "image/" + ( extension === "jpg" ? "jpeg" : extension ), data } ); }
		}
		if( attachments.reduce( ( total, attachment ) => total + attachment.data.length, 0 ) > 3 * 1024 * 1024 ) { throw new Error( "编码后的附件超过 3 MiB，请减少文件。" ); }
		state.attachments = attachments;
		byId( "attachment-files" ).value = "";
		updateAttachmentSummary();
		if( elements.attachments.open ) { elements.attachments.close(); }
	} catch( error ) {
		if( elements.attachments.open ) { byId( "attachment-notice" ).textContent = error.message; }
		else { notice( error.message ); }
	} finally {
		button.disabled = false;
		for( const id of [ "close-attachments", "clear-attachments", "attachment-files" ] ) { byId( id ).disabled = false; }
		state.attachmentLoading = false;
		controls();
		if( !elements.attachments.open ) { elements.prompt.focus(); }
	}
}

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
	link.download = ( personal ? "aiws-" : "hermes-" ) + id + "." + format;
	link.click();
	setTimeout( () => URL.revokeObjectURL( url ), 1000 );
}

elements.form.addEventListener( "submit", sendMessage );
elements.prompt.addEventListener( "input", controls );
elements.prompt.addEventListener( "keydown", ( event ) => {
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
elements.newButton.addEventListener( "click", () => {
	if( busy() || state.loading || !state.ready ) { return; }
	if( personal ) {
		// 用户可以先写草稿或试选模型，首次真正发送再建立会话。
		switchDraft( null );
		state.selected = null;
		management.toolsLabel();
		elements.title.textContent = "新会话";
		history.replaceState( null, "", location.pathname + location.search );
		renderMessages( [] );
		renderSessions();
		notice( "" );
		elements.status.textContent = "准备就绪";
		elements.prompt.focus();
		return;
	}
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
	if( personal && !byId( "management" ).hidden ) { return; }
	const target = event.target;
	if( event.key.toLowerCase() === "n" && !event.ctrlKey && !event.metaKey && !event.altKey && target instanceof HTMLElement && ![ "INPUT", "TEXTAREA", "SELECT" ].includes( target.tagName ) && !document.querySelector( "dialog[open]" ) && !elements.newButton.disabled ) {
		event.preventDefault();
		elements.newButton.click();
	}
} );

// ND-Astralan · 草稿属于会话，空白页也有独立草稿。只保留在当前窗口，避免浏览器写入明文。
const draftBySession = new Map();
const draftAttachments = new Map();
const readingBySession = new Map();
function switchDraft( next ) {
	if( !personal || next === state.selected ) { return; }
	const box = elements.scroll;
	if( state.selected ) {
		const atBottom = box.scrollHeight - box.clientHeight - box.scrollTop <= 4;
		readingBySession.set( state.selected, atBottom ? null : box.scrollTop );
	}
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
let usageVersion = 0;
async function refreshUsage() {
	const version = ++usageVersion;
	const button = byId( "session-usage" );
	personalUI.hideUsage();
	button.hidden = true;
	byId( "save-state" ).textContent = state.selected ? "本机会话" : "";
	if( !state.selected || !state.messages.length ) { return; }
	const rounds = state.messages.filter( item => item.role === "user" || item.role === "user_rich" ).length;
	const value = number => Number.isSafeInteger( number ) ? number.toLocaleString( "zh-CN" ) : "未报告";
	try {
		const data = await ( await api( sessionPath( "usage" ) ) ).json();
		if( version !== usageVersion ) { return; }
		const usage = data.usage;
		const detail = byId( "usage-details" );
		detail.replaceChildren();
		const add = ( name, content ) => {
			const label = document.createElement( "dt" ), number = document.createElement( "dd" );
			label.textContent = name;
			number.textContent = content;
			detail.append( label, number );
		};
		add( "用户消息", value( rounds ) );
		add( "已报告用量的请求", value( data.requests_with_usage ) );
		add( "输入 tokens", value( usage.input_tokens ) );
		add( "输出 tokens", value( usage.output_tokens ) );
		if( usage.cached_input_tokens != null ) { add( "其中缓存输入", value( usage.cached_input_tokens ) ); }
		if( usage.reasoning_tokens != null ) { add( "其中推理", value( usage.reasoning_tokens ) ); }
		if( usage.cost?.amount_usd != null ) { add( usage.cost.status === "known" ? "估算费用" : "已知部分费用", "$" + usage.cost.amount_usd ); }
		byId( "usage-scope" ).textContent = data.scope || "只统计模型服务返回的数据";
		const total = data.requests_with_usage && Number.isSafeInteger( usage.input_tokens ) && Number.isSafeInteger( usage.output_tokens )
			? "累计 " + value( usage.input_tokens + usage.output_tokens ) + " tok" : "会话用量";
		button.textContent = rounds + " 轮  ·  " + total + "  ⌃";
		button.hidden = false;
	} catch {
		if( version === usageVersion ) { button.hidden = true; }
	}
}

function personalPage() {
	document.title = "AiWS · 个人智能体";
	const find = selector => document.querySelector( selector );
	find( ".brand" ).setAttribute( "aria-label", "AiWS · 新会话" );
	find( ".brand" ).onclick = event => { event.preventDefault(); elements.newButton.click(); };
	find( ".brand-mark" ).textContent = "✦";
	find( ".brand > :last-child" ).textContent = "AiWS";
	find( ".star-orbit" ).removeAttribute( "hidden" );
	find( ".welcome-emblem" ).hidden = true;
	find( ".eyebrow" ).hidden = true;
	find( ".workspace-icon" ).textContent = "✧";
	find( ".workspace-label" ).textContent = "个人档案";
	find( "label[for=prompt]" ).textContent = "发送消息";
	elements.prompt.rows = 1;
	elements.prompt.addEventListener( "input", resizePrompt );
	window.addEventListener( "resize", resizePrompt );
	// 搜索只过滤导航列表，不会离开正在阅读的消息。Esc 清除过滤并回到草稿。
	elements.search.placeholder = "搜索会话    Ctrl + K";
	document.addEventListener( "keydown", event => {
		if( event.isComposing || !byId( "management" ).hidden ) { return; }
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
	for( const icon of nav.querySelectorAll( "svg" ) ) { icon.removeAttribute( "hidden" ); }
	find( ".topbar-actions" ).hidden = true;
	find( ".composer-toolbar" ).prepend( find( ".model-pill" ) );
	const stage = document.createElement( "div" );
	stage.className = "chat-stage";
	elements.scroll.before( stage );
	stage.append( elements.scroll, elements.welcome, find( ".composer-area" ), find( ".suggestions" ) );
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
	pill.onclick = () => quickModels( info, changed );
	pill.onkeydown = ( event ) => {
		if( event.key === "Enter" || event.key === " " ) { event.preventDefault(); pill.click(); }
	};
	const probe = byId( "probe-model" );
	const result = byId( "probe-result" );
	const apply = ( next ) => {
		info.preferences = next;
		personalUI.identity( next.identity || {}, status.profile );
		ctrlEnter = next.ctrl_enter;
		document.documentElement.classList.toggle( "plain", next.plain );
		document.documentElement.classList.toggle( "has-photo", info.photo && !next.plain );
		document.querySelector( ".keyboard-hint" ).textContent = ctrlEnter ? "Ctrl + Enter 发送 · Enter 换行" : "Enter 发送 · Shift + Enter 换行";
	};
	apply( info.preferences );
	function displayModel() {
		modelSelected = Boolean( info.saved_model && !info.problem );
		modelRevision = info.revision;
		const id = info.saved_model || "";
		const entry = info.services?.[0]?.models.find( model => model.id === id );
		const label = ( entry?.label || ( info.local_url ? id.split( /[\\/]/ ).pop() || id : id ) ) + ( entry?.effort ? " · " + entry.effort : "" );
		byId( "model-name" ).textContent = modelSelected ? label : info.problem ? "检查模型设置" : "选择模型";
		pill.title = info.problem || ( info.endpoint ? info.endpoint + " · " + id : "添加本机模型或 API" );
		byId( "model-name" ).title = info.problem || id || "未配置模型，仍可查看和管理会话";
		byId( "saved-model" ).textContent = label || "尚未配置模型";
		byId( "saved-model" ).title = id;
		byId( "saved-url" ).textContent = info.problem || info.endpoint || "可以先浏览会话，发送前再选择模型。";
		probe.hidden = !info.local_url || Boolean( info.services?.[0]?.needs_key );
		result.textContent = "";
		dot.dataset.probe = info.problem ? "warning" : "";
		dot.title = modelSelected ? "已配置模型，尚未检测连接" : "未连接模型";
		document.querySelector( ".welcome-description" ).textContent = modelSelected ? "今天，想从哪里开始？" : "可以先写草稿，准备好后再选模型。";
		elements.prompt.placeholder = "写下你的想法…";
		elements.send.title = modelSelected ? "发送" : "请先选择模型";
		controls();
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
		dot.dataset.probe = "pending";
		result.textContent = "正在读取本机模型列表…";
		try {
			const data = await ( await api( "/api/personal/probe", { method: "POST" } ) ).json();
			if( modelRevision !== revision ) { return; }
			dot.dataset.probe = data.matches ? "ok" : "warning";
			result.textContent = data.matches ? "连接正常，模型与配置一致。" : "服务正常，但列表中没有当前模型，请重新选择。";
		} catch( error ) { if( revision === modelRevision ) { result.textContent = error.message; dot.dataset.probe = "warning"; } }
		finally { probe.disabled = false; if( revision === modelRevision ) { dot.title = "上次检测 · " + result.textContent; } }
	};
	const settings = byId( "personal-settings" );
	settings.hidden = false;
	settings.onclick = byId( "nav-preferences" ).onclick = () => {
		if( !management.show( "preferences" ) ) { return; }
		personalUI.editIdentity();
		byId( "sky" ).checked = !info.preferences.plain;
		byId( "ctrl-enter" ).checked = ctrlEnter;
		if( !probe.disabled ) { result.textContent = ""; }
		byId( "preferences-result" ).textContent = "";
		byId( "identity-settings" ).open = true;
	};
	byId( "preferences-form" ).onsubmit = async ( event ) => {
		event.preventDefault();
		const next = { plain: !byId( "sky" ).checked, ctrl_enter: byId( "ctrl-enter" ).checked, identity: personalUI.readIdentity() };
		byId( "save-preferences" ).disabled = true;
		try {
			const response = await api( "/api/personal/preferences", { method: "POST", headers: modelRevision ? { "x-aiws-revision": modelRevision } : {}, body: JSON.stringify( next ) } );
			info.revision = modelRevision = response.headers.get( "x-aiws-revision" ) || null;
			apply( next );
			byId( "preferences-result" ).textContent = "已保存到当前档案";
		} catch( error ) { byId( "preferences-result" ).textContent = error.message; }
		finally { byId( "save-preferences" ).disabled = false; }
	};
}

// 只在桌面宿主中保留未发出的输入。重建页面后等待原回合落库，不重放发送操作。
function bindWindow() {
	window.restoreDraft = ( text, position ) => {
		elements.prompt.value = text;
		resizePrompt();
		if( position && position.id === state.selected && position.y !== null && !state.remoteRunning ) {
			elements.scroll.scrollTop = position.y;
		}
		controls();
	};
	elements.prompt.addEventListener( "input", () => window.ipc.postMessage( "draft:" + elements.prompt.value ) );
	window.ipc.postMessage( "ready" );
	elements.scroll.addEventListener( "scroll", () => {
		if( !busy() && state.selected && !state.loading ) {
			const box = elements.scroll;
			const atEnd = box.scrollHeight - box.clientHeight - box.scrollTop < 3;
			window.ipc.postMessage( "position:" + JSON.stringify( { id: state.selected, y: atEnd ? null : Math.max( 0, Math.round( box.scrollTop ) ) } ) );
		}
	}, { passive: true } );
	if( state.remoteRunning ) {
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
			}
			const display = status.profile === "default" ? "默认档案" : status.profile;
			byId( "workspace-name" ).textContent = display;
			byId( "workspace-path" ).textContent = "本地服务已连接";
			byId( "workspace-path" ).title = status.workspace;
			document.querySelector( ".workspace-label" ).textContent = display;
		}
		byId( "connection-dot" ).classList.add( "connected" );
		byId( "connection-dot" ).title = "已连接本机服务";
		state.ready = !status.shutting_down;
		await refreshSessions();
		const requested = location.hash.slice( 1 ) || ( personal && status.selected );
		if( requested && state.sessions.some( ( session ) => session.id === requested ) ) { await selectSession( requested ); }
		if( desktop ) { bindWindow(); }
		controls();
	} catch( error ) {
		state.ready = false;
		byId( "model-name" ).textContent = "未连接";
		showError( error );
	}
}
document.addEventListener( "hermes-model-changed", async () => {
	try { const response = await api( "/api/status" ); const status = await response.json(); byId( "model-name" ).textContent = status.model; } catch( error ) { showError( error ); }
} );
start();
