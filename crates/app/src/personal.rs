//! ::  Project Path  ->  AetherIsle :: crates/app/src/personal.rs
//! ::  Created User  ->  ND-Astralan
//! ::  Created Time  ->  2026-12-15
//! 个人档案保存连接、界面偏好与用户设置的核心提示。密钥和聊天原文不进入此文件。

use std::{ fs, io::{ self, IsTerminal, Write }, path::PathBuf };
use aetherisle_core::{ AgentError, SessionId };
use aetherisle_runtime::{ RuntimeConfig, extensions::{ PromptItem, PromptPlan, Hints, PromptPreview } };
use serde::{ Deserialize, Serialize };
pub mod services;
pub mod reasoning;
mod selection;

// ND-Astralan · 通用设置不能覆盖连接、档案 ID 或会话位置。
#[ derive( Default, Clone, Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct Preferences {
	pub plain: bool,
	pub ctrl_enter: bool,
	#[ serde( default ) ]
	pub identity: Identity,
	// 老档案缺少字段时沿用出厂提示。空字符串是用户明确选择的「不加核心提示」。
	#[ serde( default, skip_serializing_if = "Option::is_none" ) ]
	pub core_prompt: Option< String >,
	#[ serde( default, skip_serializing_if = "Option::is_none" ) ]
	pub prompt_order: Option< Vec< PromptItem > >,
}

impl Preferences {
	pub fn validate( &self ) -> Result< (), AgentError > {
		// 与网页 textarea 的 maxlength 保持一致，表情等字符可能占两个 UTF-16 单元。
		if let Some( text ) = &self.core_prompt {
			if text.encode_utf16().count() > 32768 || text.contains( '\0' ) {
				return Err( invalid( "核心提示最多 32768 个 UTF-16 单元，不能包含空字符" ) );
			}
		}
		if let Err( error ) = self.plan().validate() { return Err( error ); }
		self.identity.validate()
	}

	// 启动、切换模型、更新偏好和重新加载插件都走这一个入口。
	pub fn prompt( &self ) -> String {
		match self.core_prompt.as_deref() {
			None => aetherisle_runtime::TEXT_PROMPT.to_owned(),
			Some( value ) if value.trim().is_empty() => String::new(),
			Some( value ) => value.to_owned(),
		}
	}

	pub fn plan( &self ) -> PromptPlan {
		let mut text = String::new();
		if self.identity.share_names {
			for ( field, name ) in [ ( "智能体称呼", &self.identity.agent ), ( "用户称呼", &self.identity.user ) ] {
				if !name.trim().is_empty() {
					if !text.is_empty() { text.push( '\n' ); }
					text.push_str( &format!( "{field}（仅作称呼）：{}", serde_json::json!( name.trim() ) ) );
				}
			}
		}
		let order = match &self.prompt_order { Some( order ) => order.clone(), None => Vec::new() };
		PromptPlan { order, names: text }
	}

	pub fn apply_prompt( &self, config: &mut RuntimeConfig ) {
		config.system_prompt = self.prompt();
		config.prompt_plan = self.plan();
	}

	pub fn compose( &self, saved: &Personal ) -> ( Hints, PromptPreview ) {
		Hints::compose( &saved.root, &saved.profile, &self.prompt(), &self.plan() )
	}
}

// 名称默认仅用于本地展示。头像由页面裁成小图，不能指向外部网址或本机文件。
#[ derive( Default, Clone, Serialize, Deserialize ) ]
#[ serde( default, deny_unknown_fields ) ]
pub struct Identity {
	agent: String,
	user: String,
	agent_avatar: String,
	user_avatar: String,
	share_names: bool,
}

impl Identity {
	pub fn validate( &self ) -> Result< (), AgentError > {
		for name in [ &self.agent, &self.user ] {
			if name.chars().count() > 48 || name.chars().any( char::is_control ) {
				return Err( invalid( "称呼最多 48 个字符，不能包含换行或控制字符" ) );
			}
		}
		for image in [ &self.agent_avatar, &self.user_avatar ] {
			if image.is_empty() { continue; }
			let Some( data ) = image.strip_prefix( "data:image/jpeg;base64," ) else { return Err( invalid( "头像格式错误" ) ); };
			if data.len() > 32768 || !data.starts_with( "/9j/" ) || !data.bytes().all( |b| b.is_ascii_alphanumeric() || b"+/=".contains( &b ) ) {
				return Err( invalid( "请重新选择头像" ) );
			}
		}
		Ok( () )
	}

}

#[ derive( Clone, Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub struct Personal {
	#[ serde( skip ) ]
	pub tools: std::sync::Arc< aetherisle_runtime::SessionTools >,
	// 目录按最近选用排序，旧版没有此字段的档案继续沿用原连接逻辑。
	#[ serde( default, skip_serializing_if = "Vec::is_empty" ) ]
	pub services: Vec< services::Service >,
	local: bool,
	base_url: String,
	pub model: String,
	#[ serde( default, skip_serializing_if = "Option::is_none" ) ]
	pub provider: Option< String >,
	#[ serde( skip ) ]
	pub problem: Option< String >,
	// 运行期的切换标记，防止其他标签页继续向新服务投递旧草稿。
	#[ serde( skip ) ]
	pub revision: Option< uuid::Uuid >,
	#[ serde( skip ) ]
	pub root: PathBuf,
	#[ serde( skip ) ]
	pub profile: PathBuf,
	pub session: Option< SessionId >,
	#[ serde( default ) ]
	pub preferences: Preferences,
	#[ serde( default, skip_serializing_if = "Option::is_none" ) ]
	pub(crate) agent_id: Option< uuid::Uuid >,
	// 每次从启动位置重新计算，移动整个目录时不保留旧盘符。
	#[ serde( skip ) ]
	settings_dir: PathBuf,
}

fn invalid( msg: &str ) -> AgentError { AgentError::InvalidInput( msg.into() ) }
fn io_error( error: io::Error ) -> AgentError { AgentError::Io( error.to_string() ) }

// 启动目录可以是任意位置。个人版沿用原来的平铺目录，便携版将配置、档案和插件分开。
pub struct Layout {
	pub root: PathBuf,
	pub profile: PathBuf,
	pub settings: PathBuf,
	pub identity: Option< ( uuid::Uuid, String ) >,
}

impl Layout {
	pub fn new( root: PathBuf, portable: Option< &aetherisle_runtime::PortableProfile > ) -> Self {
		if let Some( profile ) = portable {
			// 旧配置继续归首份档案所有。新建档案的模型、身份和会话位置跟随档案目录。
			let settings = if profile.primary { root.join( "config" ) } else { profile.home.join( "config" ) };
			Self { profile: profile.home.clone(), settings, identity: Some( ( profile.agent_id, profile.name.clone() ) ), root }
		} else {
			Self { profile: root.clone(), settings: root.clone(), identity: None, root }
		}
	}
}

pub(crate) fn ask( prompt: &str ) -> Result< String, AgentError > {
	eprint!( "{prompt}" );
	if let Err( error ) = io::stderr().flush() { return Err( io_error( error ) ); }
	let mut answer = String::new();
	match io::stdin().read_line( &mut answer ) {
		Ok( 0 ) => Err( invalid( "已取消首次配置" ) ),
		Ok( _ ) => Ok( answer.trim().into() ),
		Err( error ) => Err( io_error( error ) ),
	}
}

impl Personal {
	// 导入只核验配置，不启动模型、连接 MCP 或改写源设置。
	pub(crate) fn validate_import( raw: &str, id: uuid::Uuid ) -> Result< (), AgentError > {
		let Ok( value ) = serde_json::from_str::< Self >( raw ) else { return Err( invalid( "旧档案 personal.json 格式不兼容，未导入" ) ); };
		if value.agent_id.is_some_and( |saved| saved != id ) { return Err( invalid( "旧档案与设置的身份 ID 不一致，未导入" ) ); }
		if value.model.is_empty() != value.base_url.is_empty() { return Err( invalid( "旧档案的模型设置不完整，未导入" ) ); }
		value.preferences.validate()
	}

	pub async fn open( layout: &Layout, web: bool, workspace: Option< PathBuf >, mut local: bool, remote: bool, mut base: Option< String >, mut model: Option< String > ) -> Result< ( RuntimeConfig, Self ), AgentError > {
		let path = layout.settings.join( "personal.json" );
		let previous = match fs::read( &path ) {
			Ok( bytes ) => match serde_json::from_slice::< Self >( &bytes ) {
				Ok( value ) => Some( value ),
				Err( _ ) => return Err( invalid( "personal.json 无法解析，已保留原文件。可指定其他 --home 启动。" ) ),
			},
			Err( error ) if error.kind() == io::ErrorKind::NotFound => None,
			Err( error ) => return Err( io_error( error ) ),
		};
		let agent_id = match &layout.identity { Some( ( id, _ ) ) => Some( *id ), None => None };
		if let Some( saved ) = &previous {
			if saved.agent_id.is_some() && saved.agent_id != agent_id {
				return Err( invalid( "连接设置与档案 ID 不一致，请核对 config 和 profiles 的来源" ) );
			}
			if saved.model.is_empty() != saved.base_url.is_empty() { return Err( invalid( "连接设置不完整，已保留原文件" ) ); }
		}
		// 终端命令中的 --model 只作用于本次调用，记录续聊位置时仍写回档案默认值。
		let temporary_model = !web && model.is_some();
		let bound = previous.as_ref().filter( |saved| !saved.model.is_empty() );
		let provider = bound.and_then( |saved| saved.provider.clone() );
		let offline = web && bound.is_none() && !local && !remote && base.is_none() && model.is_none();
		if let Some( saved ) = bound {
			// 换接口不能顺手把旧对话发给另一个服务。
			if local && !saved.local || remote && saved.local || matches!( &base, Some( url ) if url.trim_end_matches( '/' ) != saved.base_url.trim_end_matches( '/' ) ) {
				return Err( invalid( "此档案已绑定其他模型服务。请使用独立的 --home，避免发送旧对话。" ) );
			}
			local = saved.local;
			base = Some( saved.base_url.clone() );
			if model.is_none() { model = Some( saved.model.clone() ); }
		} else if !offline && !local && !remote {
			if base.is_some() || model.is_some() || !io::stdin().is_terminal() {
				return Err( invalid( "首次配置请指定 --local 或 --minimal --base-url 地址 --model 名称" ) );
			}
			let mode = match ask( "首次配置 · 回车连接本机，输入 remote 使用其他接口，输入 q 退出 > " ) {
				Ok( value ) => value, Err( error ) => return Err( error ),
			};
			local = match mode.as_str() { "" => true, "remote" => false, _ => return Err( invalid( "已取消首次配置" ) ) };
			let prompt = if local { "本机接口地址 [http://127.0.0.1:8081/v1] > " } else { "接口地址（密钥仅从 AETHERISLE_API_KEY 获取）> " };
			base = match ask( prompt ) {
				Ok( value ) if value.is_empty() && local => Some( "http://127.0.0.1:8081/v1".into() ),
				Ok( value ) => Some( value ), Err( error ) => return Err( error ),
			};
			model = match ask( if local { "模型名 [回车自动识别唯一模型] > " } else { "模型名 > " } ) {
				Ok( value ) if value.is_empty() => None, Ok( value ) => Some( value ), Err( error ) => return Err( error ),
			};
		}
		let mut problem = None;
		let services = match &previous { Some( saved ) => saved.services.clone(), None => Vec::new() };
		let loaded = if offline {
			aetherisle_runtime::offline_config( layout.profile.clone(), workspace.clone() )
		} else if let ( Some( service ), Some( id ) ) = ( services.first(), &model ) {
			if Some( &service.endpoint ) != base.as_ref() || local != ( service.provider == "local" ) {
				Err( invalid( "服务目录与当前地址不一致，请重新选择模型" ) )
			} else {
				let fallback = services::Model { id: id.clone(), ..Default::default() };
				let selected = match service.models.iter().find( |entry| entry.id == *id ) { Some( entry ) => entry, None => &fallback };
				service.config( layout.profile.clone(), workspace.clone(), selected )
			}
		} else if let ( Some( name ), Some( id ) ) = ( &provider, &model ) {
			if !aetherisle_runtime::personal_providers().any( |p| p.name == name && Some( p.base_url ) == base.as_deref() && !local ) {
				Err( invalid( "已保存的服务商与接口地址不一致，请重新选择模型" ) )
			} else {
				aetherisle_runtime::preset_config( layout.profile.clone(), workspace.clone(), name, id.clone() )
			}
		} else {
			aetherisle_runtime::minimal_config( layout.profile.clone(), workspace.clone(), local, base, model ).await
		};
		let mut config = match loaded {
			Ok( value ) => value,
			// 档案默认密钥丢失时仍支持浏览。终端续聊也可能绑定另一套可用的服务。
			Err( error ) if bound.is_some() => {
				problem = Some( error.to_string() );
				match aetherisle_runtime::offline_config( layout.profile.clone(), workspace ) {
					Ok( value ) => value, Err( error ) => return Err( error ),
				}
			},
			Err( error ) => return Err( error ),
		};
		let ( base_url, model ) = match bound {
			Some( saved ) if problem.is_some() || temporary_model => ( saved.base_url.clone(), saved.model.clone() ),
			_ => ( config.base_url.clone(), config.model.clone() ),
		};
		let ( session, preferences ) = match previous {
			Some( saved ) => ( saved.session, saved.preferences ),
			None => ( None, Preferences::default() ),
		};
		if let Some( ( _, name ) ) = &layout.identity { config.profile_name = name.clone(); }
		if let Err( error ) = preferences.validate() { return Err( error ); }
		preferences.apply_prompt( &mut config );
		let settings = Self { tools: Default::default(), agent_id, local, base_url, model, provider, services, problem, revision: None, session, preferences,
			settings_dir: layout.settings.clone(), root: layout.root.clone(), profile: layout.profile.clone() };
		Ok( ( config, settings ) )
	}

	pub fn local_url( &self ) -> Option< &str > { ( self.local && !self.base_url.is_empty() ).then_some( self.base_url.as_str() ) }

	pub fn endpoint( &self ) -> &str { &self.base_url }

	pub fn with_connection( &self, config: &RuntimeConfig, local: bool ) -> Self {
		Self { local, base_url: config.base_url.clone(), model: config.model.clone(), provider: config.launch.provider.clone(),
			problem: None, revision: Some( uuid::Uuid::new_v4() ), ..self.clone() }
	}

	pub fn background( &self ) -> PathBuf { self.visual_assets().join( "N90-FHD.jpg" ) }

	pub fn visual_assets( &self ) -> PathBuf {
		if self.agent_id.is_some() { self.root.join( "config" ) } else { self.settings_dir.clone() }
	}

	pub fn update_preferences( &mut self, next: Preferences ) -> Result< (), AgentError > {
		let previous = std::mem::replace( &mut self.preferences, next );
		if let Err( error ) = self.save() {
			self.preferences = previous;
			return Err( error );
		}
		Ok( () )
	}

	// 只在交互入口和切换会话时调用。单次请求不覆盖最近交互位置。
	pub fn remember( &mut self, id: SessionId ) -> Result< (), AgentError > {
		let previous = self.session.replace( id );
		if let Err( error ) = self.save() {
			self.session = previous;
			return Err( error );
		}
		Ok( () )
	}

	// WebUI 启动时可以只保存连接，不必先产生一条空会话。
	pub fn save( &self ) -> Result< (), AgentError > {
		let home = &self.settings_dir;
		if let Err( error ) = fs::create_dir_all( home ) { return Err( io_error( error ) ); }
		let bytes = match serde_json::to_vec_pretty( self ) { Ok( value ) => value, Err( _ ) => return Err( invalid( "无法编码连接设置" ) ) };
		let temp = home.join( format!( ".personal-{}.tmp", uuid::Uuid::new_v4() ) );
		let mut file = match fs::File::create_new( &temp ) { Ok( file ) => file, Err( error ) => return Err( io_error( error ) ) };
		if let Err( error ) = file.write_all( &bytes ) { return Err( io_error( error ) ); }
		if let Err( error ) = file.sync_all() { return Err( io_error( error ) ); }
		drop( file );
		match fs::rename( temp, home.join( "personal.json" ) ) { Ok( () ) => Ok( () ), Err( error ) => Err( io_error( error ) ) }
	}
}
