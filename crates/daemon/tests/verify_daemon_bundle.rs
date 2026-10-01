#![cfg(unix)]

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::process::{Command, Output};

const VERIFY_DAEMON_BUNDLE: &str = env!("CARGO_BIN_EXE_verify_daemon_bundle");
const VALID_TARGET: &str = "aarch64-unknown-linux-musl";
const VALID_VERSION: &str = "1.0.0";

fn run(target: OsString, version: OsString) -> Output {
    Command::new(VERIFY_DAEMON_BUNDLE).arg("unused").arg(target).arg(version).output().unwrap()
}

#[test]
fn reports_non_utf8_target_argument() {
    let output = run(OsString::from_vec(vec![0xff]), OsString::from(VALID_VERSION));

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("target argument is not valid UTF-8"));
}

#[test]
fn reports_non_utf8_version_argument() {
    let output = run(OsString::from(VALID_TARGET), OsString::from_vec(vec![0xff]));

    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("version argument is not valid UTF-8")
    );
}
