/*
Project Path  ->  HermesAgent :: assets/web/markdown.js :: main
Created User  ->  Studio :: Ep
Created Time  ->  2026-10-25 23:00:00 Sun
*/
"use strict";

function createMarkdownRenderer( markdownit ) {
	const parser = markdownit( { html: false, linkify: false, breaks: false, typographer: false, maxNesting: 32 } );
	// 中文引号与正文之间通常没有空格。只调整双星号的开闭方向，
	// 配对、转义、代码和链接仍交给原解析器，避免改写模型返回的原文。
	const cjk = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u;
	parser.inline.State = class extends parser.inline.State {
		scanDelims( start, splitWord ) {
			const flags = super.scanDelims( start, splitWord );
			if( flags.length !== 2 || this.src[start] !== "*" ) { return flags; }
			const before = this.src[start - 1] || "", after = this.src[start + 2] || "";
			if( cjk.test( before ) && /[“‘「『【（《〈"']/.test( after ) ) {
				flags.can_open = true;
				flags.can_close = false;
			} else if( /[”’」』】）》〉"']/.test( before ) && cjk.test( after ) ) {
				flags.can_close = true;
				flags.can_open = false;
			}
			return flags;
		}
	};
	const tags = new Set( [ "p", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "ul", "ol", "li", "strong", "em", "s", "table", "thead", "tbody", "tr", "th", "td", "a" ] );
	const validLink = ( value ) => {
		if( !/^(https?:|mailto:)/i.test( value ) || /[\u0000-\u0020\u007f]/.test( value ) ) { return false; }
		try {
			const url = new URL( value );
			return [ "http:", "https:" ].includes( url.protocol ) ? !!url.hostname : url.protocol === "mailto:" && !!url.pathname;
		} catch { return false; }
	};
	parser.validateLink = validLink;

	function codeBlock( document, token ) {
		const block = document.createElement( "div" );
		block.className = "markdown-code";
		const toolbar = document.createElement( "div" );
		toolbar.className = "code-toolbar";
		const language = document.createElement( "span" );
		language.textContent = token.info.trim().split( /\s+/, 1 )[ 0 ] || "代码";
		const button = document.createElement( "button" );
		button.type = "button";
		button.className = "copy-code";
		button.textContent = "复制";
		button.setAttribute( "aria-label", "复制代码" );
		button.addEventListener( "click", async () => {
			try {
				const clipboard = document.defaultView.navigator.clipboard;
				if( !clipboard || typeof clipboard.writeText !== "function" ) { throw new Error( "当前浏览器不支持复制" ); }
				await clipboard.writeText( token.content );
				button.textContent = "已复制";
			} catch { button.textContent = "复制失败，请选中代码复制"; }
		} );
		const pre = document.createElement( "pre" );
		const code = document.createElement( "code" );
		code.textContent = token.content;
		pre.append( code );
		toolbar.append( language, button );
		block.append( toolbar, pre );
		return block;
	}

	function appendTokens( parent, tokens, document ) {
		const stack = [ parent ];
		for( const token of tokens ) {
			const current = stack[ stack.length - 1 ];
			if( token.type === "inline" ) { appendTokens( current, token.children || [], document ); continue; }
			if( token.type === "fence" || token.type === "code_block" ) { current.append( codeBlock( document, token ) ); continue; }
			if( token.type === "code_inline" ) {
				const code = document.createElement( "code" );
				code.textContent = token.content;
				current.append( code );
				continue;
			}
			if( token.type === "image" ) {
				const label = document.createElement( "span" );
				label.className = "markdown-image";
				label.textContent = "[图片" + ( token.content ? "：" + token.content : "" ) + "]";
				current.append( label );
				continue;
			}
			if( token.type === "softbreak" ) { current.append( document.createTextNode( "\n" ) ); continue; }
			if( token.type === "hardbreak" || token.type === "hr" ) { current.append( document.createElement( token.type === "hr" ? "hr" : "br" ) ); continue; }
			if( token.nesting === -1 ) { if( stack.length > 1 ) { stack.pop(); } continue; }
			if( token.nesting === 1 ) {
				if( token.hidden || !tags.has( token.tag ) ) { stack.push( current ); continue; }
				let node = document.createElement( token.tag );
				if( token.tag === "a" ) {
					const href = token.attrGet( "href" ) || "";
					if( validLink( href ) ) {
						node.setAttribute( "href", href );
						node.setAttribute( "target", "_blank" );
						node.setAttribute( "rel", "noopener noreferrer" );
						const title = token.attrGet( "title" );
						if( title ) { node.setAttribute( "title", title ); }
					} else { node = document.createElement( "span" ); }
				} else if( token.tag === "ol" ) {
					const start = token.attrGet( "start" );
					if( start && /^\d{1,9}$/.test( start ) ) { node.setAttribute( "start", start ); }
				} else if( token.tag === "td" || token.tag === "th" ) {
					const alignment = token.attrGet( "style" );
					if( alignment === "text-align:center" ) { node.className = "align-center"; }
					if( alignment === "text-align:right" ) { node.className = "align-right"; }
				}
				if( token.tag === "table" ) {
					const wrapper = document.createElement( "div" );
					wrapper.className = "markdown-table";
					wrapper.append( node );
					current.append( wrapper );
				} else { current.append( node ); }
				stack.push( node );
				continue;
			}
			if( token.content ) { current.append( document.createTextNode( token.content ) ); }
		}
	}

	function render( element, source ) {
		const document = element.ownerDocument;
		const fragment = document.createDocumentFragment();
		appendTokens( fragment, parser.parse( source, {} ), document );
		element.classList.add( "markdown-body" );
		element.replaceChildren( fragment );
	}

	function createView( element, initial = "", onRendered = () => {} ) {
		let source = initial;
		let scheduled = null;
		let disposed = false;
		const flush = () => {
			if( scheduled !== null ) { clearTimeout( scheduled ); scheduled = null; }
			if( disposed ) { return; }
			render( element, source );
			onRendered();
		};
		render( element, source );
		return {
			append( text ) {
				if( disposed ) { return; }
				source += text;
				if( scheduled === null ) { scheduled = setTimeout( flush, 80 ); }
			},
			replace( text ) { if( !disposed ) { source = text; flush(); } },
			flush,
			dispose() { disposed = true; if( scheduled !== null ) { clearTimeout( scheduled ); scheduled = null; } },
		};
	}

	return { render, createView };
}

if( typeof module === "object" && module.exports ) { module.exports = createMarkdownRenderer; }
else { globalThis.AetherIsleMarkdown = createMarkdownRenderer( globalThis.markdownit ); }
