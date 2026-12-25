#![cfg(unix)]
#[path = "binding/authority.rs"]
mod authority;
#[path = "binding/lfs_uploads.rs"]
mod lfs_uploads;
#[path = "binding/protocol.rs"]
mod protocol;
pub mod watch_binding;
#[path = "binding/workers.rs"]
mod workers;
include!("binding.rs");
