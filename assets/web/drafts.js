/*
Project Path  ->  AetherIsle :: assets/web/drafts.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-27
*/
"use strict";

// 档案由服务端隔离。页面只保存当前输入框的快照，切换前写完、回来时重读。
// 不把未发内容放进浏览器本地存储，也不在恢复时重放任何发送请求。
function createDrafts() {
	const field = elements.prompt;
	const label = byId( "save-state" );
	const warning = byId( "draft-warning" );
	const copy = byId( "draft-copy" );
	const keys = new Set();
	let saved = { revision: null, text: "", attachments: state.attachments };
	let timer, writing, failed, dirtySince = 0;
	let desktopPending = false;
	const key = id => id || "new";
	const path = id => "/api/personal/drafts/" + encodeURIComponent( key( id ) );
	const dirty = () => field.value !== saved.text || state.attachments !== saved.attachments;
	const content = () => Boolean( field.value || state.attachments.length );

	function mark( id, hasDraft ) {
		const slot = key( id );
		if( keys.has( slot ) === hasDraft ) { return; }
		if( hasDraft ) { keys.add( slot ); } else { keys.delete( slot ); }
		if( !id ) { byId( "new-draft" ).hidden = !hasDraft; return; }
		for( const list of [ elements.list, elements.mobileList ] ) {
			for( const badge of list.querySelectorAll( ".draft-badge" ) ) {
				if( badge.dataset.session === id ) { badge.hidden = !hasDraft; }
			}
		}
	}

	function list( slots ) {
		if( !slots ) { return; }
		keys.clear();
		for( const slot of slots ) { keys.add( slot ); }
		byId( "new-draft" ).hidden = !keys.has( "new" );
	}

	function badge( id, title ) {
		const tag = document.createElement( "span" );
		tag.className = "draft-badge";
		tag.textContent = "草稿";
		tag.dataset.session = id;
		tag.hidden = !keys.has( id );
		title.prepend( tag );
	}

	function status() {
		const pending = Boolean( writing || dirty() || state.attachmentLoading );
		if( desktop && !state.closing && desktopPending !== pending ) {
			desktopPending = pending;
			window.ipc.postMessage( pending ? "draft-pending" : "draft-stored" );
		}
		label.textContent = failed ? "草稿未保存" : pending ? "保存中…" : saved.revision ? "草稿已保存" : state.selected ? "本机会话" : "";
		label.title = "文字和附件保存在当前档案的本机数据库中";
		warning.hidden = !failed;
		if( failed ) {
			byId( "draft-error" ).textContent = failed.message;
			copy.hidden = failed.status !== 409;
			byId( "draft-retry" ).hidden = failed.status === 409;
			byId( "draft-retry" ).textContent = saved.error && !dirty() ? "重试读取" : "重试保存";
			copy.textContent = content() ? "另存为新会话" : "查看最新草稿";
		}
	}

	// 连续输入合并写入。只在增删附件时传输原件，写入期间再次编辑则串行补写。
	async function write() {
		while( dirty() ) {
			const text = field.value, attachments = state.attachments;
			const body = { text, revision: saved.revision };
			if( attachments !== saved.attachments ) { body.attachments = attachments; }
			const data = JSON.stringify( body );
			const result = await ( await api( path( state.selected ), { method: "POST", body: data, keepalive: data.length < 15000 } ) ).json();
			saved = { text, attachments, revision: result.revision };
			mark( state.selected, Boolean( result.revision ) );
		}
	}

	async function flush() {
		clearTimeout( timer );
		dirtySince = 0;
		if( writing ) { return writing; }
		if( !dirty() ) { status(); return; }
		writing = write().then( () => { failed = null; }, error => { failed = error; throw error; } ).finally( () => {
			writing = null;
			status();
		} );
		return writing;
	}

	function background() {
		// flush 已记录失败和恢复入口。若编辑器暂时隐藏，主面板也要能看到错误。
		flush().catch( error => {
			if( panels?.onBoard() ) { showError( error ); }
			else { status(); }
		} );
	}
	function changed( files = false ) {
		clearTimeout( timer );
		status();
		if( !dirty() && !writing ) { if( failed?.status !== 409 ) { failed = saved.error; } status(); return; }
		if( failed?.status === 409 ) { return; }
		dirtySince ||= Date.now();
		if( files || Date.now() - dirtySince > 1800 ) { background(); }
		else { timer = setTimeout( background, 350 ); }
	}

	async function read( id ) {
		if( state.ready ) { await flush(); }
		try { return await ( await api( path( id ) ) ).json(); }
		catch( error ) {
			// 某份草稿损坏不应阻断历史浏览。旧记录仍有版本号，不能被空白页覆盖。
			return { revision: null, text: "", attachments: [], error };
		}
	}

	function restore( id, record ) {
		saved = record;
		failed = record.error;
		field.value = saved.text;
		state.attachments = saved.attachments;
		if( !saved.error ) { mark( id, Boolean( saved.revision ) ); }
		byId( "attachment-files" ).value = "";
		updateAttachmentSummary();
		resizePrompt();
		status();
	}

	// 只有服务端已把原草稿和消息放在同一事务中提交后才清空输入框。
	function accepted() {
		mark( state.selected, false );
		saved = { revision: null, text: "", attachments: state.attachments };
		failed = null;
		status();
	}

	async function submit() {
		if( failed?.status === 409 ) { throw failed; }
		await flush();
		if( !saved.revision || !content() ) { throw Error( "没有可以发送的草稿。" ); }
		return { text: "", draft: saved.revision };
	}

	async function checkConflict() {
		const id = state.selected, original = saved;
		try {
			const latest = await ( await api( path( id ) ) ).json();
			if( state.selected === id && saved === original && latest.revision !== saved.revision ) {
				failed = Object.assign( Error( "另一窗口已更改或发送这份草稿。本页内容仍保留。" ), { status: 409 } );
				status();
			}
		} catch( error ) { if( saved === original ) { failed = error; status(); } }
	}
	byId( "draft-retry" ).onclick = async () => {
		if( !saved.error || dirty() ) { background(); return; }
		const id = state.selected, original = saved;
		try {
			const latest = await ( await api( path( id ) ) ).json();
			if( state.selected === id && original === saved && !dirty() ) { restore( id, latest ); }
		} catch( error ) { failed = error; status(); }
	};
	copy.onclick = async () => {
		if( busy() || state.loading || state.managing || state.attachmentLoading ) { return; }
		state.loading = true;
		controls();
		try {
			if( content() ) {
				// 不允许用旧页覆盖另一窗口。保留两份，由用户自行决定继续哪一份。
				await createSession( "草稿副本", true );
				await flush();
				notice( "已另存为独立会话，原会话未改动。", true );
			} else {
				restore( state.selected, await ( await api( path( state.selected ) ) ).json() );
			}
		} catch( error ) { showError( error ); }
		finally { state.loading = false; controls(); }
	};
	field.addEventListener( "input", () => changed() );
	if( desktop ) {
		// 宿主在有待写内容时才询问页面。先等附件读取完，再让本机服务退出。
		window.aetherisleBeforeClose = async () => {
			state.closing = true;
			controls();
			try {
				await state.attachmentRead;
				await flush();
				window.ipc.postMessage( "close-ready" );
			} catch( error ) {
				state.closing = false;
				controls();
				window.ipc.postMessage( "close-blocked" );
			}
		};
	}
	window.addEventListener( "pagehide", background );
	document.addEventListener( "visibilitychange", () => { if( document.hidden ) { background(); } } );
	window.addEventListener( "beforeunload", event => {
		if( dirty() || writing || state.attachmentLoading ) { background(); event.preventDefault(); event.returnValue = true; }
	} );
	return {
		list, badge, status, read, restore, changed, flush, accepted, submit, checkConflict,
		revision: () => saved.revision,
		created( duplicate ) {
			if( duplicate ) { saved = { text: "", revision: null, attachments: [] }; failed = null; }
			else { mark( null, false ); }
			status();
		},
	};
}
