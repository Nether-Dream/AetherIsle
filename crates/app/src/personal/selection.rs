//! ::  Project Path  ->  AetherIsle :: crates/app/src/personal/selection.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-30
//! 会话只保存模型的定位信息和实际选择的强度。密钥、协议参数及上下文预算均取自当前档案。

use super::{ Personal, RuntimeConfig, invalid, services::{ Service, Model } };
use aetherisle_core::{ AgentError, Engine };
use aetherisle_store::{ SessionModel, SqliteStore };
use std::sync::Arc;
use uuid::Uuid;

fn matches_service( choice: &SessionModel, service: &Service ) -> bool {
	service.provider == choice.provider && service.endpoint == choice.endpoint
		&& serde_json::json!( service.protocol ).as_str() == Some( choice.protocol.as_str() )
}

impl Personal {
	// 只有通过模型目录配置的服务才可固定。旧版纯命令行连接继续沿用原机制。
	pub fn default_selection( &self ) -> Option< SessionModel > {
		let Some( service ) = self.services.first() else { return None; };
		let Some( model ) = service.models.iter().find( |item| item.id == self.model ) else { return None; };
		let serde_json::Value::String( protocol ) = serde_json::json!( service.protocol ) else { return None; };
		Some( SessionModel {
			provider: service.provider.clone(), endpoint: service.endpoint.clone(), protocol,
			model: model.id.clone(), effort: model.effort.clone(), version: Uuid::new_v4(),
		} )
	}

	// 同名模型可能来自完全不同的中转站。不能按模型名猜地址，也不能信任客户端传来的地址。
	fn resolve_selection( &self, choice: &SessionModel ) -> Result< ( &Service, &Model ), AgentError > {
		let Some( service ) = self.services.iter().find( |item| matches_service( choice, item ) ) else {
			return Err( invalid( "此会话的服务已不在当前档案，请重新选择模型" ) );
		};
		let Some( model ) = service.models.iter().find( |item| item.id == choice.model ) else {
			return Err( invalid( "此会话的模型已不在服务目录，请重新选择模型" ) );
		};
		// 旧目录可能只有上次选择的强度，没有映射。它只允许沿用原值或恢复默认。
		if model.reasoning.is_none() && choice.effort.is_some() && choice.effort != model.effort
			&& !super::reasoning::has_presets( &service.provider ) {
			return Err( invalid( "此模型未配置该推理档位，请先检查模型设置" ) );
		}
		Ok( ( service, model ) )
	}

	pub fn selection_config( &self, choice: &SessionModel, workspace: &str ) -> Result< RuntimeConfig, AgentError > {
		let ( service, model ) = match self.resolve_selection( choice ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut selected = model.clone();
		selected.effort.clone_from( &choice.effort );
		let mut config = match service.config( self.profile.clone(), Some( workspace.into() ), &selected ) {
			Ok( value ) => value, Err( error ) => return Err( error ),
		};
		config.system_prompt = self.preferences.prompt();
		Ok( config )
	}

	pub fn engine_for_selection(
		&self, base: &Arc< Engine >, store: &Arc< SqliteStore >, workspace: &str, selection: Option< &SessionModel >,
	) -> Result< Arc< Engine >, AgentError > {
		let Some( choice ) = selection else { return Ok( base.clone() ); };
		// 大多数会话仍在用档案默认连接，直接复用已有连接池。
		if self.problem.is_none() && self.model == choice.model && self.endpoint() == choice.endpoint
			&& self.services.first().is_some_and( |service| matches_service( choice, service )
				&& service.models.iter().any( |model| model.id == choice.model && model.effort == choice.effort ) ) {
			return Ok( base.clone() );
		}
		let config = match self.selection_config( choice, workspace ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		match aetherisle_runtime::personal_model( &config, &self.root, store.clone() ) {
			Ok( model ) => Ok( Arc::new( base.for_model( model ) ) ),
			Err( error ) => Err( error ),
		}
	}
}
