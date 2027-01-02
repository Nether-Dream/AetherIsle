/*
Project Path  ->  AetherIsle :: assets/web/management.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-20
*/
"use strict";

// 管理页只切换可见区域。只有更换档案才重新加载整个应用，避免复用另一份档案的内存状态。
const management = ( () => {
	const el = id => document.getElementById( id );
	let info, statusInfo, page = "", pending = false, generation = 0, scroll = 0, profileLoad = 0;
	let promptAnchor = false;
	const labels = new Map();
	const text = ( tag, value ) => {
		const node = document.createElement( tag );
		node.textContent = value;
		return node;
	};
	function button( label, action ) {
		const node = text( "button", label );
		node.className = "secondary-button";
		node.type = "button";
		node.onclick = action;
		return node;
	}
	function message( value = "" ) {
		const note = el( el( "quick-profiles" ).open ? "quick-profile-note" : "management-note" );
		note.textContent = value;
		note.hidden = !value;
	}
	function locked() {
		return pending || ( page === "general" && el( "general-fields" ).inert && Boolean( info.general ) ) || el( "picker-close" ).disabled || el( "library" ).inert ||
			( page === "preferences" && el( "save-preferences" ).disabled );
	}
	function exitPage() {
		promptAnchor = false;
		if( page === "mcp" ) { closeServerForm(); }
		if( page === "library" ) { profileUsage( false ); }
		if( page === "model-picker" ) {
			el( page ).cancelPending?.();
			el( "service-key" ).value = "";
		}
		if( page ) { el( page ).hidden = true; }
		personalUI.hideMenu();
		personalUI.hideUsage();
		message();
		generation++;
	}
	// 浏览器只记住页面位置。档案切换时清掉旧会话的 URL，绝不传递表单或对话内容。
	function remember( switching = false ) {
		const settings = page && !( switching && info.general?.return_to_chat ) ?
			{ page, plugin: currentPlugin, top: el( page ).scrollTop || 0 } : null;
		history.replaceState( settings ? { settings } : null, "", location.pathname + location.search + ( switching ? "" : location.hash ) );
	}
	function restore( saved ) {
		const target = Array.from( el( "management" ).querySelectorAll( "[data-page]" ) ).find( b => b.dataset.page === saved.page );
		if( saved.page === "extension" ) {
			pluginSettings( saved.plugin );
		} else if( target && !target.hidden ) {
			target.click();
			if( page === "profiles" ) { profileScroll = Number( saved.top ) || 0; }
		}
	}
	let profileScroll = 0;
	function leave() {
		if( !page || locked() ) { return; }
		exitPage();
		page = "";
		remember();
		el( "management" ).hidden = true;
		document.querySelector( ".shell" ).hidden = false;
		elements.scroll.scrollTop = scroll;
		resizePrompt();
		// 总览没有输入框。窄屏的设置入口会随左栏一起收起，改聚焦工作台按钮。
		const entry = document.querySelector( ".shell" ).dataset.sidebar === "narrow" ? el( "open-work" ) : el( "personal-settings" );
		const target = panels?.onBoard() ? entry : elements.prompt;
		target.focus( { preventScroll: true } );
	}
	function focusLink( item ) {
		item.focus( { preventScroll: true } );
		item.scrollIntoView?.( { block: "nearest", inline: "nearest" } );
	}
	// 插件异步挂载会改变后续入口的位置。只跟随仍在导航上的焦点，不打断表单编辑。
	function markPage( focus = false ) {
		const links = Array.from( el( "management" ).querySelectorAll( ".settings-nav [data-page], #nav-prompts" ) );
		const current = promptAnchor ? el( "nav-prompts" ) : links.find( item => item.dataset.page === page && ( item.dataset.plugin || "" ) === currentPlugin )
			|| ( page === "extension" ? el( "nav-plugins" ) : null );
		for( const item of links ) {
			if( item === current ) { item.setAttribute( "aria-current", promptAnchor ? "location" : "page" ); }
			else { item.removeAttribute( "aria-current" ); }
		}
		if( current && ( focus || current === document.activeElement ) ) { focusLink( current ); }
	}
	// 方向键只移动焦点。用原生按钮确认切页，经过模型或插件时不会触发请求。
	function navigationKey( event ) {
		if( event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey ) { return; }
		const { key } = event;
		if( ![ "ArrowLeft", "ArrowUp", "ArrowRight", "ArrowDown", "Home", "End" ].includes( key ) ) { return; }
		const items = Array.from( event.currentTarget.querySelectorAll( "button" ) ).filter( item => !item.disabled && !item.closest( "[hidden]" ) );
		const index = items.indexOf( event.target );
		if( index < 0 ) { return; }
		event.preventDefault();
		const step = key === "ArrowLeft" || key === "ArrowUp" ? -1 : 1;
		const next = key === "Home" ? 0 : key === "End" ? items.length - 1 : ( index + step + items.length ) % items.length;
		focusLink( items[next] );
	}
	// 编排与称呼共用一份档案草稿。已在档案页时只定位，不重新读取表单。
	function openPrompts() {
		const link = el( "nav-preferences" ), section = el( "prompt-settings" );
		if( locked() || link.hidden || link.disabled || section.hidden ) { return; }
		if( page !== "preferences" ) { link.click(); }
		if( page !== "preferences" ) { return; }
		promptAnchor = true;
		markPage( true );
		section.open = true;
		section.querySelector( "summary" ).focus( { preventScroll: true } );
		section.scrollIntoView?.( { block: "start", inline: "nearest" } );
	}
	// 会话列表加载后才知道是否支持任务。渠道配置还需要可校验的档案编号。
	const canLink = () => Boolean( currentProfileId && panels?.available() );
	function show( next, plugin = "" ) {
		if( locked() ) { return false; }
		if( next === page && !plugin ) {
			if( page === "preferences" ) {
				promptAnchor = false;
				el( page ).scrollTop = 0;
				markPage( true );
			}
			return false;
		}
		const first = !page;
		if( first ) {
			scroll = elements.scroll.scrollTop;
			el( "return-chat" ).textContent = panels?.working() ? "返回工作台" : "返回社交";
		}
		exitPage();
		page = next;
		currentPlugin = plugin;
		document.querySelector( ".shell" ).hidden = true;
		el( "management" ).hidden = false;
		el( "nav-channels" ).hidden = !canLink();
		el( next ).hidden = false;
		el( next ).scrollTop = 0;
		markPage( true );
		remember();
		if( next === "profiles" ) { loadProfiles(); }
		if( first || next === "plugins" || next === "mcp" ) { loading = loadExtensions(); }
		return true;
	}
	function row( target, title, detail ) {
		const line = document.createElement( "div" );
		line.className = "settings-row";
		const copy = document.createElement( "div" );
		copy.append( text( "strong", title ), text( "small", detail ) );
		line.append( copy );
		target.append( line );
		return line;
	}
	async function change( path, body, onSaved ) {
		if( locked() ) { return; }
		pending = true;
		message( body.action === "connect" ? "正在连接并读取工具列表…" : "正在保存…" );
		try {
			if( body.action === "use" && drafts ) { await drafts.flush(); }
			const result = await ( await api( "/api/personal/" + path, { method: "POST",
				headers: modelRevision ? { "x-aetherisle-revision": modelRevision } : {}, body: JSON.stringify( body ) } ) ).json();
			if( body.action === "use" ) {
				if( desktop ) { window.ipc.postMessage( "draft:" ); }
				remember( true );
				location.reload();
				return;
			}
			if( body.action === "server" && !body.enabled ) { labels.clear(); }
			if( path === "profiles" && body.action === "enable" ) {
				message();
				await loadProfiles( el( "quick-profiles" ).open );
			} else if( path === "profiles" ) {
				el( "profile-name" ).value = "";
				message( "已创建，可在列表中切换。" );
				await loadProfiles();
			} else {
				info.revision = modelRevision = result.revision;
				if( onSaved ) { onSaved(); } else { message(); }
				await loadExtensions();
			}
		} catch( error ) { message( error.message ); }
		finally { pending = false; }
	}
	function profileTitle( name ) { return name === "default" ? "默认档案" : name; }
	function welcome() {
		const name = statusInfo?.profile;
		const title = state.selected ? el( "session-title" ).textContent : "";
		const task = document.documentElement.dataset.panel === "task";
		document.querySelector( ".welcome h1" ).textContent = task ? title || "新任务" :
			assistantName || ( name === "default" ? "" : name ) || title || "新会话";
	}
	function updateName( status, name ) {
		status.profile = name;
		const display = profileTitle( name );
		el( "active-profile" ).textContent = display;
		el( "workspace-name" ).textContent = display;
		el( "profile-switcher" ).title = "切换档案，当前为" + display;
		el( "profile-switcher" ).setAttribute( "aria-label", el( "profile-switcher" ).title );
		document.querySelector( ".workspace-label" ).textContent = display;
		welcome();
	}

	// 先编辑，再核对原名和新名。只有最后一步发请求，不重启当前会话。
	function renameProfile( item ) {
		if( locked() ) { return; }
		const dialog = el( "profile-rename" ), form = el( "profile-rename-form" ), input = el( "profile-new-name" );
		const review = el( "profile-rename-review" ), next = el( "profile-rename-next" ), back = el( "profile-rename-back" );
		const note = el( "profile-rename-note" );
		let reviewed = null;
		const edit = () => {
			reviewed = null;
			review.hidden = true;
			input.parentElement.hidden = false;
			next.textContent = "继续";
			back.textContent = "取消";
			note.textContent = "";
			if( dialog.open ) { input.focus(); input.select?.(); }
		};
		input.value = profileTitle( item.name );
		edit();
		dialog.oncancel = event => { if( pending ) { event.preventDefault(); } };
		back.onclick = () => { if( !pending ) { if( review.hidden ) { dialog.close(); } else { edit(); } } };
		form.onsubmit = async event => {
			event.preventDefault();
			if( locked() ) { return; }
			const name = input.value.trim();
			if( !name || name === profileTitle( item.name ) || name === item.name ) {
				note.textContent = "请输入不同的新名称。"; return;
			}
			if( review.hidden || reviewed !== name ) {
				reviewed = name;
				review.textContent = "将「" + profileTitle( item.name ) + "」改为「" + name + "」？";
				review.hidden = false;
				input.parentElement.hidden = true;
				next.textContent = "确认改名";
				back.textContent = "返回修改";
				note.textContent = "";
				next.focus();
				return;
			}
			pending = next.disabled = back.disabled = true;
			try {
				const result = await ( await api( "/api/personal/profiles", { method: "POST", body: JSON.stringify( {
					action: "rename", id: item.id, name: item.name, new_name: name, confirmed: true,
				} ) } ) ).json();
				if( result.renamed !== item.id || result.name !== name ) { throw Error( "未能确认档案名，请刷新列表。" ); }
				if( result.renamed === currentProfileId ) { updateName( statusInfo, name ); }
				dialog.close();
				message();
				await loadProfiles();
			} catch( error ) { edit(); note.textContent = error.message; }
			finally { pending = next.disabled = back.disabled = false; }
		};
		dialog.showModal();
		input.focus();
		input.select?.();
	}

	function useProfile( item, line ) {
		if( locked() || item.enabled === false || item.id === currentProfileId ) { return; }
		if( busy() || state.loading || state.attachmentLoading || state.managing || state.closing || queuePosting || submitting ) {
			message( "任务结束后可切换档案。" );
			return;
		}
		if( el( "preferences-form" ).dataset.dirty ) {
			message( "档案设置有未保存的改动，请先保存或放弃改动。" );
			return;
		}
		const hasDraft = [ ...draftBySession ].some( ( [ id, value ] ) => id !== state.selected && value );
		if( !drafts && ( hasDraft || elements.prompt.value || state.attachments.length || draftAttachments.size ) ) {
			if( el( "quick-profiles" ).open ) { message( "请先处理未发送的文字和附件，再切换档案。" ); return; }
			if( !line.querySelector( ".discard-drafts" ) ) {
				const confirm = button( "放弃未发内容并切换", () => {
					if( !busy() && !state.loading && !state.attachmentLoading ) { change( "profiles", { action: "use", name: item.name, id: item.id } ); }
				} );
				confirm.classList.add( "discard-drafts" );
				line.append( confirm );
			}
			message( "还有未发出的内容，可以先返回聊天处理。" );
			return;
		}
		return change( "profiles", { action: "use", name: item.name, id: item.id } );
	}
	// 两个入口共用档案 ID 校验、草稿保护和切换请求。旧窗口或上一次展开的结果不能覆盖新列表。
	async function loadProfiles( quick = false ) {
		const version = ++profileLoad, list = el( quick ? "quick-profile-list" : "profile-list" );
		const current = () => version === profileLoad && ( quick ? el( "quick-profiles" ).open : page === "profiles" );
		const top = quick ? list.scrollTop : profileScroll || el( "profiles" ).scrollTop;
		if( !currentProfileId ) { list.textContent = "当前使用独立数据目录，切换档案请从 AetherIsle 主程序打开。"; return; }
		try {
			const data = await ( await api( "/api/personal/profiles" ) ).json();
			if( !current() ) { return; }
			if( data.current !== currentProfileId ) { message( "档案已切换，请保留草稿并刷新页面。" ); return; }
			list.replaceChildren();
			if( quick ) {
				message();
				el( "inactive-filter" ).hidden = !data.profiles.some( p => p.enabled === false );
			}
			for( const item of data.profiles ) {
				const enabled = item.enabled !== false;
				if( quick && !enabled && !el( "show-inactive" ).checked ) { continue; }
				const active = item.id === data.current;
				const title = profileTitle( item.name );
				if( active && item.name !== statusInfo.profile ) { updateName( statusInfo, item.name ); }
				const line = text( "div", "" );
				line.className = quick ? "profile-row" : "settings-row profile-row";
				const select = button( title, () => {
					if( !current() || locked() ) { return; }
					if( quick && active ) { el( "quick-profiles" ).close(); return; }
					return useProfile( item, line );
				} );
				select.className = "profile-select";
				select.disabled = !enabled;
				if( !enabled ) { select.append( text( "span", "已停用" ) ); }
				const toggle = document.createElement( "input" );
				toggle.className = "switch";
				toggle.type = "checkbox";
				toggle.setAttribute( "role", "switch" );
				toggle.checked = enabled;
				toggle.disabled = active;
				toggle.title = active ? "请先切换到其他档案" : ( enabled ? "停用" : "启用" ) + title;
				toggle.setAttribute( "aria-label", "启用档案 " + title );
				toggle.onchange = async () => {
					if( !current() || locked() || active ) { toggle.checked = enabled; return; }
					toggle.disabled = true;
					await change( "profiles", { action: "enable", id: item.id, name: item.name, enabled: toggle.checked } );
					if( current() ) { toggle.checked = enabled; toggle.disabled = false; }
				};
				if( active ) {
					select.setAttribute( "aria-current", "true" );
					select.append( text( "span", "正在使用" ) );
				}
				if( quick ) { line.append( select ); if( !active ) { line.append( toggle ); } list.append( line ); continue; }
				const more = button( "", () => menu() );
				more.dataset.icon = "more";
				more.className = "session-more";
				more.setAttribute( "aria-label", "操作档案 " + title );
				function menu( event ) {
					event?.preventDefault();
					if( locked() ) { return; }
					const entries = active ? [ [ "档案设置", () => el( "nav-preferences" ).click() ] ] :
						enabled ? [ [ "切换到此档案", () => useProfile( item, line ) ] ] : [];
					entries.push( [ "重命名", () => renameProfile( item ) ] );
					for( const [ label, value ] of [ [ "复制档案名称", item.name ], [ "复制档案 ID", item.id ] ] ) {
						entries.push( [ label, async () => {
							try { await navigator.clipboard.writeText( value ); message( "已复制" ); }
							catch { message( "请手动复制 " + value ); }
						} ] );
					}
					personalUI.openMenu( more, entries, event );
				}
				line.oncontextmenu = menu;
				line.append( select, toggle, more );
				list.append( line );
			}
			if( quick ) { list.querySelector( "[aria-current]" )?.scrollIntoView?.( { block: "nearest" } ); }
			else { el( "profiles" ).scrollTop = profileScroll || top || 0; profileScroll = 0; }
		} catch( error ) { if( current() ) { message( error.message ); } }
	}
	function profileSwitcher() {
		if( !currentProfileId ) { return; }
		const trigger = el( "profile-switcher" ), dialog = el( "quick-profiles" );
		trigger.hidden = false;
		el( "show-inactive" ).onchange = () => loadProfiles( true );
		trigger.parentElement.classList.add( "switchable" );
		trigger.title = "切换档案，当前为" + el( "active-profile" ).textContent;
		trigger.setAttribute( "aria-label", trigger.title );
		trigger.onclick = () => {
			if( locked() || dialog.open || page ) { return; }
			personalUI.hideMenu();
			personalUI.hideUsage();
			el( "quick-profile-list" ).replaceChildren();
			dialog.showModal();
			message( "正在读取档案…" );
			return loadProfiles( true );
		};
		dialog.oncancel = event => { if( pending ) { event.preventDefault(); } };
		dialog.querySelector( ".close-dialog" ).onclick = () => { if( !pending ) { dialog.close(); } };
		dialog.onclick = event => {
			if( pending || event.target !== dialog ) { return; }
			const rect = dialog.getBoundingClientRect();
			if( event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom ) { dialog.close(); }
		};
		el( "quick-profile-manage" ).onclick = () => {
			if( locked() ) { return; }
			dialog.close();
			show( "profiles" );
		};
	}
	const update = body => change( "integrations", body );
	// 从档案页进入时，未启用的插件也有设置入口。找不到就留在插件管理。
	async function pluginSettings( name ) {
		if( !show( "plugins" ) ) { return; }
		await loading;
		if( page !== "plugins" ) { return; }
		Array.from( el( "plugin-list" ).querySelectorAll( "button[data-plugin]" ) ).find( b => b.dataset.plugin === name )?.click();
	}
	let currentPlugin = "", loading;
	function renderPlugins( plugins ) {
		const list = el( "plugin-list" ), links = el( "extension-pages" );
		list.replaceChildren();
		links.replaceChildren();
		if( !plugins.length ) { list.append( text( "p", "尚未安装提示插件" ) ); }
		const channels = { stable: "稳定版", development: "开发版", prerelease: "预发布", unknown: "通道未知" };
		for( const { manifest, enabled, channel, warnings } of plugins ) {
			const { name, description, context_hint: hint, scope, page: title } = manifest;
			const scopeText = scope === "profile" ? "当前档案" : "全局";
			const detail = [ scopeText, manifest.version, channels[channel], description ].filter( Boolean ).join( " · " );
			const line = row( list, title ? title + " · " + name : name, detail );
			if( !hint || warnings?.length ) {
				line.append( text( "small", warnings?.join( " " ) || "此包需要完整运行环境" ) );
				continue;
			}
			function toggle() {
				const control = document.createElement( "input" );
				control.className = "switch";
				control.type = "checkbox";
				control.setAttribute( "role", "switch" );
				control.checked = enabled;
				control.title = scopeText + " · 启用 " + ( title || name );
				control.setAttribute( "aria-label", control.title );
				control.onchange = async () => {
					const value = control.checked;
					control.checked = enabled;
					if( locked() || value === enabled ) { return; }
					control.disabled = true;
					try { await update( { action: "plugin", name, enabled: value } ); }
					finally { control.disabled = false; }
				};
				return control;
			}
			// 只解释宿主支持的声明，绝不运行清单里的脚本或 HTML。
			function detailPage() {
				const view = el( "extension" );
				const label = text( "label", "启用插件 · " + scopeText );
				label.className = "switch-line";
				label.append( toggle() );
				view.replaceChildren( text( "h2", title || name ), text( "small", name + " · " + detail ), label,
					text( "h3", "插件提示词" ), text( "p", hint ),
					button( "调整当前档案的注入顺序", openPrompts ),
					button( "管理插件", () => show( "plugins" ) ) );
			}
			function configure() {
				if( show( "extension", name ) ) { detailPage(); }
			}
			const settings = button( "设置", configure );
			settings.setAttribute( "aria-label", ( title || name ) + " 设置" );
			settings.dataset.plugin = name;
			line.append( settings, toggle() );
			if( enabled && title ) {
				const link = button( title, configure );
				link.title = title;
				link.dataset.page = "extension";
				link.dataset.icon = "plugin";
				link.dataset.plugin = name;
				links.append( link );
			}
			if( page === "extension" && currentPlugin === name ) { detailPage(); }
		}
		markPage();
	}
	let serverNames = new Set();
	function serverType() {
		const local = el( "server-type" ).value === "stdio";
		el( "server-local" ).hidden = el( "server-local" ).disabled = !local;
		el( "server-http" ).hidden = el( "server-http" ).disabled = local;
	}
	function closeServerForm() {
		const form = el( "server-form" );
		form.hidden = true;
		form.reset();
		serverType();
		el( "new-server" ).setAttribute( "aria-expanded", "false" );
	}
	function serverPairs( field, http ) {
		const pairs = Object.create( null ), seen = new Set();
		for( const [ index, line ] of field.value.split( /\r?\n/ ).entries() ) {
			if( !line.trim() ) { continue; }
			// 只按首个等号拆分，错误提示不回显配置内容。
			const at = line.indexOf( "=" ), key = line.slice( 0, at ).trim(), value = line.slice( at + 1 );
			const label = ( http ? "请求头" : "环境变量" ) + "第 " + ( index + 1 ) + " 行";
			const valid = http ? /^[!#$%&'*+.^_\x60|~0-9A-Za-z-]+$/ : /^[A-Za-z_][A-Za-z0-9_]*$/;
			const reserved = http ? /^(?:(?:accept|content-type|host|content-length|mcp-(?:protocol-version|session-id|method|name))$|mcp-param-)/i : /^plugin_(root|data)$/i;
			if( at < 1 || !valid.test( key ) ) { throw new Error( label + "请使用合法的 KEY=VALUE 格式。" ); }
			if( reserved.test( key ) ) { throw new Error( label + "使用了保留名称。" ); }
			if( seen.has( key.toLowerCase() ) ) { throw new Error( label + "名称重复。" ); }
			if( http && /[\x00-\x08\x0a-\x1f\x7f]/.test( value ) ) { throw new Error( label + "含有非法控制字符。" ); }
			seen.add( key.toLowerCase() );
			pairs[key] = value;
		}
		return seen.size ? pairs : undefined;
	}
	function validServerUrl( value ) {
		if( !/^https?:\/\/[^/\\]/i.test( value ) || /[\s#\\]/.test( value ) ) { return false; }
		try {
			const url = new URL( value );
			const loopback = /^(localhost|127\.\d+\.\d+\.\d+|\[::1\])$/.test( url.hostname );
			return !url.username && !url.password && ( url.protocol === "https:" || loopback );
		} catch { return false; }
	}
	function initServerForm() {
		const form = el( "server-form" ), open = el( "new-server" ), save = el( "server-save" );
		open.onclick = () => {
			if( locked() ) { return; }
			form.hidden = false;
			open.setAttribute( "aria-expanded", "true" );
			el( "server-name" ).focus();
		};
		el( "server-type" ).onchange = serverType;
		el( "server-cancel" ).onclick = () => {
			if( locked() ) { return; }
			closeServerForm();
			message();
			open.focus();
		};
		form.onsubmit = async event => {
			event.preventDefault();
			if( locked() || form.hidden || page !== "mcp" ) { return; }
			const name = el( "server-name" ).value.trim(), entry = { type: el( "server-type" ).value };
			if( !name || [...name].length > 256 || /\p{Cc}/u.test( name ) ) { message( "名称需为 1 至 256 个字符，不能含控制字符。" ); return; }
			if( serverNames.has( name.toLowerCase() ) ) { message( "当前档案已有同名服务器，请换一个名称。" ); return; }
			try {
				if( entry.type === "stdio" ) {
					entry.command = el( "server-command" ).value.trim();
					if( !entry.command ) { message( "请填写启动命令。" ); return; }
					const args = el( "server-args" ).value.split( /\r?\n/ ).filter( line => line.trim() );
					if( args.length ) { entry.args = args; }
					entry.cwd = el( "server-cwd" ).value.trim() || undefined;
					entry.env = serverPairs( el( "server-env" ), false );
				} else {
					entry.url = el( "server-url" ).value.trim();
					if( !validServerUrl( entry.url ) ) { message( "请使用 HTTPS 或本机回环 HTTP 地址，不能包含账号、密码或片段。" ); return; }
					entry.headers = serverPairs( el( "server-headers" ), true );
				}
			} catch( error ) { message( error.message ); return; }
			const document = JSON.stringify( { mcpServers: { [name]: entry } } );
			if( new TextEncoder().encode( document ).length > 256 * 1024 ) { message( "配置超过 256 KiB。" ); return; }
			form.inert = save.disabled = true;
			try {
				await change( "integrations", { action: "import", filename: "mcp.json", document }, () => {
					closeServerForm();
					open.focus();
					message( "配置已保存，服务器已停用。启用后可接入会话。" );
				} );
			} finally { form.inert = save.disabled = false; }
		};
	}
	function renderServers( servers ) {
		serverNames = new Set( servers.map( server => server.name.toLowerCase() ) );
		const list = el( "server-list" ), session = state.selected;
		list.replaceChildren();
		const target = state.sessions.find( item => item.id === session );
		const archived = state.archived.has( session );
		el( "mcp-target" ).textContent = archived ? "已归档的会话需要先恢复。" : target ? "当前会话 · " + target.title : "新会话 · 接入时会建立会话，草稿仍由你决定何时发送。";
		if( !servers.length ) { list.append( text( "p", "本档案尚未添加服务" ) ); }
		let count = 0;
		for( const { name, enabled, transport, command, tools, can_use_workspace } of servers ) {
			const line = row( list, name, [ transport, command, enabled ? "已启用" : "已停用" ].filter( Boolean ).join( " · " ) );
			if( tools?.length ) {
				count += tools.length;
				line.firstElementChild.append( text( "small", tools.join( " · " ) ) );
				line.append( button( "断开本会话", () => update( { action: "disconnect", name, session } ) ) );
			} else if( enabled && !archived ) {
				line.append( button( target ? "接入本会话" : "接入新会话", () => {
					if( line.querySelector( ".trust" ) ) { return; }
					const directory = can_use_workspace ? panels?.projectPath( session ) : "";
					const useFolder = document.createElement( "input" );
					useFolder.type = "checkbox";
					const confirm = button( "信任此服务并接入", async () => {
						if( locked() || busy() || state.loading ) { message( "请等当前操作结束后再接入。" ); return; }
						if( !state.selected ) {
							pending = true;
							try { await createSession( null ); }
							catch( error ) { message( error.message ); return; }
							finally { pending = false; }
						}
						const connection = { action: "connect", name, session: state.selected };
						if( directory && useFolder.checked ) {
							if( session !== state.selected || directory !== panels?.projectPath( session ) ) { message( "请重新选择任务。" ); return; }
							connection.use_workspace = true;
						}
						await update( connection );
					} );
					const note = text( "div", "本地程序可使用当前系统账户权限。接入后，本会话的模型可自动调用服务并发送参数。" );
					note.className = "trust";
					if( directory ) {
						const local = text( "label", "" );
						local.append( useFolder, " 在此任务目录启动 · " + directory );
						note.append( local );
					}
					note.append( confirm );
					line.append( note );
				} ) );
			}
			line.append( button( enabled ? "停用" : "启用", () => update( { action: "server", name, enabled: !enabled } ) ) );
		}
		if( session ) { labels.set( session, count ); }
		toolsLabel();
	}
	let request = 0;
	async function loadExtensions() {
		const token = ++request;
		try {
			const query = state.selected ? "?session=" + encodeURIComponent( state.selected ) : "";
			const data = await ( await api( "/api/personal/integrations" + query ) ).json();
			if( token !== request || !page ) { return; }
			renderPlugins( data.plugins );
			renderServers( data.servers );
			if( data.warnings?.length && [ "plugins", "mcp" ].includes( page ) ) { message( data.warnings.join( "　" ) ); }
		} catch( error ) {
			if( token === request && [ "plugins", "mcp" ].includes( page ) ) { message( error.message ); }
		}
	}
	function toolsLabel( total ) {
		if( Number.isInteger( total ) ) { labels.set( state.selected, total ); }
		const count = labels.get( state.selected );
		const tools = el( "session-tools" );
		tools.dataset.count = Number.isInteger( count ) ? String( count ) : "";
		tools.textContent = count ? "工具 · " + count : "工具";
		tools.setAttribute( "aria-label", tools.textContent );
		tools.title = tools.textContent;
	}
	function init( status ) {
		info = status.personal;
		statusInfo = status;
		updateName( status, status.profile );
		initServerForm();
		el( "management" ).querySelector( ".settings-nav nav" ).addEventListener( "keydown", navigationKey );
		el( "return-chat" ).onclick = leave;
		el( "nav-prompts" ).onclick = openPrompts;
		el( "nav-channels" ).onclick = () => {
			if( !page || locked() || !canLink() || el( "task-link" ).open ) { return; }
			el( "link-open" ).click();
		};
		el( "nav-library" ).onclick = personalUI.library;
		el( "manage-profiles" ).onclick = () => show( "profiles" );
		profileSwitcher();
		el( "profile-create" ).hidden = !currentProfileId;
		el( "open-profile-import" ).hidden = !currentProfileId;
		if( currentProfileId ) { bindProfileImport( async result => {
			message( "已导入「" + result.name + "」 · " + result.sessions + " 个会话 · " + result.messages + " 条消息" );
			await loadProfiles();
		} ); }
		el( "profile-create" ).onsubmit = event => {
			event.preventDefault();
			return change( "profiles", { action: "create", name: el( "profile-name" ).value.trim() } );
		};
		el( "nav-plugins" ).onclick = () => show( "plugins" );
		el( "nav-mcp" ).onclick = () => show( "mcp" );
		const tools = button( "工具", () => show( "mcp" ) );
		tools.id = "session-tools";
		tools.dataset.icon = "tools";
		el( "attach-files" ).after( tools );
		for( const [ trigger, id, action, size ] of [ [ "install-plugin", "plugin-file", "install", 64 ], [ "import-server", "server-file", "import", 256 ] ] ) {
			const input = el( id );
			el( trigger ).onclick = () => input.click();
			input.onchange = async () => {
				const file = input.files[0];
				if( !file ) { return; }
				input.value = "";
				const version = generation;
				if( file.size > size * 1024 ) { message( "文件超过 " + size + " KiB" ); return; }
				try {
					const document = await file.text();
					if( version === generation ) { await update( action === "import" ? { action, filename: file.name, document } : { action, document } ); }
				} catch( error ) { if( version === generation ) { message( error.message ); } }
			};
		}
		document.addEventListener( "keydown", event => {
			if( page && !event.isComposing && !event.defaultPrevented && event.key === "Escape" && !document.querySelector( "dialog[open]" ) ) { leave(); }
		} );
	}
	return { init, show, restore, leave, toolsLabel, pluginSettings, welcome };
} )();
