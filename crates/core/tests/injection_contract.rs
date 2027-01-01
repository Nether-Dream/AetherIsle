//! ::  Project Path  ->  AetherIsle :: crates/core/tests/injection_contract.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 22:05:00 Sun

use aetherisle_core::{ ContextBlock, ContextRow, render_blocks };

#[ test ]
fn labels_do_not_assign_priority_and_explicit_order_wins() {
	let named = ContextBlock::new( "工具集合", vec![ ContextRow::text( "tools" ) ] );
	let other = ContextBlock::new( "客观事实", vec![ ContextRow::text( "facts" ) ] );
	let plain = ContextBlock::anonymous( vec![ ContextRow::text( "plain" ) ] );
	assert_eq!( named.order, other.order );
	assert_eq!( other.order, plain.order );
	let blocks = [ other.with_order( 80 ), plain.with_order( -1 ), named.with_order( 10 ) ];
	assert_eq!( render_blocks( &blocks ), "plain\n\n[来源]工具集合\ntools\n\n[来源]客观事实\nfacts" );
}

#[ test ]
fn chinese_and_combining_labels_use_display_width() {
	assert_eq!( ContextRow::field( "当前 时间", "now" ).render(), "当前 时间       ：now" );
	assert_eq!( ContextRow::field( "e\u{301}", "value" ).render(), format!( "e\u{301}{}：value", " ".repeat( 15 ) ) );
}

#[ test ]
fn empty_blocks_are_skipped_and_ties_are_deterministic() {
	let blocks = vec![ ContextBlock::new( "空", vec![ ContextRow::text( " " ) ] ), ContextBlock::new( "甲", vec![ ContextRow::text( "first" ) ] ), ContextBlock::new( "乙", vec![ ContextRow::text( "second" ) ] ) ];
	assert_eq!( render_blocks( &blocks ), "[来源]乙\nsecond\n\n[来源]甲\nfirst" );
}

#[ test ]
fn warning_indent_and_anonymous_text_are_preserved() {
	let block = ContextBlock::anonymous( vec![ ContextRow::text( "alpha\nbeta" ), ContextRow::text( "warning" ).indented( 1 ).warning() ] );
	assert_eq!( block.render(), "alpha\nbeta\n    ==warning==" );
}
