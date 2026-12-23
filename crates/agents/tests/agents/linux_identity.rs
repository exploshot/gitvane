use crate::process_identity;

use agents::current_process_identity_json;
use serde_json::{Value, json};
use shared_errors::MicroVmSessionId;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command};

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const PREVIOUS_BOOT_ID: &str = "previous-boot";
const RECOVERY_SOCKET_COUNT: usize = 3;
const RECOVERY_DIRECTORY_MODE: u32 = 0o700;
const RECOVERY_SOCKET_NAMES: [&str; RECOVERY_SOCKET_COUNT] =
    ["api.sock", "vsock.sock", "virtiofs.sock"];
const RECOVERY_PROCESS_COUNT: usize = 2;
const OTHER_EXECUTABLE: &str = "/bin/sleep";
const OTHER_EXECUTABLE_DURATION: &str = "30";
const SPAWN_BUSY_RETRIES: usize = 50;
const SPAWN_BUSY_BACKOFF: std::time::Duration = std::time::Duration::from_millis(20);

fn spawn_recovery_host(executable: &std::path::Path) -> Child {
    for _ in 0..SPAWN_BUSY_RETRIES {
        match Command::new(executable).arg(OTHER_EXECUTABLE_DURATION).spawn() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(SPAWN_BUSY_BACKOFF)
            }
            spawned => return spawned.expect("recovery host"),
        }
    }
    panic!("recovery host stayed busy")
}

fn session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session ID")
}

fn current_proof() -> Value {
    let identity = current_process_identity_json().expect("current identity");
    process_proof(&identity)
}

fn process_proof(identity: &str) -> Value {
    let value: Value = serde_json::from_str(identity).expect("identity value");
    assert!(value["executable"].is_object());
    json!({
        "pid": value["pid"].as_u64().expect("pid"),
        "start_ticks": value["start_time"].as_u64().expect("start time"),
        "boot_id": value["boot_id"].as_str().expect("boot id"),
        "executable": value["executable"],
    })
}

fn exited(proof: &Value) -> bool {
    let mut identity = proof.clone();
    identity["start_time"] = identity
        .as_object_mut()
        .expect("identity fields")
        .remove("start_ticks")
        .expect("start ticks");
    !agents::process_identity_live_json(&identity.to_string()).expect("inspection")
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
fn matching_pid_and_start_time_with_different_executable_is_exited() {
    let mut proof = current_proof();
    let device = proof["executable"]["device"].as_u64().expect("executable device");
    proof["executable"]["device"] = (device ^ 1).into();
    assert!(exited(&proof));
}

#[test]
fn identity_without_start_time_is_typed_unproven() {
    let mut proof = current_proof();
    proof.as_object_mut().expect("proof fields").remove("start_ticks").expect("start ticks");
    assert!(agents::process_identity_live_json(&proof.to_string()).is_err());
}

struct RecoveryHost(Child);

impl Drop for RecoveryHost {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct LiveRecovery {
    _root: tempfile::TempDir,
    directory: PathBuf,
    executable: PathBuf,
    hosts: Vec<RecoveryHost>,
    proof: Value,
}

impl LiveRecovery {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("recovery root");
        let directory = root.path().join(session_id().as_str());
        std::fs::create_dir(&directory).expect("recovery directory");
        std::fs::set_permissions(
            &directory,
            std::fs::Permissions::from_mode(RECOVERY_DIRECTORY_MODE),
        )
        .expect("private recovery directory");
        for name in RECOVERY_SOCKET_NAMES {
            drop(UnixListener::bind(directory.join(name)).expect("recovery socket"));
        }
        let restored = directory.join("restore");
        std::fs::create_dir(&restored).expect("restored snapshot directory");
        std::fs::write(restored.join("memory-ranges"), b"guest memory").expect("guest memory");
        let executable = root.path().join("recovery-host");
        std::fs::copy(OTHER_EXECUTABLE, &executable).expect("host executable");
        let hosts: Vec<_> = (0..RECOVERY_PROCESS_COUNT)
            .map(|_| RecoveryHost(spawn_recovery_host(&executable)))
            .collect();
        let proofs: Vec<_> = hosts
            .iter()
            .map(|host| process_proof(&process_identity::process_identity_json(host.0.id())))
            .collect();
        assert_eq!(proofs.len(), RECOVERY_PROCESS_COUNT);
        assert_ne!(proofs[0]["pid"], proofs[1]["pid"]);
        let proof = json!({
            "boot_id": proofs[0]["boot_id"],
            "vm": proofs[0],
            "virtiofsd": proofs[1],
            "runtime_directory": directory,
            "api_socket": directory.join("api.sock"),
            "vsock_socket": directory.join("vsock.sock"),
            "virtiofs_socket": directory.join("virtiofs.sock"),
        });
        Self { _root: root, directory, executable, hosts, proof }
    }

    fn assert_hosts_live(&mut self) {
        assert_eq!(self.hosts.len(), RECOVERY_PROCESS_COUNT);
        for host in &mut self.hosts {
            assert!(host.0.try_wait().expect("host status").is_none());
        }
    }
}

#[test]
fn executable_mismatch_recovers_without_signaling_unrelated_processes() {
    let mut fixture = LiveRecovery::new();
    for role in ["vm", "virtiofsd"] {
        let device = fixture.proof[role]["executable"]["device"].as_u64().expect("device");
        fixture.proof[role]["executable"]["device"] = (device ^ 1).into();
    }
    let residue =
        agents::microvm::linux::recover_session(&session_id(), &fixture.proof.to_string())
            .expect("recovery");
    fixture.assert_hosts_live();
    assert!(residue.is_empty());
    assert!(!fixture.directory.exists());
}

#[test]
fn renamed_unlinked_and_replaced_executable_keeps_matching_process_live() {
    let mut fixture = LiveRecovery::new();
    let renamed = fixture._root.path().join("renamed-host");
    std::fs::rename(&fixture.executable, &renamed).expect("rename executable");
    assert!(!exited(&fixture.proof["vm"]));
    std::fs::remove_file(&renamed).expect("unlink executable");
    assert!(!exited(&fixture.proof["vm"]));
    std::fs::copy(OTHER_EXECUTABLE, &fixture.executable).expect("replacement executable");
    assert!(!exited(&fixture.proof["vm"]));
    fixture.assert_hosts_live();
}
