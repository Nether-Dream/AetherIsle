/*
Project Path  ->  AetherIsle :: assets/web/profile-import.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-31
*/
"use strict";

// 选择来源只读取目录，最后确认才复制。切换来源会让上一次预览立即失效。
function bindProfileImport( onImported ) {
	const el = id => document.getElementById( id );
	const dialog = el( "profile-import" ), form = el( "profile-import-form" );
	const nearby = el( "import-nearby" ), path = el( "import-path" ), preview = el( "import-preview" );
	const details = el( "import-details" ), picker = el( "import-source-profile" ), name = el( "import-new-name" );
	const submit = el( "import-submit" ), cancel = el( "import-cancel" ), note = el( "profile-import-error" );
	const summary = el( "import-summary" ), url = "/api/personal/profiles/import";
	let generation = 0, sources = [], copying = false;
	const option = ( title, value ) => {
		const node = document.createElement( "option" );
		node.value = value;
		node.textContent = title;
		return node;
	};
	const source = () => path.value.trim().replace( /^"(.*)"$/, "$1" );
	const post = async body => ( await api( url, { method: "POST", body: JSON.stringify( body ) } ) ).json();
	function reset() {
		generation++;
		sources = [];
		details.hidden = true;
		picker.replaceChildren();
		note.textContent = "";
		name.value = "";
		preview.disabled = !source();
		preview.textContent = "读取档案";
		submit.disabled = true;
		submit.textContent = "导入档案";
	}
	function choose() {
		const item = sources.find( item => item.id === picker.value );
		if( !item ) { return; }
		note.textContent = "";
		name.value = item.suggestion;
		name.disabled = item.imported || !item.bytes;
		submit.disabled = name.disabled;
		summary.textContent = item.imported ? "这个档案已经存在，未重复导入。" : !item.bytes ? "没有可用的会话库。" :
			"会话库 " + ( item.bytes / 1048576 ).toFixed( 2 ) + " MiB" + ( item.settings ? " · 含个人设置" : " · 未找到个人设置" );
	}
	async function inspect() {
		if( copying || !source() ) { return; }
		reset();
		const ticket = generation;
		preview.disabled = true;
		preview.textContent = "读取中…";
		try {
			const data = await post( { action: "preview", source: source() } );
			if( ticket !== generation || !dialog.open ) { return; }
			sources = data.profiles;
			for( const item of sources ) {
				const label = item.name === "default" ? "默认档案" : item.name;
				picker.append( option( label + ( item.imported ? "（已存在）" : "" ), item.id ) );
			}
			const first = sources.find( item => !item.imported && item.bytes ) || sources[0];
			if( !first ) { throw Error( "未找到可导入的档案。" ); }
			picker.value = first.id;
			details.hidden = false;
			choose();
		} catch( error ) { if( ticket === generation ) { note.textContent = error.message; } }
		finally {
			if( ticket === generation ) { preview.disabled = !source(); preview.textContent = "读取档案"; }
		}
	}
	el( "open-profile-import" ).onclick = async () => {
		if( dialog.open ) { return; }
		path.value = "";
		reset();
		nearby.replaceChildren( option( "手动填写目录", "" ) );
		nearby.parentElement.hidden = true;
		dialog.showModal();
		path.focus();
		const ticket = generation;
		try {
			const data = await ( await api( url ) ).json();
			if( ticket !== generation || !dialog.open ) { return; }
			for( const location of data.locations ) {
				nearby.append( option( location.split( /[\\/]/ ).pop(), location ) );
			}
			nearby.parentElement.hidden = data.locations.length === 0;
		} catch { /* 同级目录不可读时仍可手动指定路径。 */ }
	};
	dialog.oncancel = event => { if( copying ) { event.preventDefault(); } };
	dialog.onclose = () => { generation++; path.value = ""; };
	cancel.onclick = () => { if( !copying ) { dialog.close(); } };
	path.oninput = () => { nearby.value = ""; reset(); };
	path.onkeydown = event => {
		if( event.key === "Enter" && !event.isComposing ) { event.preventDefault(); inspect(); }
	};
	nearby.onchange = () => {
		path.value = nearby.value;
		reset();
		if( source() ) { inspect(); } else { path.focus(); }
	};
	picker.onchange = choose;
	preview.onclick = inspect;
	name.oninput = () => { submit.disabled = name.disabled || !name.value.trim(); };
	form.onsubmit = async event => {
		event.preventDefault();
		const item = sources.find( item => item.id === picker.value );
		if( copying || !item || submit.disabled || details.hidden || !name.value.trim() ) { return; }
		const fields = [ nearby, path, preview, picker, name, submit, cancel ];
		copying = true;
		for( const field of fields ) { field.disabled = true; }
		note.textContent = "";
		submit.textContent = "复制并校验中…";
		try {
			const result = await post( { action: "copy", source: source(), id: item.id, name: item.name,
				new_name: name.value.trim(), confirmed: true } );
			dialog.close();
			await onImported( result );
		} catch( error ) { note.textContent = error.message; }
		finally {
			copying = false;
			for( const field of fields ) { field.disabled = false; }
			submit.textContent = "导入档案";
		}
	};
}
