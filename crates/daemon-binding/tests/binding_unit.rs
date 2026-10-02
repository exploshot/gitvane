#![cfg(unix)]
#![allow(dead_code)]

#[path = "../src/watch_binding.rs"]
pub mod watch_binding;

include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/binding.rs"));

mod tests {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/binding.rs"));
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/watch_binding.rs"));
}
