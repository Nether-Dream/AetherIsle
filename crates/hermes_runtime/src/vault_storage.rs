//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/vault_storage.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 10:50:00 Mon

use std::{ fs::{ File, OpenOptions }, io::{ Read, Write }, path::{ Path, PathBuf } };
use argon2::Argon2;
use base64::Engine;
use chacha20poly1305::{ XChaCha20Poly1305, XNonce, aead::{ Aead, KeyInit, OsRng, Payload, rand_core::RngCore } };
use hermes_core::AgentError;
use serde::{ Deserialize, Serialize };
use zeroize::{ Zeroize, Zeroizing };

const AAD: &[ u8 ] = b"HermesAgent Rust vault v1";
const MAXIMUM: usize = 4 * 1024 * 1024;

#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
pub(crate) struct Entry { pub id: String, pub origin: String, pub label: String, pub identifier: String, pub password: String, pub totp: Option< String >, #[ serde( default ) ] pub kind: EntryKind, #[ serde( default ) ] pub fields: std::collections::BTreeMap< String, String > }
#[ derive( Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize ) ]
#[ serde( rename_all = "snake_case" ) ]
pub(crate) enum EntryKind { #[ default ] Login, Payment, Address }
impl Drop for Entry { fn drop( &mut self ) { self.identifier.zeroize(); self.password.zeroize(); if let Some( totp ) = &mut self.totp { totp.zeroize(); } for value in self.fields.values_mut() { value.zeroize(); } } }

#[ derive( Serialize, Deserialize ) ]
#[ serde( deny_unknown_fields ) ]
struct Envelope { version: u32, salt: String, nonce: String, ciphertext: String }

#[ derive( Clone ) ]
pub(crate) struct Storage { path: PathBuf, lock: PathBuf }

fn fail( message: &str ) -> AgentError { AgentError::Tool( message.into() ) }
fn bytes( value: &str ) -> Result< Vec< u8 >, AgentError > { match base64::engine::general_purpose::STANDARD.decode( value ) { Ok( value ) => Ok( value ), Err( _ ) => Err( fail( "凭据库编码无效" ) ) } }
fn plain( value: &[ u8 ] ) -> String { base64::engine::general_purpose::STANDARD.encode( value ) }

fn regular( path: &Path, optional: bool ) -> Result< (), AgentError > {
	let metadata = match std::fs::symlink_metadata( path ) { Ok( value ) => value, Err( error ) if optional && error.kind() == std::io::ErrorKind::NotFound => return Ok( () ), Err( _ ) => return Err( fail( "无法检查凭据文件" ) ) };
	if !metadata.is_file() || metadata.file_type().is_symlink() { return Err( fail( "凭据文件不能是链接或目录" ) ); }
	#[ cfg( windows ) ] { use std::os::windows::fs::MetadataExt; if metadata.file_attributes() & 0x400 != 0 { return Err( fail( "凭据文件不能使用重解析点" ) ); } }
	Ok( () )
}

impl Storage {
	pub fn new( home: &Path ) -> Self { Self { path: home.join( "rust-vault-v1.json" ), lock: home.join( ".rust-vault.lock" ) } }
	pub fn exists( &self ) -> bool { self.path.exists() }
	fn lock( &self ) -> Result< File, AgentError > {
		if let Err( error ) = regular( &self.lock, true ) { return Err( error ); }
		let file = match OpenOptions::new().create( true ).truncate( false ).read( true ).write( true ).open( &self.lock ) { Ok( value ) => value, Err( _ ) => return Err( fail( "无法打开凭据库锁" ) ) };
		if fs2::FileExt::try_lock_exclusive( &file ).is_err() { return Err( AgentError::Busy( "另一项凭据库操作正在进行".into() ) ); } Ok( file )
	}
	fn envelope( &self ) -> Result< Envelope, AgentError > {
		if let Err( error ) = regular( &self.path, false ) { return Err( error ); }
		let file = match File::open( &self.path ) { Ok( value ) => value, Err( _ ) => return Err( fail( "无法打开凭据库" ) ) }; let mut data = Vec::new();
		if file.take( MAXIMUM as u64 + 1 ).read_to_end( &mut data ).is_err() || data.len() > MAXIMUM { return Err( fail( "凭据库读取失败或超过4MiB" ) ); }
		let envelope: Envelope = match serde_json::from_slice( &data ) { Ok( value ) => value, Err( _ ) => return Err( fail( "凭据库格式无效" ) ) };
		if envelope.version != 1 { return Err( fail( "不支持该凭据库版本" ) ); } Ok( envelope )
	}
	pub fn unlock( &self, password: Zeroizing< String >, create: bool ) -> Result< Zeroizing< [ u8; 32 ] >, AgentError > {
		let _lock = match self.lock() { Ok( value ) => value, Err( error ) => return Err( error ) };
		if password.len() < 10 || password.len() > 8192 { return Err( fail( "主密码长度须为10..8192字节" ) ); }
		let envelope = if self.exists() { match self.envelope() { Ok( value ) => Some( value ), Err( error ) => return Err( error ) } } else { if !create { return Err( fail( "凭据库尚未创建" ) ); } None };
		let salt = match &envelope { Some( envelope ) => match bytes( &envelope.salt ) { Ok( value ) if value.len() == 16 => value, _ => return Err( fail( "凭据库盐长度无效" ) ) }, None => { let mut salt = vec![ 0; 16 ]; if OsRng.try_fill_bytes( &mut salt ).is_err() { return Err( fail( "无法生成凭据库随机盐" ) ); } salt } };
		let mut key = Zeroizing::new( [ 0u8; 32 ] );
		if Argon2::default().hash_password_into( password.as_bytes(), &salt, key.as_mut() ).is_err() { return Err( fail( "主密码派生失败" ) ); }
		match envelope { Some( envelope ) => { if let Err( error ) = decrypt( &envelope, &key ) { return Err( error ); } }, None => if let Err( error ) = self.write( &salt, &key, &[] ) { return Err( error ); } }
		Ok( key )
	}
	pub fn entries( &self, key: &[ u8; 32 ] ) -> Result< Vec< Entry >, AgentError > { let envelope = match self.envelope() { Ok( value ) => value, Err( error ) => return Err( error ) }; decrypt( &envelope, key ) }
	pub fn insert( &self, key: &[ u8; 32 ], entry: Entry ) -> Result< (), AgentError > {
		let _lock = match self.lock() { Ok( value ) => value, Err( error ) => return Err( error ) }; let envelope = match self.envelope() { Ok( value ) => value, Err( error ) => return Err( error ) }; let salt = match bytes( &envelope.salt ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut entries = match decrypt( &envelope, key ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		if entries.len() >= 1000 { return Err( fail( "凭据库最多1000项" ) ); }
		entries.push( entry ); self.write( &salt, key, &entries )
	}
	pub fn replace( &self, key: &[ u8; 32 ], entry: Entry ) -> Result< (), AgentError > {
		let _lock = match self.lock() { Ok( value ) => value, Err( error ) => return Err( error ) }; let envelope = match self.envelope() { Ok( value ) => value, Err( error ) => return Err( error ) }; let salt = match bytes( &envelope.salt ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let mut entries = match decrypt( &envelope, key ) { Ok( value ) => value, Err( error ) => return Err( error ) };
		let Some( current ) = entries.iter_mut().find( |current| current.id == entry.id && current.origin == entry.origin ) else { return Err( fail( "凭据已移除或来源改变" ) ); }; *current = entry; self.write( &salt, key, &entries )
	}
	fn write( &self, salt: &[ u8 ], key: &[ u8; 32 ], entries: &[ Entry ] ) -> Result< (), AgentError > {
		let plaintext = match serde_json::to_vec( entries ) { Ok( value ) => Zeroizing::new( value ), Err( _ ) => return Err( fail( "凭据序列化失败" ) ) };
		let mut nonce = [ 0u8; 24 ]; if OsRng.try_fill_bytes( &mut nonce ).is_err() { return Err( fail( "无法生成加密随机数" ) ); }
		let cipher = match XChaCha20Poly1305::new_from_slice( key ) { Ok( value ) => value, Err( _ ) => return Err( fail( "凭据加密密钥无效" ) ) };
		let encrypted = match cipher.encrypt( XNonce::from_slice( &nonce ), Payload { msg: &plaintext, aad: AAD } ) { Ok( value ) => value, Err( _ ) => return Err( fail( "凭据加密失败" ) ) };
		let envelope = Envelope { version: 1, salt: plain( salt ), nonce: plain( &nonce ), ciphertext: plain( &encrypted ) };
		let bytes = match serde_json::to_vec( &envelope ) { Ok( value ) => value, Err( _ ) => return Err( fail( "凭据封装失败" ) ) };
		if bytes.len() > MAXIMUM { return Err( fail( "凭据库超过4MiB" ) ); }
		if let Err( error ) = regular( &self.path, true ) { return Err( error ); }
		let Some( parent ) = self.path.parent() else { return Err( fail( "凭据库目录无效" ) ); }; let temporary = parent.join( format!( ".vault-{}.tmp", uuid::Uuid::new_v4() ) );
		let result = write_protected( &temporary, &bytes );
		if let Err( error ) = result { let _ = std::fs::remove_file( &temporary ); return Err( error ); }
		if std::fs::rename( &temporary, &self.path ).is_err() { let _ = std::fs::remove_file( &temporary ); return Err( fail( "凭据库原子替换失败，旧文件已保留" ) ); } Ok( () )
	}
}

fn decrypt( envelope: &Envelope, key: &[ u8; 32 ] ) -> Result< Vec< Entry >, AgentError > {
	let nonce = match bytes( &envelope.nonce ) { Ok( value ) if value.len() == 24 => value, _ => return Err( fail( "凭据库随机数无效" ) ) }; let ciphertext = match bytes( &envelope.ciphertext ) { Ok( value ) => value, Err( error ) => return Err( error ) };
	let cipher = match XChaCha20Poly1305::new_from_slice( key ) { Ok( value ) => value, Err( _ ) => return Err( fail( "凭据密钥无效" ) ) };
	let plaintext = match cipher.decrypt( XNonce::from_slice( &nonce ), Payload { msg: &ciphertext, aad: AAD } ) { Ok( value ) => Zeroizing::new( value ), Err( _ ) => return Err( fail( "主密码不正确或凭据库已损坏" ) ) };
	match serde_json::from_slice( &plaintext ) { Ok( value ) => Ok( value ), Err( _ ) => Err( fail( "凭据内容结构无效" ) ) }
}

fn write_protected( path: &Path, bytes: &[ u8 ] ) -> Result< (), AgentError > {
	let mut options = OpenOptions::new(); options.create_new( true ).write( true );
	#[ cfg( unix ) ] { use std::os::unix::fs::OpenOptionsExt; options.mode( 0o600 ); }
	let mut file = match options.open( path ) { Ok( value ) => value, Err( _ ) => return Err( fail( "无法创建凭据临时文件" ) ) };
	#[ cfg( windows ) ] {
		use std::os::windows::process::CommandExt;
		let user = match std::env::var( "USERNAME" ) { Ok( value ) if !value.is_empty() => value, _ => return Err( fail( "无法确定当前用户" ) ) };
		if !matches!( std::process::Command::new( "icacls.exe" ).arg( path ).args( [ "/inheritance:r", "/grant:r", &format!( "{user}:F" ) ] ).creation_flags( 0x08000000 ).output(), Ok( output ) if output.status.success() ) { return Err( fail( "限制凭据文件权限失败" ) ); }
	}
	if file.write_all( bytes ).and_then( |()| file.sync_all() ).is_err() { return Err( fail( "凭据文件写入失败" ) ); } Ok( () )
}

#[ cfg( test ) ]
mod tests {
	use super::*;
	#[ test ]
	fn encrypted_storage_rejects_wrong_password_and_tampering_and_preserves_existing_entries() {
		let directory = std::env::temp_dir().join( format!( "hermes-vault-{}", uuid::Uuid::new_v4() ) ); if let Err( error ) = std::fs::create_dir( &directory ) { panic!( "{error}" ); }
		let storage = Storage::new( &directory ); let key = match storage.unlock( Zeroizing::new( "fixture-master-password".into() ), true ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		for id in [ "one", "two" ] { if let Err( error ) = storage.insert( &key, Entry { id: id.into(), origin: "https://example.test".into(), label: "fixture".into(), identifier: "user".into(), password: "fixture-private-password".into(), totp: None, kind: EntryKind::Login, fields: Default::default() } ) { panic!( "{error}" ); } }
		assert!( matches!( storage.entries( &key ), Ok( entries ) if entries.len() == 2 ) );
		let ciphertext = match std::fs::read_to_string( &storage.path ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; assert!( !ciphertext.contains( "private-password" ) ); assert!( !ciphertext.contains( "master-password" ) );
		assert!( storage.unlock( Zeroizing::new( "incorrect-password".into() ), false ).is_err() );
		let mut envelope: Envelope = match serde_json::from_str( &ciphertext ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) };
		let mut encrypted = match bytes( &envelope.ciphertext ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; encrypted[ 0 ] ^= 1; envelope.ciphertext = plain( &encrypted );
		let tampered = match serde_json::to_vec( &envelope ) { Ok( value ) => value, Err( error ) => panic!( "{error}" ) }; if let Err( error ) = std::fs::write( &storage.path, tampered ) { panic!( "{error}" ); }
		assert!( storage.entries( &key ).is_err() ); if let Err( error ) = std::fs::remove_dir_all( &directory ) { panic!( "{error}" ); }
	}
}
