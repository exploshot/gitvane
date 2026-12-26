#![cfg(unix)]
#![allow(dead_code)]

#[path = "../src/binding/authority.rs"]
mod authority;
#[path = "../src/binding/lfs_uploads.rs"]
mod lfs_uploads;
#[path = "../src/binding/protocol.rs"]
mod protocol;
#[path = "../src/watch_binding.rs"]
pub mod watch_binding;
#[path = "../src/binding/workers.rs"]
mod workers;

include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/binding.rs"));

mod tests {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/binding.rs"));
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/watch_binding.rs"));
}
