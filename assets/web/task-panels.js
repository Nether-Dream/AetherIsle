// AetherIsle · ND-Astralan · 2027-01-01
// 面板是窗口自己的选择。档案、任务和执行状态来自同一个本机服务。
const taskPhases = { pending: "待开始", working: "进行中", blocked: "待处理", done: "已完成" };
function createTaskPanels() {
	const nav = byId( "panel-switch" ), daily = byId( "open-daily" ), work = byId( "open-work" );
	const dialog = byId( "publish-dialog" );
	const title = byId( "task-title" ), text = byId( "task-body" ), error = byId( "publish-error" );
	const board = byId( "work-overview" ), strip = byId( "work-strip" );
	const channels = { chat: "社交对话", work: "工作台", qq: "QQ", telegram: "Telegram", local: "本机" };
	const statuses = { pending: "待开始", running: "运行中", completed: "本轮已回复", cancelled: "已停止", failed: "本轮失败", interrupted: "已中断" };
	let tasks = new Map(), enabled = false, posting = false, request, scope, timer, pollBusy = false;
	let lastChat = null, lastWork = null, signature = "", active = new Set(), view = 0;
	let social = new Map(), linkedView = false;
	const record = id => tasks.get( id ) || social.get( id );
	const working = () => !board.hidden || tasks.has( state.selected ) || linkedView;
	const source = item => Object.hasOwn( channels, item.channel ) ? channels[item.channel] : item.channel;
	const turn = item => active.has( item.id ) ? "运行中" : statuses[item.status] || "待查看";
	const status = item => item.archived ? "已归档" : active.has( item.id ) ? "运行中" : taskPhases[item.phase] || turn( item );
	const locked = () => !state.ready || state.loading || state.managing || state.attachmentLoading || submitting || queuePosting || posting || state.closing;
	const failures = new Map(), changedSessions = new Set();
	let seenMessage = 0;
	const banner = byId( "work-sync" );
	function syncState( failure ) {
		banner.hidden = !failure;
		byId( "work-sync-error" ).textContent = failure ? "任务状态未同步，显示上次结果 · " + failure.message : "";
	}
	function failed( id, reason ) {
		failures.set( id, reason || "回复连接中断，请检查任务记录。" );
		if( state.selected === id && board.hidden ) { notice( failures.get( id ) ); }
	}
	byId( "work-retry" ).onclick = () => { clearTimeout( timer ); poll(); };
	const all = () => [...tasks.values()].filter( item => !item.archived );
	const label = ( tag, value ) => {
		const node = document.createElement( tag );
		node.textContent = value;
		return node;
	};

	const folders = createWorkspaces( { label, task: record, create, locked } );
	bindTaskLink();
	const contact = byId( "social-strip" ), unlink = byId( "unlink-conversation" ), link = byId( "link-conversation" );
	const sender = id => {
		const peer = social.get( id );
		return peer && peer.channel !== "local" ? peer.label + " · " + source( peer ) : "";
	};
	unlink.onclick = async () => {
		const session = state.selected, link_id = social.get( session )?.link_id;
		if( locked() || !link_id ) { return; }
		posting = true;
		controls();
		try {
			await api( "/api/personal/workspaces", { method: "POST", body: JSON.stringify( { action: "unlink", session, link_id } ) } );
			await refreshSessions();
		} catch( failure ) { showError( failure ); }
		finally { posting = false; controls(); }
	};
	const progress = createTaskProgress( open, source, label );
	const related = byId( "related-work" ), update = byId( "task-update" );
	function linked() {
		if( !state.selected ) { return []; }
		// 归档记录仍可查进度。快捷入口优先继续尚未归档的任务，组内沿用服务端顺序。
		const current = [], archived = [];
		for( const item of tasks.values() ) {
			if( item.origin !== state.selected ) { continue; }
			const list = item.archived || folders.get( item )?.archived ? archived : current;
			list.push( item );
		}
		return current.concat( archived );
	}
	const jump = byId( "linked-open" );
	const inspector = createTaskInspector( { folders, open, source, status, label, locked } );
	update.onclick = () => {
		const item = tasks.get( state.selected );
		if( item ) { progress.show( [ item ], true ); }
	};
	related.onclick = () => progress.show( linked(), false );
	// 只跳转到已建立的任务关系。普通聊天中提到文件夹名称不会触发任务。
	jump.onclick = () => {
		if( !working() && linked().some( item => item.id === jump.dataset.task ) ) { open( jump.dataset.task ); }
	};

	function controlsChanged() {
		if( !enabled ) { return; }
		const blocked = Boolean( locked() );
		for( const button of [ daily, work, link, unlink, related, jump, update, byId( "work-all" ), byId( "board-create" ), byId( "task-origin" ) ] ) { button.disabled = blocked; }
		inspector.refresh();
		if( working() ) { elements.newButton.disabled = blocked; }
		if( board.hidden && tasks.has( state.selected ) ) {
			const item = tasks.get( state.selected );
			byId( "task-progress" ).textContent = busy() ? "运行中" : item.archived ? "已归档" :
				item.status === "pending" && item.phase ? "" : turn( item );
		}
		if( !board.hidden ) { byId( "current-actions" ).hidden = true; }
	}

	function drawBoard() {
		const rows = byId( "work-rows" ), filter = elements.search.value.trim().toLocaleLowerCase();
		const list = [...tasks.values()].filter( row => ( elements.showArchived.checked || !row.archived ) && folders.visible( row, true ) );
		const titles = new Map( state.sessions.map( item => [ item.id, item.title ] ) );
		for( const row of state.sessions ) {
			const peer = social.get( row.id );
			if( !peer?.link_id || !folders.visible( peer, true ) ) { continue; }
			const archived = state.archived.has( peer.id );
			if( !archived || elements.showArchived.checked ) { list.push( { ...peer, archived, updated: row.updated_at } ); }
		}
		const count = key => list.filter( item => status( item ) === key ).length;
		byId( "work-counts" ).textContent = [ "待开始", "运行中", "进行中", "待处理", "已完成" ]
			.map( phase => [ phase, count( phase ) ] ).filter( ( [ , n ] ) => n ).map( ( [ phase, n ] ) => n + " " + phase ).join( " · " );
		rows.replaceChildren();
		for( const item of list ) {
			if( filter && !( titles.get( item.id ) || "" ).toLocaleLowerCase().includes( filter ) && !item.id.includes( filter ) && !folders.matches( item, filter ) ) { continue; }
			const row = document.createElement( "button" );
			row.type = "button";
			const heading = label( "strong", titles.get( item.id ) || "任务" );
			heading.append( label( "small", folders.title( folders.get( item ) ) ) );
			const activity = item.link_id ? ( item.archived ? "已归档" : "已链接" ) : status( item );
			row.append( heading, label( "small", source( item ) ),
				label( "span", activity ), label( "time", displayDate( item.updated ) ) );
			row.dataset.progress = item.link_id ? "linked" : item.archived ? "archived" : active.has( item.id ) ? "running" : item.phase || item.status;
			row.title = titles.get( item.id ) + " · " + activity;
			row.onclick = () => open( item.id );
			rows.append( row );
		}
		if( !rows.childElementCount ) { rows.append( label( "p", filter ? "没有匹配的任务或会话" : "还没有待处理的任务" ) ); }
	}

	function paint() {
		if( !enabled ) { return; }
		const mode = working(), item = tasks.get( state.selected );
		folders.paint( mode, board.hidden ? item : null );
		const peer = social.get( state.selected );
		contact.hidden = !board.hidden || !state.selected || Boolean( item );
		if( !contact.hidden ) {
			byId( "social-source" ).textContent = sender( state.selected ) || "本机对话";
			const location = byId( "social-location" );
			location.textContent = peer?.link_id ? folders.title( folders.get( peer ) ) : "";
			location.title = folders.get( peer ) ? folders.display( folders.get( peer ).path ) : "";
			link.hidden = Boolean( peer?.link_id ) || state.archived.has( state.selected );
			unlink.hidden = !peer?.link_id;
		}
		daily.setAttribute( "aria-pressed", String( !mode ) );
		work.setAttribute( "aria-pressed", String( mode ) );
		document.documentElement.dataset.panel = !mode ? "daily" : !board.hidden ? "board" : item ? "task" : "linked";
		const pending = all().filter( row => !folders.get( row )?.archived && status( row ) === "待开始" ).length;
		byId( "work-pending" ).textContent = String( pending );
		byId( "work-pending" ).hidden = !pending;
		byId( "new-label" ).textContent = mode ? "新任务" : "新会话";
		byId( "nav-label" ).textContent = mode ? "任务" : "会话";
		elements.search.placeholder = mode ? "搜索工作区、任务或会话" : "搜索会话    Ctrl + K";
		const links = mode ? [] : linked();
		related.hidden = byId( "task-links" ).hidden = !links.length;
		jump.dataset.task = links[0]?.id || "";
		if( links.length ) {
			const target = links[0];
			byId( "linked-count" ).textContent = links.length + " 项关联任务";
			byId( "linked-title" ).textContent = state.sessions.find( row => row.id === target.id )?.title || "任务";
			byId( "linked-state" ).textContent = status( target ) + " · 查看进度";
			jump.title = "打开「" + byId( "linked-title" ).textContent + "」";
		}
		strip.hidden = !board.hidden || !item;
		inspector.paint( strip.hidden ? null : item, tasks );
		if( !strip.hidden ) {
			byId( "task-route" ).textContent = source( item );
			byId( "task-phase" ).textContent = taskPhases[item.phase] || "";
			update.textContent = item.archived ? "查看进度" : "更新进度";
			byId( "task-origin" ).hidden = !item.origin;
		}
		if( !board.hidden ) { drawBoard(); }
	}

	function setItems( items, workspaces, contacts ) {
		if( !Array.isArray( items ) ) { return; }
		if( !enabled ) {
			enabled = true;
			nav.hidden = false;
			document.addEventListener( "visibilitychange", schedule );
			schedule();
		}
		signature = JSON.stringify( [ items, workspaces, contacts ] );
		social = new Map( ( contacts || [] ).map( item => [ item.id, item ] ) );
		if( linkedView && !social.get( state.selected )?.link_id ) { linkedView = false; }
		folders.set( workspaces );
		tasks = new Map( items.map( item => [ item.id, item ] ) );
	}

	function startOnBoard( previous ) {
		if( !enabled ) { return false; }
		if( previous && state.sessions.some( row => row.id === previous ) && !state.archived.has( previous ) ) {
			const task = tasks.get( previous );
			if( task && !task.archived && !folders.get( task )?.archived ) { return false; }
			if( !task ) { lastChat = previous; }
		}
		// 不先加载上次的对话或调用 /select，用户切回时再恢复。
		board.hidden = false;
		renderSessions();
		return true;
	}

	function selected( id, pane ) {
		if( !enabled ) { return; }
		view++;
		// 同一个会话可以从两处进入，所属视图仅是当前窗口的阅读状态。
		linkedView = Boolean( social.get( id )?.link_id && ( pane ? pane === "work" : working() ) );
		board.hidden = true;
		if( tasks.has( id ) ) { lastWork = id; } else { lastChat = id; }
		seenMessage = record( id )?.message_seq ?? 0;
		changedSessions.delete( id );
		// 在本窗口内切换时保留两个阅读位置，搜索词不应让另一个面板看起来为空。
		elements.search.value = elements.mobileSearch.value = "";
	}

	async function open( id, pane ) {
		if( locked() ) { return; }
		try {
			if( id === state.selected ) {
				const stale = changedSessions.has( id ) || seenMessage !== ( record( id )?.message_seq ?? 0 );
				selected( id, pane ); renderSessions(); controls();
				if( stale ) { changed( id ); }
				return;
			}
			if( id ) { await selectSession( id, false, pane ); }
			else { await openBlankChat(); }
		} catch( failure ) { showError( failure ); }
	}
	async function overview() {
		if( locked() ) { return; }
		const epoch = view;
		try {
			// 先确认原会话的草稿落盘，冲突时留在输入框，让用户能看到恢复操作。
			await drafts?.flush();
			if( locked() || view !== epoch ) { return; }
			view++;
			board.hidden = false;
			elements.search.value = elements.mobileSearch.value = "";
			renderSessions();
			await refreshSessions();
		} catch( failure ) { showError( failure ); }
	}
	daily.onclick = () => { if( working() ) { open( lastChat, "social" ); } };
	work.onclick = () => {
		if( !working() && social.get( state.selected )?.link_id && !folders.get( social.get( state.selected ) )?.archived ) { open( state.selected, "work" ); }
		else if( !working() && lastWork && tasks.has( lastWork ) && !folders.get( tasks.get( lastWork ) )?.archived && !state.archived.has( lastWork ) ) { open( lastWork ); }
		else { overview(); }
	};
	byId( "work-all" ).onclick = () => { folders.reset(); overview(); };
	byId( "task-origin" ).onclick = () => open( tasks.get( state.selected )?.origin, "social" );

	function create( explicit ) {
		if( locked() ) { return; }
		const origin = working() ? null : state.selected;
		const channel = working() ? "work" : "chat";
		const key = channel + ":" + origin;
		const preferred = typeof explicit === "string" ? explicit : scope === key ? folders.target.value :
			!working() ? "" : !board.hidden ? folders.selected() : record( state.selected )?.workspace_id || "";
		if( scope !== key ) {
			title.value = text.value = "";
			request = null;
			scope = key;
		}
		byId( "publish-heading" ).textContent = working() ? "新建任务" : "发布任务";
		byId( "publish-source" ).textContent = origin ? "关联当前会话，只把填写的内容放入工作台。" : "任务保存在工作台，打开后可选择模型并发送。";
		error.hidden = folders.prepare( preferred );
		if( !error.hidden ) { error.textContent = "工作区已归档，请重新选择"; }
		if( request && ( request.workspace_id || "" ) !== folders.target.value ) { request = null; }
		dialog.showModal();
		text.focus();
	}
	byId( "board-create" ).onclick = create;
	byId( "publish-close" ).onclick = () => { if( !posting ) { dialog.close(); } };
	dialog.oncancel = event => { if( posting ) { event.preventDefault(); } };
	folders.target.onchange = title.oninput = text.oninput = () => { request = null; };
	byId( "publish-form" ).onsubmit = async event => {
		event.preventDefault();
		if( locked() || !text.value.trim() ) { return; }
		const show = event.submitter?.id === "publish-open";
		posting = true;
		title.disabled = text.disabled = true;
		folders.disable( true );
		error.hidden = true;
		controls();
		try {
			// 同一次投递在断线重试时复用编号。没有收到确定回执以前不清空表单。
			request ||= { request_id: crypto.randomUUID(), title: title.value.trim() || [...text.value.trim().split( /\r?\n/ )[0]].slice( 0, 48 ).join( "" ),
				text: text.value, workspace_id: folders.target.value || undefined, channel: working() ? "work" : "chat", origin: working() ? null : state.selected };
			const result = await ( await api( "/api/personal/tasks", { method: "POST", body: JSON.stringify( request ) } ) ).json();
			dialog.close();
			request = scope = null;
			title.value = text.value = "";
			await refreshSessions();
			posting = false;
			if( show ) { await open( result.id ); }
			else { notice( "已放入工作台", true ); }
		} catch( failure ) {
			if( dialog.open ) { error.textContent = failure.message; error.hidden = false; }
			else { showError( failure ); }
		} finally { posting = false; title.disabled = text.disabled = false; folders.disable( false ); controls(); }
	};

	function changed( id ) {
		if( !enabled ) { return; }
		if( state.selected === id ) { changedSessions.add( id ); }
		schedule();
	}

	// 后台读消息不用 /select，避免改写用户在其他窗口选中的续聊位置。
	async function refreshCurrent( id, signal ) {
		if( !id || state.selected !== id || state.controller || !board.hidden ) { return; }
		const epoch = view, seq = record( id )?.message_seq ?? 0;
		const data = await ( await api( "/api/sessions/" + encodeURIComponent( id ) + "/messages", { signal } ) ).json();
		if( !Array.isArray( data.messages ) || typeof data.running !== "boolean" ) { throw Error( "会话状态格式不正确" ); }
		if( locked() || view !== epoch || state.selected !== id || state.controller || !board.hidden ) { return; }
		const box = elements.scroll;
		const y = box.scrollHeight - box.scrollTop - box.clientHeight > 4 ? box.scrollTop : null;
		state.remoteRunning = data.running;
		renderMessages( data.messages );
		if( y !== null ) { box.scrollTop = y; }
		seenMessage = seq;
		changedSessions.delete( id );
		if( !data.running ) {
			elements.status.textContent = failures.has( id ) ? "需要处理" : "已同步";
			if( failures.has( id ) ) { notice( failures.get( id ) ); }
			else if( elements.notice.textContent.startsWith( "此会话正在另一个连接中运行" ) ) { notice( "" ); }
		}
		controls();
	}

	// 一次只查询轻量状态。另一窗口或适配器新发任务时再更新列表，不定时读取消息正文。
	function schedule() {
		clearTimeout( timer );
		if( document.visibilityState === "visible" ) { timer = setTimeout( poll, !banner.hidden ? 5500 : state.remoteRunning || active.size ? 1300 : board.hidden && changedSessions.has( state.selected ) ? 350 : 5500 ); }
	}
	async function poll() {
		if( pollBusy ) { return; }
		if( locked() || document.visibilityState !== "visible" || document.querySelector( "dialog[open]" ) ) { schedule(); return; }
		pollBusy = true;
		const id = state.selected, epoch = view;
		const controller = new AbortController();
		const deadline = setTimeout( () => controller.abort(), 7000 );
		try {
			const data = await ( await api( "/api/personal/tasks", { signal: controller.signal } ) ).json();
			if( locked() || view !== epoch ) { return; }
			if( !Array.isArray( data.tasks ) || !Array.isArray( data.active ) ) { throw Error( "任务列表格式不正确" ); }
			const activityChanged = data.active.length !== active.size || data.active.some( key => !active.has( key ) );
			active = new Set( data.active );
			if( signature !== JSON.stringify( [ data.tasks, data.workspaces, data.social ] ) ) { await refreshSessions( { signal: controller.signal } ); }
			else if( activityChanged ) { renderSessions(); }
			if( !locked() && view === epoch && !state.controller && id && board.hidden ) {
				if( active.has( id ) ) {
					if( !state.remoteRunning ) { state.remoteRunning = true; controls(); }
				} else if( state.remoteRunning || changedSessions.has( id ) || seenMessage !== ( record( id )?.message_seq ?? 0 ) ) {
					await refreshCurrent( id, controller.signal );
				}
			}
			syncState( null );
		} catch( failure ) { syncState( failure ); }
		finally { clearTimeout( deadline ); pollBusy = false; schedule(); }
	}
	return {
		setItems, paint, startOnBoard, selected, working, create, controlsChanged, schedule, failed, changed, refreshCurrent, sender,
		privateToSocial: id => working() && social.has( id ) && !social.get( id ).link_id,
		lastError: id => failures.get( id ), clearError: id => failures.delete( id ),
		projectPath: id => {
			const row = folders.get( tasks.get( id ) );
			return row && !row.archived ? folders.display( row.path ) : "";
		},
		onBoard: () => !board.hidden, available: () => enabled,
		inPanel: id => !enabled || ( working() ? Boolean( ( tasks.has( id ) || social.get( id )?.link_id ) && folders.visible( record( id ), false ) ) : !tasks.has( id ) ),
		groups: ( list, needle ) => working() ? folders.groups( list, needle ) : null,
		matches: ( id, needle ) => ( working() && folders.matches( record( id ), needle ) ) || sender( id ).toLocaleLowerCase().includes( needle ),
		subtitle: id => {
			const item = tasks.get( id );
			if( !item ) {
				const peer = social.get( id );
				return peer ? ( peer.link_id ? "已链接 · " : "" ) + source( peer ) + " · " : "";
			}
			const via = item.origin ? "来自社交 · " : item.channel !== "work" && item.channel !== "chat" ? source( item ) + " · " : "";
			return via + status( item ) + " · ";
		},
	};
}

// 详情栏只观察已经选中的任务。宽度不足时改成按需打开的抽屉，避免挤压消息和编辑区。
function createTaskInspector( { folders, open, source, status, label, locked } ) {
	const panel = byId( "task-inspector" ), toggle = byId( "inspect-toggle" ), shade = byId( "inspector-shade" );
	const main = document.querySelector( ".main-panel" ), sidebar = document.querySelector( ".sidebar" );
	const tabs = Array.from( panel.querySelectorAll( "nav[aria-label] > button[aria-controls]" ) );
	const folder = byId( "task-folder" ), rows = byId( "inspect-rows" ), fields = byId( "inspect-fields" );
	const list = byId( "inspect-tasks" ), context = byId( "inspect-context" );
	let current, tasks, wide = false, collapsed = false, drawer = false, tab = list.id;
	let opener, lastDetails = "", lastList = "";

	function layout() {
		// 实际空余宽度还会随左侧栏拖动变化，不能只看显示器宽度。
		const width = document.documentElement.clientWidth || window.innerWidth;
		const next = width > 860 && width - sidebar.getBoundingClientRect().width >= 880;
		if( next === wide || sidebar.hidden || sidebar.parentElement.hidden ) { return; }
		const moveFocus = !next && panel.contains( document.activeElement );
		// 被收起的文件页不随窗口再次变宽而重新读盘。
		if( !next || !drawer ) { tab = list.id; }
		wide = next;
		drawer = false;
		render();
		if( moveFocus ) { toggle.focus( { preventScroll: true } ); }
	}
	if( typeof ResizeObserver === "function" ) { new ResizeObserver( layout ).observe( sidebar ); }
	window.addEventListener( "resize", layout );
	layout();

	function refresh() {
		if( !current || panel.hidden || context.hidden ) { return; }
		const row = folders.get( current );
		const details = [
			[ "工作区", folders.title( row ) ],
			[ "来源", source( current ) ],
			[ "模型", byId( "model-name" ).dataset.label ],
			[ "推理强度", byId( "quick-effort" ).hidden ? "" : byId( "quick-effort" ).dataset.level ],
			[ "可用工具", byId( "session-tools" ).dataset.count ],
			[ "已载入消息", String( state.messages.length ) ],
		];
		const signature = JSON.stringify( details );
		if( lastDetails === signature ) { return; }
		lastDetails = signature;
		fields.replaceChildren();
		for( const [ name, value ] of details ) {
			if( value ) { fields.append( label( "dt", name ), label( "dd", value ) ); }
		}
	}

	function siblings( workspace ) {
		const names = new Map( state.sessions.map( row => [ row.id, row.title ] ) );
		const visible = [...tasks.values()].filter( item =>
			( item.workspace_id || null ) === ( current.workspace_id || null ) &&
			( !item.archived || elements.showArchived.checked || item.id === current.id ) );
		const entries = visible.map( item => [ item.id, names.get( item.id ) || "任务", status( item ), item.id === current.id ] );
		byId( "inspect-group" ).textContent = folders.title( workspace ) + " · " + entries.length;
		const signature = JSON.stringify( entries );
		if( lastList === signature ) { return; }
		lastList = signature;
		rows.replaceChildren();
		for( const [ id, name, phase, selected ] of entries ) {
			const button = label( "button", "" );
			button.type = "button";
			button.append( label( "strong", name ), label( "small", phase ) );
			if( selected ) { button.setAttribute( "aria-current", "page" ); }
			button.onclick = () => {
				if( locked() ) { return; }
				if( drawer ) { close(); }
				if( id !== current.id ) { open( id ); }
			};
			rows.append( button );
		}
	}

	function render() {
		const show = Boolean( current ) && ( wide ? !collapsed : drawer );
		const overlay = show && !wide;
		const row = folders.get( current );
		const readable = row && !row.archived;
		if( !readable && tab === "project-files" ) { tab = list.id; }
		toggle.hidden = !current;
		toggle.setAttribute( "aria-expanded", String( show ) );
		panel.hidden = !show;
		if( panel.hasAttribute( "aria-modal" ) !== overlay ) {
			shade.hidden = !overlay;
			main.inert = sidebar.inert = overlay;
			const handle = byId( "sidebar-resize" );
			if( handle ) { handle.inert = overlay; }
			if( overlay ) {
				panel.setAttribute( "role", "dialog" );
				panel.setAttribute( "aria-modal", "true" );
			} else {
				panel.removeAttribute( "role" );
				panel.removeAttribute( "aria-modal" );
			}
		}
		for( const button of tabs ) {
			const key = button.getAttribute( "aria-controls" );
			button.setAttribute( "aria-pressed", String( tab === key ) );
			button.disabled = key === "project-files" && !readable;
			button.title = button.disabled ? "需关联可用的工作区" : "";
		}
		list.hidden = !show || tab !== list.id;
		context.hidden = !show || tab !== context.id;
		// 切换标签时取消在途读取。只有明确打开文件标签才会访问工作区。
		if( show && tab === "project-files" ) { folders.files.open( current.id, row ); }
		else { folders.files.close(); }
		if( !list.hidden ) { siblings( row ); }
		if( !context.hidden ) {
			byId( "inspect-title" ).textContent = state.sessions.find( item => item.id === current.id )?.title || "当前任务";
			refresh();
		}
	}

	function close() {
		if( wide ) { collapsed = true; }
		drawer = false;
		render();
		( opener && !opener.hidden ? opener : toggle ).focus( { preventScroll: true } );
	}
	function reveal( anchor, next ) {
		if( !current ) { return; }
		if( !panel.hidden && tab === next ) { close(); return; }
		opener = anchor;
		tab = next;
		if( wide ) { collapsed = false; } else { drawer = true; }
		render();
		panel.querySelector( '[aria-pressed="true"]' )?.focus( { preventScroll: true } );
	}
	for( const button of tabs ) {
		button.onclick = () => { tab = button.getAttribute( "aria-controls" ); render(); };
	}
	toggle.onclick = () => reveal( toggle, tab );
	folder.onclick = () => reveal( folder, "project-files" );
	shade.onclick = byId( "files-close" ).onclick = close;
	panel.addEventListener( "keydown", event => {
		if( event.key === "Escape" && !event.isComposing ) { event.preventDefault(); close(); }
	} );
	byId( "inspect-prompts" ).onclick = () => {
		if( drawer ) { close(); }
		byId( "nav-prompts" ).click();
	};

	function paint( item, all ) {
		if( current?.id !== item?.id ) {
			tab = list.id;
			drawer = false;
			opener = null;
			// 归档、返回社交或切换任务时，不保留上一条会话的明细。
			rows.replaceChildren();
			fields.replaceChildren();
			byId( "inspect-title" ).textContent = byId( "inspect-group" ).textContent = "";
			lastDetails = lastList = "";
		}
		current = item;
		tasks = all;
		render();
	}
	return { paint, refresh };
}

// 进度只存在任务记录里。来源会话共用同一个查看入口，不往消息历史或输入框写入说明。
function createTaskProgress( open, source, label ) {
	const dialog = byId( "progress-dialog" ), history = byId( "progress-history" ), form = byId( "progress-form" );
	const choice = byId( "progress-choice" ), name = byId( "progress-name" ), go = byId( "progress-open" );
	const phase = byId( "progress-phase" ), note = byId( "progress-note" ), save = byId( "progress-save" );
	const reload = byId( "progress-reload" ), error = byId( "progress-error" ), close = byId( "progress-close" );
	const drafts = new Map();
	let items, current, editing, generation = 0, previous = null, request, writing = false;
	const url = item => "/api/personal/tasks/" + encodeURIComponent( item.id ) + "/progress";
	const title = item => state.sessions.find( entry => entry.id === item.id )?.title || "任务";
	function warning( message = "", retry = false ) {
		error.textContent = message;
		error.hidden = !message;
		reload.hidden = !retry;
	}
	function draw( entries ) {
		history.replaceChildren();
		if( !entries.length ) { history.append( label( "p", "还没有进度记录" ) ); }
		for( const entry of entries ) {
			const row = document.createElement( "article" );
			row.append( label( "strong", taskPhases[entry.phase] ), label( "time", displayDate( entry.at ) ) );
			if( entry.note ) { row.append( label( "p", entry.note ) ); }
			history.append( row );
		}
		if( entries.length === 30 ) { history.append( label( "small", "显示最近 30 条进度" ) ); }
		history.scrollTop = 0;
	}
	function remember() {
		if( !editing ) { return; }
		request = null;
		drafts.set( current.id, { phase: phase.value, note: note.value, previous } );
	}
	phase.onchange = note.oninput = remember;

	async function read( acknowledge = false ) {
		const epoch = ++generation, item = current;
		save.disabled = true;
		form.hidden = true;
		warning();
		history.replaceChildren( label( "p", "正在读取进度…" ) );
		name.textContent = title( item );
		try {
			const entries = await ( await api( url( item ) ) ).json();
			if( generation !== epoch || !dialog.open ) { return; }
			if( !Array.isArray( entries ) ) { throw Error( "进度格式不正确" ); }
			draw( entries );
			if( !editing ) { return; }
			const draft = drafts.get( item.id );
			previous = entries[0]?.revision ?? null;
			// 上次断线后服务端可能已收到提交，可直接用新读回的记录核对。
			if( draft?.request && entries.some( entry => entry.revision === draft.request.revision ) ) {
				drafts.delete( item.id );
			}
			const pending = drafts.get( item.id );
			request = pending?.request ?? null;
			phase.value = pending?.phase || entries[0]?.phase || "working";
			note.value = pending?.note || "";
			form.hidden = false;
			byId( "progress-audience" ).textContent = item.bound ? "发起任务的 " + source( item ) + " 私聊可查询最新状态和说明。" :
				item.origin ? "来源会话可查看，不会加入聊天记录。" : "保存在本机任务中。";
			if( pending && previous !== pending.previous ) {
				if( !acknowledge ) { warning( "其他窗口已更新，草稿已保留。请先核对最新进度。", true ); return; }
				remember();
			}
			save.disabled = false;
		} catch( failure ) {
			if( generation === epoch ) { history.replaceChildren(); warning( failure.message, true ); }
		}
	}
	function show( rows, editable ) {
		if( !rows.length || writing || dialog.open ) { return; }
		items = rows;
		current = items[0];
		editing = editable && !current.archived;
		choice.hidden = items.length < 2;
		name.hidden = !choice.hidden;
		go.hidden = editable;
		choice.replaceChildren();
		if( !choice.hidden ) {
			for( const item of items ) {
				const option = label( "option", title( item ) + " · " + ( item.archived ? "已归档" : taskPhases[item.phase] || "查看" ) );
				option.value = item.id;
				choice.append( option );
			}
			choice.value = current.id;
		}
		dialog.showModal();
		read();
	}
	choice.onchange = () => {
		current = items.find( item => item.id === choice.value );
		read();
	};
	reload.onclick = () => read( true );
	close.onclick = () => { if( !writing ) { dialog.close(); } };
	go.onclick = () => { dialog.close(); open( current.id ); };
	dialog.oncancel = event => { if( writing ) { event.preventDefault(); } };
	form.onsubmit = async event => {
		event.preventDefault();
		if( !editing || writing || save.disabled ) { return; }
		request ||= { revision: crypto.randomUUID(), previous, phase: phase.value, note: note.value.trim() };
		drafts.set( current.id, { ...request, request } );
		writing = close.disabled = phase.disabled = note.disabled = save.disabled = true;
		warning();
		try {
			const reply = await ( await api( url( current ), { method: "POST", body: JSON.stringify( request ) } ) ).json();
			if( reply.revision !== request.revision ) { throw Error( "更新回执不一致，请核对最新进度。" ); }
			drafts.delete( current.id );
			dialog.close();
			try { await refreshSessions(); }
			catch( failure ) { showError( Error( "进度已保存，列表刷新失败。" + failure.message ) ); }
		} catch( failure ) {
			warning( failure.message, true );
			save.disabled = failure.status === 409;
		} finally { writing = close.disabled = phase.disabled = note.disabled = false; }
	};
	return { show };
}

// 本机连接只暴露给用户安装的适配器。界面不索取平台令牌，也不在后台启动机器人。
function bindTaskLink() {
	const dialog = byId( "task-link" ), toggle = byId( "link-auto" ), config = byId( "link-config" );
	const field = byId( "link-platform" ), error = byId( "link-error" ), copy = byId( "link-copy" );
	const url = "/api/personal/tasks/connection";
	let details, busy = false;
	function render() {
		const channel = field.value || "qq";
		const endpoint = details.enabled ? { port_file: details.file } : { port: Number( location.port ) };
		config.value = JSON.stringify( { ...endpoint, profile: details.profile, bindings: [
			{ channel, instance: "填写机器人编号", social: byId( "link-social" ).checked, tasks: true, owner: channel === "qq" ? "填写用户 OpenID" : "填写私聊用户 ID", hermes_profile: "" }
		] }, null, 2 );
		copy.textContent = "复制配置";
	}
	async function sync( save ) {
		if( busy ) { return; }
		busy = true;
		error.hidden = config.hidden = true;
		toggle.disabled = field.disabled = copy.disabled = true;
		try {
			if( save ) { await api( url, { method: "POST", body: JSON.stringify( { enabled: toggle.checked } ) } ); }
			details = await ( await api( url ) ).json();
			if( !details.profile || details.profile !== currentProfileId ) { throw Error( "需要有效的个人档案" ); }
			toggle.checked = details.enabled;
			config.hidden = false;
			toggle.disabled = field.disabled = copy.disabled = false;
			render();
		} catch( failure ) {
			error.hidden = false;
			error.textContent = failure.message;
		} finally { busy = false; }
	}
	byId( "link-open" ).onclick = () => { dialog.showModal(); sync( false ); };
	byId( "link-close" ).onclick = () => dialog.close();
	toggle.onchange = () => sync( true );
	field.onchange = byId( "link-social" ).onchange = render;
	copy.onclick = async () => {
		try { await navigator.clipboard.writeText( config.value ); copy.textContent = "已复制"; }
		catch( failure ) { config.select(); error.hidden = false; error.textContent = "剪贴板不可用，请按 Ctrl + C 复制。"; }
	};
}
