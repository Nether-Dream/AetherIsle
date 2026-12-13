//! ::  Project Path  ->  HermesAgent :: crates/hermes_core/tests/injection_contract.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:05:00 Sun

use hermes_core::{ ContextBlock, ContextRow, render_blocks };

#[ test ]
fn catalog_order_interleaves_core_and_plugin_blocks() {
	let blocks = vec![
		ContextBlock::new( "记忆生命周期状态", vec![ ContextRow::text( "lifecycle" ) ] ),
		ContextBlock::new( "任务列表", vec![ ContextRow::text( "tasks" ) ] ),
		ContextBlock::new( "客观事实", vec![ ContextRow::text( "facts" ) ] ),
		ContextBlock::new( "会话状态", vec![ ContextRow::text( "session" ) ] ),
		ContextBlock::new( "记忆提示", vec![ ContextRow::text( "memory" ) ] ),
	];
	assert_eq!( render_blocks( &blocks ), "[AiWS]客观事实\nfacts\n\n[AiWS]记忆提示\nmemory\n\n[AiWS]会话状态\nsession\n\n[AiWS]任务列表\ntasks\n\n[AiWS]记忆生命周期状态\nlifecycle" );
}

#[ test ]
fn chinese_and_combining_labels_use_display_width() {
	assert_eq!( ContextRow::field( "当前 时间", "now" ).render(), "当前 时间       ：now" );
	assert_eq!( ContextRow::field( "e\u{301}", "value" ).render(), format!( "e\u{301}{}：value", " ".repeat( 15 ) ) );
}

#[ test ]
fn empty_blocks_are_skipped_and_ties_are_deterministic() {
	let blocks = vec![ ContextBlock::new( "空", vec![ ContextRow::text( " " ) ] ), ContextBlock::new( "甲", vec![ ContextRow::text( "first" ) ] ), ContextBlock::new( "乙", vec![ ContextRow::text( "second" ) ] ) ];
	assert_eq!( render_blocks( &blocks ), "[AiWS]乙\nsecond\n\n[AiWS]甲\nfirst" );
}

#[ test ]
fn warning_indent_and_anonymous_text_are_preserved() {
	let block = ContextBlock::anonymous( vec![ ContextRow::text( "alpha\nbeta" ), ContextRow::text( "warning" ).indented( 1 ).warning() ] );
	assert_eq!( block.render(), "alpha\nbeta\n    ==warning==" );
}
