#![cfg(unix)]

use providers_remote::{
    APPARMOR_PROFILE_LABEL, APPARMOR_REFUSAL_EXIT, APPARMOR_REFUSAL_MARKER, APPARMOR_REQUIRED_ENV,
    DAEMON_READY_NONCE_ENV, runs_under_required_profile,
};
use std::process::Command;

const NONCE: &str = "0123456789abcdef0123456789abcdef";
const APPARMOR_CURRENT: &str = "/proc/self/attr/current";

#[test]
fn owned_daemon_refuses_when_required_profile_is_missing() {
    if std::fs::read_to_string(APPARMOR_CURRENT)
        .is_ok_and(|current| runs_under_required_profile(&current))
    {
        return;
    }
    let output = Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"))
        .arg("--serve-owned")
        .arg("/missing-gitvane-owned-runtime")
        .env_clear()
        .env(APPARMOR_REQUIRED_ENV, APPARMOR_PROFILE_LABEL)
        .env(DAEMON_READY_NONCE_ENV, NONCE)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(APPARMOR_REFUSAL_EXIT));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.lines().any(|line| line == format!("{APPARMOR_REFUSAL_MARKER} {NONCE}")));
}
