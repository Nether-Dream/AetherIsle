/*
Project Path  ->  HermesAgent :: assets/web/app.js :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-25 21:50:00 Sun
*/
"use strict";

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
const queuedSessions = new Set();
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
	elements.send.disabled = !state.ready || locked || running || ( !elements.prompt.value.trim() && !state.attachments.length );
	elements.send.hidden = running;
	elements.stop.hidden = !running;
	elements.stop.disabled = !state.selected;
	elements.newButton.disabled = !state.ready || locked || running;
	elements.openSessions.disabled = !state.ready || locked || running;
	elements.prompt.disabled = locked || !state.ready;
	elements.manage.disabled = !state.ready || locked || running || !state.selected;
	elements.attach.disabled = !state.ready || locked || running;
	for( const button of [ elements.queue, elements.steer ] ) { button.hidden = !running; button.disabled = queuePosting || locked || !state.selected || ( !elements.prompt.value.trim() && !state.attachments.length ); }
	for( const list of [ elements.list, elements.mobileList ] ) {
		for( const button of list.querySelectorAll( "button" ) ) { button.disabled = running || locked; }
	}
}

async function api( path, options = {} ) {
	const response = await fetch( path, { ...options, headers: { "Content-Type": "application/json", ...options.headers }, credentials: "same-origin" } );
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

function message( role, text ) {
	elements.welcome.hidden = true;
	const article = document.createElement( "article" );
	article.className = "message " + role;
	const heading = document.createElement( "div" );
	heading.className = "message-heading";
	const avatar = document.createElement( "span" );
	avatar.className = "message-avatar";
	avatar.textContent = role === "user" ? "你" : "H";
	const label = document.createElement( "span" );
	label.textContent = role === "user" ? "你" : role === "system" ? "会话提示" : "Hermes";
	heading.append( avatar, label );
	const body = document.createElement( "div" );
	body.className = "message-body";
	if( role !== "assistant" ) { body.textContent = text; }
	article.append( heading, body );
	elements.messages.append( article );
	if( role === "assistant" ) {
		const view = HermesMarkdown.createView( body, text, scrollToEnd );
		assistantViews.add( view );
		return view;
	}
	return body;
}

function attachmentLabels( attachments ) {
	if( !attachments.length ) { return ""; }
	return "\n附件：" + attachments.map( ( attachment ) => attachment.type === "image" ? "图片（" + attachment.mime_type + "）" : attachment.type === "audio" ? "音频（" + attachment.format + "）" : attachment.name ).join( "、" );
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
	state.messages = messages;
	for( const view of assistantViews ) { view.dispose(); }
	assistantViews.clear();
	elements.messages.replaceChildren();
	state.tools.clear();
	state.assistant = null;
	elements.welcome.hidden = messages.length > 0;
	for( const item of messages ) {
		if( item.role === "user" || item.role === "user_rich" || item.role === "system" ) {
			message( item.role === "user_rich" ? "user" : item.role, item.content + attachmentLabels( item.attachments || [] ) );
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
			list.append( button );
		}
		if( !count ) {
			const empty = document.createElement( "p" );
			empty.className = "sidebar-empty";
			empty.textContent = filter ? "没有匹配的会话" : "新想法，从第一条消息开始";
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
		const response = await api( "/api/sessions/" + encodeURIComponent( id ) + "/messages" );
		const body = await response.json();
		state.selected = id;
		state.remoteRunning = body.running;
		const session = state.sessions.find( ( item ) => item.id === id );
		elements.title.textContent = session ? session.title : "会话";
		history.replaceState( null, "", "#" + id );
		renderMessages( body.messages );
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
	state.selected = session.id;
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
	const text = queued ? queued.text : elements.prompt.value;
	const attachments = queued ? [] : state.attachments;
	if( !text.trim() && !attachments.length && !( queued && queued.has_attachments ) ) { return; }
	state.loading = true;
	controls();
	let terminal = false;
	let completed = false;
	let selected = state.selected;
	try {
		if( !selected ) { selected = ( await createSession( text.trim().slice( 0, 40 ) || "附件会话" ) ).id; }
		const controller = new AbortController();
		state.controller = controller;
		state.loading = false;
		state.assistant = null;
		state.tools.clear();
		notice( "" );
		updateAttachmentSummary();
		elements.status.textContent = "Hermes 正在思考…";
		controls();
		scrollToEnd();
		const endpoint = queued ? "/queue/" + encodeURIComponent( queued.id ) + "/run" : "/turns";
		const response = await api( "/api/sessions/" + encodeURIComponent( selected ) + endpoint, { method: "POST", body: JSON.stringify( queued ? {} : { text, attachments } ), signal: controller.signal } );
		if( !queued && elements.prompt.value === text ) { elements.prompt.value = ""; }
		if( !queued && state.attachments === attachments ) { state.attachments = []; }
		updateAttachmentSummary();
		message( "user", text + attachmentLabels( attachments ) );
		scrollToEnd();
		await consumeEvents( response, ( item ) => {
			switch( item.type ) {
				case "started":
					elements.status.textContent = "正在生成回答…";
					break;
				case "text_delta":
					if( !state.assistant ) { state.assistant = message( "assistant", "" ); }
					state.assistant.append( item.text );
					break;
				case "tool_started":
					toolStarted( item.call );
					elements.status.textContent = "正在使用 " + item.call.name;
					break;
				case "input_applied":
					if( state.assistant ) { state.assistant.flush(); } state.assistant = null;
					message( "user", item.message.content + ( item.message.attachments ? "\n（含已排队附件）" : "" ) );
					break;
				case "tool_finished":
					toolFinished( item.call_id, item.name, item.output.content, item.output.is_error );
					elements.status.textContent = "继续处理…";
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
	if( completed ) { await queueInFlight; }
	if( completed && selected === state.selected && queuedSessions.has( selected ) && !busy() ) {
		try { const pending = await ( await api( "/api/sessions/" + encodeURIComponent( selected ) + "/queue" ) ).json(); if( pending.length ) { await sendMessage( { preventDefault() {} }, pending[ 0 ] ); } else { queuedSessions.delete( selected ); } } catch( error ) { showError( error ); }
	}
}

async function queueMessage( mode ) {
	if( queuePosting || !busy() || state.loading || state.managing || !state.selected ) { return; }
	const text = elements.prompt.value, attachments = state.attachments, session = state.selected;
	if( !text.trim() && !attachments.length ) { return; } queuePosting = true; controls();
	try { await api( "/api/sessions/" + encodeURIComponent( session ) + "/queue", { method: "POST", body: JSON.stringify( { text, attachments, mode } ) } ); queuedSessions.add( session ); if( elements.prompt.value === text ) { elements.prompt.value = ""; } if( state.attachments === attachments ) { state.attachments = []; } updateAttachmentSummary(); notice( mode === "steer" ? "已保存追加要求，模型将在当前请求或整批工具结束后读取。" : "已加入队列，当前回合成功结束后继续。", true ); } catch( error ) { showError( error ); } finally { queuePosting = false; controls(); }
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
	elements.attachmentSummary.textContent = attachmentLabels( state.attachments );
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

elements.attach.addEventListener( "click", () => { byId( "attachment-notice" ).textContent = ""; elements.attachments.showModal(); } );
byId( "close-attachments" ).addEventListener( "click", () => { if( !state.attachmentLoading ) { elements.attachments.close(); } } );
elements.attachments.addEventListener( "cancel", ( event ) => { if( state.attachmentLoading ) { event.preventDefault(); } } );
byId( "clear-attachments" ).addEventListener( "click", () => { if( state.attachmentLoading ) { return; } state.attachments = []; byId( "attachment-files" ).value = ""; updateAttachmentSummary(); elements.attachments.close(); } );
byId( "attachment-form" ).addEventListener( "submit", async ( event ) => {
	event.preventDefault();
	if( state.attachmentLoading || busy() || state.loading || state.managing ) { return; }
	state.attachmentLoading = true;
	controls();
	const button = byId( "confirm-attachments" );
	button.disabled = true;
	for( const id of [ "close-attachments", "clear-attachments", "attachment-files" ] ) { byId( id ).disabled = true; }
	try {
		const files = Array.from( byId( "attachment-files" ).files || [] );
		if( !files.length || files.length > 8 || files.reduce( ( total, file ) => total + file.size, 0 ) > 2304 * 1024 ) { throw new Error( "请选择 1～8 个文件，合计不超过 2.25 MiB。" ); }
		const attachments = [];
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
		updateAttachmentSummary();
		elements.attachments.close();
	} catch( error ) { byId( "attachment-notice" ).textContent = error.message; }
	finally { button.disabled = false; for( const id of [ "close-attachments", "clear-attachments", "attachment-files" ] ) { byId( id ).disabled = false; } state.attachmentLoading = false; controls(); }
} );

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
byId( "export-session" ).addEventListener( "click", () => manageAction( async () => {
	const format = byId( "export-format" ).value;
	const response = await api( sessionPath( "export" ) + "?format=" + encodeURIComponent( format ) + "&redact=" + byId( "export-redact" ).checked );
	const url = URL.createObjectURL( await response.blob() );
	const link = document.createElement( "a" );
	link.href = url;
	link.download = "hermes-" + state.selected + "." + format;
	link.click();
	setTimeout( () => URL.revokeObjectURL( url ), 1000 );
} ) );

elements.form.addEventListener( "submit", sendMessage );
elements.prompt.addEventListener( "input", controls );
elements.prompt.addEventListener( "keydown", ( event ) => {
	if( event.key === "Enter" && !event.shiftKey && !event.isComposing ) {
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
		elements.prompt.value = button.dataset.prompt;
		elements.prompt.focus();
		controls();
	} );
}
document.addEventListener( "keydown", ( event ) => {
	const target = event.target;
	if( event.key.toLowerCase() === "n" && !event.ctrlKey && !event.metaKey && !event.altKey && target instanceof HTMLElement && ![ "INPUT", "TEXTAREA", "SELECT" ].includes( target.tagName ) && !document.querySelector( "dialog[open]" ) && !elements.newButton.disabled ) {
		event.preventDefault();
		elements.newButton.click();
	}
} );

async function start() {
	try {
		const response = await api( "/api/status" );
		const status = await response.json();
		byId( "model-name" ).textContent = status.model;
		const workspaceParts = status.workspace.split( /[\\/]/ ).filter( Boolean );
		byId( "workspace-name" ).textContent = workspaceParts.length ? workspaceParts[ workspaceParts.length - 1 ] : "本地工作空间";
		byId( "workspace-path" ).textContent = status.workspace;
		byId( "workspace-path" ).title = status.workspace;
		byId( "connection-dot" ).classList.add( "connected" );
		byId( "connection-dot" ).title = "已连接本机服务";
		state.ready = !status.shutting_down;
		await refreshSessions();
		const requested = location.hash.slice( 1 );
		if( requested && state.sessions.some( ( session ) => session.id === requested ) ) { await selectSession( requested ); }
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

