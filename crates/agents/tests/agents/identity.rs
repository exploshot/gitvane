use std::process::Command;

use agents::current_process_identity_json;
use agents::microvm::session::macos_backend_process_exited_for_test;
use shared_errors::MicroVmSessionId;
use shared_types::daemon_artifact::DAEMON_ARTIFACT_FILENAME;

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_EXECUTABLE: &str = "/bin/sleep";
const OTHER_EXECUTABLE_DURATION: &str = "30";

fn session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session ID")
}

#[test]
fn reused_pid_with_different_start_time_is_exited() {
    let identity = current_process_identity_json().expect("current identity");
    let mut value: serde_json::Value = serde_json::from_str(&identity).expect("identity value");
    let start = value["start_time"].as_u64().expect("start time");
    value["start_time"] = (start + 1).into();
    let reused = serde_json::to_string(&value).expect("reused identity");
    assert!(macos_backend_process_exited_for_test(&reused, &session_id()).expect("inspection"));
}

#[test]
fn matching_pid_and_start_time_from_another_boot_is_exited() {
    let identity = current_process_identity_json().expect("current identity");
    let mut value: serde_json::Value = serde_json::from_str(&identity).expect("identity value");
    value["boot_id"] = "previous-boot".into();
    let old_boot = serde_json::to_string(&value).expect("old boot identity");
    assert!(macos_backend_process_exited_for_test(&old_boot, &session_id()).expect("inspection"));
}

#[test]
fn live_matching_process_identity_is_not_stopped() {
    let identity = current_process_identity_json().expect("current identity");
    assert!(!macos_backend_process_exited_for_test(&identity, &session_id()).expect("inspection"));
}

#[test]
fn legacy_pid_with_different_executable_is_exited() {
    let mut child = Command::new(OTHER_EXECUTABLE)
        .arg(OTHER_EXECUTABLE_DURATION)
        .spawn()
        .expect("other executable");
    let identity = format!("pid:{}", child.id());
    let exited =
        macos_backend_process_exited_for_test(&identity, &session_id()).expect("legacy inspection");
    child.kill().expect("stop other executable");
    child.wait().expect("reap other executable");
    assert!(exited);
}

#[test]
fn legacy_pid_with_another_gitvane_host_name_is_unproven() {
    let host = tempfile::tempdir().expect("host directory");
    let executable = host.path().join(DAEMON_ARTIFACT_FILENAME);
    std::fs::copy(OTHER_EXECUTABLE, &executable).expect("host executable");
    let current = std::env::current_exe().expect("current executable");
    assert_ne!(current.file_name(), executable.file_name());
    let mut child =
        Command::new(&executable).arg(OTHER_EXECUTABLE_DURATION).spawn().expect("host process");
    let identity = format!("pid:{}", child.id());
    let exited =
        macos_backend_process_exited_for_test(&identity, &session_id()).expect("legacy inspection");
    child.kill().expect("stop host process");
    child.wait().expect("reap host process");
    assert!(!exited);
}
