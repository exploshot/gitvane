use agents::current_process_identity_json;
use agents::microvm::linux::linux_process_exited_for_test;
use serde_json::{Value, json};
use shared_errors::MicroVmSessionId;

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const PREVIOUS_BOOT_ID: &str = "previous-boot";
const RECOVERY_PROCESS_COUNT: usize = 2;

fn session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session ID")
}

fn current_proof() -> Value {
    let identity = current_process_identity_json().expect("current identity");
    let value: Value = serde_json::from_str(&identity).expect("identity value");
    json!({
        "pid": value["pid"].as_u64().expect("pid"),
        "start_ticks": value["start_time"].as_u64().expect("start time"),
        "boot_id": value["boot_id"].as_str().expect("boot id"),
    })
}

fn exited(proof: &Value) -> bool {
    let identity = serde_json::to_string(proof).expect("process proof");
    linux_process_exited_for_test(&identity, &session_id()).expect("inspection")
}

#[test]
fn reused_pid_with_different_start_time_is_exited() {
    let mut proof = current_proof();
    let start = proof["start_ticks"].as_u64().expect("start ticks");
    proof["start_ticks"] = (start + 1).into();
    assert!(exited(&proof));
}

#[test]
fn matching_pid_from_another_boot_is_exited() {
    let mut proof = current_proof();
    proof["boot_id"] = PREVIOUS_BOOT_ID.into();
    assert!(exited(&proof));
}

#[test]
fn live_matching_process_identity_is_not_stopped() {
    assert!(!exited(&current_proof()));
}

#[test]
fn legacy_proof_without_boot_id_uses_start_time() {
    let mut proof = current_proof();
    proof.as_object_mut().expect("process proof").remove("boot_id");
    assert!(!exited(&proof));
    let start = proof["start_ticks"].as_u64().expect("start ticks");
    proof["start_ticks"] = (start + 1).into();
    assert!(exited(&proof));
}

#[test]
fn previous_boot_processes_leave_no_recovery_residue() {
    let current = current_proof();
    let pid = current["pid"].as_u64().expect("pid");
    let sidecar_pid = pid.checked_add(1).expect("sidecar pid");
    let runtime = tempfile::tempdir().expect("runtime parent");
    let path = runtime
        .path()
        .join(&session_id().as_str()[..agents::microvm::linux::SESSION_DIRECTORY_ID_BYTES]);
    let process = |pid| {
        json!({
            "pid": pid,
            "start_ticks": current["start_ticks"],
            "boot_id": PREVIOUS_BOOT_ID,
        })
    };
    let proof = json!({
        "boot_id": current["boot_id"],
        "vm": process(pid),
        "virtiofsd": process(sidecar_pid),
        "runtime_directory": path,
        "api_socket": path.join("api.sock"),
        "vsock_socket": path.join("vsock.sock"),
        "virtiofs_socket": path.join("virtiofs.sock"),
    });
    let identity = serde_json::to_string(&proof).expect("recovery proof");
    let process_count =
        ["vm", "virtiofsd"].into_iter().filter(|name| proof.get(*name).is_some()).count();
    assert_eq!(process_count, RECOVERY_PROCESS_COUNT);
    let residue = agents::microvm::linux::recover_session(&session_id(), &identity)
        .expect("previous boot recovery");
    assert!(residue.is_empty());
}
