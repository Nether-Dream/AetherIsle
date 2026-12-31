//! ::  Project Path  ->  AetherIsle :: crates/app/src/personal/reasoning.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-28
//! 预设、是否显示调节入口、当前选择是三件事。选择默认只清空当前选择。

use super::{ AgentError, invalid, services::Model };
use aetherisle_runtime::{ EffortFormat, ProviderOptions, ProviderProtocol };
use serde::{ Deserialize, Serialize };
use std::{ collections::BTreeMap, sync::LazyLock };

#[ derive( Deserialize, Serialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct Preset {
	provider: String,
	models: Vec< String >,
	levels: Vec< String >,
}

#[ derive( Clone, Default, Deserialize, Serialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct Settings {
	pub enabled: bool,
	pub deepseek: bool,
	pub mapping: BTreeMap< String, String >,
}

// 界面和实际请求使用同一份清单。打包时嵌入，离线使用也不必访问模型目录。
pub fn presets() -> &'static [ Preset ] {
	static PRESETS: LazyLock< Vec< Preset > > = LazyLock::new( || {
		match serde_json::from_str( include_str!( "../../../../assets/providers/reasoning.json" ) ) {
			Ok( records ) => records,
			Err( error ) => { eprintln!( "推理预设读取失败：{error}" ); Vec::new() },
		}
	} );
	PRESETS.as_slice()
}

pub(super) fn has_presets( provider: &str ) -> bool {
	presets().iter().any( |item| item.provider == provider )
}

fn valid_level( level: &str ) -> bool {
	matches!( level, "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" )
}

pub fn apply( provider: &str, model: &Model, options: &mut ProviderOptions ) -> Result< (), AgentError > {
	let id = match ( provider, model.id.strip_prefix( "models/" ) ) {
		( "gemini", Some( id ) ) => id,
		_ => &model.id,
	};
	let rules = presets().iter().filter( |item| item.provider == provider );
	let official = has_presets( provider );
	let preset = rules.into_iter().find( |item| item.models.iter().any( |name| name == id ) );
	let settings = model.reasoning.as_ref();
	let effort = model.effort.as_deref();
	options.reasoning_effort = None;
	options.effort_format = EffortFormat::Standard;
	if provider == "openai-api" && preset.is_some() { options.chat_max_completion_tokens = true; }
	if settings.is_some_and( |item| !item.enabled ) && effort.is_some() {
		return Err( invalid( "已关闭推理调节，请使用默认强度" ) );
	}
	if official {
		if settings.is_some_and( |item| item.deepseek || !item.mapping.is_empty() ) {
			return Err( invalid( "官方模型使用内置档位。需要自己映射时请选择自定义接口" ) );
		}
		if let Some( level ) = effort {
			if !preset.is_some_and( |item| item.levels.iter().any( |value| value == level ) ) {
				return Err( invalid( "此模型未确认支持该强度，请在模型设置中改回默认" ) );
			}
			options.reasoning_effort = Some( level.into() );
		}
		return Ok( () );
	}
	// 兼容旧版只写入 effort 的连接，保留它原来的协议校验。
	let Some( settings ) = settings else {
		options.reasoning_effort = model.effort.clone();
		return Ok( () );
	};
	if settings.deepseek && options.protocol != ProviderProtocol::ChatCompletions {
		return Err( invalid( "DeepSeek 思考开关仅适用于 Chat Completions 接口" ) );
	}
	if settings.enabled && settings.mapping.is_empty() { return Err( invalid( "请至少选择一个可用的推理档位" ) ); }
	for ( key, value ) in &settings.mapping {
		if !valid_level( key ) || !ProviderOptions::valid_effort_value( value ) {
			return Err( invalid( "推理参数值须为 1 至 32 个英文字母、数字、点、横线或下划线" ) );
		}
		if ( key == "none" ) != matches!( value.to_ascii_lowercase().as_str(), "none" | "off" | "disabled" ) {
			return Err( invalid( "关闭档只可映射为 none、off 或 disabled" ) );
		}
		if settings.deepseek && ( key != value || !matches!( value.as_str(), "none" | "low" | "high" | "max" ) ) {
			return Err( invalid( "DeepSeek 思考开关仅支持固定档位 none、low、high、max" ) );
		}
		if key == "none" && options.protocol == ProviderProtocol::Anthropic {
			return Err( invalid( "当前 Anthropic 适配器会启用自适应思考，请去掉关闭档" ) );
		}
	}
	if let Some( level ) = effort {
		let Some( value ) = settings.mapping.get( level ) else { return Err( invalid( "此模型未启用该推理档位" ) ); };
		options.effort_format = if settings.deepseek { EffortFormat::DeepSeek } else { EffortFormat::Custom };
		options.reasoning_effort = Some( value.clone() );
	}
	Ok( () )
}

#[ cfg( test ) ]
mod tests {
	use super::*;

	#[ test ]
	fn preset_ids_are_unique_and_each_level_passes_the_provider() {
		assert!( !presets().is_empty() );
		let mut keys = std::collections::HashSet::new();
		for group in presets() {
			let Some( source ) = aetherisle_runtime::personal_providers().find( |entry| entry.name == group.provider ) else { panic!( "服务商错别字" ); };
			assert!( !group.models.is_empty() && !group.levels.is_empty() );
			for id in &group.models {
				assert!( keys.insert( ( &group.provider, id ) ) );
				let mut seen = std::collections::HashSet::new();
				for level in &group.levels {
					assert!( valid_level( level ) && seen.insert( level ) );
					let mut options = ProviderOptions { protocol: source.protocol, ..Default::default() };
					let model = Model { id: id.clone(), effort: Some( level.clone() ), ..Default::default() };
					assert!( apply( &group.provider, &model, &mut options ).is_ok() );
					assert_eq!( options.reasoning_effort.as_ref(), Some( level ) );
					assert!( options.validate().is_ok() );
				}
			}
		}
	}

	#[ test ]
	fn invalid_or_conflicting_custom_rules_never_reach_the_model() {
		let mut options = ProviderOptions::default();
		for ( key, value, deepseek ) in [
			( "none", "high", false ), ( "low", "off", false ), ( "high", "disabled", false ),
			( "extra", "max", false ), ( "high", "bad value", false ), ( "medium", "low", true ),
			( "low", "high", true ), ( "low", "low,other", false ), ( "low", "", false ),
		] {
			let settings = Settings { enabled: true, deepseek, mapping: BTreeMap::from( [ ( key.into(), value.into() ) ] ) };
			let model = Model { id: "fixture".into(), reasoning: Some( settings ), ..Default::default() };
			assert!( apply( "custom", &model, &mut options ).is_err() );
		}
		let mut model = Model { id: "fixture".into(), reasoning: Some( Settings {
			enabled: true, deepseek: true, mapping: BTreeMap::from( [ ( "none".into(), "none".into() ) ] ),
		} ), ..Default::default() };
		options.protocol = ProviderProtocol::Responses;
		assert!( apply( "custom", &model, &mut options ).is_err() );
		if let Some( settings ) = &mut model.reasoning { settings.deepseek = false; }
		options.protocol = ProviderProtocol::Anthropic;
		assert!( apply( "custom", &model, &mut options ).is_err() );
	}

	#[ test ]
	fn official_models_do_not_inherit_protocol_wide_or_gateway_levels() {
		let mut options = ProviderOptions::default();
		let mut model = Model { id: "deepseek-flash".into(), effort: Some( "medium".into() ), ..Default::default() };
		assert!( apply( "deepseek", &model, &mut options ).is_err() );
		model.id = "gpt-6.3-astra".into();
		model.effort = Some( "max".into() );
		assert!( apply( "openai-api", &model, &mut options ).is_err() );
		model.effort = None;
		assert!( apply( "openai-api", &model, &mut options ).is_ok() );
		assert!( options.chat_max_completion_tokens && options.reasoning_effort.is_none() );
		model.id = "gpt-6.3-astra-other".into();
		model.effort = Some( "high".into() );
		assert!( apply( "openai-api", &model, &mut options ).is_err() );
		model.reasoning = Some( Settings { enabled: true, mapping: BTreeMap::from( [ ( "high".into(), "custom_deep".into() ) ] ), ..Default::default() } );
		assert!( apply( "custom", &model, &mut options ).is_ok() );
		assert_eq!( options.reasoning_effort.as_deref(), Some( "custom_deep" ) );
		assert!( options.validate().is_ok() );
		model.effort = Some( "low".into() );
		assert!( apply( "custom", &model, &mut options ).is_err() );
	}
}
