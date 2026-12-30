/*
Project Path  ->  HermesAgent :: assets/web/workbench.js :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-26 10:15:00 Mon
*/
"use strict";
( () => {
	// 个人版没有完整工作台的服务，不创建面板，也不轮询这些接口。
	if( document.documentElement.dataset.mode === "personal" ) { return; }
	const node = ( tag, text, className ) => { const item = document.createElement( tag ); if( text ) { item.textContent = text; } if( className ) { item.className = className; } return item; };
	const button = ( text, action ) => { const item = node( "button", text, "secondary-button" ); item.type = "button"; item.addEventListener( "click", action ); return item; };
	const dialog = node( "dialog" ); dialog.id = "workbench-dialog";
	const heading = node( "div", "", "dialog-heading" ); heading.append( node( "h2", "工作台" ), button( "关闭", () => dialog.close() ) );
	const layout = node( "div", "", "workbench-layout" ), tabs = node( "nav", "", "workbench-tabs" ), body = node( "section", "", "workbench-body" ), status = node( "p", "", "workbench-status" ); status.setAttribute( "role", "status" );
	layout.append( tabs, body ); dialog.append( heading, layout, status ); document.body.append( dialog );
	let generation = 0, executing = false, catalog = [];
	const names = { read_file: "读取文件", write_file: "写入文件", list_directory: "查看目录", search_files: "搜索文件", patch: "修改文件", edit_file: "精确编辑文件", read_document: "读取文档", terminal: "执行命令", process_manage: "后台进程", memory_aiws_manage: "事实与实体", memory_aiws_search: "搜索记忆", memory_aiws_read: "读取记忆", memory_aiws_queue: "记忆候选", feedback_aiws_list: "反馈记录", feedback_aiws_record: "新增反馈", model_aiws_status: "资源状态", model_aiws_load: "加载资源", model_aiws_unload: "卸载资源", skills_list: "技能目录", skill_view: "阅读技能", todo: "待办事项", session_search: "搜索会话" };
	const fieldNames = { path: "路径", content: "内容", query: "搜索内容", name: "名称", action: "操作", limit: "最多返回", offset: "起始位置", command: "命令", file_path: "文件路径", question: "问题", timeout: "超时秒数", category: "分类", id: "编号", status: "状态", detail: "详细说明", title: "标题" };
	const path = ( operation ) => "/api/sessions/" + encodeURIComponent( state.selected ) + "/" + operation;
	const load = async ( url, options ) => ( await api( url, options ) ).json();
	const pretty = ( value ) => typeof value === "string" ? value : JSON.stringify( value, null, 2 );
	const show = ( value ) => { const output = node( "pre", pretty( value ) ); body.append( output ); return output; };
	async function operate( action, duringTurn = false ) {
		if( executing ) { return; } if( ( busy() && !duringTurn ) || state.managing || state.loading || state.attachmentLoading ) { status.textContent = "请等待当前操作完成后再继续。"; return; } executing = true; state.managing = true; controls(); status.textContent = "正在处理…";
		const lockedControls = [ ...dialog.querySelectorAll( "button, input, textarea, select" ) ].map( ( control ) => ( { control, disabled: control.disabled } ) ); for( const { control } of lockedControls ) { control.disabled = true; }
		try { await action(); status.textContent = "已完成"; } catch( error ) { status.textContent = error.message; }
		finally { executing = false; state.managing = false; for( const { control, disabled } of lockedControls ) { control.disabled = disabled; } controls(); }
	}
	function toolForm( tool ) {
		const form = node( "form" ), description = node( "p", tool.description, "workbench-note" ), fields = [];
		form.append( description );
		for( const [ key, schema ] of Object.entries( tool.parameters.properties || {} ) ) {
			const label = node( "label", fieldNames[ key ] || key ), input = node( schema.enum ? "select" : [ "object", "array" ].includes( schema.type ) || key === "content" ? "textarea" : "input" );
			if( schema.enum ) { input.append( node( "option", "请选择" ) ); input.firstChild.value = ""; for( const value of schema.enum ) { const option = node( "option", String( value ) ); option.value = String( value ); input.append( option ); } }
			else if( input.tagName === "INPUT" ) { input.type = schema.type === "boolean" ? "checkbox" : [ "integer", "number" ].includes( schema.type ) ? "number" : "text"; }
			input.required = ( tool.parameters.required || [] ).includes( key );
			if( schema.minimum !== undefined ) { input.min = String( schema.minimum ); } if( schema.maximum !== undefined ) { input.max = String( schema.maximum ); }
			input.placeholder = schema.description || ( [ "array", "object" ].includes( schema.type ) ? "填写 JSON " + ( schema.type === "array" ? "数组" : "对象" ) : "" );
			label.append( input ); form.append( label ); fields.push( { key, schema, input } );
		}
		const submit = node( "button", "执行", "primary-button" ); submit.type = "submit"; form.append( submit );
		form.addEventListener( "submit", ( event ) => { event.preventDefault(); operate( async () => {
			if( !state.selected ) { await createSession( "工作台操作" ); }
			const args = {};
			for( const { key, schema, input } of fields ) {
				if( schema.type === "boolean" ) { if( input.checked || input.required ) { args[ key ] = input.checked; } continue; }
				if( input.value === "" && !input.required ) { continue; }
				args[ key ] = [ "integer", "number" ].includes( schema.type ) ? Number( input.value ) : [ "array", "object" ].includes( schema.type ) ? JSON.parse( input.value ) : input.value;
			}
			const result = await load( path( "tool" ), { method: "POST", body: JSON.stringify( { name: tool.name, arguments: args } ) } );
			let content = result.content; try { content = JSON.parse( content ); } catch {}
			show( content ); if( result.is_error ) { throw new Error( "操作返回失败，具体原因见结果。" ); }
		} ); } );
		return form;
	}
	async function category( key, title, filter ) {
		const revision = ++generation; body.replaceChildren( node( "h3", title ) ); status.textContent = "";
		for( const item of tabs.children ) { item.setAttribute( "aria-selected", String( item.dataset.category === key ) ); }
		try {
			if( key === "history" ) { historyPanel(); return; }
			if( key === "settings" ) { await settingsPanel( revision ); return; }
			if( key === "profiles" ) { await profilesPanel( revision ); return; }
			if( key === "accounts" ) { await accountsPanel( revision ); return; }
			if( key === "context" ) {
				const sources = await load( "/api/context-sources" ); if( revision !== generation ) { return; }
				body.append( node( "p", "查看实际加载的项目规则、来源与截断状态。", "workbench-note" ) ); show( sources );
				if( state.selected ) { body.append( button( "查看当前上下文", () => operate( async () => show( await load( path( "context" ) ) ) ) ), button( "压缩历史上下文", () => operate( async () => show( await load( path( "compact" ), { method: "POST", body: "{}" } ) ) ) ) ); }
				return;
			}
			catalog = await load( "/api/tools" ); if( revision !== generation ) { return; }
			const tools = catalog.filter( filter );
			if( !tools.length ) { body.append( node( "p", "当前没有启用此类工具。请检查对应服务配置。", "workbench-note" ) ); return; }
			const select = node( "select" ), panel = node( "div" );
			for( const tool of tools ) { const option = node( "option", names[ tool.name ] || tool.name ); option.value = tool.name; select.append( option ); }
			const choose = () => { const tool = tools.find( ( tool ) => tool.name === select.value ) || tools[ 0 ]; panel.replaceChildren( toolForm( tool ) ); };
			select.addEventListener( "change", choose ); body.append( select, panel ); choose();
		} catch( error ) { if( revision === generation ) { status.textContent = error.message; } }
	}
	for( const [ key, title, filter ] of [ [ "files", "文件与搜索", ( tool ) => /file|patch|document|directory/.test( tool.name ) ], [ "memory", "记忆与事实", ( tool ) => /memory|fact/.test( tool.name ) ], [ "feedback", "反馈记录", ( tool ) => /feedback/.test( tool.name ) ], [ "resources", "本地模型", ( tool ) => /model_aiws/.test( tool.name ) ], [ "skills", "技能与待办", ( tool ) => /skill|todo|session_search/.test( tool.name ) ], [ "history", "历史与导入", () => false ], [ "profiles", "配置与工作区", () => false ], [ "tools", "全部工具", () => true ], [ "context", "规则与上下文", () => false ], [ "settings", "模型与设置", () => false ], [ "accounts", "账号登录", () => false ] ] ) {
		const tab = button( title, () => category( key, title, filter ) );
		tab.dataset.category = key;
		tab.dataset.icon = { files: "folder", resources: "model", skills: "plan", profiles: "preferences", accounts: "user" }[key] || key;
		tabs.append( tab );
	}
	byId( "open-workbench" ).addEventListener( "click", () => { dialog.showModal(); tabs.firstChild.click(); } );
	function historyPanel() {
		if( state.selected ) {
			const queueArea = node( "div", "", "queue-list" ), queuePath = path( "queue" );
			async function queuePanel() {
				const pending = await load( queuePath ); queueArea.replaceChildren();
				if( !pending.length ) { queueArea.append( node( "p", "没有待发消息。" ) ); return; }
				for( const [ index, item ] of pending.entries() ) {
					const row = node( "section", "", "queue-item" ), label = node( "label", ( index + 1 ) + ". " + ( item.mode === "steer" ? "本轮补充" : "后续提问" ) + ( item.has_attachments ? "（保留现有附件）" : "" ) ), text = node( "textarea" ); text.value = item.text; text.rows = 3; label.append( text ); row.append( label );
					const update = ( action, payload ) => operate( async () => { await load( queuePath + "/" + encodeURIComponent( item.id ) + "/" + action, { method: "POST", body: JSON.stringify( payload ) } ); await queuePanel(); }, true );
					row.append( button( "保存正文", () => update( "edit", { text: text.value, expected_text: item.text } ) ), button( "发送这条", async () => { if( executing || busy() || state.managing ) { return; } if( text.value !== item.text ) { status.textContent = "请先保存修改后的正文。"; return; } dialog.close(); queuedSessions.add( state.selected ); await sendMessage( { preventDefault() {} }, item ); } ) );
					const up = button( "上移", () => update( "move", { position: index } ) ), down = button( "下移", () => update( "move", { position: index + 2 } ) ); up.disabled = index === 0; down.disabled = index === pending.length - 1;
					row.append( up, down, button( "移出队列", () => update( "remove", {} ) ) ); queueArea.append( row );
				}
				queueArea.append( button( "清空待发消息", () => { const confirmation = node( "div", "将移除当前会话中全部尚未发送的消息。" ); confirmation.append( button( "确认清空", () => operate( async () => { await load( queuePath + "/clear", { method: "POST", body: "{}" } ); await queuePanel(); }, true ) ), button( "保留消息", () => confirmation.remove() ) ); queueArea.append( confirmation ); } ) );
			}
			body.append( button( "查看待发消息", () => operate( queuePanel, true ) ), queueArea );
			const turns = field( body, "撤销最近几个用户回合", "1", "number" ); turns.min = "1"; turns.max = "4096";
			body.append( node( "p", "撤销前会保存完整修订档。已经写入的文件、已执行的命令及产生的费用不会撤销。", "workbench-note" ) );
			body.append( button( "撤销这些回合", () => operate( async () => { const result = await load( path( "undo" ), { method: "POST", body: JSON.stringify( { turns: Number( turns.value ) } ) } ); await selectSession( state.selected, true ); show( { revision: result.revision, remaining_messages: result.remaining_messages, notice: result.notice } ); } ) ), button( "查看修订档", () => operate( async () => show( await load( path( "revisions" ) ) ) ) ) );
		}
		const query = field( body, "搜索全部会话的标题与内容", "" );
		body.append( button( "搜索", () => operate( async () => { const results = await load( "/api/sessions/search", { method: "POST", body: JSON.stringify( { query: query.value, limit: 50 } ) } ); for( const result of results ) { body.append( button( result.title + ( result.archived ? "（已归档）" : "" ), () => operate( async () => { await selectSession( result.id, true ); dialog.close(); } ) ) ); } if( !results.length ) { show( "没有匹配的会话" ); } } ) ) );
		const file = field( body, "导入会话 JSON（最多 64 MiB）", "", "file" ); file.accept = ".json,application/json";
		body.append( button( "导入为新会话", () => operate( async () => { const source = file.files[ 0 ]; if( !source || source.size > 64 * 1024 * 1024 ) { throw new Error( "请选择不超过64 MiB的会话JSON文件" ); } const archive = JSON.parse( await source.text() ); const session = await load( "/api/sessions/import", { method: "POST", body: JSON.stringify( { archive } ) } ); await refreshSessions(); await selectSession( session.id, true ); file.value = ""; show( "已导入为新会话：" + session.title ); } ) ) );
		body.append( node( "h3", "状态数据库快照" ), node( "p", "保存会话、事实、反馈及队列。配置文件、工作区文件和文件型记忆候选需另外备份。恢复必须指定新的数据库文件，不替换正在使用的数据。", "workbench-note" ) );
		const checkpointPath = path( "checkpoints" );
		body.append( button( "查看文件检查点", () => operate( async () => {
			const result = await load( checkpointPath ); show( result.scope );
			for( const entry of result.checkpoints ) { const row = node( "div" ); row.append( node( "p", new Date( entry.created_at ).toLocaleString() + " · " + entry.tool + " · " + entry.files.map( ( file ) => file.path ).join( ", " ) ), button( "恢复文件并保留手改", () => operate( async () => show( await load( checkpointPath, { method: "POST", body: JSON.stringify( { checkpoint: entry.id, force: false } ) } ) ) ) ) ); body.append( row ); }
			if( !result.checkpoints.length ) { show( "当前会话没有文件检查点" ); }
		} ) ) );
		const snapshotPath = field( body, "快照文件路径", "" ), restoredPath = field( body, "恢复到新的数据库路径", "" );
		const snapshot = ( action ) => operate( async () => show( await load( "/api/snapshots", { method: "POST", body: JSON.stringify( action ) } ) ) );
		body.append( button( "保存状态快照", () => snapshot( { action: "create", output: snapshotPath.value } ) ), button( "检查快照", () => snapshot( { action: "inspect", source: snapshotPath.value } ) ), button( "恢复到新位置", () => snapshot( { action: "restore", source: snapshotPath.value, output: restoredPath.value } ) ) );
		body.append( button( "管理检查点归档", () => operate( async () => {
			for( const archived of [ false, true ] ) { const result = await load( checkpointPath + "?archived=" + archived ); for( const entry of result.checkpoints ) { body.append( button( ( archived ? "取回检查点：" : "归档检查点：" ) + entry.id, () => operate( async () => show( await load( checkpointPath, { method: "POST", body: JSON.stringify( { checkpoint: entry.id, action: archived ? "unarchive" : "archive" } ) } ) ) ) ) ); } }
		} ) ) );
		body.append( node( "h3", "配置与资料备份" ), node( "p", "同时备份会话、配置、技能文件、记忆候选和检查点。工作区、其他配置和模型权重不包含在内。恢复到新的资料目录，当前会话保持原位置。", "workbench-note" ) );
		const backupPath = field( body, "资料备份 ZIP 路径", "" ), backupHome = field( body, "恢复到新的资料目录", "" ), credentials = field( body, "包含此配置的登录凭据（ZIP 未加密，请妥善保管）", false, "checkbox" );
		const backup = ( action ) => operate( async () => show( await load( "/api/backups", { method: "POST", body: JSON.stringify( action ) } ) ) );
		body.append( button( "备份配置与资料", () => backup( { action: "create", output: backupPath.value, include_credentials: credentials.checked } ) ), button( "检查资料备份", () => backup( { action: "inspect", source: backupPath.value } ) ), button( "恢复到新资料目录", () => backup( { action: "restore", source: backupPath.value, output: backupHome.value } ) ) );
	}
	function field( parent, text, value, type = "text" ) { const label = node( "label", text ), input = node( "input" ); input.type = type; if( type === "checkbox" ) { input.checked = Boolean( value ); } else { input.value = value ?? ""; } label.append( input ); parent.append( label ); return input; }
	async function profilesPanel( revision ) {
		const current = await load( "/api/profiles" ); if( revision !== generation ) { return; }
		body.append( node( "p", "正在使用：" + current.current + " · " + current.current_workspace ), node( "p", "各配置的会话、记忆与登录资料分别保存。选择配置或修改工作目录在重启后生效；运行中的实例保持当前配置。", "workbench-note" ) );
		const selected = node( "select" ); selected.setAttribute( "aria-label", "已有配置" );
		for( const item of current.profiles ) { const option = node( "option", item.name + ( item.default ? "（下次默认）" : "" ) + ( item.valid ? "" : "（资料无效）" ) ); option.value = item.name; option.disabled = !item.valid; option.selected = item.name === current.current; selected.append( option ); } body.append( selected );
		const action = ( payload ) => operate( async () => { const result = await load( "/api/profiles", { method: "POST", body: JSON.stringify( payload ) } ); await category( "profiles", "配置与工作区", () => false ); show( result ); } );
		body.append( button( "下次使用此配置", () => action( { action: "use", name: selected.value } ) ) );
		const directory = field( body, "工作目录（本机现有目录）", current.current_workspace ); body.append( button( "保存工作目录", () => action( { action: "workspace", name: selected.value, directory: directory.value } ) ) );
		const newName = field( body, "新配置名称", "" ); newName.placeholder = "例如 coding 或 writing";
		body.append( button( "创建空配置", () => action( { action: "create", name: newName.value, directory: directory.value || null } ) ), button( "复制所选配置", () => action( { action: "create", name: newName.value, clone: selected.value, directory: directory.value || null } ) ), button( "重命名所选配置", () => action( { action: "rename", name: selected.value, new_name: newName.value } ) ) );
		body.append( node( "p", "复制与配置包包含模型设置、角色、记忆文件和 Markdown 技能；会话数据库、登录凭据文件及任务记录不会随配置复制。", "workbench-note" ) );
		const archivePath = field( body, "配置包路径（本机 JSON 文件）", "" ); body.append( button( "导出所选配置", () => action( { action: "export", name: selected.value, output: archivePath.value } ) ), button( "导入为新配置", () => action( { action: "import", name: newName.value, source: archivePath.value, directory: directory.value || null } ) ) );
		body.append( button( "归档所选配置", () => { const name = selected.value, confirmation = node( "div", "将停用配置 “" + name + "”，资料移至可恢复归档目录。" ); confirmation.append( button( "确认归档", () => action( { action: "archive", name } ) ), button( "保留配置", () => confirmation.remove() ) ); body.append( confirmation ); } ) );
		body.append( button( "查看可恢复归档", () => operate( async () => {
			const archives = await load( "/api/profiles", { method: "POST", body: JSON.stringify( { action: "archives" } ) } );
			for( const item of archives ) { const row = node( "div" ); const restoredName = field( row, "恢复名称", item.name ); row.append( node( "small", item.id ), button( "恢复此配置", () => action( { action: "restore", archive: item.id, name: restoredName.value } ) ) ); body.append( row ); }
			if( !archives.length ) { show( "没有可恢复的配置归档" ); }
		} ) ) );
		body.append( node( "h3", "Git 工作树" ), node( "p", "从当前提交创建独立目录。现有工作区继续使用，未提交的文件改动留在原目录。", "workbench-note" ) );
		const worktreeName = field( body, "新工作树名称", "" );
		const worktree = ( payload ) => operate( async () => show( await load( "/api/worktrees", { method: "POST", body: JSON.stringify( payload ) } ) ) );
		body.append( button( "查看工作树", () => worktree( { action: "list" } ) ), button( "创建独立工作树", () => worktree( { action: "new", name: worktreeName.value || null } ) ), button( "预览过期登记", () => worktree( { action: "prune", dry_run: true } ) ) );
	}
	async function settingsPanel( revision ) {
		const [ current, presets ] = await Promise.all( [ load( "/api/settings" ), load( "/api/providers" ) ] ); if( revision !== generation ) { return; }
		const values = current.settings || {}, form = node( "form" ), service = node( "select" );
		service.append( node( "option", "保留当前服务配置" ) ); service.firstChild.value = "";
		for( const preset of presets ) { const option = node( "option", preset.name ); option.value = preset.name; service.append( option ); }
		const label = node( "label", "服务预设" ); label.append( service ); form.append( label );
		const model = field( form, "模型", values.model ), base = field( form, "服务地址", values.base_url ), key = field( form, "API 密钥所在的环境变量名称", values.api_key_env ), rounds = field( form, "最多工具轮数", values.max_tool_rounds ?? 32, "number" ), shell = field( form, "允许模型执行终端命令", values.allow_shell, "checkbox" ); rounds.min = "1"; rounds.max = "4096";
		model.required = true; base.required = true;
		service.addEventListener( "change", () => { const preset = presets.find( ( item ) => item.name === service.value ); if( preset ) { base.value = preset.base_url; key.value = preset.key_env || ""; } } );
		const available = node( "select" ); available.hidden = true;
		form.append( button( "读取当前配置的模型列表", () => operate( async () => { const models = await load( "/api/models" ); available.replaceChildren( node( "option", "选择模型" ) ); available.firstChild.value = ""; for( const item of models ) { const option = node( "option", item.display_name ? item.display_name + " · " + item.id : item.id ); option.value = item.id; available.append( option ); } available.hidden = false; } ) ), available );
		available.addEventListener( "change", () => { if( available.value ) { model.value = available.value; } } );
		form.append( button( "立即切换模型", () => operate( async () => { if( !model.value.trim() ) { throw new Error( "请填写模型名称" ); } const result = await load( "/api/settings", { method: "POST", body: JSON.stringify( { model: model.value.trim() } ) } ); show( result ); document.dispatchEvent( new document.defaultView.CustomEvent( "aetherisle-model-changed" ) ); } ) ) );
		form.append( node( "p", "立即切换仅改变当前服务使用的模型，后续回合生效；外部 CLI 桥接需要重启。其他设置通过保存后重启应用。密钥使用环境变量或账号登录。", "workbench-note" ) );
		const save = node( "button", "保存设置", "primary-button" ); save.type = "submit"; form.append( save );
		form.addEventListener( "submit", ( event ) => { event.preventDefault(); operate( async () => { const patch = { model: model.value.trim(), base_url: base.value.trim(), api_key_env: key.value.trim() || null, max_tool_rounds: Number( rounds.value ), allow_shell: shell.checked }; const preset = presets.find( ( item ) => item.name === service.value ); if( preset ) { patch.provider = { name: preset.name, protocol: preset.protocol, auth: { type: "legacy" } }; } show( await load( "/api/settings", { method: "POST", body: JSON.stringify( patch ) } ) ); } ); } );
		body.append( form );
	}
	async function accountsPanel( revision ) {
		const current = await load( "/api/accounts" ); if( revision !== generation ) { return; }
		body.append( node( "p", "在对应服务的网站完成授权。此界面只显示登录状态，登录凭据保存在本机。", "workbench-note" ) );
		for( const account of current.accounts ) { const row = node( "p", account.provider + " · " + ( account.invalid ? "记录无效" : account.expired ? "已过期" : "已登录" ) ); row.append( button( "退出本机账号", () => operate( async () => { show( await load( "/api/auth/logout", { method: "POST", body: JSON.stringify( { provider: account.provider } ) } ) ); } ) ) ); body.append( row ); }
		const select = node( "select" ); for( const name of [ "openai-codex", "qwen-oauth", "xai", "nous", "copilot", "minimax", "minimax-cn", "openrouter" ] ) { const option = node( "option", name ); option.value = name; select.append( option ); }
		const form = node( "div" ), linkArea = node( "div" ); form.append( select );
		const callback = field( form, "浏览器授权回调地址（设备码登录留空）", "", "url" ); callback.placeholder = "http://localhost:1455/auth/callback";
		form.append( button( "开始登录", () => operate( async () => {
			const login = await load( "/api/auth/start", { method: "POST", body: JSON.stringify( { provider: select.value, redirect_uri: callback.value.trim() || null } ) } );
			linkArea.replaceChildren(); const url = login.kind === "pkce" ? login.url : login.verification_uri_complete || login.verification_uri;
			const link = node( "a", "打开服务登录页面" ); const parsed = new URL( url ); if( parsed.protocol !== "https:" ) { throw new Error( "登录服务未返回安全的 HTTPS 地址" ); } link.href = parsed.href; link.target = "_blank"; link.rel = "noopener noreferrer"; linkArea.append( link );
			if( login.kind === "device" ) {
				linkArea.append( node( "p", "设备代码：" + login.user_code ) );
				const result = node( "p", "完成网站授权后点击检查。" ); linkArea.append( result, button( "检查授权结果", () => operate( async () => { const value = await load( "/api/auth/poll", { method: "POST", body: JSON.stringify( { login_id: login.login_id } ) } ); result.textContent = value.status === "complete" ? value.message : "仍在等待授权，请在 " + ( value.retry_after_seconds || 5 ) + " 秒后再检查。"; } ) ) );
			} else {
				const returned = field( linkArea, "授权后浏览器地址栏中的完整回调地址", "", "password" ); returned.autocomplete = "off";
				linkArea.append( node( "p", "本机回调页无法打开时，也可复制地址栏中的完整地址并粘贴。", "workbench-note" ), button( "完成授权", () => operate( async () => { const returnedUrl = new URL( returned.value ), expected = new URL( callback.value ); if( returnedUrl.origin !== expected.origin || returnedUrl.pathname !== expected.pathname ) { throw new Error( "回调地址与开始登录时填写的地址不一致" ); } const payload = { login_id: login.login_id, code: returnedUrl.searchParams.get( "code" ), state: returnedUrl.searchParams.get( "state" ) }; returned.value = ""; const value = await load( "/api/auth/finish", { method: "POST", body: JSON.stringify( payload ) } ); linkArea.replaceChildren( node( "p", value.message ) ); } ) ) );
			}
		} ) ), linkArea ); body.append( form );
	}

	const interaction = node( "dialog" ); interaction.id = "interaction-dialog";
	const question = node( "h2" ), detail = node( "pre" ), options = node( "div", "", "interaction-options" ), answer = node( "input", "", "interaction-answer" ), error = node( "p", "", "workbench-status" ), actions = node( "div", "", "dialog-actions" ); detail.id = "interaction-details";
	let activeRequest = null, replying = false, questionInputs = [];
	const replyValue = () => { if( activeRequest.kind === "approval" ) { return true; } if( questionInputs.length ) { return { answers: Object.fromEntries( questionInputs.map( ( item ) => [ item.id, { answers: [ item.input.value ] } ] ) ) }; } return answer.value; };
	async function reply( value ) {
		if( replying || !activeRequest ) { return; } replying = true;
		const request = activeRequest;
		try { await load( "/api/sessions/" + encodeURIComponent( request.session ) + "/interactions/" + request.id, { method: "POST", body: JSON.stringify( value ) } ); answer.value = ""; for( const item of questionInputs ) { item.input.value = ""; } questionInputs = []; options.replaceChildren(); interaction.close(); activeRequest = null; }
		catch( problem ) { error.textContent = problem.message; } finally { replying = false; }
	}
	const reject = button( "取消", () => reply( null ) ), confirm = button( "发送回答", () => reply( replyValue() ) ); confirm.className = "primary-button";
	actions.append( reject, confirm ); interaction.append( question, detail, options, answer, error, actions ); document.body.append( interaction );
	interaction.addEventListener( "cancel", ( event ) => { event.preventDefault(); reply( null ); } );
	async function poll() {
		try {
			const pending = await load( "/api/interactions" );
			if( activeRequest && !pending.some( ( request ) => request.id === activeRequest.id ) ) { answer.value = ""; for( const item of questionInputs ) { item.input.value = ""; } questionInputs = []; options.replaceChildren(); interaction.close(); activeRequest = null; }
			if( !activeRequest && pending.length ) {
				activeRequest = pending[ 0 ]; question.textContent = activeRequest.title; error.textContent = ""; answer.value = ""; options.replaceChildren(); questionInputs = [];
				detail.textContent = activeRequest.kind === "clarify" ? "" : pretty( activeRequest.details );
				answer.type = activeRequest.kind === "secret" ? "password" : "text"; answer.autocomplete = "off"; answer.hidden = activeRequest.kind === "approval";
				confirm.textContent = activeRequest.kind === "approval" ? "批准这次操作" : "发送回答"; reject.textContent = activeRequest.kind === "approval" ? "拒绝" : "取消";
				for( const text of activeRequest.details.options || [] ) { options.append( button( text, () => { answer.value = text; } ) ); }
				for( const entry of activeRequest.details.questions || [] ) { const input = field( options, entry.question || entry.header || entry.id, "", entry.secret ? "password" : "text" ); input.autocomplete = "off"; questionInputs.push( { id: entry.id, input } ); for( const option of entry.options || [] ) { const text = typeof option === "string" ? option : option.label; options.append( button( text, () => { input.value = text; } ) ); } }
				if( questionInputs.length ) { answer.hidden = true; }
				interaction.showModal(); if( answer.hidden ) { reject.focus(); } else { answer.focus(); }
			}
		} catch( problem ) { if( interaction.open ) { error.textContent = problem.message; } }
		setTimeout( poll, 1000 );
	}
	poll();
} )();
