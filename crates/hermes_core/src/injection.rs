//! ::  Project Path  ->  HermesAgent :: crates/hermes_core/src/injection.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-25 21:55:00 Sun

use serde::{ Deserialize, Serialize };
use unicode_width::UnicodeWidthStr;

#[ derive( Debug, Clone, Serialize, Deserialize, PartialEq, Eq ) ]
#[ serde( tag = "kind", rename_all = "snake_case" ) ]
pub enum ContextRow {
	Field { label: String, value: String, indent: u16, warning: bool },
	Text { text: String, indent: u16, warning: bool },
}

impl ContextRow {
	pub fn field( label: impl Into< String >, value: impl Into< String > ) -> Self {
		Self::Field { label: label.into().trim().to_owned(), value: value.into(), indent: 0, warning: false }
	}

	pub fn text( text: impl Into< String > ) -> Self {
		Self::Text { text: text.into().trim().to_owned(), indent: 0, warning: false }
	}

	pub fn indented( mut self, depth: u16 ) -> Self {
		match &mut self {
			Self::Field { indent, .. } | Self::Text { indent, .. } => { *indent = depth; }
		}
		self
	}

	pub fn warning( mut self ) -> Self {
		match &mut self {
			Self::Field { warning, .. } | Self::Text { warning, .. } => { *warning = true; }
		}
		self
	}

	pub fn is_empty( &self ) -> bool {
		match self {
			Self::Field { label, .. } => label.trim().is_empty(),
			Self::Text { text, .. } => text.trim().is_empty(),
		}
	}

	pub fn render( &self ) -> String {
		let ( body, indent, warning ) = match self {
			Self::Field { label, value, indent, warning } => {
				let label = label.trim();
				let width = UnicodeWidthStr::width( label );
				let spacing = 16_usize.saturating_sub( width ).max( 1 );
				( format!( "{label}{}：{value}", " ".repeat( spacing ) ), *indent, *warning )
			}
			Self::Text { text, indent, warning } => ( text.trim().to_owned(), *indent, *warning ),
		};
		let padding = "    ".repeat( usize::from( indent ) );
		if warning { format!( "{padding}=={body}==" ) } else { format!( "{padding}{body}" ) }
	}
}

#[ derive( Debug, Clone, Serialize, Deserialize, PartialEq, Eq ) ]
pub struct ContextBlock {
	pub name: Option< String >,
	pub order: i32,
	pub rows: Vec< ContextRow >,
}

impl ContextBlock {
	pub fn new( name: impl Into< String >, rows: Vec< ContextRow > ) -> Self {
		let name = name.into().trim().to_owned();
		let order = match name.as_str() {
			"客观事实" => 10,
			"记忆提示" => 20,
			"会话状态" => 30,
			"任务列表" => 40,
			"记忆生命周期状态" => 50,
			"运行状态" => 60,
			"本地模型状态" => 70,
			"工具集合" => 80,
			_ => 50,
		};
		let name = if name.is_empty() { None } else { Some( name ) };
		Self { name, order, rows }
	}

	pub fn anonymous( rows: Vec< ContextRow > ) -> Self { Self { name: None, order: 50, rows } }

	pub fn with_order( mut self, order: i32 ) -> Self { self.order = order; self }

	pub fn body( &self ) -> String {
		self.rows.iter().filter( |row| !row.is_empty() ).map( ContextRow::render ).collect::< Vec< _ > >().join( "\n" )
	}

	pub fn is_empty( &self ) -> bool { self.rows.iter().all( ContextRow::is_empty ) }

	pub fn render( &self ) -> String {
		if self.is_empty() { return String::new(); }
		let body = self.body();
		match &self.name {
			Some( name ) if !name.trim().is_empty() => format!( "[AiWS]{}\n{body}", name.trim() ),
			_ => body,
		}
	}
}

pub fn render_blocks( blocks: &[ ContextBlock ] ) -> String {
	let mut ordered: Vec< &ContextBlock > = blocks.iter().filter( |block| !block.is_empty() ).collect();
	ordered.sort_by( |left, right| left.order.cmp( &right.order ).then_with( || left.name.cmp( &right.name ) ) );
	ordered.into_iter().map( ContextBlock::render ).collect::< Vec< _ > >().join( "\n\n" )
}
