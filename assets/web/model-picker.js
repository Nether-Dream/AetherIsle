/*
Project Path  ->  AetherIsle :: assets/web/model-picker.js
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
	button.dataset.icon = "check";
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
	const revision = info.revision;
	const body = JSON.stringify( { ...choice, revision, confirm: true } );
	const next = await ( await api( "/api/personal/connect", { method: "POST", body } ) ).json();
	if( revision !== info.revision ) { throw Error( "档案已变化，请刷新后确认默认模型。" ); }
	const changed = info.endpoint && info.endpoint !== next.endpoint;
	onChange( next );
	if( changed && !state.selection && state.messages.length ) { notice( "已切换至 " + next.endpoint + "。继续发送会附带本会话历史。", true ); }
}

const effortNames = { none: "关闭", minimal: "极低", low: "低", medium: "中", high: "高", xhigh: "极高", max: "最大" };

// 匹配服务商和完整模型 ID。自建服务即便使用同名模型，也可能有完全不同的接口。
function reasoningFor( info, service, model ) {
	const groups = ( info.reasoning_presets || [] ).filter( item => item.provider === service.provider );
	if( groups.length ) {
		const id = service.provider === "gemini" ? model.id.replace( /^models\//, "" ) : model.id;
		const levels = groups.find( item => item.models.includes( id ) )?.levels || [];
		return { preset: true, levels, enabled: levels.length > 0 && model.reasoning?.enabled !== false };
	}
	// 旧档案只保存了上次选中的强度，先保留这一档，切回默认后也能再选。
	const mapping = model.reasoning?.mapping || ( model.effort ? { [model.effort]: model.effort } : {} );
	const levels = Object.keys( effortNames ).filter( key => mapping[key] );
	return { enabled: model.reasoning?.enabled ?? Boolean( model.effort ), levels, mapping, deepseek: Boolean( model.reasoning?.deepseek ) };
}

function reasoningEditor( info, service, model ) {
	const rule = reasoningFor( info, service, model );
	const toggle = byId( "reasoning" ), note = byId( "reasoning-note" ), custom = byId( "reasoning-custom" );
	const rows = byId( "reasoning-mapping" ), deepseek = byId( "reasoning-deepseek" );
	toggle.checked = rule.enabled;
	toggle.disabled = !model.id || Boolean( rule.preset && !rule.levels.length );
	byId( "deepseek-format" ).hidden = service.protocol !== "chat_completions";
	deepseek.checked = rule.deepseek || false;
	const values = { ...rule.mapping };
	// 仅新建映射时提供示例。已有的勾选和别名在关闭、重新开启入口时保留。
	const chatLevels = [ "none", "low", "high", "max" ];
	const regular = new Set( rule.levels.length && !rule.deepseek ? rule.levels : [ "low", "medium", "high" ] );
	const special = new Set( rule.deepseek ? rule.levels : chatLevels );
	const selectedLevels = () => deepseek.checked ? special : regular;
	function render() {
		custom.hidden = !toggle.checked || Boolean( rule.preset );
		if( !model.id ) { note.textContent = "选择模型后可检查推理支持。"; }
		else if( toggle.disabled ) { note.textContent = "该型号暂无已确认的档位，沿用服务默认值。"; }
		else if( !toggle.checked ) { note.textContent = "不指定强度，沿用服务默认值。"; }
		else if( rule.preset ) { note.textContent = "内置档位 · " + rule.levels.map( level => effortNames[level] ).join( "、" ); }
		else { note.textContent = "在聊天时选档。选择默认将省略强度参数。"; }
		rows.replaceChildren();
		if( custom.hidden ) { return; }
		byId( "mapping-help" ).textContent = deepseek.checked
			? "只勾选服务支持的档位。关闭档会明确请求停止思考，其余档位会开启思考。"
			: "勾选模型支持的档位，右侧填写接口接受的参数值。";
		const chosen = selectedLevels();
		for( const level of deepseek.checked ? chatLevels : Object.keys( effortNames ) ) {
			if( level === "none" && service.protocol === "anthropic" ) { continue; }
			const row = document.createElement( "div" ), label = document.createElement( "label" );
			const check = document.createElement( "input" ), field = document.createElement( "input" );
			check.type = "checkbox";
			check.checked = chosen.has( level );
			label.append( check, effortNames[level] );
			field.setAttribute( "aria-label", effortNames[level] + "档 API 参数值" );
			field.autocomplete = "off";
			field.maxLength = 32;
			field.value = deepseek.checked ? ( level === "none" ? "thinking · disabled" : level ) : values[level] ?? level;
			field.disabled = !check.checked || deepseek.checked;
			check.onchange = () => {
				if( check.checked ) { chosen.add( level ); } else { chosen.delete( level ); }
				field.disabled = !check.checked || deepseek.checked;
			};
			field.oninput = () => { values[level] = field.value; };
			row.append( label, field );
			rows.append( row );
		}
	}
	toggle.onchange = render;
	deepseek.onchange = render;
	render();
	return () => {
		const enabled = toggle.checked && !toggle.disabled;
		if( toggle.disabled ) { return { effort: null, reasoning: null }; }
		const reasoning = { enabled };
		let levels = rule.levels;
		if( !rule.preset ) {
			if( !enabled ) {
				return { effort: null, reasoning: rule.levels.length ? { enabled, deepseek: rule.deepseek, mapping: rule.mapping } : null };
			}
			levels = Array.from( selectedLevels() );
			if( !levels.length ) { throw Error( "请选择模型支持的推理档位。" ); }
			reasoning.deepseek = deepseek.checked;
			reasoning.mapping = Object.fromEntries( levels.map( key => [ key, deepseek.checked ? key : ( values[key] ?? key ).trim() ] ) );
		}
		return { effort: enabled && levels.includes( model.effort ) ? model.effort : null, reasoning };
	};
}

// 固定会话按完整服务地址和协议查目录。空强度表示由服务决定，不能继承档案强度。
function chatModel( info, selection ) {
	const services = info.services || [];
	const service = selection ? services.find( item => item.provider === selection.provider &&
		item.endpoint === selection.endpoint && item.protocol === selection.protocol ) : services[0];
	const id = selection ? selection.model : info.saved_model || "";
	const entry = service?.models.find( item => item.id === id );
	const effort = ( selection ? selection.effort : entry?.effort ) ?? null;
	// 旧目录可能只有上次的强度，没有独立映射。
	const rule = entry && reasoningFor( info, service, effort && !entry.reasoning ? { ...entry, effort } : entry );
	let problem = info.problem;
	if( selection ) {
		problem = selection.problem;
		if( !problem && ( !entry || !selection.version ) ) { problem = "会话模型不可用，请重新选择"; }
		if( !problem && service.needs_key && !service.key_ready && !service.env_ready ) { problem = "请在设置中补充密钥"; }
		if( !problem && effort && ( !rule.enabled || !rule.levels.includes( effort ) ) ) { problem = "原推理档位不可用，请重新选择模型"; }
	}
	const label = entry?.label || ( service?.provider === "local" || ( !selection && info.local_url ) ? id.split( /[\\/]/ ).pop() || id : id );
	return { service, id, entry, label, effort, rule, problem, endpoint: selection ? selection.endpoint : info.endpoint };
}

// 只有空白页的快捷选择会修改档案默认。
function quickModels( info, onChange, strengthOnly = false, session = null ) {
	const services = info.services || [];
	if( !services.length && !session ) { openModelPicker( info, onChange ); return; }
	const activeModel = chatModel( info, session?.selection );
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
			if( session ) {
				// 只发送选型字段，不带目录参数或密钥。
				await session.save( service ? { provider: service.provider, endpoint: service.endpoint,
					protocol: service.protocol, model: model.id, effort: model.effort ?? null } : null );
			} else {
				await applyModel( info, { source: modelSource( service ), model: model.id, options: model }, onChange );
			}
			dialog.close();
		} catch( error ) {
			status.textContent = error.message;
		} finally { pending = false; dialog.inert = false; }
	}
	function render() {
		list.replaceChildren();
		const term = search.value.trim().toLowerCase();
		const { entry: current, rule, service: source } = activeModel;
		if( strengthOnly && current ) {
			if( !rule.enabled ) { return; }
			for( const value of [ null, ...rule.levels ] ) {
				const active = activeModel.effort === value;
				const off = value === "none" && ( rule.deepseek || source.provider === "deepseek" );
				const subtitle = off ? "停止思考" : value ? rule.mapping?.[value] || value : "由服务决定";
				const button = modelButton( list, effortNames[value] || "默认", active, () => {
					if( active && ( !session || session.selection ) ) { dialog.close(); return; }
					const reasoning = rule.preset ? { enabled: true } : { enabled: true, mapping: rule.mapping, deepseek: rule.deepseek };
					choose( source, { ...current, effort: value, reasoning } );
				}, subtitle );
				button.dataset.level = value || "default";
			}
			return;
		}
		if( session && !term ) {
			modelButton( list, "跟随档案默认", !session.selection, () => {
				if( session.selection ) { choose( null ); } else { dialog.close(); }
			}, info.saved_model || "尚未配置" );
		}
		for( const service of services ) {
			const title = serviceTitle( service );
			const matches = service.models.filter( m => [ title, service.endpoint, m.id, m.label ].join( " " ).toLowerCase().includes( term ) );
			if( !matches.length ) { continue; }
			const group = document.createElement( "small" );
			group.textContent = title + ( session || service !== services[0] ? " · " + service.endpoint : "" );
			group.title = service.endpoint;
			list.append( group );
			for( const model of matches ) {
				const same = service === source && model.id === activeModel.id;
				const retry = same && session?.selection && activeModel.problem;
				const active = same && !activeModel.problem && ( !session || Boolean( session.selection ) );
				modelButton( list, model.label || model.id, active, () => {
					if( active ) { dialog.close(); }
					else if( service.needs_key && !service.key_ready && !service.env_ready ) { configure( service ); }
					else if( retry ) {
						// 修复密钥或目录后重新校验原选型，尽量保留会话强度，包括服务默认和关闭。
						const { effort, rule } = activeModel;
						const supported = effort === null || ( rule.enabled && rule.levels.includes( effort ) );
						choose( service, { ...model, effort: supported ? effort : model.effort } );
					} else { choose( service, model ); }
				}, retry ? "重新选择 · " + model.id : model.label ? model.id : "" );
			}
		}
		if( !list.childElementCount ) { list.textContent = "没有匹配的模型"; }
	}
	const title = ( strengthOnly ? "推理强度" : "切换模型" ) + ( session ? " · 仅本会话" : " · 档案默认" );
	dialog.querySelector( "h2" ).textContent = title;
	dialog.setAttribute( "aria-label", title );
	dialog.classList.toggle( "effort-list", strengthOnly );
	dialog.oncancel = event => { if( pending ) { event.preventDefault(); } };
	dialog.querySelector( ".close-dialog" ).onclick = () => dialog.close();
	dialog.onclick = event => { if( event.target === dialog && !pending ) {
		const rect = dialog.getBoundingClientRect();
		if( event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom ) { dialog.close(); }
	} };
	byId( "quick-manage" ).onclick = () => configure( services[0] );
	search.value = "";
	search.hidden = byId( "quick-manage" ).hidden = strengthOnly;
	search.oninput = render;
	status.textContent = activeModel.problem || "";
	render();
	dialog.showModal();
	positionQuickModels();
	if( strengthOnly ) { list.querySelector( '[aria-pressed="true"]' )?.focus(); } else { search.focus(); }
}

// 顶栏优先向下展开，输入框内向上展开，避免跨屏缩放后菜单留在原来的位置。
function positionQuickModels() {
	const dialog = byId( "quick-models" );
	if( !dialog.open ) { return; }
	const anchor = dialog.classList.contains( "effort-list" ) ? byId( "quick-effort" ) : document.querySelector( ".model-pill" );
	const box = anchor.getBoundingClientRect();
	dialog.style.left = Math.max( 8, Math.min( window.innerWidth - dialog.offsetWidth - 8, box.right - dialog.offsetWidth ) ) + "px";
	const below = window.innerHeight - box.bottom > box.top;
	const gap = below ? box.bottom + 6 : window.innerHeight - box.top + 6;
	const inset = Math.max( 8, Math.min( window.innerHeight - dialog.offsetHeight - 8, gap ) ) + "px";
	dialog.style.top = below ? inset : "auto";
	dialog.style.bottom = below ? "auto" : inset;
}

async function openModelPicker( info, onChange, initial = info.services?.[0] ) {
	const dialog = byId( "model-picker" );
	if( !management.show( "model-picker" ) ) { return; }
	const status = byId( "picker-status" ), port = byId( "local-port" ), sources = byId( "provider-list" );
	const filter = byId( "provider-filter" ), models = byId( "model-list" ), search = byId( "model-filter" );
	const input = byId( "model-id" ), read = byId( "fetch-models" ), save = byId( "use-model" ), close = byId( "picker-close" );
	const url = byId( "service-url" ), key = byId( "service-key" ), protocol = byId( "service-protocol" ), name = byId( "service-name" );
	const label = byId( "model-label" ), max = byId( "max-output" ), images = byId( "model-images" );
	let readReasoning;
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
		// 改过端口、协议或地址后不应把同名模型的参数带给另一个服务。
		const sameSource = localMode() ? selected.endpoint === "http://127.0.0.1:" + port.value + "/v1"
			: !customMode() || ( selected.endpoint === url.value.trim().replace( /\/+$/, "" ) && selected.protocol === currentProtocol() );
		const model = sameSource && selected.models?.find( m => m.id === id );
		label.value = model?.label || "";
		max.value = model?.max_output_tokens || "";
		images.value = model?.image === true ? "yes" : model?.image === false ? "no" : "";
		const policy = model?.compression;
		const mode = byId( "compression-mode" );
		mode.value = policy ? ( policy.self_review ? "review" : "direct" ) : "";
		mode.onchange = () => { byId( "compression-options" ).hidden = !mode.value; };
		mode.onchange();
		byId( "compression-budget" ).value = policy?.budget || 32000;
		byId( "compression-trigger" ).value = policy?.trigger || 24000;
		byId( "compression-keep" ).value = policy?.keep || 2;
		readReasoning = reasoningEditor( info, { provider: selected.provider, protocol: currentProtocol() }, model || { id } );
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
	input.oninput = () => { options( input.value.trim() ); renderModels(); update(); };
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
				options: { label: label.value.trim(), ...readReasoning(), image: images.value ? images.value === "yes" : null, max_output_tokens: max.value ? Number( max.value ) : null,
					compression: byId( "compression-mode" ).value ? {
						budget: Number( byId( "compression-budget" ).value ), trigger: Number( byId( "compression-trigger" ).value ),
						keep: Number( byId( "compression-keep" ).value ), self_review: byId( "compression-mode" ).value === "review"
					} : null },
			}, onChange );
			key.value = "";
			close.disabled = false;
			status.textContent = "已保存为档案默认";
			renderSources();
		} catch( error ) { status.textContent = error.message; }
		finally { saving = close.disabled = dialog.querySelector( ".picker-columns" ).inert = false; update(); }
	};
	close.onclick = management.leave;
	select( initial || local );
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
