use std::process::Command;

#[path = "../private/process_identity.rs"]
mod process_identity;

use agents::current_process_identity_json;
use shared_types::daemon_artifact::DAEMON_ARTIFACT_FILENAME;

const OTHER_EXECUTABLE: &str = "/bin/sleep";
const OTHER_EXECUTABLE_DURATION: &str = "30";

#[test]
fn reused_pid_with_different_start_time_is_exited() {
    let identity = current_process_identity_json().expect("current identity");
    let mut value: serde_json::Value = serde_json::from_str(&identity).expect("identity value");
    let start = value["start_time"].as_u64().expect("start time");
    value["start_time"] = (start + 1).into();
    let reused = serde_json::to_string(&value).expect("reused identity");
    assert!(!agents::process_identity_live_json(&reused).expect("inspection"));
}

#[test]
fn matching_pid_and_start_time_from_another_boot_is_exited() {
    let identity = current_process_identity_json().expect("current identity");
    let mut value: serde_json::Value = serde_json::from_str(&identity).expect("identity value");
    value["boot_id"] = "00000000-0000-0000-0000-000000000001".into();
    let old_boot = serde_json::to_string(&value).expect("old boot identity");
    assert!(!agents::process_identity_live_json(&old_boot).expect("inspection"));
}

#[test]
fn matching_pid_and_start_time_with_different_executable_is_exited() {
    let identity = current_process_identity_json().expect("current identity");
    let mut value: serde_json::Value = serde_json::from_str(&identity).expect("identity value");
    let uuid = value["executable"]["uuid"].as_array_mut().expect("executable UUID");
    let first = uuid.first_mut().expect("UUID byte");
    *first = if first.as_u64().expect("UUID byte value") == 1 { 2.into() } else { 1.into() };
    let other = serde_json::to_string(&value).expect("different executable identity");
    assert!(!agents::process_identity_live_json(&other).expect("inspection"));
}

#[test]
fn identity_without_start_time_is_typed_unproven() {
    let identity = current_process_identity_json().expect("current identity");
    let mut value: serde_json::Value = serde_json::from_str(&identity).expect("identity value");
    value.as_object_mut().expect("identity fields").remove("start_time").expect("start time");
    let legacy = serde_json::to_string(&value).expect("legacy identity");
    assert!(agents::process_identity_live_json(&legacy).is_err());
}

#[test]
fn renamed_and_unlinked_executable_keeps_matching_host_live() {
    let host = tempfile::tempdir().expect("host directory");
    let executable = host.path().join(DAEMON_ARTIFACT_FILENAME);
    std::fs::copy(OTHER_EXECUTABLE, &executable).expect("host executable");
    let mut child =
        Command::new(&executable).arg(OTHER_EXECUTABLE_DURATION).spawn().expect("host process");
    let identity = process_identity::process_identity_json(child.id());
    let renamed = host.path().join("renamed-host");
    std::fs::rename(&executable, &renamed).expect("rename host executable");
    let renamed_live = agents::process_identity_live_json(&identity);
    std::fs::remove_file(&renamed).expect("unlink host executable");
    let unlinked_live = agents::process_identity_live_json(&identity);
    let live = child.try_wait().expect("host status").is_none();
    child.kill().expect("stop host process");
    child.wait().expect("reap host process");
    assert!(live);
    assert!(renamed_live.expect("renamed inspection"));
    assert!(unlinked_live.expect("unlinked inspection"));
}
