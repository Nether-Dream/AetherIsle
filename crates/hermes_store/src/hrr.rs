//! ::  Project Path  ->  HermesAgent :: crates/hermes_store/src/hrr.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 02:15:46 Mon

use sha2::{ Digest, Sha256 };

pub(crate) const DIMENSION: usize = 1024;

pub(crate) fn atom( word: &str ) -> Vec< f64 > {
	let mut output = Vec::with_capacity( DIMENSION );
	for block in 0..DIMENSION.div_ceil( 16 ) {
		let digest = Sha256::digest( format!( "{word}:{block}" ).as_bytes() );
		for pair in digest.chunks_exact( 2 ) { output.push( f64::from( u16::from_le_bytes( [ pair[ 0 ], pair[ 1 ] ] ) ) * std::f64::consts::TAU / 65536.0 ); }
	}
	output.truncate( DIMENSION );
	output
}

pub(crate) fn bundle( vectors: &[ Vec< f64 > ] ) -> Vec< f64 > {
	let mut sine = vec![ 0.0; DIMENSION ];
	let mut cosine = vec![ 0.0; DIMENSION ];
	for vector in vectors { for ( index, value ) in vector.iter().enumerate() { sine[ index ] += value.sin(); cosine[ index ] += value.cos(); } }
	sine.into_iter().zip( cosine ).map( |( sine, cosine )| sine.atan2( cosine ).rem_euclid( std::f64::consts::TAU ) ).collect()
}

pub(crate) fn bind( left: &[ f64 ], right: &[ f64 ] ) -> Vec< f64 > { left.iter().zip( right ).map( |( left, right )| ( left + right ).rem_euclid( std::f64::consts::TAU ) ).collect() }
pub(crate) fn unbind( left: &[ f64 ], right: &[ f64 ] ) -> Vec< f64 > { left.iter().zip( right ).map( |( left, right )| ( left - right ).rem_euclid( std::f64::consts::TAU ) ).collect() }

pub(crate) fn text( value: &str ) -> Vec< f64 > {
	let mut sine = vec![ 0.0; DIMENSION ];
	let mut cosine = vec![ 0.0; DIMENSION ];
	let mut count = 0;
	for word in value.to_lowercase().split_whitespace().map( |word| word.trim_matches( [ '.', ',', '!', '?', ';', ':', '"', '\'', '(', ')', '[', ']', '{', '}' ] ) ).filter( |word| !word.is_empty() ) {
		for ( index, phase ) in atom( word ).iter().enumerate() { sine[ index ] += phase.sin(); cosine[ index ] += phase.cos(); }
		count += 1;
	}
	if count == 0 { atom( "__hrr_empty__" ) } else { sine.into_iter().zip( cosine ).map( |( sine, cosine )| sine.atan2( cosine ).rem_euclid( std::f64::consts::TAU ) ).collect() }
}

pub(crate) fn fact( content: &str, entities: &[ String ] ) -> Vec< f64 > {
	let content_role = atom( "__hrr_role_content__" );
	let entity_role = atom( "__hrr_role_entity__" );
	let mut vectors = vec![ text( content ).iter().zip( content_role ).map( |( value, role )| ( value + role ).rem_euclid( std::f64::consts::TAU ) ).collect() ];
	for entity in entities { vectors.push( atom( &entity.to_lowercase() ).iter().zip( &entity_role ).map( |( value, role )| ( value + role ).rem_euclid( std::f64::consts::TAU ) ).collect() ); }
	bundle( &vectors )
}

pub(crate) fn encode( phases: &[ f64 ] ) -> Vec< u8 > {
	let mut output = b"HRR1".to_vec();
	for value in phases { output.extend_from_slice( &( *value as f32 ).to_le_bytes() ); }
	output
}

pub(crate) fn decode( bytes: &[ u8 ] ) -> Option< Vec< f64 > > {
	let values: Vec< f64 > = if bytes.starts_with( b"HRR1" ) && bytes.len() == 4 + DIMENSION * 4 {
		bytes[ 4.. ].chunks_exact( 4 ).map( |chunk| f64::from( f32::from_le_bytes( [ chunk[ 0 ], chunk[ 1 ], chunk[ 2 ], chunk[ 3 ] ] ) ) ).collect()
	} else if bytes.len() == DIMENSION * 8 {
		bytes.chunks_exact( 8 ).map( |chunk| f64::from_le_bytes( [ chunk[ 0 ], chunk[ 1 ], chunk[ 2 ], chunk[ 3 ], chunk[ 4 ], chunk[ 5 ], chunk[ 6 ], chunk[ 7 ] ] ) ).collect()
	} else { return None; };
	if values.iter().all( |value| value.is_finite() ) { Some( values ) } else { None }
}

pub(crate) fn similarity( left: &[ f64 ], right: &[ f64 ] ) -> f64 {
	if left.len() != DIMENSION || right.len() != DIMENSION { return 0.0; }
	left.iter().zip( right ).map( |( left, right )| ( left - right ).cos() ).sum::< f64 >() / DIMENSION as f64
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn deterministic_phase_algorithm_and_legacy_formats() {
		let digest = Sha256::digest( b"rust:0" );
		let expected = f64::from( u16::from_le_bytes( [ digest[ 0 ], digest[ 1 ] ] ) ) * std::f64::consts::TAU / 65536.0;
		let phases = text( "Rust!" );
		assert!( ( phases[ 0 ] - expected ).abs() < 1e-12 );
		let Some( decoded ) = decode( &encode( &phases ) ) else { panic!( "valid HRR1 phases rejected" ); };
		assert!( similarity( &phases, &decoded ) > 0.999999 );
		let raw: Vec< u8 > = phases.iter().flat_map( |value| value.to_le_bytes() ).collect();
		assert_eq!( decode( &raw ), Some( phases ) );
		assert!( decode( b"HRR1broken" ).is_none() );
		assert!( similarity( &text( "GPU memory" ), &text( "GPU memory" ) ) > 0.99999 );
	}
}
