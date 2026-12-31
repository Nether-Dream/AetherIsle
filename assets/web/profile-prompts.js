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
	const states = { active: "启用", off: "已关闭", empty: "内容为空", private: "未共享称呼", inactive: "插件未启用", missing: "插件不可用", budget: "超出插件提示额度" };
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
	function move( index, offset ) {
		const target = index + offset;
		if( target < 0 || target >= order.length ) { return; }
		order.splice( target, 0, order.splice( index, 1 )[0] );
		changed( target );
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
			const up = tool( "上移 " + name, "up", () => move( index, -1 ) );
			const down = tool( "下移 " + name, "down", () => move( index, 1 ) );
			const more = tool( "操作 " + name, "more", () => menu( more, index ) );
			up.disabled = index === 0;
			down.disabled = index === order.length - 1;
			const toggle = node( "input" );
			toggle.className = "switch";
			toggle.type = "checkbox";
			toggle.setAttribute( "role", "switch" );
			toggle.setAttribute( "aria-label", "注入 " + name );
			toggle.onchange = () => {
				item.enabled = toggle.checked;
				dirty();
				refresh();
			};
			controls.append( up, down, more, toggle );
			bar.append( node( "span", String( index + 1 ).padStart( 2, "0" ) ), label, node( "small" ), controls );
			row.append( bar );
			row.oncontextmenu = event => menu( more, index, event );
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
			const reason = detail?.state;
			const blocked = [ "inactive", "missing", "private" ].includes( reason );
			const status = blocked ? reason : !item.enabled ? "off" : item.kind === "core" ? core.value.trim() ? "active" : "empty" : reason || "active";
			const toggle = row.querySelector( ".switch" );
			toggle.checked = item.enabled && !blocked;
			toggle.disabled = blocked;
			if( item.kind === "plugin" ) {
				row.querySelector( ":scope > button" ).hidden = reason !== "inactive";
				toggle.title = reason === "inactive" ? "先在插件设置中启用，再选择是否注入" : "只调整本档案的提示词";
			}
			row.dataset.state = status;
			row.querySelector( "small" ).textContent = states[status];
			if( item.kind === "plugin" || item.kind === "names" ) { row.querySelector( "p" ).textContent = detail?.content || ""; }
		} );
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
			if( showPreview ) {
				el( "prompt-preview-text" ).textContent = data.text || "当前没有启用的提示词";
				if( !preview.open ) { preview.showModal(); }
			}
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
