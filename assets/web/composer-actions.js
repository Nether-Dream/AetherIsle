/*
Project Path  ->  AetherIsle :: assets/web/composer-actions.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-30
*/
"use strict";

// 共享脚本先于 app.js 加载，等个人版完成绑定后再访问控件。
let composerActions = null;
function isComposerCommand() { return composerActions?.matches() ?? false; }
function handleComposerKey( event ) { return composerActions?.key( event ) ?? false; }
function syncComposerActions() { composerActions?.sync(); }

function bindComposerActions() {
	if( !personal || composerActions ) { return; }
	const menu = byId( "composer-menu" );
	if( !menu ) { return; }
	const { prompt, attach } = elements;
	const commands = [
		[ "file", "添加文件", "选择本机文件 · Ctrl + U" ],
		[ "task", "发布任务", "关联当前会话，放入工作台" ],
		[ "model", "选择模型", "切换模型或配置连接" ],
		[ "effort", "推理强度", "调整当前模型的推理强度" ],
		[ "tools", "工具", "管理可用工具" ],
		[ "context", "上下文", "查看会话上下文" ],
		[ "export", "导出", "导出当前会话" ],
		[ "queue", "待发队列", "查看待发消息" ],
	];
	let composing = false;
	let active = 0;
	let opened = null;
	let literal = null;
	const hint = "快捷操作未打开或当前不可用。按 Esc 退出指令模式后可发送原文。";

	// 只匹配整段指令。路径、带空格的句子和正文中的斜杠仍是普通草稿。
	function filter( keyword ) {
		return commands.filter( ( [ name, label ] ) => name.startsWith( keyword ) || label.includes( keyword ) );
	}
	function keyword() {
		const match = /^\/([a-z]*|[\u4e00-\u9fff]+)$/i.exec( prompt.value );
		return match ? match[1].toLowerCase() : null;
	}
	function matches() {
		if( literal && literal.value === prompt.value && literal.session === state.selected ) { return false; }
		literal = null;
		const word = keyword();
		return word !== null && filter( word ).length > 0;
	}
	function ready() {
		return state.ready && !prompt.disabled && !attach.disabled && !busy() &&
			byId( "management" ).hidden && !document.querySelector( "dialog[open]" );
	}
	// 每次打开和执行前重新检查。工具按钮在连接初始化时才创建，推理按钮随模型变化。
	function action( [ name, label ] ) {
		if( name === "task" ) {
			if( !panels?.available() || panels.working() || state.archived.has( state.selected ) ) { return null; }
			return () => panels.create();
		}
		if( name === "file" ) {
			const picker = byId( "attachment-files" );
			return picker && !picker.disabled ? () => picker.click() : null;
		}
		if( name === "model" || name === "effort" || name === "tools" ) {
			const control = name === "model" ? document.querySelector( ".model-pill" ) :
				byId( name === "effort" ? "quick-effort" : "session-tools" );
			if( !control || control.hidden || control.disabled || control.getAttribute( "aria-disabled" ) === "true" ) { return null; }
			if( name === "model" && !control.onclick ) { return null; }
			return () => control.click();
		}
		if( !state.selected || byId( "current-actions" )?.disabled || ( state.archived.has( state.selected ) && name !== "export" ) ||
			!state.sessions.some( item => item.id === state.selected ) ||
			typeof personalUI.sessionCommand !== "function" ) { return null; }
		return () => personalUI.sessionCommand( label );
	}
	function close() {
		opened = null;
		menu.hidden = true;
		menu.replaceChildren();
		attach.setAttribute( "aria-expanded", "false" );
		prompt.removeAttribute( "aria-activedescendant" );
	}
	function select( index ) {
		const rows = menu.children;
		active = ( index + rows.length ) % rows.length;
		for( const row of rows ) { row.setAttribute( "aria-selected", String( row === rows[active] ) ); }
		prompt.setAttribute( "aria-activedescendant", rows[active].id );
		rows[active].scrollIntoView?.( { block: "nearest" } );
	}
	function valid() {
		return opened && ready() && opened.session === state.selected && opened.value === prompt.value;
	}
	function choose( command ) {
		const run = valid() && action( command );
		const current = opened;
		close();
		if( !run || run() === false ) { return; }
		// ＋ 不碰正文。只移除刚才匹配的指令，同时通知草稿保存和输入框高度监听器。
		if( current.slash && current.value === prompt.value && current.session === state.selected ) {
			prompt.value = "";
			prompt.dispatchEvent( new Event( "input", { bubbles: true } ) );
		}
	}
	function open( slash ) {
		if( opened ) { close(); }
		const word = slash ? keyword() : "";
		if( word === null || composing || !ready() ) { return; }
		const items = filter( word ).filter( item => action( item ) );
		if( !items.length ) { return; }
		opened = { slash, value: prompt.value, session: state.selected, items };
		for( const item of items ) {
			const [ name, label, detail ] = item;
			const row = document.createElement( "button" );
			row.type = "button";
			row.tabIndex = -1;
			row.id = "composer-command-" + name;
			row.dataset.command = name;
			row.dataset.icon = name === "task" ? "plan" : name;
			row.setAttribute( "role", "option" );
			for( const [ css, text ] of [ [ "label", label ], [ "key", "/" + name ], [ "detail", detail ] ] ) {
				const span = document.createElement( "span" );
				span.className = "command-" + css;
				span.textContent = text;
				row.append( span );
			}
			row.onmousedown = event => event.preventDefault();
			row.onclick = () => choose( item );
			menu.append( row );
		}
		menu.hidden = false;
		attach.setAttribute( "aria-expanded", "true" );
		if( typeof positionComposerMenu === "function" ) { positionComposerMenu(); }
		select( 0 );
	}
	function clearHint() {
		if( elements.notice.textContent === hint ) { notice( "" ); }
	}
	function key( event ) {
		if( event.defaultPrevented || event.isComposing || composing || event.keyCode === 229 ) { return true; }
		if( opened && !valid() ) { close(); }
		// 明确按 Esc 可发送原文，点外部只收起菜单，仍防止误发指令。
		if( event.key === "Escape" && ( opened || matches() ) ) {
			event.preventDefault();
			if( matches() ) { literal = { value: prompt.value, session: state.selected }; }
			close();
			clearHint();
			controls();
			return true;
		}
		if( event.key === "Enter" && !event.shiftKey && ( opened || matches() ) ) {
			event.preventDefault();
			if( !opened ) { notice( hint, true ); }
			else if( !event.repeat ) { choose( opened.items[active] ); }
			return true;
		}
		if( !opened ) { return false; }
		if( event.key === "ArrowDown" || event.key === "ArrowUp" ) {
			select( active + ( event.key === "ArrowDown" ? 1 : -1 ) );
		} else {
			if( event.key === "Tab" || ( event.ctrlKey || event.metaKey ) && event.key.toLowerCase() === "u" ) { close(); }
			return false;
		}
		event.preventDefault();
		return true;
	}
	function sync() {
		// controls() 每次先按运行状态重算按钮。关闭浮层后仍保护尚未改写的指令。
		if( matches() ) {
			for( const button of [ elements.send, elements.queue, elements.steer ] ) { button.disabled = true; }
		}
		if( opened && ( !valid() || opened.items.some( item => !action( item ) ) ) ) { close(); }
	}

	composerActions = { matches, key, sync };
	prompt.setAttribute( "aria-controls", menu.id );
	close();
	attach.addEventListener( "click", () => {
		if( opened ) { close(); return; }
		prompt.focus();
		// 生成期间仍允许像原来一样为下一条消息选文件。
		if( busy() && !attach.disabled ) { byId( "attachment-files" ).click(); return; }
		open( false );
	} );
	prompt.addEventListener( "compositionstart", () => { composing = true; close(); } );
	prompt.addEventListener( "compositionend", () => { composing = false; open( true ); } );
	prompt.addEventListener( "input", event => {
		literal = null;
		clearHint();
		if( !event.isComposing && !composing ) { open( true ); }
	}, true );
	function outside( event ) {
		if( opened && !menu.contains( event.target ) && !attach.contains( event.target ) && event.target !== prompt ) { close(); }
	}
	document.addEventListener( "pointerdown", outside );
	document.addEventListener( "click", outside );
	document.addEventListener( "keydown", event => {
		if( opened && event.key === "Escape" && !event.isComposing ) { close(); }
	} );
}
