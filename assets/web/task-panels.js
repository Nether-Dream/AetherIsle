// AetherIsle · ND-Astralan · 2027-01-01
// 面板是窗口自己的选择。档案、任务和执行状态来自同一个本机服务。
function createTaskPanels() {
	const nav = byId( "panel-switch" ), daily = byId( "open-daily" ), work = byId( "open-work" );
	const publish = byId( "publish-task" ), dialog = byId( "publish-dialog" );
	const title = byId( "task-title" ), text = byId( "task-body" ), error = byId( "publish-error" );
	const board = byId( "work-overview" ), strip = byId( "work-strip" );
	const channels = { chat: "日常对话", work: "工作台", qq: "QQ", telegram: "Telegram", local: "本机" };
	const statuses = { pending: "待开始", running: "运行中", completed: "本轮已回复", cancelled: "已停止", failed: "本轮失败", interrupted: "已中断" };
	let tasks = new Map(), enabled = false, posting = false, request, scope, timer, pollBusy = false;
	let lastChat = null, lastWork = null, signature = "", active = new Set(), view = 0;
	const working = () => !board.hidden || tasks.has( state.selected );
	const source = item => Object.hasOwn( channels, item.channel ) ? channels[item.channel] : item.channel;
	const status = item => item.archived ? "已归档" : active.has( item.id ) ? "运行中" : statuses[item.status] || "待查看";
	const locked = () => !state.ready || state.loading || state.managing || state.attachmentLoading || submitting || queuePosting || posting || state.closing;
	const failures = new Map();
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

	function controlsChanged() {
		if( !enabled ) { return; }
		const blocked = Boolean( locked() );
		for( const button of [ daily, work, publish, byId( "work-all" ), byId( "board-create" ), byId( "task-origin" ) ] ) { button.disabled = blocked; }
		if( working() ) { elements.newButton.disabled = blocked; }
		if( board.hidden && tasks.has( state.selected ) ) {
			byId( "task-progress" ).textContent = busy() ? "运行中" : status( tasks.get( state.selected ) );
		}
		if( !board.hidden ) { byId( "current-actions" ).hidden = true; }
	}

	function drawBoard() {
		const rows = byId( "work-rows" ), filter = elements.search.value.trim().toLocaleLowerCase();
		const list = [...tasks.values()].filter( row => elements.showArchived.checked || !row.archived );
		const titles = new Map( state.sessions.map( item => [ item.id, item.title ] ) );
		const count = key => list.filter( item => status( item ) === key ).length;
		byId( "work-counts" ).textContent = count( "待开始" ) + " 待开始 · " + count( "运行中" ) + " 运行中";
		rows.replaceChildren();
		for( const item of list ) {
			if( filter && !( titles.get( item.id ) || "" ).toLocaleLowerCase().includes( filter ) && !item.id.includes( filter ) ) { continue; }
			const row = document.createElement( "button" );
			row.type = "button";
			row.append( label( "strong", titles.get( item.id ) || "任务" ), label( "small", source( item ) ),
				label( "span", status( item ) ), label( "time", displayDate( item.updated ) ) );
			row.dataset.progress = item.status;
			row.onclick = () => open( item.id );
			rows.append( row );
		}
		if( !rows.childElementCount ) { rows.append( label( "p", filter ? "没有匹配的任务" : "还没有待处理的任务" ) ); }
	}

	function paint() {
		if( !enabled ) { return; }
		const mode = working(), item = tasks.get( state.selected );
		if( item && !board.hidden ) { byId( "task-route" ).title = byId( "work-path" ).textContent; }
		daily.setAttribute( "aria-pressed", String( !mode ) );
		work.setAttribute( "aria-pressed", String( mode ) );
		document.documentElement.dataset.panel = !mode ? "daily" : board.hidden ? "task" : "board";
		const pending = all().filter( row => row.status === "pending" ).length;
		byId( "work-pending" ).textContent = String( pending );
		byId( "work-pending" ).hidden = !pending;
		byId( "new-label" ).textContent = mode ? "新任务" : "新会话";
		byId( "nav-label" ).textContent = mode ? "任务" : "会话";
		elements.search.placeholder = mode ? "搜索任务    Ctrl + K" : "搜索会话    Ctrl + K";
		publish.hidden = mode;
		strip.hidden = !board.hidden || !item;
		if( !strip.hidden ) {
			byId( "task-route" ).textContent = source( item );
			byId( "task-progress" ).textContent = busy() ? "运行中" : status( item );
			byId( "task-origin" ).hidden = !item.origin;
		}
		if( !board.hidden ) { drawBoard(); }
	}

	function setItems( items ) {
		if( !Array.isArray( items ) ) { return; }
		if( !enabled ) {
			enabled = true;
			nav.hidden = false;
			document.addEventListener( "visibilitychange", schedule );
			schedule();
		}
		signature = JSON.stringify( items );
		tasks = new Map( items.map( item => [ item.id, item ] ) );
	}

	function selected( id ) {
		if( !enabled ) { return; }
		view++;
		board.hidden = true;
		if( tasks.has( id ) ) { lastWork = id; } else { lastChat = id; }
		// 在本窗口内切换时保留两个阅读位置，搜索词不应让另一个面板看起来为空。
		elements.search.value = elements.mobileSearch.value = "";
	}

	async function open( id ) {
		if( locked() ) { return; }
		try {
			if( id === state.selected ) { selected( id ); renderSessions(); return; }
			if( id ) { await selectSession( id ); }
			else { await openBlankChat(); }
		} catch( failure ) { showError( failure ); }
	}
	function overview() {
		if( locked() ) { return; }
		view++;
		board.hidden = false;
		elements.search.value = elements.mobileSearch.value = "";
		renderSessions();
		refreshSessions().catch( showError );
	}
	daily.onclick = () => { if( working() ) { open( lastChat ); } };
	work.onclick = () => {
		if( !working() && lastWork && tasks.has( lastWork ) && !state.archived.has( lastWork ) ) { open( lastWork ); }
		else { overview(); }
	};
	byId( "work-all" ).onclick = overview;
	byId( "task-origin" ).onclick = () => open( tasks.get( state.selected )?.origin );

	function create() {
		if( locked() ) { return; }
		const origin = working() ? null : state.selected;
		const channel = working() ? "work" : "chat";
		const key = channel + ":" + origin;
		if( scope !== key ) {
			title.value = text.value = "";
			request = null;
			scope = key;
		}
		byId( "publish-heading" ).textContent = working() ? "新建任务" : "发布任务";
		byId( "publish-source" ).textContent = origin ? "关联当前会话，只把填写的内容放入工作台。" : "任务保存在工作台，打开后可选择模型并发送。";
		error.hidden = true;
		dialog.showModal();
		text.focus();
	}
	publish.onclick = byId( "board-create" ).onclick = create;
	byId( "publish-close" ).onclick = () => { if( !posting ) { dialog.close(); } };
	dialog.oncancel = event => { if( posting ) { event.preventDefault(); } };
	title.oninput = text.oninput = () => { request = null; };
	byId( "publish-form" ).onsubmit = async event => {
		event.preventDefault();
		if( locked() || !text.value.trim() ) { return; }
		const show = event.submitter?.id === "publish-open";
		posting = true;
		title.disabled = text.disabled = true;
		error.hidden = true;
		controls();
		try {
			// 同一次投递在断线重试时复用编号。没有收到确定回执以前不清空表单。
			request ||= { request_id: crypto.randomUUID(), title: title.value.trim() || [...text.value.trim().split( /\r?\n/ )[0]].slice( 0, 48 ).join( "" ),
				text: text.value, channel: working() ? "work" : "chat", origin: working() ? null : state.selected };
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
		} finally { posting = false; title.disabled = text.disabled = false; controls(); }
	};

	// 一次只查询轻量状态。另一窗口或适配器新发任务时再更新列表，不定时读取消息正文。
	function schedule() {
		clearTimeout( timer );
		if( document.visibilityState === "visible" ) { timer = setTimeout( poll, state.remoteRunning || active.size ? 1300 : 5500 ); }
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
			active = new Set( data.active );
			if( signature !== JSON.stringify( data.tasks ) ) { await refreshSessions(); }
			syncState( null );
			if( locked() || view !== epoch || state.controller || !id || !board.hidden ) { return; }
			if( active.has( id ) && !state.remoteRunning ) { state.remoteRunning = true; controls(); }
			else if( state.remoteRunning && !active.has( id ) ) {
				await selectSession( id );
			}
		} catch( failure ) { syncState( failure ); }
		finally { clearTimeout( deadline ); pollBusy = false; schedule(); }
	}
	return {
		setItems, paint, selected, working, create, controlsChanged, schedule, failed,
		lastError: id => failures.get( id ), clearError: id => failures.delete( id ),
		onBoard: () => !board.hidden, available: () => enabled,
		inPanel: id => !enabled || tasks.has( id ) === working(),
		subtitle: id => tasks.has( id ) ? status( tasks.get( id ) ) + " · " : "",
	};
}
