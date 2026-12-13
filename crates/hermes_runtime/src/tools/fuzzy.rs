//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/fuzzy.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:59:12 Mon

use hermes_core::AgentError;

type Span = ( usize, usize );

pub(super) fn replace( text: &str, old: &str, new: &str, all: bool ) -> Result< String, AgentError > {
	if old.is_empty() || old == new { return Err( AgentError::Tool( "old_string须非空且与new_string不同".into() ) ); }
	let strategies = [ "exact", "line_trimmed", "whitespace_normalized", "indentation_flexible", "escape_normalized", "trimmed_boundary", "unicode_normalized", "block_anchor", "context_aware" ];
	for strategy in strategies {
		let mut spans = find( text, old, strategy );
		spans.sort_unstable();
		spans.dedup();
		if spans.is_empty() { continue; }
		if spans.len() > 1 && ( !all || matches!( strategy, "block_anchor" | "context_aware" ) ) { return Err( AgentError::Tool( format!( "{strategy}匹配{}处，拒绝不唯一或相似性批量替换", spans.len() ) ) ); }
		if spans.len() > 1000 { return Err( AgentError::LimitExceeded( "替换超过1000处".into() ) ); }
		if spans.windows( 2 ).any( |pair| pair[ 0 ].1 > pair[ 1 ].0 ) { return Err( AgentError::Tool( "匹配区域重叠，未修改文件".into() ) ); }
		let mut result = text.to_string();
		for ( start, end ) in spans.into_iter().rev() {
			let region = &text[ start..end ];
			let mut replacement = if strategy == "escape_normalized" { unescape( new ) } else { new.to_string() };
			if strategy != "exact" { replacement = reindent( region, old, &replacement ); }
			if strategy == "unicode_normalized" { replacement = preserve_typography( region, &replacement ); }
			if region.contains( "\r\n" ) || text.contains( "\r\n" ) { replacement = replacement.replace( "\r\n", "\n" ).replace( '\n', "\r\n" ); }
			let size = result.len().saturating_sub( end - start ).saturating_add( replacement.len() );
			if size as u64 > super::files::MAX_FILE { return Err( AgentError::LimitExceeded( "替换结果超过1 MiB".into() ) ); }
			result.replace_range( start..end, &replacement );
		}
		return Ok( result );
	}
	if !new.is_empty() && text.contains( new ) && !text.contains( old ) { return Ok( text.to_string() ); }
	Err( AgentError::Tool( "9种匹配策略均未找到安全候选，未修改；请read_file取得当前上下文".into() ) )
}

fn exact( text: &str, pattern: &str ) -> Vec< Span > { if pattern.is_empty() { return Vec::new(); } text.match_indices( pattern ).map( |( start, value )| ( start, start + value.len() ) ).take( 1001 ).collect() }
fn unescape( value: &str ) -> String { value.replace( "\\n", "\n" ).replace( "\\t", "\t" ).replace( "\\r", "\r" ) }

fn find( text: &str, pattern: &str, strategy: &str ) -> Vec< Span > {
	match strategy {
		"exact" => return exact( text, pattern ),
		"escape_normalized" => { let unescaped = unescape( pattern ); return if unescaped == pattern { Vec::new() } else { exact( text, &unescaped ) }; },
		"whitespace_normalized" | "unicode_normalized" => {
			let unicode = strategy == "unicode_normalized";
			let ( normalized, starts, ends ) = normalize( text, unicode );
			let ( needle, _, _ ) = normalize( pattern, unicode );
			if normalized == text && needle == pattern { return Vec::new(); }
			let mut positions = exact( &normalized, &needle );
			if unicode && positions.is_empty() { positions = line_spans( &normalized, &needle, "line_trimmed" ); }
			return positions.into_iter().filter_map( |( start, end )| match ( starts.get( start ), ends.get( end.saturating_sub( 1 ) ) ) { ( Some( start ), Some( end ) ) => Some( ( *start, *end ) ), _ => None } ).collect();
		},
		_ => {},
	}
	line_spans( text, pattern, strategy )
}

fn line_spans( text: &str, pattern: &str, strategy: &str ) -> Vec< Span > {
	let source: Vec< &str > = text.split( '\n' ).collect();
	let needle: Vec< &str > = pattern.split( '\n' ).collect();
	if needle.len() > source.len() || needle.len() > 2000 { return Vec::new(); }
	let mut positions = Vec::with_capacity( source.len() );
	let mut position = 0;
	for line in &source { positions.push( position ); position += line.len() + 1; }
	let mut result = Vec::new();
	let mut budget = 2_000_000usize;
	let mut anchor_candidates = 0;
	if strategy == "block_anchor" && needle.len() >= 2 { for start in 0..=source.len() - needle.len() { if typography( source[ start ].trim() ) == typography( needle[ 0 ].trim() ) && typography( source[ start + needle.len() - 1 ].trim() ) == typography( needle[ needle.len() - 1 ].trim() ) { anchor_candidates += 1; } } }
	for start in 0..=source.len() - needle.len() {
		if budget < needle.len() { break; }
		budget -= needle.len();
		let window = &source[ start..start + needle.len() ];
		let matched = match strategy {
			"line_trimmed" => window.iter().zip( &needle ).all( |( left, right )| left.trim() == right.trim() ),
			"indentation_flexible" => window.iter().zip( &needle ).all( |( left, right )| left.trim_start() == right.trim_start() ),
			"trimmed_boundary" => window.iter().zip( &needle ).enumerate().all( |( index, ( left, right ) )| if index == 0 || index + 1 == needle.len() { left.trim() == right.trim() } else { left == right } ),
			"block_anchor" => {
				if needle.len() < 2 || typography( window[ 0 ].trim() ) != typography( needle[ 0 ].trim() ) || typography( window[ needle.len() - 1 ].trim() ) != typography( needle[ needle.len() - 1 ].trim() ) { false } else if needle.len() <= 2 { true } else { similarity( &typography( &window[ 1..window.len() - 1 ].join( "\n" ) ), &typography( &needle[ 1..needle.len() - 1 ].join( "\n" ) ), &mut budget ) >= if anchor_candidates == 1 { 0.5 } else { 0.7 } }
			},
			"context_aware" => similarity( window[ 0 ].trim(), needle[ 0 ].trim(), &mut budget ) >= 0.8 && similarity( window[ window.len() - 1 ].trim(), needle[ needle.len() - 1 ].trim(), &mut budget ) >= 0.8 && window.iter().zip( &needle ).all( |( left, right )| right.trim().is_empty() || similarity( left.trim(), right.trim(), &mut budget ) >= 0.8 ),
			_ => false,
		};
		if matched { let end = ( positions[ start + needle.len() - 1 ] + window[ window.len() - 1 ].len() ).min( text.len() ); result.push( ( positions[ start ], end ) ); if result.len() > 1000 { break; } }
		if matches!( strategy, "block_anchor" | "context_aware" ) && budget == 0 { break; }
	}
	result
}

fn normalize( text: &str, unicode: bool ) -> ( String, Vec< usize >, Vec< usize > ) {
	let mut result = String::new(); let mut starts = Vec::new(); let mut ends = Vec::new(); let mut whitespace = false;
	for ( start, ch ) in text.char_indices() {
		let end = start + ch.len_utf8();
		if !unicode && matches!( ch, ' ' | '\t' ) {
			if whitespace { if let Some( last ) = ends.last_mut() { *last = end; } continue; }
			result.push( ' ' ); starts.push( start ); ends.push( end ); whitespace = true; continue;
		}
		whitespace = false;
		let replacement = if unicode { unicode_char( ch ) } else { ch.to_string() };
		result.push_str( &replacement );
		for _ in 0..replacement.len() { starts.push( start ); ends.push( end ); }
	}
	( result, starts, ends )
}

fn unicode_char( ch: char ) -> String {
	match ch { '\u{201c}' | '\u{201d}' => "\"".into(), '\u{2018}' | '\u{2019}' => "'".into(), '\u{2014}' => "--".into(), '\u{2013}' | '\u{2212}' => "-".into(), '\u{2026}' => "...".into(), '\u{00a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => " ".into(), _ => ch.to_string() }
}
fn typography( text: &str ) -> String { text.chars().map( unicode_char ).collect() }

fn similarity( left: &str, right: &str, budget: &mut usize ) -> f64 {
	if left == right { return 1.0; }
	let left: Vec< char > = left.chars().collect(); let right: Vec< char > = right.chars().collect();
	if left.is_empty() || right.is_empty() { return 0.0; }
	let cost = left.len().saturating_mul( right.len() );
	if cost > *budget { *budget = 0; return 0.0; }
	*budget -= cost;
	let mut previous = vec![ 0usize; right.len() + 1 ]; let mut current = vec![ 0usize; right.len() + 1 ];
	for left in &left { for ( index, right ) in right.iter().enumerate() { current[ index + 1 ] = if left == right { previous[ index ] + 1 } else { current[ index ].max( previous[ index + 1 ] ) }; } std::mem::swap( &mut previous, &mut current ); current.fill( 0 ); }
	2.0 * previous[ right.len() ] as f64 / ( left.len() + right.len() ) as f64
}

fn reindent( region: &str, old: &str, new: &str ) -> String {
	let actual = region.lines().find( |line| !line.trim().is_empty() ); let expected = old.lines().find( |line| !line.trim().is_empty() );
	let ( actual, expected ) = match ( actual, expected ) { ( Some( actual ), Some( expected ) ) => ( actual, expected ), _ => return new.into() };
	let actual_indent = &actual[ ..actual.len() - actual.trim_start().len() ]; let expected_indent = &expected[ ..expected.len() - expected.trim_start().len() ];
	if actual_indent == expected_indent { return new.into(); }
	new.split_inclusive( '\n' ).map( |line| match line.strip_prefix( expected_indent ) { Some( line ) if !line.trim().is_empty() => format!( "{actual_indent}{line}" ), _ => line.to_string() } ).collect()
}

fn preserve_typography( original: &str, replacement: &str ) -> String {
	let original_lines: Vec< &str > = original.split_inclusive( '\n' ).collect();
	replacement.split_inclusive( '\n' ).enumerate().map( |( index, line )| match original_lines.get( index ) { Some( original ) if typography( original ) == typography( line ) => original.to_string(), _ => line.to_string() } ).collect()
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn normalization_and_similarity_strategies_preserve_boundaries() {
		for ( original, old, new, expected ) in [ ( "a  b\n", "a b", "a c", "a c\n" ), ( "\tfirst\n\tsecond\n", "first\nsecond", "first\nchanged", "\tfirst\n\tchanged\n" ), ( "first\nsecond", "first\\nsecond", "first\\nthird", "first\nthird" ), ( "“hello”\nvalue=old\n", "\"hello\"\nvalue=old", "\"hello\"\nvalue=new", "“hello”\nvalue=new\n" ) ] {
			let actual = match replace( original, old, new, false ) { Ok( text ) => text, Err( error ) => panic!( "{error}" ) }; assert_eq!( actual, expected );
		}
		assert!( !find( "START\nalpha old value\nEND", "START\nalpha older value\nEND", "block_anchor" ).is_empty() );
		assert!( !find( "config_value=1234", "config_value=1235", "context_aware" ).is_empty() );
		assert!( replace( "same\nsame\n", "same", "new", false ).is_err() );
	}
}
