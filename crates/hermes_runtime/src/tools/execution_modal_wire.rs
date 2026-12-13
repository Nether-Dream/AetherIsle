//! ::  Project Path  ->  HermesAgent :: crates/hermes_runtime/src/tools/execution_modal_wire.rs :: main
//! ::  Created User  ->  Studio :: Ep
//! ::  Created Time  ->  2026-10-26 15:50:00 Mon

// Minimal wire subset of modal-labs/modal-client at 4f6365df02a4a9548026eaa1113a878f276e84fd.
// Omitted protobuf fields remain forward-compatible unknown fields, never Python objects.

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Empty {
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct AppRequest {
	#[ prost( string, tag = "1" ) ]
	pub app_name: String,
	#[ prost( string, tag = "2" ) ]
	pub environment_name: String,
	#[ prost( int32, tag = "3" ) ]
	pub object_creation_type: i32,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct AppResponse {
	#[ prost( string, tag = "1" ) ]
	pub app_id: String,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Id {
	#[ prost( string, tag = "1" ) ]
	pub id: String,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct NamedSandbox {
	#[ prost( string, tag = "1" ) ]
	pub sandbox_name: String,
	#[ prost( string, tag = "2" ) ]
	pub environment_name: String,
	#[ prost( string, tag = "3" ) ]
	pub app_name: String,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Tag {
	#[ prost( string, tag = "1" ) ]
	pub tag_name: String,
	#[ prost( string, tag = "2" ) ]
	pub tag_value: String,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Tags {
	#[ prost( message, repeated, tag = "1" ) ]
	pub tags: Vec< Tag >,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Resources {
	#[ prost( uint32, tag = "2" ) ]
	pub memory_mb: u32,
	#[ prost( uint32, tag = "3" ) ]
	pub milli_cpu: u32,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Definition {
	#[ prost( string, repeated, tag = "1" ) ]
	pub entrypoint_args: Vec< String >,
	#[ prost( string, tag = "3" ) ]
	pub image_id: String,
	#[ prost( message, optional, tag = "5" ) ]
	pub resources: Option< Resources >,
	#[ prost( uint32, tag = "7" ) ]
	pub timeout_secs: u32,
	#[ prost( string, optional, tag = "8" ) ]
	pub workdir: Option< String >,
	#[ prost( string, optional, tag = "30" ) ]
	pub name: Option< String >,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Create {
	#[ prost( string, tag = "1" ) ]
	pub app_id: String,
	#[ prost( message, optional, tag = "2" ) ]
	pub definition: Option< Definition >,
	#[ prost( message, repeated, tag = "4" ) ]
	pub tags: Vec< Tag >,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Status {
	#[ prost( int32, tag = "1" ) ]
	pub status: i32,
	#[ prost( int32, tag = "3" ) ]
	pub exitcode: i32,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Wait {
	#[ prost( string, tag = "1" ) ]
	pub sandbox_id: String,
	#[ prost( float, tag = "2" ) ]
	pub timeout: f32,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct WaitResult {
	#[ prost( message, optional, tag = "1" ) ]
	pub result: Option< Status >,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct TaskRequest {
	#[ prost( string, tag = "1" ) ]
	pub sandbox_id: String,
	#[ prost( float, optional, tag = "2" ) ]
	pub timeout: Option< f32 >,
	#[ prost( bool, tag = "3" ) ]
	pub wait_until_ready: bool,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct TaskResponse {
	#[ prost( string, optional, tag = "1" ) ]
	pub task_id: Option< String >,
	#[ prost( message, optional, tag = "2" ) ]
	pub task_result: Option< Status >,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Access {
	#[ prost( string, tag = "1" ) ]
	pub jwt: String,
	#[ prost( string, tag = "2" ) ]
	pub url: String,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Image {
	#[ prost( string, repeated, tag = "6" ) ]
	pub dockerfile_commands: Vec< String >,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Build {
	#[ prost( message, optional, tag = "2" ) ]
	pub image: Option< Image >,
	#[ prost( string, tag = "4" ) ]
	pub app_id: String,
	#[ prost( string, tag = "9" ) ]
	pub builder_version: String,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct ImageResult {
	#[ prost( string, tag = "1" ) ]
	pub image_id: String,
	#[ prost( message, optional, tag = "2" ) ]
	pub result: Option< Status >,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct JoinImage {
	#[ prost( string, tag = "1" ) ]
	pub image_id: String,
	#[ prost( float, tag = "2" ) ]
	pub timeout: f32,
	#[ prost( string, tag = "3" ) ]
	pub last_entry_id: String,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct ImageProgress {
	#[ prost( message, optional, tag = "1" ) ]
	pub result: Option< Status >,
	#[ prost( string, tag = "3" ) ]
	pub entry_id: String,
	#[ prost( bool, tag = "4" ) ]
	pub eof: bool,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Exec {
	#[ prost( string, tag = "1" ) ]
	pub task_id: String,
	#[ prost( string, tag = "2" ) ]
	pub exec_id: String,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Start {
	#[ prost( string, tag = "1" ) ]
	pub task_id: String,
	#[ prost( string, tag = "2" ) ]
	pub exec_id: String,
	#[ prost( string, repeated, tag = "3" ) ]
	pub command_args: Vec< String >,
	#[ prost( int32, tag = "4" ) ]
	pub stdout_config: i32,
	#[ prost( int32, tag = "5" ) ]
	pub stderr_config: i32,
	#[ prost( uint32, optional, tag = "6" ) ]
	pub timeout_secs: Option< u32 >,
	#[ prost( string, optional, tag = "7" ) ]
	pub workdir: Option< String >,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct InputStatus {
	#[ prost( uint64, tag = "1" ) ]
	pub num_bytes_written: u64,
	#[ prost( bool, tag = "2" ) ]
	pub closed: bool,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Input {
	#[ prost( string, tag = "1" ) ]
	pub task_id: String,
	#[ prost( string, tag = "2" ) ]
	pub exec_id: String,
	#[ prost( uint64, tag = "3" ) ]
	pub offset: u64,
	#[ prost( bytes = "vec", tag = "4" ) ]
	pub data: Vec< u8 >,
	#[ prost( bool, tag = "5" ) ]
	pub eof: bool,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Read {
	#[ prost( string, tag = "1" ) ]
	pub task_id: String,
	#[ prost( string, tag = "2" ) ]
	pub exec_id: String,
	#[ prost( uint64, tag = "3" ) ]
	pub offset: u64,
	#[ prost( int32, tag = "4" ) ]
	pub file_descriptor: i32,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Data {
	#[ prost( bytes = "vec", tag = "1" ) ]
	pub data: Vec< u8 >,
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Exit {
	#[ prost( oneof = "ExitStatus", tags = "1, 2" ) ]
	pub exit_status: Option< ExitStatus >,
}

#[ derive( Clone, PartialEq, prost::Oneof ) ]
pub(super) enum ExitStatus {
	#[ prost( int32, tag = "1" ) ] Code( i32 ),
	#[ prost( int32, tag = "2" ) ] Signal( i32 ),
}

#[ derive( Clone, PartialEq, prost::Message ) ]
pub(super) struct Snapshot {
	#[ prost( string, tag = "1" ) ]
	pub task_id: String,
	#[ prost( string, tag = "2" ) ]
	pub snapshot_id: String,
	#[ prost( int64, optional, tag = "3" ) ]
	pub ttl_seconds: Option< i64 >,
}

