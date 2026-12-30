/*
Project Path  ->  AetherIsle :: assets/web/attachments.js
Created User  ->  ND-Astralan
Created Time  ->  2026-12-24
*/
"use strict";

// 选文件、拖放和粘贴共用一份草稿。这里不发请求，也不让页面通过文件名读取本机路径。
function bindAttachmentInput() {
	const picker = byId( "attachment-files" );
	const overlay = byId( "file-drop" );
	const maxBytes = 3 * 1024 * 1024;
	const chatVisible = () => !document.querySelector( "dialog[open]" ) && ( !personal || byId( "management" ).hidden );
	const canAdd = () => chatVisible() && !elements.attach.disabled;

	function readFile( file ) {
		return new Promise( ( resolve, reject ) => {
			const reader = new FileReader();
			reader.onerror = reader.onabort = () => reject( Error( "无法读取文件「" + file.name + "」" ) );
			reader.onload = () => {
				const data = String( reader.result ).split( "," )[1];
				if( data ) { resolve( data ); } else { reader.onerror(); }
			};
			reader.readAsDataURL( file );
		} );
	}

	// 这里只区分输入方式。普通文件（包括无后缀文本）由运行时复用文档工具解析。
	const media = new Map( [
		[ "png", "image/png" ], [ "jpg", "image/jpeg" ], [ "jpeg", "image/jpeg" ], [ "webp", "image/webp" ], [ "gif", "image/gif" ],
		[ "mp3", "audio/mpeg" ], [ "wav", "audio/wav" ], [ "mp4", "video/mp4" ], [ "webm", "video/webm" ], [ "mov", "video/quicktime" ],
		[ "pdf", "application/pdf" ],
	] );
	function part( file, data ) {
		const name = file.name;
		const ext = /\.([^.]+)$/.exec( name )?.[1].toLowerCase();
		const mime = media.get( ext ) || file.type?.toLowerCase() || "";
		if( mime.startsWith( "image/" ) ) {
			if( !/^image\/(png|jpeg|webp|gif)$/.test( mime ) ) { throw Error( "图片「" + name + "」请转换为 PNG、JPG、WebP 或 GIF。" ); }
			return { type: "image", mime_type: mime, data };
		}
		if( mime.startsWith( "audio/" ) ) {
			const format = mime === "audio/mpeg" ? "mp3" : mime.slice( 6 );
			if( ![ "wav", "mp3" ].includes( format ) ) { throw Error( "音频「" + name + "」请转换为 WAV 或 MP3。" ); }
			return { type: "audio", format, data };
		}
		// Windows 可能把 TypeScript 源码标作 MPEG 视频流。交给文字解析器校验，二进制不会强转为文字。
		if( mime.startsWith( "video/" ) && ext !== "ts" ) {
			if( !/^video\/(mp4|webm|quicktime)$/.test( mime ) ) { throw Error( "视频「" + name + "」请转换为 MP4、WebM 或 MOV。" ); }
			return { type: "video", name, mime_type: mime, data };
		}
		if( mime === "application/pdf" ) { return { type: "document", name, mime_type: mime, data }; }
		return { type: "text", name, data };
	}


	function add( files ) {
		if( !files.length || !canAdd() ) { return; }
		state.attachmentRead = readBatch( files );
	}

	async function readBatch( files ) {
		const session = state.selected;
		const current = state.attachments;
		state.attachmentLoading = true;
		drafts?.status();
		controls();
		try {
			if( current.length + files.length > 8 ) { throw Error( "每条消息最多添加 8 个文件。" ); }
			let bytes = current.reduce( ( sum, item ) => sum + item.data.length, 0 );
			for( const file of files ) {
				if( !file.size ) { throw Error( "「" + file.name + "」为空或无法读取，请选择非空文件。" ); }
				bytes += Math.ceil( file.size / 3 ) * 4;
			}
			if( bytes > maxBytes ) { throw Error( "本条消息的附件合计超过约 2.25 MiB，请减少文件或分次发送。" ); }
			// 整批成功才追加。过程中切换了会话或发生读取错误，原草稿保持不变。
			const result = [ ...current ];
			for( const file of files ) { result.push( part( file, await readFile( file ) ) ); }
			if( result.reduce( ( sum, item ) => sum + item.data.length, 0 ) > maxBytes ) { throw Error( "附件编码后合计超过 3 MiB。" ); }
			if( state.selected !== session || state.attachments !== current ) { throw Error( "草稿已变化，请重新添加文件。" ); }
			state.attachments = result;
			updateAttachmentSummary();
			drafts?.changed( true );
			notice( "" );
		} catch( error ) {
			notice( error.message );
		} finally {
			state.attachmentLoading = false;
			drafts?.status();
			controls();
			if( chatVisible() ) { elements.prompt.focus(); }
		}
	}

	if( !personal ) {
		elements.attach.addEventListener( "click", () => { if( canAdd() ) { picker.click(); } } );
	}
	picker.addEventListener( "change", () => {
		const files = Array.from( picker.files || [] );
		picker.value = ""; // 删除后仍能重新选中同一个文件。
		add( files );
	} );
	elements.prompt.addEventListener( "paste", event => {
		const files = Array.from( event.clipboardData?.files || [] );
		if( !files.length || !canAdd() ) { return; }
		event.preventDefault();
		add( files );
	} );

	// 拖动选中的文字或链接时保留浏览器的编辑行为。文件则始终拦截默认打开，避免离开会话。
	const isFiles = transfer => Array.from( transfer?.types || [] ).includes( "Files" ) || Boolean( transfer?.files?.length );
	let entered = null;
	function reset() { entered = null; overlay.hidden = true; }
	function drag( event ) {
		if( !isFiles( event.dataTransfer ) ) { return; }
		event.preventDefault();
		entered = event.target;
		overlay.hidden = !canAdd();
		event.dataTransfer.dropEffect = overlay.hidden ? "none" : "copy";
	}
	document.addEventListener( "dragenter", drag );
	document.addEventListener( "dragover", drag );
	document.addEventListener( "dragleave", event => {
		if( event.target === entered && !event.relatedTarget ) { reset(); }
	} );
	document.addEventListener( "dragend", reset );
	document.addEventListener( "visibilitychange", reset );
	document.defaultView?.addEventListener( "blur", reset );
	document.addEventListener( "drop", event => {
		reset();
		const transfer = event.dataTransfer;
		if( !isFiles( transfer ) ) { return; }
		event.preventDefault();
		if( !canAdd() ) { return; }
		if( Array.from( transfer.items || [] ).some( item => item.webkitGetAsEntry?.()?.isDirectory ) ) {
			notice( "请直接选择文件，可一次拖入多个文件。" );
			return;
		}
		const files = Array.from( transfer.files || [] );
		if( !files.length ) { notice( "未能读取拖入的文件，请点 ＋ 重新选择。" ); return; }
		add( files );
	} );
	document.addEventListener( "keydown", event => {
		if( event.key === "Escape" ) { reset(); }
		if( event.isComposing || event.repeat || event.altKey || event.shiftKey || !( event.ctrlKey || event.metaKey ) ) { return; }
		if( event.key.toLowerCase() === "u" && chatVisible() ) {
			event.preventDefault();
			if( canAdd() ) { picker.click(); }
		}
	} );
}
