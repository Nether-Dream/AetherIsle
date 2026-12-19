/*
Project Path  ->  AiWS :: assets/web/model-picker.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-18
*/
"use strict";

const providerTitles = new Map( Object.entries( {
	local: "本机模型", custom: "自定义 API", "openai-api": "OpenAI", anthropic: "Anthropic · Claude",
	deepseek: "DeepSeek", openrouter: "OpenRouter", gemini: "Google · Gemini", xai: "xAI · Grok",
	alibaba: "通义千问 · 国际", "alibaba-cn": "通义千问 · 中国", "kimi-coding-cn": "Kimi · 中国",
	"ollama-cloud": "Ollama Cloud", nvidia: "NVIDIA",
} ) );

function serviceTitle( service ) {
	return service.name || ( service.provider === "custom" ? service.endpoint : "" ) || providerTitles.get( service.provider ) || service.provider;
}
function modelSource( service ) {
	switch( service.provider ) {
		case "local": return { provider: "local", port: Number( new URL( service.endpoint ).port || 80 ) };
		case "custom": return { provider: "custom", name: service.name, endpoint: service.endpoint, protocol: service.protocol };
		default: return { provider: service.provider };
	}
}
function modelButton( parent, text, active, action, subtitle ) {
	const button = document.createElement( "button" );
	button.type = "button";
	button.textContent = text;
	button.setAttribute( "aria-pressed", String( active ) );
	if( subtitle ) {
		const small = document.createElement( "small" );
		small.textContent = subtitle;
		button.append( small );
	}
	button.onclick = action;
	parent.append( button );
	return button;
}

// 选中即切换，不发送草稿。服务变更在按钮旁明确显示，旧标签仍由后端 revision 拦截。
async function applyModel( info, choice, onChange ) {
	const body = JSON.stringify( { ...choice, revision: info.revision, confirm: true } );
	const next = await ( await api( "/api/personal/connect", { method: "POST", body } ) ).json();
	const changed = info.endpoint && info.endpoint !== next.endpoint;
	onChange( next );
	if( changed && state.messages.length ) { notice( "已切换至 " + next.endpoint + "。继续发送会附带本会话历史。", true ); }
}

function effortValues( protocol ) {
	if( protocol === "anthropic" ) { return [ "low", "medium", "high", "max" ]; }
	if( protocol === "gemini" ) { return [ "minimal", "low", "medium", "high" ]; }
	return [ "none", "minimal", "low", "medium", "high", "xhigh", "max" ];
}

// 快捷切换完全使用本地目录，不让打开菜单本身产生外部请求。
function quickModels( info, onChange ) {
	const services = info.services || [];
	if( !services.length ) { openModelPicker( info, onChange ); return; }
	const dialog = byId( "quick-models" );
	const list = byId( "quick-list" ), search = byId( "quick-search" ), status = byId( "quick-status" );
	let pending = false;
	const configure = ( service ) => { dialog.close(); openModelPicker( info, onChange, service ); };
	async function choose( service, model ) {
		if( pending ) { return; }
		pending = true;
		dialog.inert = true;
		status.textContent = "正在切换…";
		try {
			await applyModel( info, { source: modelSource( service ), model: model.id, options: model }, onChange );
			dialog.close();
		} catch( error ) {
			status.textContent = error.message;
		} finally { pending = false; dialog.inert = false; }
	}
	function render() {
		list.replaceChildren();
		const term = search.value.trim().toLowerCase();
		const current = services[0].models.find( entry => entry.id === info.saved_model );
		if( current?.effort && !term ) {
			modelButton( list, "推理等级 · " + current.effort, false, () => {
				search.hidden = true;
				list.replaceChildren();
				modelButton( list, "‹ 返回模型列表", false, back );
				for( const value of [ null, ...effortValues( services[0].protocol ) ] ) {
					modelButton( list, value || "默认（不指定）", current.effort === value, () => choose( services[0], { ...current, effort: value } ) );
				}
			} );
		}
		for( const service of services ) {
			const title = serviceTitle( service );
			const matches = service.models.filter( m => [ title, service.endpoint, m.id, m.label ].join( " " ).toLowerCase().includes( term ) );
			if( !matches.length ) { continue; }
			const group = document.createElement( "small" );
			group.textContent = title + ( service === services[0] ? "" : " · " + service.endpoint );
			group.title = service.endpoint;
			list.append( group );
			for( const model of matches ) {
				const active = service === services[0] && model.id === info.saved_model && !info.problem;
				modelButton( list, model.label || model.id, active, () => {
					if( active ) { dialog.close(); }
					else if( service.needs_key && !service.key_ready ) { configure( service ); }
					else { choose( service, model ); }
				}, model.label ? model.id : "" );
			}
		}
		if( !list.childElementCount ) { list.textContent = "没有匹配的模型"; }
	}
	function back() { search.hidden = false; render(); search.focus(); }
	dialog.oncancel = event => {
		if( pending || search.hidden ) { event.preventDefault(); if( !pending ) { back(); } }
	};
	dialog.querySelector( ".close-dialog" ).onclick = () => dialog.close();
	dialog.onclick = event => { if( event.target === dialog && !pending ) {
		const rect = dialog.getBoundingClientRect();
		if( event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom ) { dialog.close(); }
	} };
	byId( "quick-manage" ).onclick = () => configure( services[0] );
	search.value = "";
	search.hidden = false;
	search.oninput = render;
	status.textContent = "";
	render();
	dialog.showModal();
	const box = document.querySelector( ".model-pill" ).getBoundingClientRect();
	dialog.style.left = Math.max( 8, Math.min( window.innerWidth - dialog.offsetWidth - 8, box.right - dialog.offsetWidth ) ) + "px";
	dialog.style.bottom = Math.max( 8, Math.min( window.innerHeight - dialog.offsetHeight - 8, window.innerHeight - box.top + 6 ) ) + "px";
	search.focus();
}

async function openModelPicker( info, onChange, initial = info.services?.[0] ) {
	const dialog = byId( "model-picker" );
	if( dialog.open ) { return; }
	const status = byId( "picker-status" ), port = byId( "local-port" ), sources = byId( "provider-list" );
	const filter = byId( "provider-filter" ), models = byId( "model-list" ), search = byId( "model-filter" );
	const input = byId( "model-id" ), read = byId( "fetch-models" ), save = byId( "use-model" ), close = byId( "picker-close" );
	const url = byId( "service-url" ), key = byId( "service-key" ), protocol = byId( "service-protocol" ), name = byId( "service-name" );
	const label = byId( "model-label" ), max = byId( "max-output" ), effort = byId( "reasoning" );
	const local = { provider: "local", name: "", protocol: "chat_completions", aliases: [ "localhost", "ollama", "llama.cpp" ] };
	const custom = { provider: "custom", name: "", protocol: "chat_completions" };
	const entries = [ local, custom, ...( info.services || [] ) ];
	const legacy = info.endpoint && !info.services?.length && !info.provider;
	if( legacy ) {
		const old = { ...( info.local_url && /^http:\/\/127\.0\.0\.1:\d+\/v1$/.test( info.local_url ) ? local : custom ),
			endpoint: info.endpoint, models: [ { id: info.saved_model } ] };
		entries.push( old );
		initial = old;
	}
	let selected, ids, checked, loading, saving = false;
	dialog.cancelPending?.();
	const lifetime = new AbortController();
	dialog.cancelPending = () => { lifetime.abort(); loading?.abort(); };
	const localMode = () => selected.provider === "local";
	const customMode = () => selected.provider === "custom";
	const currentProtocol = () => customMode() ? protocol.value : selected.protocol;
	function source() {
		const result = { provider: selected.provider };
		if( localMode() ) { result.port = Number( port.value ); }
		if( customMode() ) { Object.assign( result, { endpoint: url.value.trim(), name: name.value.trim(), protocol: protocol.value } ); }
		if( key.value.trim() ) { result.api_key = key.value.trim(); }
		return result;
	}
	function update() {
		const invalid = localMode() ? !port.value || !port.validity.valid : customMode() ? !url.value.trim() || !url.validity.valid : false;
		read.disabled = saving || invalid || Boolean( loading );
		save.disabled = saving || invalid || !input.value.trim() || !max.validity.valid;
		if( localMode() ) { byId( "provider-url" ).textContent = "http://127.0.0.1:" + port.value + "/v1"; }
	}
	function renderSources() {
		sources.replaceChildren();
		const term = filter.value.trim().toLowerCase();
		for( const entry of entries ) {
			const title = serviceTitle( entry );
			if( ![ entry.provider, title, entry.key_env, entry.endpoint, ...( entry.aliases || [] ) ].join( " " ).toLowerCase().includes( term ) ) { continue; }
			const caption = entry.models ? "已添加 · " + entry.endpoint : entry.configured ? "已检测到环境变量" : "";
			modelButton( sources, title, selected === entry, () => {
				if( selected !== entry ) {
					select( entry );
					if( !entry.models && ( localMode() || entry.configured ) ) { loadModels(); }
				} else if( localMode() && !ids.length ) { loadModels(); }
			}, caption );
		}
		if( !sources.childElementCount ) { sources.textContent = "未找到服务商"; }
	}
	function options( id ) {
		const summary = byId( "model-options" ).querySelector( "summary" );
		summary.textContent = id ? "模型参数 · " + id : "模型参数";
		summary.title = id;
		const model = selected.models?.find( m => m.id === id );
		label.value = model?.label || "";
		max.value = model?.max_output_tokens || "";
		const policy = model?.compression;
		const mode = byId( "compression-mode" );
		mode.value = policy ? ( policy.self_review ? "review" : "direct" ) : "";
		mode.onchange = () => { byId( "compression-options" ).hidden = !mode.value; };
		mode.onchange();
		byId( "compression-budget" ).value = policy?.budget || 32000;
		byId( "compression-trigger" ).value = policy?.trigger || 24000;
		byId( "compression-keep" ).value = policy?.keep || 2;
		effort.replaceChildren();
		for( const value of [ "", ...effortValues( currentProtocol() ) ] ) {
			const opt = document.createElement( "option" );
			opt.value = value;
			opt.textContent = value || "默认（不指定）";
			opt.selected = ( model?.effort || "" ) === value;
			effort.append( opt );
		}
	}
	function renderModels() {
		models.replaceChildren();
		search.hidden = ids.length < 2;
		const term = search.value.trim().toLowerCase();
		for( const id of ids ) {
			if( !id.toLowerCase().includes( term ) ) { continue; }
			const row = document.createElement( "div" );
			const keep = document.createElement( "input" );
			keep.type = "checkbox";
			keep.checked = checked.has( id );
			keep.disabled = input.value === id;
			keep.setAttribute( "aria-label", "在快捷列表保留 " + id );
			keep.onchange = () => { if( keep.checked ) { checked.add( id ); } else { checked.delete( id ); } };
			row.append( keep );
			modelButton( row, id, input.value === id, () => {
				input.value = id;
				checked.add( id );
				options( id );
				for( const other of models.children ) {
					const active = other === row;
					other.lastElementChild.setAttribute( "aria-pressed", String( active ) );
					other.firstElementChild.disabled = active;
					if( active ) { other.firstElementChild.checked = true; }
				}
				status.textContent = "将使用 " + id;
				update();
			} );
			models.append( row );
		}
		if( !models.childElementCount ) {
			models.textContent = loading ? "正在读取列表…" : ids.length ? "没有匹配的模型" : "获取列表后选择模型，也可以手动添加。";
		}
	}
	function resetCatalog() {
		loading?.abort();
		loading = null;
		ids = [];
		checked = new Set();
		input.value = search.value = "";
		status.textContent = "读取列表不会发送会话内容";
		options( "" );
		renderModels();
		update();
	}
	function select( entry ) {
		selected = entry;
		dialog.querySelector( ".picker-models" ).scrollTop = 0;
		port.value = localMode() && entry.endpoint ? modelSource( entry ).port : "8081";
		key.value = "";
		name.value = entry.name || "";
		url.value = customMode() ? entry.endpoint || "" : "";
		protocol.value = entry.protocol;
		byId( "port-label" ).hidden = !localMode();
		byId( "custom-fields" ).hidden = customMode() === false;
		byId( "provider-name" ).textContent = serviceTitle( entry );
		byId( "provider-url" ).textContent = customMode() ? "" : entry.endpoint || "";
		key.placeholder = entry.key_ready ? "本次运行已填写，留空沿用" : entry.key_env ? "留空使用 " + entry.key_env : entry.needs_key ? "请重新输入密钥" : "无需认证时可留空";
		byId( "key-note" ).textContent = "手填密钥仅本次运行有效，按回车获取列表";
		byId( "manual-model" ).open = byId( "model-options" ).open = false;
		resetCatalog();
		models.scrollTop = 0;
		ids = ( entry.models || [] ).map( m => m.id );
		checked = new Set( ids );
		input.value = ids[0] || "";
		options( input.value );
		renderSources();
		renderModels();
		update();
	}

	async function loadModels() {
		if( read.disabled ) { return; }
		const request = new AbortController();
		loading = request;
		status.textContent = "正在连接…";
		update();
		renderModels();
		try {
			const response = await api( "/api/personal/models", { method: "POST", body: JSON.stringify( source() ), signal: request.signal } );
			const data = await response.json();
			if( request.signal.aborted ) { return; }
			const found = Array.from( new Set( data.models ) );
			// 手工添加的模型可能不在服务商目录里，刷新列表不能把它们删掉。
			ids = Array.from( new Set( [ ...found, ...checked ] ) );
			search.value = "";
			if( !checked.size && found.length <= 100 ) { checked = new Set( found ); }
			if( !input.value && found.length === 1 ) { input.value = found[0]; checked.add( found[0] ); options( input.value ); }
			status.textContent = found.length ? "获取 " + found.length + " 项，勾选保留，点击名称选用" : "没有找到模型，可手动添加";
		} catch( error ) {
			if( !request.signal.aborted ) { status.textContent = error.message; }
		} finally {
			if( !request.signal.aborted ) { loading = null; update(); renderModels(); }
		}
	}
	for( const field of [ port, url, protocol ] ) {
		field.oninput = () => { key.value = ""; key.placeholder = "如需认证，请重新填写"; resetCatalog(); };
		field.onkeydown = event => { if( event.key === "Enter" && !event.isComposing ) { event.preventDefault(); loadModels(); } };
	}
	key.oninput = () => {
		if( loading ) { loading.abort(); loading = null; status.textContent = "密钥已更改，请重新获取列表"; renderModels(); }
		update();
	};
	key.onkeydown = url.onkeydown;
	filter.value = "";
	filter.oninput = renderSources;
	search.oninput = renderModels;
	input.oninput = () => { options( input.value ); renderModels(); update(); };
	max.oninput = update;
	read.onclick = loadModels;
	save.onclick = async () => {
		if( saving || save.disabled ) { return; }
		loading?.abort();
		loading = null;
		saving = close.disabled = dialog.querySelector( ".picker-columns" ).inert = true;
		update();
		try {
			await applyModel( info, {
				source: source(), model: input.value.trim(), catalog: [ ...checked ],
				options: { label: label.value.trim(), effort: effort.value || null, max_output_tokens: max.value ? Number( max.value ) : null,
					compression: byId( "compression-mode" ).value ? {
						budget: Number( byId( "compression-budget" ).value ), trigger: Number( byId( "compression-trigger" ).value ),
						keep: Number( byId( "compression-keep" ).value ), self_review: byId( "compression-mode" ).value === "review"
					} : null },
			}, onChange );
			key.value = "";
			dialog.close();
		} catch( error ) { status.textContent = error.message; }
		finally { saving = close.disabled = dialog.querySelector( ".picker-columns" ).inert = false; update(); }
	};
	close.onclick = () => dialog.close();
	dialog.oncancel = event => { if( saving ) { event.preventDefault(); } };
	dialog.onclose = () => { if( !dialog.open ) { dialog.cancelPending(); key.value = ""; } };
	select( initial || local );
	dialog.showModal();
	try {
		const list = await ( await api( "/api/personal/providers", { signal: lifetime.signal } ) ).json();
		if( lifetime.signal.aborted ) { return; }
		for( const entry of list ) {
			const existing = entries.find( item => item.provider === entry.name );
			if( existing ) {
				existing.key_env = entry.key_env;
				existing.aliases = entry.aliases;
				existing.configured = entry.configured;
				if( selected === existing && !selected.key_ready ) { key.placeholder = "留空使用 " + entry.key_env; }
			} else {
				entries.push( { ...entry, provider: entry.name, name: "" } );
			}
		}
		// 升级前只存了预设名和单个模型，保留它们，不在打开窗口时自动请求远端。
		const previous = entries.find( entry => entry.provider === info.provider );
		if( previous && !initial && info.saved_model && selected === local && !key.value && !input.value && !filter.value && !loading && port.value === "8081" ) {
			previous.models = [ { id: info.saved_model } ];
			select( previous );
		} else { renderSources(); }
	} catch( error ) { if( !lifetime.signal.aborted ) { status.textContent = error.message; } }
}
