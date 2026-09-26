#![cfg(unix)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const BODY_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/body-shim.sh");
const BODY_SUFFIX: &str = ".body";

pub fn body_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(BODY_SUFFIX);
    PathBuf::from(name)
}

pub fn write_executable(path: &Path, body: &str) -> PathBuf {
    if path.symlink_metadata().is_ok() {
        std::fs::remove_file(path).expect("replace script link");
    }
    std::fs::write(body_path(path), body).expect("write script body");
    std::os::unix::fs::symlink(BODY_SHIM, path).expect("link prebuilt script");
    path.to_path_buf()
}
