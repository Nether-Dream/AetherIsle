// ND-Astralan · 仅在隔离的 WebView2 测试窗口中使用本机模拟服务。
window.addEventListener( "load", async () => {
	const el = id => document.getElementById( id );
	if( !el( "composer" ) || location.hostname !== "127.0.0.1" ) { return; }
	const post = message => window.ipc.postMessage( message );
	const pause = ms => new Promise( resolve => setTimeout( resolve, ms ) );
	const check = ( ok, name ) => { if( !ok ) { throw Error( name ); } };
	async function until( test, name ) {
		for( let n = 0; n < 240; n++ ) {
			if( test() ) { return; }
			await pause( 50 );
		}
		throw Error( name + " " + el( "notice" ).textContent + " " + el( "picker-status" ).textContent );
	}
	function type( id, value ) {
		el( id ).value = value;
		el( id ).dispatchEvent( new Event( "input", { bubbles: true } ) );
	}
	async function preview( name ) {
		await pause( 450 );
		post( "preview-" + name );
		await pause( 600 );
	}
	const serverSaved = () => {
		const list = el( "server-list" );
		return el( "server-form" ).hidden && list.textContent.includes( "desktop-fixture" )
			&& list.textContent.includes( "已停用" ) && list.querySelector( "button" )?.textContent === "启用";
	};
	const input = el( "prompt" );
	const answered = () => el( "messages" ).querySelector( ".assistant .message-body" )?.textContent === "星图回声";
	try {
		await until( () => window.restoreDraft && !input.disabled, "加载桌面" );
		const width = () => document.querySelector( ".sidebar" ).getBoundingClientRect().width;
		await until( () => el( "sidebar-resize" ), "侧栏加载" );
		if( window.checkReopen ) {
			await until( () => Math.abs( width() - 247 ) < 1, "跨端口恢复侧栏宽度" );
			await until( () => el( "session-title" ).textContent === "桌面验收" && answered(), "重开会话和历史" );
			await until( () => input.value === "恢复草稿", "重开后恢复草稿" );
			check( el( "model-name" ).textContent === "fixture", "模型未恢复" );
			el( "personal-settings" ).click();
			check( el( "ctrl-enter" ).checked, "偏好未恢复" );
			el( "nav-mcp" ).click();
			await until( serverSaved, "重开后 MCP 配置仍停用" );
			post( "check:ok" );
			return;
		}
		if( location.hash ) {
			await until( () => input.value === "恢复草稿" && !el( "manage-session" ).disabled && answered(), "渲染进程恢复草稿与历史" );
			el( "manage-session" ).click();
			el( "rename-title" ).value = "桌面验收";
			el( "rename-form" ).requestSubmit();
			await until( () => el( "session-title" ).textContent === "桌面验收" && el( "session-list" ).textContent.includes( "桌面验收" ), "重命名" );
			el( "close-manage" ).click();
			post( "check:ok" );
			return;
		}
		check( el( "model-name" ).textContent === "选择模型", "首次启动已有模型" );
		// 用分隔条键盘操作设定固定宽度，避开不同窗口尺寸的默认值。
		for( const key of [ "Home", "ArrowRight" ] ) {
			el( "sidebar-resize" ).dispatchEvent( new KeyboardEvent( "keydown", { key, shiftKey: true, cancelable: true } ) );
		}
		await until( () => Math.abs( width() - 247 ) < 1, "手调侧栏宽度" );
		await preview( "setup" );
		type( "prompt", "先写草稿，不发送" );
		check( el( "send" ).disabled && !el( "new-session" ).disabled, "无模型发送与新建" );
		el( "open-sessions" ).click();
		check( el( "sessions-dialog" ).open, "无模型浏览会话" );
		el( "close-sessions" ).click();
		el( "model-library" ).click();
		await until( () => el( "provider-list" ).children.length > 5, "服务商目录" );
		// 点击已配置的服务商可能自动联网，只验证筛选，保持初始本机来源。
		type( "provider-filter", "deepseek" );
		check( el( "provider-list" ).textContent.includes( "DeepSeek" ), "服务商筛选" );
		type( "provider-filter", "" );
		type( "local-port", "0" );
		check( el( "fetch-models" ).disabled, "无效端口未拦截" );
		el( "picker-close" ).click();
		check( input.value === "先写草稿，不发送" && el( "send" ).disabled, "取消配置丢失草稿" );
		el( "model-library" ).click();
		type( "local-port", String( window.checkPort ) );
		check( el( "provider-url" ).textContent === "http://127.0.0.1:" + window.checkPort + "/v1", "模拟服务地址" );
		el( "fetch-models" ).click();
		await until( () => el( "model-list" ).querySelector( "button" ), "获取模型" );
		el( "model-list" ).querySelector( "button" ).click();
		await preview( "models" );
		el( "use-model" ).click();
		await until( () => el( "management" ).hidden && el( "model-name" ).textContent === "fixture", "保存模型" );
		check( !el( "send" ).disabled && input.value === "先写草稿，不发送", "配置后草稿或发送不可用" );
		type( "prompt", "" );
		await preview( "welcome" );
		el( "model-library" ).click();
		el( "probe-model" ).click();
		await until( () => el( "probe-result" ).textContent.includes( "连接正常" ), "检测连接" );
		el( "return-chat" ).click();
		el( "personal-settings" ).click();
		await preview( "settings" );
		el( "ctrl-enter" ).click();
		el( "save-preferences" ).click();
		await until( () => el( "preferences-result" ).textContent === "已保存到当前档案", "保存偏好" );
		el( "nav-mcp" ).click();
		await until( () => el( "new-server" ).getClientRects().length > 0, "显示 MCP 页" );
		el( "new-server" ).click();
		check( !el( "server-form" ).hidden && el( "server-type" ).value === "stdio", "新建本地 MCP 表单" );
		type( "server-name", "desktop-fixture" );
		type( "server-command", "aetherisle-fixture-never-run.exe" );
		type( "server-args", "example with spaces.txt" );
		el( "server-save" ).click();
		await until( serverSaved, "保存 MCP 后表单折叠且默认停用" );
		el( "return-chat" ).click();
		type( "prompt", "只回复这四个字：星图回声" );
		el( "send" ).click();
		await until( () => location.hash && !input.value && !el( "new-session" ).disabled && answered(), "问答" );
		await preview( "chat" );
		// 撑长本地页面，核对桌面宿主保存的非末尾阅读位置。
		const spacer = document.createElement( "div" );
		spacer.style.minHeight = "2200px";
		el( "messages" ).appendChild( spacer );
		const box = el( "conversation-scroll" );
		box.scrollTop = 320;
		await pause( 500 );
		check( Math.abs( box.scrollTop - 320 ) < 0.5 && box.scrollHeight - box.clientHeight > 325, "阅读位置 " + box.scrollTop + "/" + box.scrollHeight );
		// 隐藏窗口可能延迟原生滚动事件，按实际布局触发页面监听器。
		box.dispatchEvent( new Event( "scroll" ) );
		await pause( 250 );
		type( "prompt", "恢复草稿" );
		// 等待服务端实际写入后再模拟渲染进程退出。
		const status = await ( await fetch( "/api/status" ) ).json();
		const endpoint = "/api/personal/drafts/" + status.selected;
		for( let n = 0; n < 60; n++ ) {
			const response = await fetch( endpoint, { headers: { "x-aetherisle-profile": status.personal.agent_id } } );
			if( response.ok && ( await response.json() ).text === input.value ) {
				post( "check-render" );
				return;
			}
			await pause( 100 );
		}
		throw Error( "会话草稿未写入" );
	} catch( error ) { post( "check:" + error.message ); }
});
