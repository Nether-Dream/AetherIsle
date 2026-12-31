/*
Project Path  ->  AetherIsle :: assets/web/general.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-31
*/
"use strict";

/* 外观与操作习惯跟随安装目录，保留老档案的两个字段供旧版读取。 */
function bindGeneral( info ) {
	const el = byId, panel = el( "general-fields" ), note = el( "general-result" ), file = el( "background-file" );
	const controls = { sky: "use_background", "ctrl-enter": "ctrl_enter", "return-to-chat": "return_to_chat" };
	const chat = document.querySelector( ".main-panel" );
	const imageUrl = id => id ? "/backgrounds/" + id : info.photo ? "/N90-FHD.jpg" : "";
	function apply() {
		const current = info.general || { use_background: !info.preferences.plain, ctrl_enter: info.preferences.ctrl_enter, images: [] };
		for( const [ key, field ] of Object.entries( controls ) ) { el( key ).checked = Boolean( current[field] ); }
		ctrlEnter = current.ctrl_enter;
		document.querySelector( ".keyboard-hint" ).textContent = ctrlEnter ? "Ctrl + Enter 发送 · Enter 换行" : "Enter 发送 · Shift + Enter 换行";
		const selected = current.images.find( image => image.id === current.selected );
		document.documentElement.classList.toggle( "plain", !current.use_background );
		document.documentElement.classList.toggle( "has-photo", current.use_background && Boolean( info.photo || selected ) );
		if( current.use_background && selected && /^[0-9a-f]{64}$/.test( selected.id ) ) {
			chat.style.setProperty( "--sky", 'url("' + imageUrl( selected.id ) + '")' );
		} else { chat.style.removeProperty( "--sky" ); }
	}
	function render() {
		const target = el( "background-list" );
		target.replaceChildren();
		const current = info.general;
		if( !current ) { return; }
		for( const { id, name } of [ { id: null, name: info.photo ? "默认星空" : "默认背景" }, ...current.images ] ) {
			const card = document.createElement( "div" ), choose = document.createElement( "button" );
			choose.type = "button";
			choose.className = "background-choice";
			choose.title = name;
			choose.setAttribute( "aria-pressed", String( id === current.selected ) );
			if( imageUrl( id ) ) {
				const image = document.createElement( "img" );
				image.alt = "";
				image.loading = "lazy";
				image.onerror = () => { image.hidden = true; choose.title = name + " · 图片不可用"; };
				image.src = imageUrl( id );
				choose.append( image );
			}
			const label = document.createElement( "span" );
			label.textContent = name;
			if( id === current.selected ) { label.dataset.icon = "check"; }
			choose.append( label );
			choose.onclick = () => save( { selected: id, use_background: true } );
			card.append( choose );
			if( id ) {
				const remove = document.createElement( "button" );
				remove.type = "button";
				remove.className = "background-remove";
				remove.dataset.icon = "close";
				remove.title = "移出列表，保留本机文件";
				remove.setAttribute( "aria-label", "移出列表 " + name );
				remove.onclick = () => save( { remove: id } );
				card.append( remove );
			}
			target.append( card );
		}
	}
	async function save( patch ) {
		if( !info.general || panel.inert ) { apply(); return; }
		panel.inert = true;
		note.textContent = "正在保存…";
		try {
			const { revision, use_background, ctrl_enter, return_to_chat, selected } = info.general;
			const request = { revision, use_background, ctrl_enter, return_to_chat, selected, ...patch };
			if( patch.upload ) {
				const input = patch.upload;
				if( input.size > 8 * 1024 * 1024 ) { throw Error( "背景图片不能超过 8 MiB" ); }
				const data = await new Promise( ( resolve, reject ) => {
					const reader = new FileReader();
					reader.onload = () => resolve( reader.result.split( "," )[1] );
					reader.onerror = reader.onabort = () => reject( Error( "无法读取图片" ) );
					reader.readAsDataURL( input );
				} );
				request.upload = { name: input.name, data };
			}
			info.general = await ( await api( "/api/personal/general", { method: "POST", body: JSON.stringify( request ) } ) ).json();
			note.textContent = patch.remove ? "已移出列表，本机文件已保留" : "";
			if( "selected" in patch || patch.upload || patch.remove ) { render(); }
		} catch( error ) { note.textContent = error.message; }
		finally { apply(); panel.inert = false; }
	}
	for( const [ key, field ] of Object.entries( controls ) ) {
		el( key ).onchange = () => save( { [field]: el( key ).checked } );
	}
	el( "add-background" ).onclick = () => file.click();
	file.onchange = () => {
		const selected = file.files[0];
		file.value = "";
		if( selected ) { return save( { upload: selected } ); }
	};
	el( "nav-general" ).onclick = () => {
		if( !management.show( "general" ) ) { return; }
		if( !info.general ) { panel.inert = true; note.textContent = info.general_error || "通用设置未加载，请刷新页面"; }
		render();
	};
	apply();
}
