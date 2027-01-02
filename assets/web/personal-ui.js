/*
Project Path  ->  AetherIsle :: assets/web/personal-ui.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-19
*/
"use strict";

// 个人入口只调用共享的会话服务。操作对象由点击的行确定，不借用正在聊天的会话 ID。
const personalUI = ( () => {
	const el = id => document.getElementById( id );
	const path = ( id, op ) => "/api/sessions/" + encodeURIComponent( id ) + "/" + op;
	const get = async url => ( await api( url ) ).json();
	const revisionHeaders = () => modelRevision ? { "x-aetherisle-revision": modelRevision } : {};
	const post = async ( url, data, signal, headers = revisionHeaders() ) => ( await api( url, {
		method: "POST", body: JSON.stringify( data ), signal,
		headers,
	} ) ).json();
	function node( tag, text, css ) {
		const item = document.createElement( tag );
		if( text != null ) { item.textContent = text; }
		if( css ) { item.className = css; }
		return item;
	}
	function button( text, run, css = "secondary-button" ) {
		const item = node( "button", text, css );
		item.type = "button";
		item.onclick = run;
		return item;
	}

	let profile = {}, draft = {}, upload = 0;
	function avatar( span, role, source ) {
		span.replaceChildren();
		span.classList.toggle( "portrait", Boolean( source ) );
		if( source ) {
			const image = node( "img" );
			image.alt = "";
			image.src = source;
			span.append( image );
		}
		span.dataset.icon = role === "user" ? "user" : "star";
	}
	function heading( head, role ) {
		if( head.dataset.sender ) {
			head.firstElementChild.dataset.icon = "user";
			head.children[1].textContent = head.dataset.sender;
			return;
		}
		if( role !== "assistant" && role !== "user" ) { return; }
		const key = role === "user" ? "user" : "agent";
		avatar( head.firstElementChild, key, profile[key + "_avatar"] );
		head.children[1].textContent = profile[key] || ( key === "user" ? "我" : "" );
		head.children[1].hidden = !head.children[1].textContent;
	}
	function identity( next ) {
		profile = next;
		assistantName = profile.agent || "";
		avatar( document.querySelector( ".workspace-icon" ), "agent", profile.agent_avatar );
		management.welcome();
		for( const article of elements.messages.querySelectorAll( ".user,.assistant" ) ) {
			const title = article.querySelector( ".message-heading" );
			if( title ) { heading( title, article.classList.contains( "user" ) ? "user" : "assistant" ); }
		}
	}
	function editIdentity() {
		draft = { ...profile };
		upload++;
		el( "save-preferences" ).disabled = false;
		el( "share-names" ).checked = Boolean( draft.share_names );
		for( const role of [ "agent", "user" ] ) {
			const input = el( role + "-file" );
			input.value = "";
			el( role + "-name" ).value = draft[role] || "";
			const show = value => {
				draft[role + "_avatar"] = value || "";
				avatar( el( role + "-preview" ), role, value );
			};
			show( draft[role + "_avatar"] );
			el( role + "-clear" ).onclick = () => { upload++; show( "" ); input.value = ""; el( "save-preferences" ).disabled = false; };
			input.onchange = async () => {
				const file = input.files[0];
				if( !file ) { return; }
				const token = ++upload;
				el( "save-preferences" ).disabled = true;
				el( "preferences-result" ).textContent = "";
				try {
					if( file.size > 8 * 1024 * 1024 || !/^image\/(png|jpeg|webp)$/.test( file.type ) ) { throw Error( "请选择 8 MiB 以内的 JPG、PNG 或 WebP 图片" ); }
					const bitmap = await createImageBitmap( file );
					try {
						if( token !== upload ) { return; }
						const side = Math.min( bitmap.width, bitmap.height ), canvas = node( "canvas" );
						canvas.width = canvas.height = 128;
						canvas.getContext( "2d" ).drawImage( bitmap, ( bitmap.width - side ) / 2, ( bitmap.height - side ) / 2, side, side, 0, 0, 128, 128 );
						show( canvas.toDataURL( "image/jpeg", 0.82 ) );
					} finally { bitmap.close(); }
				} catch( error ) { if( token === upload ) { el( "preferences-result" ).textContent = error.message; } }
				finally { if( token === upload ) { el( "save-preferences" ).disabled = false; } }
			};
		}
	}
	function readIdentity() {
		return { ...draft, agent: el( "agent-name" ).value.trim(), user: el( "user-name" ).value.trim(), share_names: el( "share-names" ).checked };
	}

	// 只记当前列表里的勾选框，过滤掉的会话不会进入下一次批量操作。
	const checks = new Map();
	let searchTimer;
	let generation = 0, menu, working = false, controller;
	const libraryNotice = text => { el( "library-note" ).textContent = text; };
	function selection() {
		const archive = [], restore = [];
		for( const [ id, check ] of checks ) {
			if( !check.checked ) { continue; }
			if( state.archived.has( id ) ) { restore.push( id ); } else { archive.push( id ); }
		}
		return { archive, restore };
	}
	function counts() {
		const { archive, restore } = selection(), total = archive.length + restore.length;
		const all = el( "library-all" );
		all.disabled = working || !checks.size;
		all.checked = total > 0 && total === checks.size;
		all.indeterminate = total > 0 && total < checks.size;
		const visible = state.sessions.filter( row => !panels?.privateToSocial( row.id ) );
		const summary = visible.length + " 条会话 · " + visible.filter( row => state.archived.has( row.id ) ).length + " 已归档";
		el( "library-count" ).textContent = summary + ( checks.size === visible.length ? "" : " · 当前 " + checks.size ) + " · 选中 " + total;
		for( const [ id, label, count ] of [ [ "batch-archive", "归档所选", archive.length ], [ "batch-restore", "恢复所选", restore.length ] ] ) {
			el( id ).disabled = working || !count;
			el( id ).textContent = count ? label + " (" + count + ")" : label;
		}
	}
	function resetList() {
		clearTimeout( searchTimer );
		checks.clear();
		el( "library-list" ).replaceChildren();
		counts();
	}
	async function libraryList() {
		const version = ++generation, scope = el( "library-scope" ).value, query = el( "library-query" ).value.trim();
		const list = el( "library-list" );
		resetList();
		let rows = state.sessions;
		try {
			if( query ) { rows = await post( "/api/sessions/search", { query, limit: 200 } ); }
			if( version !== generation ) { return; }
			const children = new Set( state.links.map( link => link.child ) );
			for( const session of rows ) {
				if( panels?.privateToSocial( session.id ) ) { continue; }
				const archived = state.archived.has( session.id );
				if( ( scope === "active" && archived ) || ( scope === "archive" && !archived ) || ( scope === "branch" && !children.has( session.id ) ) ) { continue; }
				const line = node( "div", null, "library-line" ), check = node( "input" );
				check.type = "checkbox";
				check.setAttribute( "aria-label", "选择 " + session.title );
				check.onchange = counts;
				checks.set( session.id, check );
				const item = button( "", () => go( session.id ), "library-open" );
				const meta = [ archived ? "已归档" : "", children.has( session.id ) ? "分支" : "", session.message_count != null ? session.message_count + " 条消息" : "", displayDate( session.updated_at ) ];
				item.append( node( "strong", session.title ), node( "small", meta.filter( Boolean ).join( " · " ) ) );
				line.append( check, item, more( session ) );
				line.oncontextmenu = event => { event.preventDefault(); actions( session, line.lastElementChild, event ); };
				list.append( line );
			}
			counts();
			if( !list.childElementCount ) { list.append( node( "p", query || state.sessions.length ? "没有匹配的会话" : "暂无会话，可导入已有记录。" ) ); }
			if( query && rows.length === 200 ) { list.append( node( "p", "已检索最近 200 条匹配结果，请细化关键词。" ) ); }
		} catch( error ) { if( version === generation ) { libraryNotice( error.message ); } return false; }
	}
	function library() {
		if( !management.show( "library" ) ) { return; }
		libraryNotice( "" );
		libraryList();
		el( "library-query" ).focus();
	}
	async function refresh() {
		await refreshSessions();
		if( !el( "library" ).hidden ) { return libraryList(); }
	}
	function closeLists() {
		hideMenu();
		management.leave();
		for( const dialog of [ el( "session-action" ), elements.sessionsDialog ] ) { if( dialog.open ) { dialog.close(); } }
	}
	async function go( id ) {
		closeLists();
		try { await selectSession( id, true ); } catch( error ) { showError( error ); }
	}
	// 批量操作逐条回报结果。部分失败也重新读库，不声称整批成功。
	async function batch( archived ) {
		const { archive, restore } = selection();
		const ids = archived ? archive : restore;
		if( working || !ids.length ) { return; }
		working = true;
		el( "library" ).inert = true;
		const failed = new Set();
		let failure = "";
		try {
			for( const id of ids ) {
				try { await post( path( id, "archive" ), { archived } ); }
				catch( error ) { failed.add( id ); failure = error.message; }
			}
			if( await refresh() === false ) { return; }
			// 请求可能在服务端成功后才断线，重新读库后只选回仍需处理的记录。
			for( const id of failed ) {
				const check = checks.get( id );
				if( check && state.archived.has( id ) !== archived ) { check.checked = true; }
			}
			libraryNotice( ( archived ? "归档" : "恢复" ) + "完成 " + ( ids.length - failed.size ) + " / " + ids.length + ( failure ? " · " + failure : "" ) );
		} catch( error ) { resetList(); libraryNotice( "请刷新列表核对结果。" + error.message ); }
		finally { working = false; el( "library" ).inert = false; counts(); }
	}
	async function importFile( file ) {
		if( !file || working ) { return; }
		working = true;
		el( "library-import" ).disabled = true;
		try {
			if( file.size > 64 * 1024 * 1024 ) { throw Error( "导入文件不能超过 64 MiB" ); }
			const archive = JSON.parse( await file.text() );
			const entry = await post( "/api/sessions/import", { archive } );
			await refresh();
			libraryNotice( "已导入为独立会话「" + entry.title + "」。继续发送前请核对历史和附件来源。" );
		} catch( error ) { libraryNotice( error.message ); }
		finally { working = false; el( "library-import" ).disabled = false; counts(); }
	}
	function hideUsage() {
		el( "usage-dialog" ).hidden = true;
		el( "session-usage" ).setAttribute( "aria-expanded", "false" );
	}
	function hideMenu( restore = false ) {
		if( !menu ) { return; }
		const { anchor, popup } = menu;
		menu = null;
		anchor.setAttribute( "aria-expanded", "false" );
		popup.remove();
		if( restore && anchor.isConnected ) { anchor.focus( { preventScroll: true } ); }
	}
	function row( session, item ) {
		const line = node( "div", null, "session-line" );
		line.append( item, more( session ) );
		line.oncontextmenu = event => { event.preventDefault(); actions( session, line.lastElementChild, event ); };
		return line;
	}
	function more( session ) {
		const trigger = button( "", () => actions( session, trigger ), "session-more" );
		trigger.dataset.icon = "more";
		trigger.setAttribute( "aria-label", "操作会话 " + session.title );
		trigger.setAttribute( "aria-haspopup", "menu" );
		trigger.setAttribute( "aria-expanded", "false" );
		return trigger;
	}
	// 会话和档案菜单共用固定的图标位置，切换语言或字号时不靠字形对齐。
	const operationIcons = {
		"重命名": "rename", "分支": "branch", "导出": "export", "上下文": "context",
		"待发队列": "queue", "历史版本": "history", "复制会话 ID": "copy",
	};
	const operations = Object.keys( operationIcons );
	const menuIcons = { ...operationIcons, "归档": "archive", "恢复": "restore", "档案设置": "settings",
		"在上方插入": "plus", "在下方插入": "plus", "编辑段落": "rename", "移除段落": "close", "插件设置": "plugin",
		"切换到此档案": "switch", "复制档案名称": "copy", "复制档案 ID": "copy" };
	function available() {
		return state.ready && !busy() && !working && !state.loading && !state.managing &&
			!state.attachmentLoading && !state.closing && !submitting && !queuePosting;
	}
	function chatReady() {
		return available() && conversationVisible() &&
			![ ...document.querySelectorAll( "dialog" ) ].some( dialog => dialog.open || dialog.hasAttribute( "open" ) );
	}
	// 输入区只能操作当前会话。归档和恢复必须从绑定具体会话的菜单选择。
	function sessionCommand( op, through ) {
		if( !operations.includes( op ) || !state.selected || !chatReady() || el( "current-actions" ).disabled ) { return false; }
		const session = state.sessions.find( item => item.id === state.selected );
		if( !session ) { return false; }
		if( state.archived.has( session.id ) && op !== "导出" && op !== "复制会话 ID" ) {
			notice( "请先从会话菜单恢复已归档的会话。", true );
			return false;
		}
		hideMenu();
		hideUsage();
		action( session, op, through );
		return true;
	}
	function branch( article, index ) {
		const id = state.selected;
		const item = button( "从此处分支", () => {
			if( id === state.selected ) { sessionCommand( "分支", index ); }
		}, "message-branch" );
		item.dataset.icon = "branch";
		item.title = "复制此条之前的记录，原会话保持不变";
		article.querySelector( ".message-heading" ).append( item );
	}
	function actions( session, anchor, event ) {
		if( !session || !available() || anchor.disabled ) { return; }
		const archived = state.archived.has( session.id );
		const ops = [ ...operations, archived ? "恢复" : "归档" ];
		openMenu( anchor, ops.map( op => [ op, () => {
			// 打开菜单后可能发生刷新或切换，不能把旧菜单的操作转给另一条会话。
			if( !available() || !anchor.isConnected || anchor.disabled || archived !== state.archived.has( session.id ) ) { return; }
			if( anchor.id === "current-actions" && ( session.id !== state.selected || !chatReady() ) ) { return; }
			action( session, op );
		} ] ), event );
	}
	function openMenu( anchor, entries, event ) {
		hideMenu();
		hideUsage();
		if( !entries.length ) { return; }
		const popup = node( "div", null, "session-popup" );
		menu = { popup, anchor, index: 0 };
		anchor.setAttribute( "aria-haspopup", "menu" );
		anchor.setAttribute( "aria-expanded", "true" );
		popup.setAttribute( "role", "menu" );
		popup.setAttribute( "aria-label", anchor.getAttribute( "aria-label" ) || anchor.textContent );
		for( const [ label, run ] of entries ) {
			// 先还原焦点，随后打开的模态框会自行接管并在关闭时归还焦点。
			const item = button( label, () => {
				if( menu?.popup !== popup ) { return; }
				hideMenu( true );
				run();
			} );
			item.setAttribute( "role", "menuitem" );
			if( menuIcons[label] ) { item.dataset.icon = menuIcons[label]; }
			item.tabIndex = -1;
			popup.append( item );
		}
		( anchor.closest( "dialog" ) || document.body ).append( popup );
		const bounds = anchor.getBoundingClientRect();
		const pointer = event?.clientX || event?.clientY;
		popup.style.left = Math.max( 8, Math.min( window.innerWidth - popup.offsetWidth - 8, pointer ? event.clientX : bounds.right - popup.offsetWidth ) ) + "px";
		popup.style.top = Math.max( 8, Math.min( window.innerHeight - popup.offsetHeight - 8, pointer ? event.clientY : bounds.bottom + 4 ) ) + "px";
		popup.firstElementChild.focus();
	}

	// 弹出的编辑框始终绑定打开时的会话，过期响应不能改写后来打开的内容。
	let actionVersion = 0;
	async function action( session, op, through ) {
		const dialog = el( "session-action" ), body = el( "action-body" ), note = el( "action-note" );
		const version = ++actionVersion;
		const id = session.id, url = suffix => path( id, suffix );
		if( op === "复制会话 ID" ) {
			try {
				await navigator.clipboard.writeText( id );
				if( version === actionVersion ) {
					if( !el( "library" ).hidden ) { libraryNotice( "已复制会话 ID" ); }
					else { notice( "已复制会话 ID", true ); }
				}
				return;
			} catch {
				// 剪贴板不可用时只在操作框展示原始 ID，不写入聊天草稿。
				if( version !== actionVersion ) { return; }
			}
		}
		if( op === "归档" || op === "恢复" ) {
			if( working ) { return; }
			working = true;
			try {
				await post( url( "archive" ), { archived: op === "归档" } );
				await refresh();
			} catch( error ) {
				if( !el( "library" ).hidden ) { libraryNotice( error.message ); } else { showError( error ); }
			} finally { working = false; counts(); }
			return;
		}
		const stale = () => version !== actionVersion || !dialog.open;
		el( "action-title" ).textContent = op + " · " + session.title;
		body.replaceChildren();
		note.textContent = "";
		if( !dialog.open ) { dialog.showModal(); }
		const add = ( text, fn, css ) => {
			const trigger = button( text, async () => {
				if( working || stale() ) { return; }
				working = true;
				body.inert = true;
				note.textContent = "处理中…";
				try { await fn(); }
				catch( error ) { if( !stale() ) { note.textContent = error.message; } }
				finally { working = false; body.inert = false; counts(); }
			}, css );
			body.append( trigger );
			return trigger;
		};
		const input = ( text, name ) => {
			const box = node( "input" );
			box.setAttribute( "aria-label", name );
			box.value = text;
			body.append( box );
			return box;
		};
		try {
			if( op === "复制会话 ID" ) {
				const box = input( id, "会话 ID" );
				box.readOnly = true;
				note.textContent = "无法访问剪贴板，请手动复制会话 ID。";
				box.focus();
				box.select?.();
			} else if( op === "重命名" || op === "分支" ) {
				const fork = op === "分支";
				const box = input( fork ? session.title.slice( 0, 110 ) + " · 分支" : session.title, "会话标题" );
				box.maxLength = 120;
				let select;
				if( fork ) {
					const data = await get( url( "messages" ) );
					if( stale() ) { return; }
					select = node( "select" );
					select.setAttribute( "aria-label", "分支位置" );
					const end = data.messages.length;
					for( let i = 0; i <= end; i++ ) {
						if( i !== end && ![ "user", "user_rich" ].includes( data.messages[i].role ) ) { continue; }
						const option = node( "option", i === end ? "会话末尾" : "第 " + ( i + 1 ) + " 条之前 · " + data.messages[i].content.slice( 0, 28 ) );
						option.value = String( i );
						option.selected = i === ( through ?? end );
						select.append( option );
					}
					body.append( select, node( "p", "复制所选位置之前的消息。原记录和费用归属保持不变。" ) );
				}
				const save = add( fork ? "创建分支" : "保存名称", async () => {
					const title = box.value.trim();
					if( !title ) { throw Error( "请填写标题" ); }
					const result = await post( url( fork ? "fork" : "rename" ), fork ? { title, through: Number( select.value ) } : { title } );
					if( !fork && state.selected === id ) { elements.title.textContent = title; }
					await refresh();
					dialog.close();
					if( fork && state.selected === id && el( "library" ).hidden ) { await go( result.id ); }
					else if( fork ) { libraryNotice( "已创建分支" ); }
				}, "primary-button" );
				if( fork ) {
					for( const link of state.links ) {
						if( link.child !== id && link.parent !== id ) { continue; }
						const target = link.child === id ? link.parent : link.child;
						const other = state.sessions.find( item => item.id === target );
						if( other ) { body.append( button( ( link.child === id ? "来源 · " : "后续 · " ) + other.title, () => go( target ) ) ); }
					}
				}
				box.onkeydown = e => { if( e.key === "Enter" && !e.repeat && !e.isComposing && e.keyCode !== 229 ) { save.click(); } };
				box.focus();
				box.select?.();
			} else if( op === "导出" ) {
				const check = node( "input" ), label = node( "label", null, "preference-option" );
				check.type = "checkbox";
				check.checked = true;
				label.append( check, node( "span", "隐藏密钥并省略附件原文" ) );
				body.append( label, node( "p", "需要完整备份时，请关闭脱敏并妥善保管原始 JSON。文本和网页用于阅读。" ) );
				for( const [ format, title ] of [ [ "json", "JSON 记录" ], [ "md", "Markdown" ], [ "html", "离线网页" ] ] ) {
					add( title, async () => { await exportChat( id, format, check.checked ); dialog.close(); } );
				}
			} else if( op === "上下文" ) {
				// 压缩沿用打开预览时的档案版本和目标会话选型，不能借用聊天区的版本。
				const revision = modelRevision, headers = revisionHeaders();
				const current = id === state.selected;
				const fallback = current ? state.selection?.version : null;
				const data = await get( url( "context" ) );
				if( stale() ) { return; }
				body.append( node( "p", data.messages + " 条消息 · 原文约 " + data.raw_estimated_tokens + " token · " + data.tool_count + " 个工具" ),
					node( "p", "当前配置预览，不含未发出的草稿。估算未扣除摘要覆盖部分。" ), node( "strong", "本轮系统提示" ),
					node( "pre", data.system_messages.map( m => m.content ).join( "\n" ) || "无" ) );
				if( data.checkpoint ) { body.append( node( "strong", "已保存摘要" ), node( "pre", data.checkpoint.summary ) ); }
				const selectionVersion = data.selection_version === undefined ? fallback : data.selection_version;
				if( selectionVersion ) { headers["x-aetherisle-selection"] = selectionVersion; }
				const available = data.model_id === undefined ? modelSelected : data.model_id && ( !current || modelSelected );
				if( data.budget && available ) {
					body.append( node( "p", "输入预算 " + data.budget + " · 触发阈值 " + data.trigger + "。手动压缩可能额外调用此会话的模型，保留全部原文。" ) );
					add( data.model_id ? "使用 " + data.model_id + " 压缩" : "使用当前模型压缩", async () => {
						if( revision !== modelRevision ) { throw Error( "档案已更新，请重新打开上下文。" ); }
						controller = new AbortController();
						try {
							const result = await post( url( "compact" ), {}, controller.signal, headers );
							if( stale() ) { return; }
							await action( session, op );
							if( version + 1 !== actionVersion || !dialog.open ) { return; }
							note.textContent = result.checkpoint?.source_digest !== data.checkpoint?.source_digest ? "摘要已保存" : "没有新的可压缩历史";
							if( id === state.selected ) { refreshUsage(); }
						} finally { controller = null; }
					} );
				} else { body.append( node( "p", "要压缩，请连接模型并在「模型参数」中启用上下文压缩。" ) ); }
			} else if( op === "历史版本" ) {
				const revisions = await get( url( "revisions" ) );
				if( stale() ) { return; }
				body.append( node( "p", "回退会先保存原版本。恢复版本会创建独立会话，不覆盖当前记录。模型费用不会撤销。" ) );
				add( "回退最后一轮…", async () => {
					body.replaceChildren( node( "p", "确认把最后一轮从当前历史移到历史版本？" ) );
					note.textContent = "";
					add( "确认回退一轮", async () => {
						await post( url( "undo" ), { turns: 1 } );
						await refresh();
						if( id === state.selected ) { await selectSession( id ); }
						await action( session, op );
					} );
				} );
				for( const rev of revisions ) {
					add( "恢复为副本 · " + displayDate( rev.created_at ) + " · " + rev.message_count + " 条消息", async () => {
						await post( url( "revisions/" + encodeURIComponent( rev.id ) + "/restore" ), { title: session.title.slice( 0, 110 ) + " · 恢复" } );
						await refresh();
						note.textContent = "已恢复到新会话";
					} );
				}
			} else if( op === "待发队列" ) {
				const entries = await get( url( "queue" ) );
				if( stale() ) { return; }
				body.append( node( "p", entries.length ? "保存只更新文字。发送时使用此会话的模型。" : "没有待发消息。回复生成时可以选择「稍后发送」或「追加要求」。" ) );
				// 编辑待发文字不调用模型。仅发送需要切换并确认目标会话。
				const canSend = id === state.selected && modelSelected;
				const edits = [];
				if( entries.length && id !== state.selected ) {
					add( "切换到此会话确认发送", async () => {
						if( edits.some( ({ box, entry }) => box.value !== entry.text ) ) { throw Error( "请先保存修改" ); }
						await go( id );
						if( id === state.selected ) { await action( session, op ); }
					} );
				} else if( entries.length && !canSend ) { body.append( node( "p", "请先选择可用模型再发送。" ) ); }
				for( const [index,entry] of entries.entries() ) {
					const prefix = url( "queue/" + encodeURIComponent( entry.id ) + "/" );
					const change = async ( name, payload ) => { await post( prefix + name, payload ); await action( session, op ); };
					body.append( node( "strong", ( index + 1 ) + ( entry.mode === "steer" ? " · 追加要求" : " · 排队" ) + ( entry.has_attachments ? " · 含附件" : "" ) ) );
					const box = node( "textarea" );
					box.value = entry.text;
					edits.push( { box, entry } );
					box.setAttribute( "aria-label", "待发正文" );
					body.append( box );
					const buttons = node( "div", null, "library-actions" );
					buttons.append( add( "保存", () => change( "edit", { text: box.value, expected_text: entry.text } ) ) );
					if( index ) { buttons.append( add( "上移", () => change( "move", { position: index } ) ) ); }
					buttons.append( add( "移除", () => change( "remove", {} ) ) );
					if( canSend ) { buttons.append( add( "发送", async () => {
						if( box.value !== entry.text ) { throw Error( "请先保存修改" ); }
						if( state.selected !== id || !modelSelected ) { throw Error( "请重新确认会话和模型。" ); }
						closeLists();
						queuedSessions.delete( id );
						await sendMessage( { preventDefault() {} }, entry );
					} ) ); }
					body.append( buttons );
				}
			}
		} catch( error ) {
			if( !stale() ) { note.textContent = error.message; }
		}
	}
	function menuKey( event ) {
		const { key } = event;
		if( key === "Escape" || key === "Tab" ) {
			if( key === "Escape" ) { event.preventDefault(); }
			hideMenu( true );
			return;
		}
		if( event.ctrlKey || event.altKey || event.metaKey || event.shiftKey ) { return; }
		const items = menu.popup.children, count = items.length;
		const focused = [ ...items ].indexOf( event.target );
		const index = focused < 0 ? menu.index : focused;
		if( key === "ArrowDown" ) { menu.index = ( index + 1 ) % count; }
		else if( key === "ArrowUp" ) { menu.index = ( index + count - 1 ) % count; }
		else if( key === "Home" ) { menu.index = 0; }
		else if( key === "End" ) { menu.index = count - 1; }
		else if( key === "Enter" || key === " " ) {
			event.preventDefault();
			if( !event.repeat ) { items[index].click(); }
			return;
		} else { return; }
		event.preventDefault();
		items[menu.index].focus();
	}
	function chatKey( event ) {
		if( event.defaultPrevented || event.isComposing || event.keyCode === 229 || event.getModifierState?.( "AltGraph" ) ) { return; }
		if( menu ) { menuKey( event ); return; }
		if( !el( "usage-dialog" ).hidden ) {
			if( event.key === "Escape" ) { event.preventDefault(); hideUsage(); el( "session-usage" ).focus(); }
			return;
		}
		if( event.repeat || event.metaKey || el( "composer-menu" )?.hidden === false ) { return; }
		if( !event.ctrlKey ) {
			if( !event.altKey && !event.shiftKey && ( event.key === "ArrowDown" || event.key === "ArrowUp" ) && event.target.matches?.( "button.session-more" ) ) {
				event.preventDefault();
				event.target.click();
				if( menu && event.key === "ArrowUp" ) { menuKey( event ); }
			}
			return;
		}
		const key = event.key.toLowerCase();
		const alt = event.altKey && !event.shiftKey;
		const fork = event.shiftKey && !event.altKey && key === "f";
		if( !fork && !( alt && ( key === "g" || key === "n" ) ) ) { return; }
		if( !chatReady() ) { return; }
		if( event.target !== elements.prompt && event.target.closest?.( "input, textarea, select, [contenteditable]" ) ) { return; }
		if( key === "n" ) {
			if( elements.newButton.disabled || !el( "draft-warning" ).hidden ) { return; }
			event.preventDefault();
			// 沿用按钮的草稿保存和冲突检查。已在新会话时只聚焦，不重载草稿。
			if( state.selected ) { elements.newButton.click(); } else { elements.prompt.focus(); }
		} else if( sessionCommand( fork ? "分支" : "重命名" ) ) { event.preventDefault(); }
	}
	function init() {
		// 桌面外壳没有浏览器导航，文本选择和输入框仍保留系统编辑菜单。
		document.addEventListener( "contextmenu", event => {
			if( desktop && !event.target.closest( "input, textarea, [contenteditable], a" ) && !window.getSelection?.()?.toString() ) {
				event.preventDefault();
			}
		} );
		const current = button( "", () => actions( state.sessions.find( s => s.id === state.selected ), current ), "session-more" );
		current.id = "current-actions";
		current.dataset.icon = "more";
		current.setAttribute( "aria-label", "当前会话操作" );
		current.setAttribute( "aria-haspopup", "menu" );
		current.setAttribute( "aria-expanded", "false" );
		elements.newButton.setAttribute( "aria-keyshortcuts", "N Control+Alt+N" );
		document.querySelector( ".topbar" ).append( current );
		const usage = el( "usage-dialog" );
		el( "session-usage" ).onclick = () => {
			hideMenu();
			usage.hidden = !usage.hidden;
			el( "session-usage" ).setAttribute( "aria-expanded", String( !usage.hidden ) );
		};
		usage.querySelector( ".close-dialog" ).onclick = hideUsage;
		document.addEventListener( "pointerdown", event => {
			if( !menu?.popup.contains( event.target ) ) { hideMenu(); }
			if( !usage.contains( event.target ) && !el( "session-usage" ).contains( event.target ) ) { hideUsage(); }
		} );
		document.addEventListener( "focusin", event => {
			if( menu && !menu.popup.contains( event.target ) ) { hideMenu(); }
		} );
		document.addEventListener( "keydown", chatKey );
		const dialog = el( "session-action" );
		dialog.querySelector( ".close-dialog" ).onclick = () => { if( !working || controller ) { controller?.abort(); dialog.close(); } };
		dialog.oncancel = e => { if( working && !controller ) { e.preventDefault(); } else { controller?.abort(); } };
		el( "profile-usage-toggle" ).onclick = () => profileUsage( el( "profile-usage-panel" ).hidden );
		el( "library-refresh" ).onclick = async () => {
			libraryNotice( "" );
			if( !el( "profile-usage-panel" ).hidden ) { profileUsage( true ); }
			try { await refresh(); } catch( error ) { libraryNotice( error.message ); }
		};
		el( "library-scope" ).onchange = libraryList;
		el( "library-all" ).onchange = event => {
			for( const check of checks.values() ) { check.checked = event.target.checked; }
			counts();
		};
		el( "library-query" ).oninput = () => {
			// 输入时立即撤销旧选择，避免在等待新搜索的间隙提交上一批。
			generation++;
			resetList();
			libraryNotice( "" );
			searchTimer = setTimeout( libraryList, 220 );
		};
		el( "batch-archive" ).onclick = () => batch( true );
		el( "batch-restore" ).onclick = () => batch( false );
		el( "library-import" ).onclick = () => el( "library-file" ).click();
		el( "library-file" ).onchange = async event => {
			await importFile( event.target.files[0] );
			event.target.value = "";
		};
	}
	return { init, heading, identity, editIdentity, readIdentity, row, library, openMenu, hideMenu, hideUsage, branch, sessionCommand };
} )();
