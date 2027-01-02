/*
Project Path  ->  AetherIsle :: assets/web/profile-prompts.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-31
*/
"use strict";

/* 页面只编辑顺序，哪些段落真正进入上下文由运行时统一判断。 */
function bindProfilePrompts( info, apply ) {
	const el = byId, list = el( "prompt-list" ), core = el( "core-prompt" ), editor = el( "core-card" );
	const form = el( "preferences-form" ), result = el( "preferences-result" ), save = el( "save-preferences" );
	const edit = el( "prompt-edit" ), preview = el( "prompt-preview" );
	const states = { loading: "正在读取", active: "启用", off: "已关闭", empty: "内容为空", private: "未共享称呼", inactive: "插件未启用", missing: "插件不可用", budget: "超出插件提示额度" };
	const source = { core: "核心提示", names: "共享称呼", plugin: "插件", custom: "自定义" };
	let order, details = [], generation = 0, draft = false;
	function node( tag, text ) {
		const element = document.createElement( tag );
		if( text ) { element.textContent = text; }
		return element;
	}
	function dirty() {
		draft = true;
		form.dataset.dirty = "true";
		el( "undo-preferences" ).hidden = false;
		result.textContent = "尚未保存";
	}
	function settings() {
		const { plain, ctrl_enter } = info.preferences;
		return { plain, ctrl_enter, core_prompt: core.value, identity: personalUI.readIdentity(), prompt_order: order };
	}
	function tool( title, icon, run ) {
		const btn = node( "button" );
		btn.type = "button";
		btn.title = title;
		btn.dataset.icon = icon;
		btn.setAttribute( "aria-label", title );
		btn.onclick = run;
		return btn;
	}
	// 按钮尽量跟着鼠标走，遇到列表边界时由滚动容器自动限位。
	function move( index, offset, jump ) {
		const target = jump ? ( offset < 0 ? 0 : order.length - 1 ) : index + offset;
		if( target === index || target < 0 || target >= order.length ) { return; }
		const scroller = el( "preference-fields" ), selector = offset < 0 ? "[data-icon=up]" : "[data-icon=down]";
		const previous = list.children[index].querySelector( selector ).getBoundingClientRect().top;
		order.splice( target, 0, order.splice( index, 1 )[0] );
		changed();
		const row = list.children[target], button = row.querySelector( selector );
		const focus = button.disabled ? row.querySelector( "[data-icon=more]" ) : button;
		focus.focus( { preventScroll: true } );
		scroller.scrollTop += button.getBoundingClientRect().top - previous;
		// 到达首尾时，若整段放得下，就连正文一起露出来。
		const anchor = row.offsetHeight <= scroller.clientHeight ? row : focus;
		anchor.scrollIntoView?.( { block: "nearest", inline: "nearest", behavior: "instant" } );
	}
	const notice = el( "prompt-notice" ), requirement = "开启注入需要同时开启插件。";
	let hideNotice;
	function showRequirement() {
		clearTimeout( hideNotice );
		notice.hidden = false;
		notice.textContent = requirement;
		hideNotice = setTimeout( () => { notice.hidden = true; }, 3000 );
	}
	function insert( index, replace = false ) {
		const item = replace ? order[index] : null;
		const title = el( "prompt-title" ), text = el( "prompt-text" ), note = el( "prompt-edit-result" );
		title.value = item?.name || "";
		text.value = item?.text || "";
		note.textContent = "";
		el( "prompt-edit-title" ).textContent = replace ? "编辑段落" : "插入提示词";
		el( "prompt-accept" ).textContent = replace ? "应用" : "插入";
		el( "prompt-edit-form" ).onsubmit = event => {
			event.preventDefault();
			const name = title.value.trim();
			if( !name || !text.value.trim() ) { note.textContent = "请填写段落名称和内容"; return; }
			const total = order.reduce( ( n, entry ) => n + ( entry === item ? 0 : entry.text?.length || 0 ), text.value.length );
			if( total > 32768 ) { note.textContent = "自定义提示合计最多 32768 个字符"; return; }
			order.splice( index, replace ? 1 : 0, { kind: "custom", name, text: text.value, enabled: item?.enabled ?? true } );
			edit.close();
			changed( index );
		};
		edit.showModal();
		title.focus();
	}
	function menu( anchor, index, event ) {
		if( event?.target?.closest( "textarea,input" ) ) { return; }
		event?.preventDefault();
		const entries = [ [ "在上方插入", () => insert( index ) ], [ "在下方插入", () => insert( index + 1 ) ] ];
		if( order[index].kind === "custom" ) {
			entries.push( [ "编辑段落", () => insert( index, true ) ], [ "移除段落", () => {
				const removed = order.splice( index, 1 )[0];
				changed();
				const undo = node( "button", "撤销移除" );
				undo.type = "button";
				undo.onclick = () => { order.splice( index, 0, removed ); changed( index ); };
				result.replaceChildren( undo );
			} ] );
		}
		if( order[index].kind === "plugin" ) { entries.push( [ "插件设置", () => management.pluginSettings( order[index].name ) ] ); }
		personalUI.openMenu( anchor, entries, event );
	}
	function render() {
		const rows = order.map( ( item, index ) => {
			const row = node( "article" ), bar = node( "header" ), controls = node( "div" );
			row.className = "prompt-row";
			row.dataset.kind = item.kind;
			const name = source[item.kind] + ( item.name ? " · " + item.name : "" );
			const label = node( "strong", name );
			const up = tool( "上移 " + name, "up", event => move( index, -1, event?.shiftKey ) );
			const down = tool( "下移 " + name, "down", event => move( index, 1, event?.shiftKey ) );
			up.title += " · Shift + 单击置顶";
			down.title += " · Shift + 单击置底";
			const more = tool( "操作 " + name, "more", () => menu( more, index ) );
			up.disabled = index === 0;
			down.disabled = index === order.length - 1;
			const toggle = node( "input" );
			toggle.className = "switch";
			toggle.type = "checkbox";
			toggle.setAttribute( "role", "switch" );
			toggle.setAttribute( "aria-label", "注入 " + name );
			// 插件总开关和档案内的注入开关独立。拦截点击也适用于键盘空格。
			toggle.onclick = event => {
				if( row.dataset.state !== "inactive" ) { return; }
				event.preventDefault();
				showRequirement();
			};
			toggle.onchange = () => {
				if( row.dataset.state === "inactive" ) { toggle.checked = false; return; }
				item.enabled = toggle.checked;
				dirty();
				refresh();
			};
			controls.append( up, down, more, toggle );
			bar.append( node( "span", String( index + 1 ).padStart( 2, "0" ) ), label, node( "small" ), controls );
			row.append( bar );
			row.oncontextmenu = event => menu( more, index, event );
			// 只在排序工具栏响应快捷键，保留文本框里的 Shift 选区操作。
			controls.addEventListener( "keydown", event => {
				if( !event.shiftKey || event.ctrlKey || event.metaKey || event.altKey || event.isComposing ) { return; }
				if( event.key !== "ArrowUp" && event.key !== "ArrowDown" ) { return; }
				event.preventDefault();
				move( index, event.key === "ArrowUp" ? -1 : 1, true );
			} );
			if( item.kind === "core" ) { row.append( editor ); }
			else {
				row.append( node( "p", item.text ) );
				if( item.kind === "plugin" ) {
					const link = node( "button", "插件设置" );
					link.type = "button";
					link.onclick = () => management.pluginSettings( item.name );
					row.append( link );
				}
				if( item.kind === "custom" ) {
					const change = node( "button", "编辑" );
					change.type = "button";
					change.onclick = () => insert( index, true );
					row.append( change );
				}
			}
			return row;
		} );
		list.replaceChildren( ...rows );
		el( "no-prompt-plugin" ).hidden = order.some( item => item.kind === "plugin" );
		paint();
	}
	function paint() {
		order.forEach( ( item, index ) => {
			const row = list.children[index];
			const detail = details.find( entry => entry.item.kind === item.kind && entry.item.name === item.name );
			const reason = detail?.state ?? ( item.kind === "plugin" ? "loading" : null );
			const blocked = [ "loading", "inactive", "missing", "private" ].includes( reason );
			const status = blocked ? reason : !item.enabled ? "off" : item.kind === "core" ? core.value.trim() ? "active" : "empty" : reason || "active";
			const toggle = row.querySelector( ".switch" );
			toggle.checked = item.enabled && !blocked;
			toggle.disabled = blocked && reason !== "inactive";
			if( item.kind === "plugin" ) {
				row.querySelector( ":scope > button" ).hidden = reason !== "inactive";
				toggle.title = reason === "inactive" ? requirement : "只调整本档案的提示词";
			}
			row.dataset.state = status;
			row.querySelector( "small" ).textContent = states[status];
			if( item.kind === "plugin" || item.kind === "names" ) { row.querySelector( "p" ).textContent = detail?.content || ""; }
		} );
	}

	// 来源卡片供本地核对；“发送原文”直接显示运行时结果，不在前端重拼。
	const raw = el( "prompt-raw" ), rendered = el( "prompt-preview-text" ), sources = el( "prompt-sources" );
	raw.onchange = () => {
		rendered.hidden = !raw.checked;
		sources.hidden = raw.checked;
		el( "preview-mode" ).textContent = raw.checked ? "发送原文" : "按来源查看";
	};
	// 对比后端返回的原文，不从卡片反推。按完整字符计数，避免把半个汉字算成相同前缀。
	function comparePrefix( next ) {
		const encoder = new TextEncoder();
		let summary = "当前全文 " + encoder.encode( next ).length + " B";
		if( rendered.hasAttribute( "data-previewed" ) ) {
			const previous = rendered.textContent;
			let end = 0;
			for( const character of next ) {
				if( !previous.startsWith( character, end ) ) { break; }
				end += character.length;
			}
			summary += " · 相同开头 " + encoder.encode( next.slice( 0, end ) ).length + " B";
		} else { summary += " · 再次预览即可对比"; }
		el( "prefix-result" ).textContent = summary;
		rendered.setAttribute( "data-previewed", "" );
	}
	function showSources( data ) {
		sources.replaceChildren();
		for( const [ index, row ] of data.rows.entries() ) {
			if( row.state !== "active" ) { continue; }
			const { item, plugin } = row;
			const card = node( "section" ), title = node( "header" );
			const type = plugin?.bundled ? "随包插件" : source[item.kind];
			const label = plugin?.page || item.name;
			title.append( node( "span", String( index + 1 ).padStart( 2, "0" ) ),
				node( "strong", label ? type + " · " + label : type ) );
			card.append( title );
			if( plugin ) {
				const scope = plugin.scope === "profile" ? "当前档案" : "全局";
				card.append( node( "small", [ item.name, plugin.version, scope, "静态提示" ].filter( Boolean ).join( " · " ) ) );
			}
			card.append( node( "pre", row.content.trim() ) );
			sources.append( card );
		}
		if( !sources.childElementCount ) { sources.append( node( "p", "当前没有启用的提示词" ) ); }
		comparePrefix( data.text );
		rendered.textContent = data.text;
		raw.disabled = !data.text;
		if( raw.disabled ) { raw.checked = false; }
		raw.onchange();
		if( !preview.open ) { preview.showModal(); }
		preview.scrollTop = 0;
	}
	// 返回的是当前草稿的真实拼装结果。过期响应不能把刚刚移动或关闭的段落改回去。
	async function refresh( showPreview = false ) {
		const token = ++generation;
		const body = settings();
		delete body.identity.agent_avatar;
		delete body.identity.user_avatar;
		if( !body.identity.share_names ) { body.identity.agent = ""; body.identity.user = ""; }
		try {
			const response = await api( "/api/personal/prompt-preview", { method: "POST", body: JSON.stringify( body ) } );
			const data = await response.json();
			if( token !== generation || el( "preferences" ).hidden ) { return; }
			details = data.rows;
			const next = details.map( row => row.item );
			// 新安装的插件和首次共享的称呼由后端补入。仅更新状态时保留光标与选区。
			if( next.length !== order.length ) { order = next; render(); }
			else { paint(); }
			if( showPreview ) { showSources( data ); }
		} catch( error ) { if( token === generation ) { result.textContent = error.message; } }
	}
	function changed( index ) {
		dirty();
		render();
		if( index !== undefined ) { list.children[index]?.querySelector( "[data-icon=more]" )?.focus(); }
		refresh();
	}
	const defaultCore = info.default_core_prompt ?? "";
	function open() {
		notice.hidden = true;
		el( "prompt-prefix" ).open = false;
		rendered.removeAttribute( "data-previewed" );
		rendered.textContent = "";
		sources.replaceChildren();
		if( !draft ) {
			personalUI.editIdentity();
			core.value = info.preferences.core_prompt ?? defaultCore;
			order = ( info.preferences.prompt_order || [] ).map( item => ( { ...item } ) );
			if( !order.some( item => item.kind === "core" ) ) { order.unshift( { kind: "core", enabled: true } ); }
			result.textContent = "";
			details = [];
			render();
		}
		return refresh();
	};
	el( "nav-preferences" ).onclick = () => { if( management.show( "preferences" ) ) { return open(); } };
	el( "undo-preferences" ).onclick = () => {
		draft = false;
		delete form.dataset.dirty;
		el( "undo-preferences" ).hidden = true;
		return open();
	};
	core.oninput = () => { dirty(); paint(); };
	el( "reset-core-prompt" ).onclick = () => { core.value = defaultCore; core.oninput(); core.focus(); };
	el( "clear-core-prompt" ).onclick = () => { core.value = ""; core.oninput(); core.focus(); };
	el( "identity-settings" ).oninput = dirty;
	el( "identity-settings" ).onchange = () => { dirty(); refresh(); };
	el( "identity-settings" ).addEventListener( "click", event => { if( event.target.closest( "button" ) ) { dirty(); } } );
	el( "no-prompt-plugin" ).onclick = () => el( "nav-plugins" ).click();
	el( "add-prompt" ).onclick = () => insert( order.length );
	el( "prompt-cancel" ).onclick = () => edit.close();
	el( "preview-prompt" ).onclick = () => refresh( true );
	el( "prompt-preview-close" ).onclick = () => preview.close();
	form.onsubmit = async event => {
		event.preventDefault();
		if( save.disabled ) { return; }
		const next = settings();
		save.disabled = form.inert = true;
		generation++;
		try {
			const response = await api( "/api/personal/preferences", { method: "POST", headers: modelRevision ? { "x-aetherisle-revision": modelRevision } : {}, body: JSON.stringify( next ) } );
			info.revision = modelRevision = response.headers.get( "x-aetherisle-revision" ) || null;
			// 保存的快照和继续编辑的对象分开，关闭段落时保留原文。
			apply( { ...next, prompt_order: order.map( item => ( { ...item } ) ) } );
			draft = false;
			delete form.dataset.dirty;
			el( "undo-preferences" ).hidden = true;
			result.textContent = "已保存到当前档案";
			await refresh();
		} catch( error ) { result.textContent = error.message; }
		finally { save.disabled = form.inert = false; }
	};
}
