//! ::  Project Path  ->  AetherIsle :: crates/app/src/web/drafts.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-27

use super::*;

fn session( key: &str ) -> Result< Option< SessionId >, ApiError > {
	if key == "new" { return Ok( None ); }
	match key.parse() { Ok( id ) => Ok( Some( id ) ), Err( error ) => Err( ApiError( error ) ) }
}

pub(super) async fn load( State( state ): State< Arc< ChatState > >, Path( key ): Path< String > ) -> Result< Json< aetherisle_store::Draft >, ApiError > {
	let id = match session( &key ) { Ok( id ) => id, Err( error ) => return Err( error ) };
	match state.store.load_draft( id ).await {
		Ok( draft ) => Ok( Json( draft ) ),
		Err( error ) => Err( ApiError( error ) ),
	}
}

#[ derive( Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(super) struct Update {
	revision: Option< Uuid >,
	text: String,
	attachments: Option< Vec< InputAttachment > >,
}

pub(super) async fn save( State( state ): State< Arc< ChatState > >, Path( key ): Path< String >, Json( mut update ): Json< Update > ) -> Result< Json< serde_json::Value >, ApiError > {
	let id = match session( &key ) { Ok( id ) => id, Err( error ) => return Err( error ) };
	if let Some( files ) = &mut update.attachments {
		// 草稿只保存用户选中的原件。解析和模型能力检查留到主动发送时执行。
		for file in files {
			if let InputAttachment::Text { text, .. } = file { text.clear(); }
		}
	}
	match state.store.save_draft( id, update.revision, update.text, update.attachments ).await {
		Ok( revision ) => Ok( Json( json!( { "revision": revision } ) ) ),
		Err( error ) => Err( ApiError( error ) ),
	}
}

// 发送和入队只传用户刚刚确认的版本，避免重新上传附件。
// 解析期间若有其他窗口更新，最终写入事务还会再次核对版本。
pub(super) async fn resolve( state: &ChatState, id: SessionId, revision: Uuid, text: &mut String, attachments: &mut Vec< InputAttachment > ) -> Result< (), ApiError > {
	if state.personal.is_none() || !text.is_empty() || !attachments.is_empty() {
		return Err( ApiError( AgentError::InvalidInput( "请选择已保存的草稿或直接提交内容".into() ) ) );
	}
	let draft = match state.store.load_draft( Some( id ) ).await {
		Ok( draft ) => draft,
		Err( error ) => return Err( ApiError( error ) ),
	};
	if draft.revision != Some( revision ) { return Err( ApiError( aetherisle_store::draft_conflict() ) ); }
	*text = draft.text;
	*attachments = draft.attachments;
	Ok( () )
}
