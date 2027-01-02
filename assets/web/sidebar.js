/*
Project Path  ->  AetherIsle :: assets/web/sidebar.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-30
*/
"use strict";

async function bindSidebar() {
	const root = document.documentElement;
	if( root.dataset.mode !== "personal" || document.getElementById( "sidebar-toggle" ) ) { return; }
	const shell = document.querySelector( ".shell" );
	const sidebar = shell?.querySelector( ".sidebar" );
	const crumb = shell?.querySelector( ".topbar .breadcrumb" );
	if( !sidebar || !crumb ) { return; }

	const desktopSidebar = window.aetherisleSidebar;
	const storageKey = "AetherIsle.sidebar";
	const minimum = 215, maximum = 440, mainMinimum = 436;
	let preferred = null, collapsed = false;
	try {
		const saved = desktopSidebar
			? await desktopSidebar()
			: JSON.parse( window.localStorage?.getItem( storageKey ) || "null" );
		if( Number.isInteger( saved?.width ) && saved.width >= minimum && saved.width <= maximum ) {
			preferred = saved.width;
		}
		collapsed = saved?.collapsed === true;
	} catch { /* 存储不可用或内容损坏时沿用原布局。 */ }

	function save() {
		try {
			const data = JSON.stringify( { width: preferred, collapsed } );
			if( desktopSidebar ) { window.ipc.postMessage( "sidebar:" + data ); }
			else { window.localStorage?.setItem( storageKey, data ); }
		} catch { /* 禁用存储时，仅在当前页面保留选择。 */ }
	}

	if( !sidebar.id ) { sidebar.id = "chat-sidebar"; }
	const toggle = document.createElement( "button" );
	toggle.id = "sidebar-toggle";
	toggle.dataset.icon = "sidebar";
	toggle.type = "button";
	toggle.setAttribute( "aria-controls", sidebar.id );
	shell.querySelector( ".topbar" ).prepend( toggle );
	const close = document.getElementById( "sidebar-close" ), shade = document.getElementById( "sidebar-shade" );
	const main = shell.querySelector( ".main-panel" );
	// 手机临时打开同一份会话列表，关闭时不改桌面的折叠偏好。
	function drawer( show ) {
		shade.hidden = close.hidden = !show;
		main.inert = show;
		shell.dataset.sidebar = show ? "drawer" : "narrow";
		toggle.setAttribute( "aria-expanded", String( show ) );
		if( show ) { close.focus(); } else { toggle.focus( { preventScroll: true } ); }
	}
	close.onclick = shade.onclick = () => drawer( false );
	sidebar.addEventListener( "keydown", event => {
		if( !shade.hidden && !event.defaultPrevented && !event.isComposing && event.key === "Escape" ) {
			event.preventDefault();
			drawer( false );
		}
	} );
	sidebar.addEventListener( "click", event => {
		if( !shade.hidden && event.target.closest( ".session-item,#new-session,#profile-switcher,#personal-nav button" ) ) { drawer( false ); }
	}, true );

	const handle = document.createElement( "div" );
	handle.id = "sidebar-resize";
	handle.tabIndex = 0;
	handle.title = "拖动或用左右方向键调整侧栏宽度，双击或按 Enter 恢复默认";
	handle.setAttribute( "role", "separator" );
	handle.setAttribute( "aria-label", "侧栏宽度" );
	handle.setAttribute( "aria-controls", sidebar.id );
	handle.setAttribute( "aria-orientation", "vertical" );
	handle.setAttribute( "aria-valuemin", String( minimum ) );
	sidebar.after( handle );

	let width, limit, defaultWidth, drag = null;
	function clamp( value ) {
		return Math.max( minimum, Math.min( limit, Math.round( value ) ) );
	}

	function setWidth( value ) {
		if( width === value ) { return; }
		width = value;
		shell.style.setProperty( "--sidebar-width", width + "px" );
		handle.setAttribute( "aria-valuenow", String( width ) );
		handle.setAttribute( "aria-valuetext", width + " 像素" );
	}

	// 只限制当前显示宽度。临时缩小窗口不应改写桌面偏好。
	function layout() {
		const viewport = window.innerWidth || root.clientWidth || 1024;
		const narrow = viewport <= 650;
		const compact = narrow || collapsed;
		limit = Math.max( minimum, Math.min( maximum, Math.floor( viewport - mainMinimum ) ) );
		defaultWidth = viewport <= 900 ? 215 : 256;
		const focus = document.activeElement;
		const sessions = document.getElementById( "open-sessions" );
		const inList = focus?.closest?.( ".search-box, .session-list, .archive-filter" );
		if( !narrow && !shade.hidden ) { drawer( false ); }
		shell.dataset.sidebar = narrow ? ( shade.hidden ? "narrow" : "drawer" ) : collapsed ? "collapsed" : "expanded";
		toggle.title = compact ? "展开侧栏" : "折叠侧栏";
		toggle.setAttribute( "aria-label", toggle.title );
		toggle.setAttribute( "aria-expanded", String( !compact || !shade.hidden ) );
		handle.hidden = compact;
		handle.setAttribute( "aria-valuemax", String( limit ) );
		setWidth( clamp( preferred ?? defaultWidth ) );

		// 等目标按钮显示后再转移焦点，只处理即将隐藏的控件。
		if( narrow && shade.hidden && ( sidebar.contains( focus ) || focus === handle ) ) {
			toggle.focus();
		} else if( compact && !narrow && ( focus === handle || ( inList && sidebar.contains( inList ) ) ) ) {
			sessions?.focus?.();
		} else if( !compact && sessions && focus === sessions ) {
			toggle.focus?.();
		}
	}

	function commit( value ) {
		preferred = value;
		setWidth( value ?? defaultWidth );
		save();
		if( typeof resizePrompt === "function" ) { resizePrompt(); }
	}

	// 鼠标切换侧栏时，保留正在编辑的草稿光标和选区。
	toggle.addEventListener( "mousedown", event => {
		if( event.button === 0 && document.activeElement?.id === "prompt" ) { event.preventDefault(); }
	} );
	toggle.addEventListener( "click", () => {
		if( toggle.hidden || drag ) { return; }
		if( shell.dataset.sidebar === "narrow" ) { drawer( true ); return; }
		collapsed = !collapsed;
		layout();
		save();
		if( typeof resizePrompt === "function" ) { resizePrompt(); }
	} );

	handle.addEventListener( "dblclick", () => {
		if( !handle.hidden && !drag ) { commit( null ); }
	} );
	handle.addEventListener( "keydown", event => {
		if( handle.hidden || drag || event.isComposing ) { return; }
		const step = event.shiftKey ? 32 : 8;
		let next;
		switch( event.key ) {
			case "ArrowLeft": next = clamp( width - step ); break;
			case "ArrowRight": next = clamp( width + step ); break;
			case "Home": next = minimum; break;
			case "End": next = limit; break;
			case "Enter": next = null; break;
			default: return;
		}
		event.preventDefault();
		if( next !== width ) { commit( next ); }
	} );

	// 用按下时的坐标和宽度计算位移，避免反复读取布局或让分隔条跳到鼠标中心。
	handle.addEventListener( "pointerdown", event => {
		if( handle.hidden || drag || event.button > 0 || event.isPrimary === false || !Number.isFinite( event.clientX ) ) { return; }
		event.preventDefault();
		drag = { id: event.pointerId, x: event.clientX, start: width, next: width, pending: false };
		shell.classList.add( "sidebar-resizing" );
		try { handle.setPointerCapture?.( event.pointerId ); } catch { /* 仍可使用文档上的指针事件。 */ }
	} );
	document.addEventListener( "pointermove", event => {
		if( !drag || event.pointerId !== drag.id || !Number.isFinite( event.clientX ) ) { return; }
		drag.next = clamp( drag.start + event.clientX - drag.x );
		if( drag.pending ) { return; }
		const current = drag;
		const paint = () => {
			current.pending = false;
			if( drag === current ) { setWidth( current.next ); }
		};
		current.pending = true;
		if( typeof window.requestAnimationFrame === "function" ) { window.requestAnimationFrame( paint ); }
		else { paint(); }
	} );

	function finish( accept ) {
		if( !drag ) { return; }
		const { id, start, next } = drag;
		drag = null;
		shell.classList.remove( "sidebar-resizing" );
		try {
			if( handle.hasPointerCapture?.( id ) ) { handle.releasePointerCapture?.( id ); }
		} catch { /* 窗口失焦时，系统可能已经释放指针。 */ }
		if( accept && next !== start ) { commit( next ); }
		else { setWidth( start ); }
	}
	document.addEventListener( "pointerup", event => {
		if( drag && event.pointerId === drag.id ) { finish( true ); }
	} );
	function cancel( event ) {
		if( drag && event.pointerId === drag.id ) { finish( false ); }
	}
	document.addEventListener( "pointercancel", cancel );
	handle.addEventListener( "lostpointercapture", cancel );
	document.addEventListener( "keydown", event => {
		if( drag && event.key === "Escape" ) { event.preventDefault(); finish( false ); }
	} );
	window.addEventListener?.( "blur", () => finish( false ) );
	window.addEventListener?.( "resize", () => { finish( false ); layout(); } );
	layout();
}
