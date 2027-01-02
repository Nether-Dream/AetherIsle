// ND-Astralan · 只编译进隔离的桌面测试，不接触真实桌面、剪贴板或用户档案。
window.addEventListener( "load", async () => {
	const el = id => document.getElementById( id );
	if( !el( "composer" ) || location.hostname !== "127.0.0.1" ) { return; }
	const post = message => window.ipc.postMessage( message );
	const pause = ms => new Promise( done => setTimeout( done, ms ) );
	const check = ( flag, message ) => { if( !flag ) { throw Error( message ); } };
	async function until( test, description ) {
		for( let n = 0; n < 160; n++ ) {
			if( test() ) { return; }
			await pause( 50 );
		}
		throw Error( description + " " + el( "notice" ).textContent );
	}
	// 在 WebView2 中检查控件中心的实际命中对象，避免直接 click 掩盖遮挡。
	function hit( node ) {
		const rect = node.getBoundingClientRect();
		const clientX = rect.left + rect.width / 2, clientY = rect.top + rect.height / 2;
		const target = document.elementFromPoint( clientX, clientY );
		check( rect.width && rect.height && !node.disabled && node.contains( target ), "控件不可点 " + node.id );
		return { bubbles: true, cancelable: true, clientX, clientY };
	}
	function click( node ) {
		node.dispatchEvent( new MouseEvent( "click", hit( node ) ) );
	}
	function keydown( key, options = {} ) {
		return !el( "prompt" ).dispatchEvent( new KeyboardEvent( "keydown", { bubbles: true, cancelable: true, key, ...options } ) );
	}
	function checkSidebar() {
		const handle = el( "sidebar-resize" ), toggle = el( "sidebar-toggle" );
		const width = () => document.querySelector( ".sidebar" ).getBoundingClientRect().width;
		const initial = width(), point = hit( handle );
		const pointer = ( type, dx ) => handle.dispatchEvent( new PointerEvent( type, {
			...point, pointerId: 11, isPrimary: true, clientX: point.clientX + dx
		} ) );
		pointer( "pointerdown", 0 );
		pointer( "pointermove", 32 );
		pointer( "pointerup", 32 );
		check( Math.abs( width() - initial - 32 ) < 1, "拖动没有改变侧栏宽度" );
		click( toggle );
		check( handle.hidden && width() < initial, "折叠侧栏" );
		hit( el( "profile-switcher" ) );
		hit( el( "open-sessions" ) );
		click( toggle );
		check( Math.abs( width() - initial - 32 ) < 1, "展开丢失侧栏宽度" );
		handle.dispatchEvent( new MouseEvent( "dblclick", hit( handle ) ) );
		check( Math.abs( width() - initial ) < 1, "恢复侧栏宽度" );
	}
	function checkComposer( input ) {
		const menu = el( "composer-menu" ), quick = el( "quick-models" );
		const picker = el( "attachment-files" );
		let picks = 0, submits = 0;
		// 拦截文件选择和表单提交，测试失败时也不会打开系统窗口或发送消息。
		const blockPick = event => { event.preventDefault(); picks++; };
		const blockSend = event => { event.preventDefault(); event.stopImmediatePropagation(); submits++; };
		picker.addEventListener( "click", blockPick, true );
		el( "composer" ).addEventListener( "submit", blockSend, true );
		const type = text => { input.value = text; input.dispatchEvent( new Event( "input", { bubbles: true } ) ); };
		type( "快捷操作保留正文" );
		click( el( "attach-files" ) );
		const panel = menu.getBoundingClientRect();
		check( !picks && !menu.hidden && panel.top >= 0 && panel.left >= 0 && panel.right <= innerWidth && panel.bottom <= innerHeight, "加号菜单越界或误选文件" );
		click( menu.querySelector( '[data-command="model"]' ) );
		check( menu.hidden && quick.open && input.value === "快捷操作保留正文", "加号切换模型影响草稿" );
		quick.close();
		check( keydown( "u", { ctrlKey: true } ) && picks === 1 && menu.hidden, "Ctrl+U 未直达文件选择" );
		type( "/effort" );
		check( keydown( "Enter" ) && quick.open && el( "quick-search" ).hidden && !input.value, "斜杠未打开推理强度" );
		quick.close();
		type( "/mo" );
		document.body.dispatchEvent( new PointerEvent( "pointerdown", { bubbles: true } ) );
		keydown( "Enter" );
		check( menu.hidden && !quick.open && input.value === "/mo" && !submits && !el( "messages" ).children.length, "收起快捷操作后误发送" );
		check( keydown( "Escape" ) && !el( "send" ).disabled && input.value === "/mo" && !submits, "退出指令模式未恢复原文" );
		picker.removeEventListener( "click", blockPick, true );
		el( "composer" ).removeEventListener( "submit", blockSend, true );
	}
	async function preview( name ) {
		await pause( 120 );
		window.previewSaved = false;
		post( "preview-" + name );
		await until( () => window.previewSaved, "截图未完成 " + name );
	}
	try {
		const input = el( "prompt" );
		await until( () => window.restoreDraft && !input.disabled, "加载桌面" );
		const status = await ( await fetch( "/api/status" ) ).json();
		if( !el( "work-overview" ).hidden ) {
			el( "open-daily" ).click();
			await until( () => el( "work-overview" ).hidden && !input.disabled, "切换到输入区" );
		}
		if( status.profile === "第二份" ) {
			check( status.personal.preferences.core_prompt == null, "新档案串入了自定义提示" );
			check( !el( "messages" ).children.length && !input.value && el( "attachment-summary" ).hidden, "档案串入草稿或历史" );
			input.value = "刚打完就关窗";
			input.dispatchEvent( new Event( "input" ) );
			// 不等防抖计时器，直接走桌面宿主的关窗路径。
			post( "check-close" );
			return;
		}
		if( !status.personal.saved_model ) {
			const send = async ( action, body ) => {
				const response = await fetch( "/api/personal/" + action, { method: "POST", headers: {
					"Content-Type": "application/json", "x-aetherisle-profile": status.personal.agent_id
				}, body: JSON.stringify( body ) } );
				check( response.ok, action + " HTTP " + response.status );
			};
			await send( "profiles", { action: "create", name: "第二份" } );
			await send( "connect", { source: { provider: "local", port: window.checkPort }, model: "fixture", revision: status.personal.revision, confirm: true } );
			location.reload();
			return;
		}
		const path = "/api/personal/drafts/";
		const draft = async key => ( await fetch( path + key, { headers: { "x-aetherisle-profile": status.personal.agent_id } } ) ).json();
		if( !location.hash ) {
			await pause( 150 );
			check( el( "quick-effort" ).hidden, "本机未知模型不应自动发送强度" );
			el( "model-library" ).click();
			el( "model-options" ).open = true;
			el( "reasoning" ).click();
			el( "reasoning-deepseek" ).click();
			el( "reasoning-settings" ).scrollIntoView( { block: "center" } );
			await preview( "mapping" );
			el( "use-model" ).click();
			await until( () => !el( "quick-effort" ).hidden && !el( "quick-effort" ).disabled, "启用推理调节 " + el( "picker-status" ).textContent );
			el( "nav-prompts" ).click();
			check( !el( "preferences" ).hidden && el( "prompt-settings" ).open, "提示词快捷入口" );
			const core = el( "core-prompt" );
			check( core.value === status.personal.default_core_prompt && core.value.length > 0, "缺少默认核心提示" );
			await preview( "settings" );
			el( "clear-core-prompt" ).click();
			check( core.value === "", "无法清空" );
			el( "reset-core-prompt" ).click();
			check( core.value === status.personal.default_core_prompt, "恢复默认" );
			core.value = "桌面验收的自定义提示";
			core.dispatchEvent( new Event( "input" ) );
			el( "save-preferences" ).click();
			await until( () => !el( "save-preferences" ).disabled && el( "preferences-result" ).textContent === "已保存到当前档案", "保存核心提示" );
			el( "return-chat" ).click();
			const setEffort = async level => {
				el( "quick-effort" ).click();
				const item = el( "quick-list" ).querySelector( '[data-level="' + level + '"]' );
				check( item && el( "quick-models" ).open, "缺少档位 " + level );
				item.click();
				await until( () => !el( "quick-models" ).open, "选择强度 " + level );
				check( !el( "quick-effort" ).hidden, "切换后强度入口消失" );
			};
			await setEffort( "high" );
			await setEffort( "default" );
			check( el( "quick-effort" ).textContent.includes( "默认" ), "无法切回默认" );
			checkSidebar();
			checkComposer( input );
			input.value = "一起看看这张星空照片，结合观测笔记整理一下报告。";
			input.dispatchEvent( new Event( "input" ) );
			// 用 WebView2 本身的输入事件读取磁盘文件，核实宿主没有吞掉文件拖放。
			let over = false, dropped = false;
			document.addEventListener( "dragover", event => { over = event.isTrusted && event.defaultPrevented; } );
			document.addEventListener( "drop", event => { dropped = event.isTrusted && event.dataTransfer.files.length === 3; }, { once: true } );
			post( "dragEnter" );
			await until( () => !el( "file-drop" ).hidden, "接收文件拖入" );
			post( "dragOver" );
			await until( () => over, "接收控件拖放事件" );
			check( el( "file-drop" ).offsetHeight >= innerHeight - 1, "遮罩没有覆盖窗口" );
			await preview( "drop" );
			post( "drop" );
			await until( () => dropped && el( "file-drop" ).hidden, "读取三个文件并关闭遮罩" );
			await until( () => el( "attachment-summary" ).querySelector( "img" )?.naturalWidth, "读取草稿图片" );
			check( el( "attachment-summary" ).textContent.includes( "观测笔记.md" ) && input.value.startsWith( "一起" ), "草稿被覆盖" );
			check( el( "attachment-summary" ).textContent.includes( "项目进展.docx" ), "缺少 Word 文件卡片" );
			await setEffort( "high" );
			el( "quick-effort" ).click();
			check( el( "quick-list" ).querySelector( '[aria-pressed="true"]' )?.dataset.level === "high", "选中档位错误" );
			await preview( "effort" );
			el( "quick-models" ).querySelector( ".close-dialog" ).click();
			await preview( "draft" );
			await until( () => el( "save-state" ).textContent === "草稿已保存", "附件落盘" );
			check( ( await draft( "new" ) ).attachments.length === 3, "磁盘草稿缺附件" );
			location.hash = "new";
			location.reload();
			return;
		}
		check( el( "quick-effort" ).textContent.includes( "高" ), "重载丢失强度" );
		check( location.hash === "#new" && input.value.startsWith( "一起" ), "重载未恢复文字" );
		await until( () => el( "attachment-summary" ).querySelector( "img" )?.naturalWidth, "重载草稿图片" );
		check( el( "attachment-summary" ).querySelectorAll( ".remove-attachment" ).length === 3, "重载丢失附件" );
		// 混入损坏的文档后仅移除该文件再发。首个失败请求不能丢失输入或联系模型。
		const broken = new DataTransfer();
		broken.items.add( new File( [ "not an archive" ], "损坏.docx" ) );
		input.dispatchEvent( new DragEvent( "drop", { bubbles: true, cancelable: true, dataTransfer: broken } ) );
		await until( () => el( "attachment-summary" ).querySelectorAll( ".remove-attachment" ).length === 4 && !el( "send" ).disabled, "追加坏文档" );
		el( "send" ).click();
		await until( () => el( "notice" ).textContent.includes( "损坏.docx" ) && !el( "send" ).disabled, "定位解析失败的文档" );
		check( input.value.startsWith( "一起" ) && !el( "messages" ).children.length, "拒收后出现幽灵消息或丢失草稿" );
		const key = location.hash.slice( 1 );
		check( key !== "new" && !( await draft( "new" ) ).revision && ( await draft( key ) ).attachments.length === 4, "草稿迁移或拒收保存失败" );
		el( "attachment-summary" ).querySelector( '[aria-label="移除损坏.docx"]' ).click();
		el( "send" ).click();
		await until( () => el( "messages" ).querySelector( ".model-wait" )?.textContent.includes( "等待" ), "首段回复等待提示" );
		await until( () => !el( "new-session" ).disabled && el( "messages" ).querySelector( ".assistant .message-body" )?.textContent === "完成", "等待模型回复" );
		check( !document.querySelector( ".model-wait" ) && !input.value && el( "attachment-summary" ).hidden, "发送结束后状态残留" );
		check( !( await draft( key ) ).revision, "已发草稿仍存在" );
		await until( () => el( "messages" ).querySelector( ".user img" )?.naturalWidth, "历史缩略图" );
		check( el( "messages" ).textContent.includes( "项目进展.docx" ) && !el( "messages" ).textContent.includes( "损坏.docx" ), "历史附件不一致" );
		await preview( "chat" );
		input.value = "只留在第一份档案的未发草稿";
		input.dispatchEvent( new Event( "input" ) );
		check( keydown( "g", { ctrlKey: true, altKey: true } ) && el( "session-action" ).open && el( "action-title" ).textContent.includes( "重命名" ), "重命名快捷键" );
		el( "session-action" ).close();
		check( keydown( "F", { ctrlKey: true, shiftKey: true } ), "分支快捷键" );
		await until( () => el( "session-action" ).open && el( "action-body" ).querySelector( "select" ), "分支位置" );
		el( "session-action" ).close();
		check( location.hash.slice( 1 ) === key && input.value === "只留在第一份档案的未发草稿", "快捷键改变了会话或草稿" );
		el( "personal-settings" ).click();
		el( "manage-profiles" ).click();
		await until( () => el( "profile-list" ).querySelector( ".profile-select:not([aria-current])" ), "档案列表" );
		const next = el( "profile-list" ).querySelector( ".profile-select:not([aria-current])" );
		const rect = next.getBoundingClientRect();
		const event = new MouseEvent( "contextmenu", { bubbles: true, cancelable: true, clientX: rect.left + 75, clientY: rect.top + 15 } );
		check( !next.dispatchEvent( event ) && document.querySelector( ".session-popup" )?.textContent.includes( "切换到此档案" ), "档案右键菜单" );
		await preview( "profiles" );
		document.dispatchEvent( new KeyboardEvent( "keydown", { key: "Escape" } ) );
		el( "return-chat" ).click();
		const trigger = el( "profile-switcher" ), popup = el( "quick-profiles" );
		click( trigger );
		await until( () => popup.open && el( "quick-profile-list" ).querySelector( "[aria-current]" ), "聊天档案快切" );
		const card = trigger.getBoundingClientRect(), panel = popup.getBoundingClientRect();
		check( card.width > 0 && panel.bottom <= card.top + 2 && panel.top >= 0 && panel.right <= innerWidth, "档案浮层位置" );
		check( input.value === "只留在第一份档案的未发草稿", "打开快切影响草稿" );
		click( el( "quick-profile-list" ).querySelector( ".profile-select:not([aria-current])" ) );
	} catch( error ) { post( "check:" + error.message ); }
} );
