//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/provider/pricing.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 09:48:00 Mon

use hermes_core::{ AgentError, CostStatus, ModelCost, ModelUsage };
use serde::{ Deserialize, Serialize };

#[ derive( Debug, Clone, Default, Deserialize, Serialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct PricingRates {
	pub input_per_million: Option< String >,
	pub output_per_million: Option< String >,
	pub cache_read_per_million: Option< String >,
	pub cache_write_per_million: Option< String >,
	pub request: Option< String >,
	pub above_threshold_tokens: Option< u64 >,
	pub above_threshold: Option< Box< PricingRates > >,
	pub subscription_included: bool,
	pub source: String,
	pub version: Option< String >,
}

// Dollar rates use nine decimal places; per-million multiplication retains fifteen.
fn decimal( value: &str ) -> Option< u128 > {
	let mut parts = value.split( '.' ); let whole = parts.next(); let fraction = parts.next();
	if parts.next().is_some() { return None; }
	let whole = match whole { Some( value ) if !value.is_empty() && value.bytes().all( |byte| byte.is_ascii_digit() ) => match value.parse::< u128 >() { Ok( value ) => value, Err( _ ) => return None }, _ => return None };
	let fraction = match fraction { Some( value ) if value.len() <= 9 && value.bytes().all( |byte| byte.is_ascii_digit() ) => value, None => "", _ => return None };
	let digits = if fraction.is_empty() { 0 } else { match fraction.parse::< u128 >() { Ok( value ) => value, Err( _ ) => return None } };
	match whole.checked_mul( 1_000_000_000 ) { Some( value ) => value.checked_add( digits * 10u128.pow( 9 - fraction.len() as u32 ) ), None => None }
}

fn amount( value: u128 ) -> String {
	let whole = value / 1_000_000_000_000_000; let fraction = value % 1_000_000_000_000_000;
	if fraction == 0 { whole.to_string() } else { format!( "{whole}.{:015}", fraction ).trim_end_matches( '0' ).into() }
}

pub fn reported_cost( value: &serde_json::Value ) -> Option< ModelCost > {
	let raw = match value { serde_json::Value::String( value ) => value.clone(), serde_json::Value::Number( value ) => value.to_string(), _ => return None };
	let value = scaled( &raw, 15 ); value.map( |value| ModelCost { amount_usd: Some( amount( value ) ), status: CostStatus::Known, source: "provider_response".into(), pricing_version: None, notes: Vec::new() } )
}

fn scaled( value: &str, scale: u32 ) -> Option< u128 > {
	let mut parts = value.split( [ 'e', 'E' ] ); let mantissa = parts.next(); let exponent = match parts.next() { Some( value ) => match value.parse::< i32 >() { Ok( value ) if ( -100..=100 ).contains( &value ) => value, _ => return None }, None => 0 }; if parts.next().is_some() { return None; }
	let mantissa = match mantissa { Some( value ) if !value.is_empty() => value, _ => return None }; let mut decimal_seen = false; let mut fraction = 0i32; let mut digits = String::new();
	for byte in mantissa.bytes() {
		if byte == b'.' && !decimal_seen { decimal_seen = true; continue; }
		if !byte.is_ascii_digit() { return None; }
		digits.push( char::from( byte ) ); if decimal_seen { fraction += 1; }
	}
	let number = match digits.parse::< u128 >() { Ok( value ) => value, Err( _ ) => return None }; let shift = scale as i32 + exponent - fraction;
	if shift >= 0 { match 10u128.checked_pow( shift as u32 ) { Some( multiplier ) => number.checked_mul( multiplier ), None => None } }
	else { let divisor = match 10u128.checked_pow( ( -shift ) as u32 ) { Some( value ) => value, None => return None }; if number % divisor != 0 { None } else { Some( number / divisor ) } }
}

pub fn catalog_rates( pricing: &serde_json::Value, source: &str ) -> Option< PricingRates > {
	let per_million = |field: &str| pricing.get( field ).and_then( |value| match value { serde_json::Value::String( value ) => Some( value.clone() ), serde_json::Value::Number( value ) => Some( value.to_string() ), _ => None } ).and_then( |value| scaled( &value, 15 ) ).and_then( |value| value.checked_mul( 1_000_000 ) ).map( amount );
	let rates = PricingRates { input_per_million: per_million( "prompt" ), output_per_million: per_million( "completion" ), cache_read_per_million: per_million( "input_cache_read" ), cache_write_per_million: per_million( "input_cache_write" ), request: pricing.get( "request" ).and_then( reported_cost ).and_then( |value| value.amount_usd ), source: format!( "provider_models_api:{source}" ), ..PricingRates::default() };
	if rates.input_per_million.is_none() && rates.output_per_million.is_none() { return None; }
	if rates.validate().is_err() { return None; } Some( rates )
}

impl PricingRates {
	pub fn validate( &self ) -> Result< (), AgentError > {
		for value in [ &self.input_per_million, &self.output_per_million, &self.cache_read_per_million, &self.cache_write_per_million, &self.request ].into_iter().flatten() { if decimal( value ).is_none() { return Err( AgentError::InvalidInput( "费用单价须为非负十进制字符串，最多 9 位小数".into() ) ); } }
		if self.source.trim().is_empty() { return Err( AgentError::InvalidInput( "费用配置必须标明 source".into() ) ); }
		if self.above_threshold_tokens.is_some() != self.above_threshold.is_some() { return Err( AgentError::InvalidInput( "费用阶梯阈值与阶梯单价必须一起配置".into() ) ); }
		if let Some( rates ) = &self.above_threshold { if rates.above_threshold.is_some() { return Err( AgentError::InvalidInput( "费用阶梯不可递归嵌套".into() ) ); } let mut rates = rates.as_ref().clone(); if rates.source.is_empty() { rates.source = self.source.clone(); } return rates.validate(); }
		Ok( () )
	}

	pub fn calculate( &self, usage: &ModelUsage ) -> ModelCost {
		let mut cost = ModelCost { amount_usd: None, status: CostStatus::Unknown, source: self.source.clone(), pricing_version: self.version.clone(), notes: Vec::new() };
		if self.subscription_included { cost.amount_usd = Some( "0".into() ); cost.status = CostStatus::Known; cost.notes.push( "配置明确声明该请求包含在订阅中；不是按量报价".into() ); return cost; }
		let selected = match ( usage.input_tokens, self.above_threshold_tokens, &self.above_threshold ) { ( Some( count ), Some( threshold ), Some( rates ) ) if count > threshold => rates.as_ref(), ( None, Some( _ ), _ ) => { cost.notes.push( "缺少输入用量，无法选择整请求计费阶梯".into() ); return cost; }, _ => self };
		let read = usage.cached_input_tokens; let write = usage.cache_creation_input_tokens;
		let uncached = match ( usage.input_tokens, read, write ) { ( Some( total ), Some( read ), Some( write ) ) => match read.checked_add( write ) { Some( cached ) => total.checked_sub( cached ), None => None }, ( Some( total ), None, None ) if self.cache_read_per_million == self.input_per_million && self.cache_write_per_million == self.input_per_million => Some( total ), _ => None };
		let choose = | selected: &Option< String >, original: &Option< String > | match selected { Some( value ) => Some( value.clone() ), None => original.clone() };
		let input = choose( &selected.input_per_million, &self.input_per_million ); let output = choose( &selected.output_per_million, &self.output_per_million );
		let read_rate = choose( &selected.cache_read_per_million, &self.cache_read_per_million ); let write_rate = choose( &selected.cache_write_per_million, &self.cache_write_per_million );
		let mut sum = 0u128; let mut known = 0usize; let mut unknown = false;
		for ( label, tokens, rate ) in [ ( "未缓存输入", uncached, input ), ( "输出（包含推理）", usage.output_tokens, output ), ( "缓存读取", read, read_rate ), ( "缓存写入", write, write_rate ) ] {
			if tokens == Some( 0 ) { known += 1; continue; }
			let value = match ( tokens, rate.as_deref().and_then( decimal ) ) { ( Some( tokens ), Some( rate ) ) => rate.checked_mul( u128::from( tokens ) ), _ => None };
			match value.and_then( |value| sum.checked_add( value ) ) { Some( value ) => { sum = value; known += 1; }, None => { unknown = true; cost.notes.push( format!( "{label}的用量或单价未知" ) ); } }
		}
		if let Some( request ) = choose( &selected.request, &self.request ) {
			match decimal( &request ).and_then( |value| value.checked_mul( 1_000_000 ) ).and_then( |value| sum.checked_add( value ) ) { Some( value ) => { sum = value; known += 1; }, None => { unknown = true; cost.notes.push( "每请求费用无法计算".into() ); } }
		}
		if known > 0 { cost.amount_usd = Some( amount( sum ) ); cost.status = if unknown { CostStatus::Partial } else { CostStatus::Known }; }
		cost
	}
}
