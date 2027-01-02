// AetherIsle · ND-Astralan · 2027-01-01
// 分组跟着档案走，筛选、折叠和打开的文件只属于当前窗口。
function createWorkspaces( { label, task, create, locked } ) {
	const filter = byId( "workspace-filter" ), edit = byId( "workspace-edit" );
	const dialog = byId( "workspace-dialog" ), form = byId( "workspace-form" );
	const path = byId( "folder-path" ), alias = byId( "folder-alias" ), archived = byId( "folder-archived" );
	const pick = byId( "choose-folder" ), save = byId( "workspace-save" ), error = byId( "workspace-error" );
	const target = byId( "task-workspace" ), add = byId( "task-workspace-add" );
	const assign = byId( "assign-dialog" ), choice = byId( "assign-select" ), attach = byId( "assign-folder" );
	const folder = byId( "task-folder" ), files = createProjectFiles( folder, label );
	const collapsed = new Set();
	let roots = new Map(), editing, choosing, saving = false;
	const get = item => roots.get( item?.workspace_id );
	const display = value => value.replace( /^\\\\\?\\UNC\\/i, "\\\\" ).replace( /^\\\\\?\\(?=[a-z]:\\)/i, "" );
	const title = row => row ? row.name + ( row.archived ? " · 已归档" : "" ) : "默认工作区";
	const option = ( key, name ) => Object.assign( label( "option", name ), { value: key } );
	function options( field, selected ) {
		field.replaceChildren();
		if( field === filter ) {
			field.append( option( "", "全部工作区" ), option( "none", "默认工作区" ) );
		} else { field.append( option( "", field === target ? "默认工作区" : "选择工作区" ) ); }
		if( field === choice && linking ) { field.append( option( "default", "默认工作区" ) ); }
		const names = new Set( [ "默认工作区" ] ), repeated = new Set();
		for( const row of roots.values() ) { if( names.has( row.name ) ) { repeated.add( row.name ); } names.add( row.name ); }
		for( const row of roots.values() ) {
			if( row.archived && field !== filter ) { continue; }
			const item = option( row.id, title( row ) + ( repeated.has( row.name ) ? " · " + display( row.path ) : "" ) );
			item.title = display( row.path );
			field.append( item );
		}
		field.value = selected || "";
		if( !field.value ) { field.value = ""; }
	}
	function set( rows ) {
		roots = new Map( ( rows || [] ).map( row => [ row.id, row ] ) );
		options( filter, filter.value );
	}
	function paint( mode, item ) {
		byId( "add-folder" ).hidden = !mode;
		elements.openSessions.lastElementChild.textContent = mode ? "任务" : "会话";
		byId( "sessions-dialog-title" ).textContent = mode ? "工作区与任务" : "会话";
		const row = get( item );
		folder.hidden = !row;
		attach.hidden = !item || Boolean( row || item.archived );
		folder.disabled = Boolean( row?.archived );
		folder.firstElementChild.textContent = title( row );
		folder.title = row ? ( row.archived ? "已归档 · " : "浏览文件 · " ) + display( row.path ) : "";
		if( !item || !row || row.archived || !files.matches( item.id, row.id ) ) { files.close(); }
		else { files.rename( row ); }
		const scope = roots.get( filter.value );
		edit.hidden = !scope;
		byId( "work-path" ).textContent = scope ? display( scope.path ) : "";
	}
	const problem = message => { error.textContent = message; error.hidden = !message; };
	function show( row ) {
		if( saving || locked() || dialog.open ) { return; }
		editing = row;
		byId( "workspace-heading" ).textContent = row ? "管理工作区" : "添加工作区";
		save.textContent = row ? "保存" : "添加";
		path.value = row ? display( row.path ) : "";
		path.readOnly = Boolean( row );
		alias.value = row?.name || "";
		alias.required = Boolean( row );
		archived.checked = Boolean( row?.archived );
		byId( "folder-archived-label" ).hidden = !row;
		byId( "folder-hint" ).hidden = Boolean( row );
		pick.hidden = Boolean( row ) || typeof window.aetherislePickFolder !== "function";
		problem( "" );
		dialog.showModal();
		( row ? alias : path ).focus();
	}
	byId( "workspace-add" ).onclick = byId( "add-folder" ).onclick = add.onclick = () => show();
	byId( "workspace-close" ).onclick = () => { if( !saving ) { dialog.close(); } };
	dialog.oncancel = event => { if( saving ) { event.preventDefault(); } };
	dialog.onclose = () => { choosing = null; pick.disabled = save.disabled = false; };
	filter.onchange = () => renderSessions();
	edit.onclick = () => show( roots.get( filter.value ) );
	pick.onclick = () => {
		if( choosing || editing ) { return; }
		choosing = crypto.randomUUID();
		pick.disabled = save.disabled = true;
		try { window.aetherislePickFolder( choosing ); }
		catch( failure ) { window.aetherisleFolderPicked( choosing, null, failure.message ); }
	};
	// 关闭后迟到的原生结果不能填到下一次添加窗口。
	window.aetherisleFolderPicked = ( request, value, reason ) => {
		if( !request || request !== choosing || !dialog.open || editing ) { return; }
		choosing = null;
		pick.disabled = save.disabled = false;
		problem( reason || "" );
		if( value ) { path.value = value; alias.focus(); }
	};
	form.onsubmit = async event => {
		event.preventDefault();
		if( saving || choosing ) { return; }
		saving = save.disabled = true;
		const row = editing;
		const change = row ? { action: "update", id: row.id, revision: row.revision, name: alias.value, archived: archived.checked }
			: { action: "add", path: path.value, name: alias.value };
		try {
			const result = await ( await api( "/api/personal/workspaces", { method: "POST", body: JSON.stringify( change ) } ) ).json();
			dialog.close();
			await refreshSessions();
			if( assign.open ) {
				options( choice, result.id ); choice.onchange();
			} else if( byId( "publish-dialog" ).open ) {
				options( target, result.id );
				target.onchange();
			} else {
				filter.value = change.archived ? "" : result.id;
				collapsed.delete( result.id );
				renderSessions();
			}
		} catch( failure ) {
			if( dialog.open ) { problem( failure.message ); }
			else { showError( failure ); }
		} finally { saving = save.disabled = false; }
	};
	const assignSave = byId( "assign-save" ), assignError = byId( "assign-error" );
	let assigning, assigningBusy = false, linking = false;
	const note = byId( "assign-note" ), taskNote = note.textContent;
	attach.onclick = () => choose( false );
	byId( "link-conversation" ).onclick = () => choose( true );
	function choose( social ) {
		if( locked() || assigningBusy ) { return; }
		assigning = state.selected;
		linking = social;
		byId( "assign-heading" ).textContent = social ? "链接到工作区" : "关联工作区";
		assignSave.textContent = social ? "链接" : "关联";
		note.textContent = social ? "两处显示同一段对话。对方不会获得工作区文件或工具权限。" : taskNote;
		assignError.hidden = true;
		options( choice, "" ); choice.onchange();
		assign.showModal();
	};
	byId( "assign-close" ).onclick = () => { if( !assigningBusy ) { assign.close(); } };
	byId( "assign-add" ).onclick = () => show();
	assign.oncancel = event => { if( assigningBusy ) { event.preventDefault(); } };
	choice.onchange = () => {
		const row = roots.get( choice.value );
		byId( "assign-path" ).textContent = row ? display( row.path ) : "";
		assignSave.disabled = !row && !( linking && choice.value === "default" );
	};
	byId( "assign-form" ).onsubmit = async event => {
		event.preventDefault();
		if( assigningBusy || assigning !== state.selected || !choice.value ) { return; }
		const workspace_id = choice.value;
		assigningBusy = assignSave.disabled = choice.disabled = byId( "assign-add" ).disabled = true;
		try {
			const change = linking ? { action: "link", session: assigning, workspace_id } : { action: "assign", task: assigning, workspace_id };
			await api( "/api/personal/workspaces", { method: "POST", body: JSON.stringify( change ) } );
			collapsed.delete( workspace_id === "default" ? "none" : workspace_id );
			assign.close();
			await refreshSessions();
		} catch( failure ) {
			if( assign.open ) { assignError.textContent = failure.message; assignError.hidden = false; }
			else { showError( failure ); }
		} finally { assigningBusy = assignSave.disabled = choice.disabled = byId( "assign-add" ).disabled = false; }
	};
	const matches = ( item, needle ) => {
		const row = get( item );
		return Boolean( row && ( row.name + "\n" + display( row.path ) ).toLocaleLowerCase().includes( needle ) );
	};
	function visible( item, board ) {
		const key = item?.workspace_id || "none";
		if( board && filter.value ) { return filter.value === key; }
		return !get( item )?.archived || elements.showArchived.checked || ( !board && byId( "work-overview" ).hidden && item.id === state.selected );
	}
	// 工作区标题行单独处理折叠、新任务与管理。任务行沿用原会话菜单和键盘操作。
	function groups( list, needle ) {
		const sections = new Map();
		function section( row ) {
			const id = row?.id || "none";
			if( sections.has( id ) ) { return sections.get( id ); }
			const group = label( "section", "" ), head = label( "div", "" ), body = label( "div", "" );
			group.className = "project-group";
			head.className = "project-head";
			group.dataset.workspace = id;
			const toggle = label( "button", "" );
			toggle.type = "button";
			toggle.dataset.icon = "folder";
			toggle.title = row ? display( row.path ) : "默认工作区";
			toggle.append( label( "strong", title( row ) ) );
			function expand( yes ) { body.hidden = !yes; toggle.setAttribute( "aria-expanded", String( yes ) ); }
			expand( Boolean( needle ) || !collapsed.has( id ) );
			toggle.onclick = () => {
				if( body.hidden ) { collapsed.delete( id ); } else { collapsed.add( id ); }
				expand( body.hidden );
			};
			head.append( toggle );
			function action( icon, hint, run ) {
				const button = label( "button", "" );
				button.type = "button";
				button.dataset.icon = icon;
				button.title = hint;
				button.setAttribute( "aria-label", title( row ) + " · " + hint );
				button.onclick = run;
				head.append( button );
			}
			if( !row?.archived ) { action( "plus", "新任务", () => {
				if( elements.sessionsDialog.open ) { elements.sessionsDialog.close(); }
				create( row?.id || "" );
			} ); }
			if( row ) {
				action( "more", "管理工作区", () => show( row ) );
				toggle.oncontextmenu = event => { event.preventDefault(); show( row ); };
			}
			group.append( head, body );
			list.append( group );
			sections.set( id, body );
			return body;
		}
		if( !needle ) {
			section( null );
			for( const row of roots.values() ) {
				if( !row.archived || elements.showArchived.checked ) { section( row ); }
			}
		}
		return ( id, node ) => section( get( task( id ) ) ).append( node );
	}
	function prepare( preferred ) {
		options( target, preferred );
		return !preferred || Boolean( target.value );
	}
	return { set, paint, title, get, display, groups, matches, visible, prepare, target, files,
		selected: () => roots.get( filter.value )?.id || "",
		reset: () => { filter.value = ""; },
		disable: value => { target.disabled = add.disabled = value; } };
}

function createProjectFiles( button, label ) {
	const panel = byId( "project-files" ), list = byId( "file-list" ), text = byId( "file-text" );
	const crumbs = byId( "file-crumbs" ), status = byId( "files-status" ), search = byId( "files-filter" );
	const actions = byId( "file-actions" ), up = byId( "files-up" );
	let session, project, parts = [], entries = [], request;
	const matches = ( id, key ) => id === session && project?.id === key;
	function showStatus( value ) { status.textContent = value; status.hidden = !value; }
	function close() {
		if( panel.hidden ) { return; }
		request?.abort();
		request = session = project = null;
		parts = entries = [];
		search.value = text.textContent = "";
		byId( "project-label" ).textContent = "";
		byId( "project-label" ).title = "";
		showStatus( "" );
		crumbs.replaceChildren();
		list.replaceChildren();
		panel.hidden = true;
		button.setAttribute( "aria-expanded", "false" );
	}
	function draw() {
		const needle = search.value.trim().toLocaleLowerCase();
		list.replaceChildren();
		for( const row of entries ) {
			if( needle && !row.name.toLocaleLowerCase().includes( needle ) ) { continue; }
			const entry = label( "button", "" );
			entry.type = "button";
			entry.dataset.icon = row.directory ? "folder" : "file";
			entry.append( label( "span", row.name ) );
			entry.title = row.name;
			if( !row.directory ) { entry.append( label( "small", Math.ceil( row.size / 1024 ) + " KiB" ) ); }
			entry.onclick = () => visit( [ ...parts, row.name ] );
			list.append( entry );
		}
		if( !list.childElementCount ) { list.append( label( "p", needle ? "没有匹配项" : "此目录没有可显示的文件" ) ); }
	}
	function location() {
		crumbs.replaceChildren();
		up.disabled = !parts.length;
		[project.name, ...parts].forEach( ( name, index ) => {
			const item = label( "button", name );
			item.type = "button";
			item.title = name;
			item.onclick = () => visit( parts.slice( 0, index ) );
			crumbs.append( item );
		} );
		crumbs.scrollLeft = crumbs.scrollWidth;
	}
	async function visit( next ) {
		request?.abort();
		const current = request = new AbortController();
		showStatus( "读取中…" );
		try {
			const response = await api( "/api/personal/tasks/" + encodeURIComponent( session ) + "/files", {
				method: "POST", signal: current.signal, body: JSON.stringify( { parts: next } ),
			} );
			const data = await response.json();
			// 切换会话、回到日常或再次点开文件，都使旧请求失效。
			if( current !== request || state.selected !== session ) { return; }
			parts = next;
			location();
			const preview = typeof data.text === "string";
			entries = data.items || [];
			text.hidden = actions.hidden = !preview;
			list.hidden = search.hidden = preview;
			text.textContent = preview ? data.text : "";
			list.replaceChildren();
			search.value = "";
			if( preview ) { text.scrollTop = text.scrollLeft = 0; }
			else { draw(); list.scrollTop = 0; }
			showStatus( [ data.limited && "仅显示前 500 项", data.skipped && "已略过受限或不可读的项目" ].filter( Boolean ).join( " · " ) );
		} catch( failure ) {
			if( current !== request ) { return; }
			showStatus( failure.message );
			if( !text.hidden ) { text.textContent = ""; text.hidden = actions.hidden = true; }
		} finally { if( request === current ) { request = null; } }
	}
	function rename( row ) {
		if( project?.name === row.name ) { return; }
		project = row;
		byId( "project-label" ).textContent = row.name;
		byId( "project-label" ).title = button.title;
		location();
	}
	function open( id, row ) {
		if( matches( id, row.id ) ) { return; }
		close();
		session = id;
		panel.hidden = false;
		rename( row );
		button.setAttribute( "aria-expanded", "true" );
		search.hidden = actions.hidden = text.hidden = true;
		visit( [] );
	}
	function insert( content ) {
		const prompt = elements.prompt;
		if( request || text.hidden || !session || session !== state.selected || state.loading || prompt.disabled || prompt.readOnly ) {
			showStatus( "请等当前任务准备好后再试" ); return;
		}
		let value = parts.join( "/" );
		if( content ) {
			const selection = window.getSelection?.();
			const excerpt = selection && !selection.isCollapsed && text.contains( selection.anchorNode ) && text.contains( selection.focusNode )
				? selection.toString() : text.textContent;
			if( !excerpt ) { showStatus( "文件内容为空" ); return; }
			const tick = String.fromCharCode( 96 );
			const fence = tick.repeat( Math.max( 3, ...( excerpt.match( /`{3,}/g ) || [] ).map( run => run.length + 1 ) ) );
			value += "\n" + fence + "\n" + excerpt + "\n" + fence;
		}
		const next = prompt.value + ( prompt.value ? "\n\n" : "" ) + value + "\n";
		if( next.length > prompt.maxLength || new TextEncoder().encode( next ).length > 262144 ) {
			showStatus( "超出草稿上限，请选中较短的片段" ); return;
		}
		prompt.value = next;
		prompt.dispatchEvent( new Event( "input", { bubbles: true } ) );
		showStatus( "已加入当前任务草稿" );
		if( byId( "task-inspector" ).getAttribute( "aria-modal" ) === "true" ) { byId( "files-close" ).click(); }
		prompt.focus();
	}
	up.onclick = () => visit( parts.slice( 0, -1 ) );
	search.oninput = draw;
	byId( "files-refresh" ).onclick = () => visit( parts );
	byId( "insert-path" ).onclick = () => insert( false );
	byId( "insert-text" ).onmousedown = event => event.preventDefault();
	byId( "insert-text" ).onclick = () => insert( true );
	return { open, close, matches, rename };
}
