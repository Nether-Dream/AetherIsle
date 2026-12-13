//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/vault_forms.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 12:07:20 Mon

use super::*;

impl VaultService {
	pub(super) async fn save_item( &self, session: SessionId, origin: &str, arguments: &Value, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		let kind = match arguments[ "kind" ].as_str() { Some( "payment" ) => EntryKind::Payment, Some( "address" ) => EntryKind::Address, _ => return Err( fail( "kind须为payment或address" ) ) };
		let label = match arguments[ "label" ].as_str() { Some( value ) if !value.trim().is_empty() => value, _ => origin };
		match self.hub.request( session, "approval", "在本机加密保存当前网站的资料", json!( { "kind": kind, "origin": origin, "label": label, "notice": "填写后仅保存；不会提交表单或发起支付。" } ), cancel ).await { Ok( Value::Bool( true ) ) => {}, Ok( _ ) => return Err( AgentError::Cancelled ), Err( error ) => return Err( error ) }
		let key = match self.unlock( session, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		let fields: &[ ( &str, &str ) ] = match kind { EntryKind::Payment => &[ ( "cc-number", "卡号" ), ( "cc-name", "持卡人姓名" ), ( "cc-exp", "有效期，格式MM/YYYY" ), ( "cc-csc", "安全码；可留空，每次填写时再输入" ) ], EntryKind::Address => &[ ( "name", "收件人" ), ( "street-address", "街道与门牌" ), ( "address-level2", "城市" ), ( "address-level1", "省或州" ), ( "postal-code", "邮编" ), ( "country", "国家代码，例如CN" ), ( "tel", "电话，可留空" ) ], _ => return Err( fail( "此接口不保存登录密码" ) ) };
		let questions = fields.iter().map( |( id, title )| json!( { "id": id, "question": title, "secret": true } ) ).collect::< Vec< _ > >();
		let mut answer = crate::vault_external::SecretJson( match self.hub.request( session, "clarify", "填写专用资料表单（不会进入聊天记录）", json!( { "questions": questions } ), cancel ).await { Ok( Value::Null ) => return Err( AgentError::Cancelled ), Ok( value ) => value, Err( error ) => return Err( error ) } );
		let handle = format!( "vault_{}", uuid::Uuid::new_v4().simple() ); let mut entry = Entry { id: handle.clone(), origin: origin.into(), label: label.into(), identifier: String::new(), password: String::new(), totp: None, kind, fields: std::collections::BTreeMap::new() }; let values = &mut entry.fields;
		for ( id, _ ) in fields { let value = answer.0[ "answers" ][ id ][ "answers" ][ 0 ].take(); let value = match value { Value::String( value ) if value.len() <= 2048 => value, _ => return Err( fail( "专用表单字段缺失或过长" ) ) }; if !value.is_empty() { values.insert( ( *id ).into(), value ); } }
		if kind == EntryKind::Payment {
			let number = match values.get_mut( "cc-number" ) { Some( value ) => value, None => return Err( fail( "卡号不能为空" ) ) }; *number = number.chars().filter( |value| *value != ' ' && *value != '-' ).collect();
			if !( 12..=19 ).contains( &number.len() ) || !number.bytes().all( |value| value.is_ascii_digit() ) { return Err( fail( "卡号格式无效" ) ); }
			if values.get( "cc-exp" ).is_none_or( |value| { let Some( ( month, year ) ) = value.split_once( '/' ) else { return true; }; !matches!( month.parse::< u8 >(), Ok( month ) if ( 1..=12 ).contains( &month ) ) || !matches!( year.parse::< u16 >(), Ok( year ) if ( 2000..=2199 ).contains( &year ) ) } ) { return Err( fail( "有效期须为MM/YYYY" ) ); }
			if values.get( "cc-csc" ).is_some_and( |value| !( 3..=4 ).contains( &value.len() ) || !value.bytes().all( |value| value.is_ascii_digit() ) ) { return Err( fail( "安全码须为3或4位数字" ) ); }
		} else if values.get( "street-address" ).is_none_or( |value| value.trim().is_empty() ) { return Err( fail( "地址不能为空" ) ); }
		let storage = self.storage.clone();
		match tokio::task::spawn_blocking( move || storage.insert( &key, entry ) ).await { Ok( Ok( () ) ) => Ok( json!( { "saved": true, "handle": handle, "kind": kind, "origin": origin, "filled": false } ) ), Ok( Err( error ) ) => Err( error ), Err( _ ) => Err( fail( "保存资料任务失败" ) ) }
	}

	pub(super) async fn fill_item( &self, session: SessionId, origin: &str, entry: &Entry, cancel: &CancellationToken ) -> Result< Value, AgentError > {
		if entry.kind == EntryKind::Login { return self.fill( session, origin, &entry.password, false, cancel ).await; }
		if entry.kind == EntryKind::Payment { match self.hub.request( session, "approval", "在当前网站填写已保存的支付卡", json!( { "origin": origin, "label": entry.label, "notice": "只填写字段，不提交支付。" } ), cancel ).await { Ok( Value::Bool( true ) ) => {}, Ok( _ ) => return Err( AgentError::Cancelled ), Err( error ) => return Err( error ) } }
		let code = if entry.kind == EntryKind::Payment && !entry.fields.contains_key( "cc-csc" ) {
			let probe = "(() => ({ count: [...document.querySelectorAll('input')].filter(e => { const r=e.getBoundingClientRect(); return r.width>0&&r.height>0&&!e.disabled&&!e.readOnly&&(e.autocomplete||'').split(/\\s+/).at(-1)==='cc-csc'; }).length }))()";
			let count = match self.browser.evaluate_browser_secret( session, origin, probe, cancel ).await { Ok( value ) => value[ "count" ].as_u64(), Err( error ) => return Err( error ) };
			match count { Some( 0 ) => None, Some( 1 ) => { let value = match self.secret( session, "输入本次填写的安全码（不会保存）", json!( { "origin": origin } ), cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) }; if !( 3..=4 ).contains( &value.len() ) || !value.bytes().all( |byte| byte.is_ascii_digit() ) { return Err( fail( "安全码须为3或4位数字" ) ); } Some( value ) }, _ => return Err( fail( "安全码字段不唯一，未填写任何支付字段" ) ) }
		} else { None };
		if let Some( code ) = &code && let Err( error ) = self.browser.register_browser_secret( session, code ).await { return Err( error ); }
		for value in entry.fields.values() { if let Err( error ) = self.browser.register_browser_secret( session, value ).await { return Err( error ); } }
		if let Some( expiry ) = entry.fields.get( "cc-exp" ) && let Some( ( month, year ) ) = expiry.split_once( '/' ) { for value in [ month, year ] { if let Err( error ) = self.browser.register_browser_secret( session, value ).await { return Err( error ); } } }
		let mut values = crate::vault_external::SecretJson( json!( { "fields": entry.fields, "payment": entry.kind == EntryKind::Payment } ) ); if let Some( code ) = &code { values.0[ "fields" ][ "cc-csc" ] = json!( code.as_str() ); } let payload = Zeroizing::new( values.0.to_string() );
		let expression = Zeroizing::new( format!( r#"(() => {{ const a={}; const values=a.fields; if(values['cc-exp']) {{const [m,y]=values['cc-exp'].split('/'); values['cc-exp-month']=m;values['cc-exp-year']=y;}} if(values['street-address']) values['address-line1']=values['street-address']; const visible=e=>{{const r=e.getBoundingClientRect();return r.width>0&&r.height>0&&!e.disabled&&!e.readOnly;}}; const controls=[...document.querySelectorAll('input,select,textarea')].filter(visible); const operations=[]; for(const [token,value] of Object.entries(values)) {{const fields=controls.filter(e=>(e.autocomplete||'').split(/\s+/).at(-1)===token); if(fields.length>1) return {{success:false,filled:false,count:0}}; if(fields.length===1) operations.push([fields[0],value,token]);}} if(!operations.length) return {{success:false,filled:false,count:0}}; for(const [e,value] of operations) {{const proto=e.tagName==='SELECT'?HTMLSelectElement.prototype:e.tagName==='TEXTAREA'?HTMLTextAreaElement.prototype:HTMLInputElement.prototype; const descriptor=Object.getOwnPropertyDescriptor(proto,'value'); if(!descriptor||!descriptor.set) return {{success:false,filled:false,count:0}}; if(e.tagName==='SELECT'&&![...e.options].some(o=>o.value===value)) return {{success:false,filled:false,count:0}};}} for(const [e,value] of operations) {{const proto=e.tagName==='SELECT'?HTMLSelectElement.prototype:e.tagName==='TEXTAREA'?HTMLTextAreaElement.prototype:HTMLInputElement.prototype; Object.getOwnPropertyDescriptor(proto,'value').set.call(e,value); e.setAttribute('data-hermes-secret','true');if(a.payment)e.style.webkitTextSecurity='disc';e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));}} return {{success:true,filled:true,count:operations.length}};}})()"#, payload.as_str() ) );
		let value = match self.browser.evaluate_browser_secret( session, origin, &expression, cancel ).await { Ok( value ) => value, Err( error ) => return Err( error ) };
		if value[ "filled" ] != true { return Err( fail( "没有唯一且匹配的地址或支付字段，未填写" ) ); } Ok( value )
	}
}
