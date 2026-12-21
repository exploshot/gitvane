#![cfg(unix)]

use crate::common::{self, assert_failure, create_contained_branch, json_in};
use agents::{LeaseClock, LeaseStatus};
use daemon_binding::DaemonReadBinding;
use gitvane_cli::reply::{EXIT_BUSY, EXIT_PARTIAL_BUSY, EXIT_UNAVAILABLE};
use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use serde_json::Value;
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RpcRequest, ServerWelcome,
};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::net::UnixListener;
use workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY;
use workspace_runtime::branch_hygiene::{BranchCleanupDecision, BranchCleanupPreparation};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices};
use workspace_runtime::repository_lease_admin::hold_repository_lease;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const BRANCHES: [&str; 3] = ["lease-topic-a", "lease-topic-b", "lease-topic-c"];
const MINIMUM_BRANCH_POPULATION: usize = 2;
const PRIVATE_MODE: u32 = 0o700;
const UNTRUSTED_MODE: u32 = 0o755;
const SECRET: [u8; 32] = [91; 32];
const INVALID_SECRET: &[u8] = b"invalid";
const LABEL: &str = "Hygiene lease fixture";
const INCARNATION: &str = "hygiene-lease-fixture";
const VERSION: &str = "fixture";
const OWNER: &str = "daemon-lease-owner";
const TASK: &str = "daemon-lease-task";
const LEASE_TTL: Duration = Duration::from_secs(600);
const GUI_PROCESS_TEXT: &str = "GitVane GUI process";
const NOT_PRIVATE_TEXT: &str = "not private";
const IN_USE_SKIP: &str = "inUse";
const BUSY_SKIP: &str = "busy";
const BASE_SKIP: &str = "base";
const PAIR_BRANCHES: [&str; 2] = [BRANCHES[0], BRANCHES[1]];
const LEASED_INDEX: usize = 0;
const IDLE_INDEX: usize = 1;
const SINGLE_BRANCH: [&str; 1] = [BRANCHES[0]];
const FRESH_GRACE_OFF: &str = "0s";
const DAEMON_SOCKET_NAME: &str = "gitvane.sock";
const RUNTIME_BASE_ENV: &str = "GITVANE_DAEMON_RUNTIME_BASE";
const RUNTIME_DIRECTORY_ENV: &str = "GITVANE_DAEMON_RUNTIME_DIR";
const DATA_DIRECTORY_ENV: &str = "GITVANE_DATA_DIR";
const SOCKET_BASENAME: &str = "conflict-agent-host.sock";
const OWNER_MARKER_BASENAME: &str = "conflict-agent-host.active";
const HOST_ALIVE_RESPONSE: &[u8] = br#"{"status":"alive"}"#;

#[derive(Default)]
struct TestLeaseClock(AtomicU64);

impl TestLeaseClock {
    fn set(&self, seconds: u64) {
        self.0.store(seconds, Ordering::SeqCst);
    }
}

impl LeaseClock for TestLeaseClock {
    fn now(&self) -> agents::LeaseResult<Duration> {
        Ok(Duration::from_secs(self.0.load(Ordering::SeqCst)))
    }
}

struct Landed {
    fixture: common::Fixture,
    worktrees: Vec<PathBuf>,
}

fn landed() -> Landed {
    landed_branches(&BRANCHES)
}

fn landed_branches(branches: &[&str]) -> Landed {
    let fixture = common::repository();
    let mut worktrees = Vec::new();
    for name in branches {
        create_contained_branch(&fixture, name);
        let path = fixture.temp.path().join(name);
        let (exit, reply) =
            json_in(&fixture.path, ["worktree", "add", path.to_str().unwrap(), "--branch", name]);
        assert_eq!(exit, 0, "{reply}");
        worktrees.push(path);
    }
    assert!(!worktrees.is_empty());
    assert_eq!(worktrees.len(), branches.len());
    Landed { fixture, worktrees }
}

fn directory(parent: &Path, name: &str, mode: u32) -> PathBuf {
    let path = parent.join(name);
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path
}

fn hygiene_command(
    repository: &Path,
    data_dir: &Path,
    runtime_base: &Path,
    daemon: Option<&Path>,
) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command
        .env(DATA_DIRECTORY_ENV, data_dir)
        .env(RUNTIME_BASE_ENV, runtime_base)
        .env_remove(RUNTIME_DIRECTORY_ENV);
    if let Some(runtime) = daemon {
        command.arg("--daemon").arg(runtime);
    }
    command.arg("--repo").arg(repository).args([
        "--json",
        "branch",
        "hygiene",
        "--cleanup",
        "--fresh-grace",
        FRESH_GRACE_OFF,
    ]);
    command
}

fn remote_hygiene_command(runtime: &Path, data_dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command
        .env(DATA_DIRECTORY_ENV, data_dir)
        .arg("--remote")
        .arg(runtime)
        .arg("--grant")
        .arg(LABEL)
        .args(["--json", "branch", "hygiene", "--cleanup", "--fresh-grace", FRESH_GRACE_OFF]);
    command
}

fn daemon_hygiene_command(
    remote: bool,
    discovered: bool,
    repository: &Path,
    data_dir: &Path,
    runtime_base: &Path,
    runtime: &Path,
    dry_run: bool,
) -> Command {
    let mut command = if remote {
        remote_hygiene_command(runtime, data_dir)
    } else {
        hygiene_command(repository, data_dir, runtime_base, (!discovered).then_some(runtime))
    };
    if dry_run {
        command.arg("--dry-run");
    }
    command
}

fn run(mut command: Command) -> (i32, Value) {
    let output = command.output().unwrap();
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

fn removed_branches(reply: &Value) -> Vec<String> {
    reply["result"]["removed"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|change| change["kind"] == "branch")
        .map(|change| change["branchName"].as_str().unwrap().to_owned())
        .collect()
}

fn assert_all_present(worktrees: &[PathBuf]) {
    assert!(worktrees.len() >= MINIMUM_BRANCH_POPULATION);
    for worktree in worktrees {
        assert!(worktree.exists(), "{}", worktree.display());
    }
}

fn assert_no_branches_cleaned(landed: &Landed) {
    let remaining = BRANCHES
        .iter()
        .filter(|name| landed.fixture.repo.find_branch(name, git2::BranchType::Local).is_ok())
        .count();
    assert!(remaining >= MINIMUM_BRANCH_POPULATION);
    assert_eq!(remaining, landed.worktrees.len());
    assert_eq!(landed.worktrees.len() - remaining, 0);
}

#[test]
fn stale_gui_owner_record_fails_closed_with_a_typed_stale_owner() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "gui-data", PRIVATE_MODE);
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");
    let socket = data_dir.join(SOCKET_BASENAME);
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(std::os::unix::fs::FileTypeExt::is_socket(
        &std::fs::symlink_metadata(&socket).unwrap().file_type()
    ));

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, None));

    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "agent_lease_owner_stale", "unavailable");
    assert!(reply.get("result").is_none(), "{reply}");
    assert!(!reply["message"].as_str().unwrap().contains(GUI_PROCESS_TEXT));
    assert_all_present(&landed.worktrees);
    assert_no_branches_cleaned(&landed);
}

#[test]
fn missing_gui_socket_with_owner_marker_fails_closed() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "missing-gui-socket", PRIVATE_MODE);
    std::fs::write(data_dir.join(OWNER_MARKER_BASENAME), b"").unwrap();
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, None));

    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "agent_lease_owner_stale", "unavailable");
    assert!(reply.get("result").is_none(), "{reply}");
    assert_all_present(&landed.worktrees);
}

const ACCEPT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(20);
const ACCEPT_POLL: std::time::Duration = std::time::Duration::from_millis(10);

fn accept_within_deadline(
    listener: &std::os::unix::net::UnixListener,
) -> std::os::unix::net::UnixStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = std::time::Instant::now() + ACCEPT_DEADLINE;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(std::time::Instant::now() < deadline, "host was never contacted");
                std::thread::sleep(ACCEPT_POLL);
            }
            Err(error) => panic!("{error}"),
        }
    }
}

fn marker_for_dead_process() -> String {
    let mut child = Command::new("/bin/sleep")
        .arg("60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let identity = agents::process_identity_json_for_test(child.id());
    child.kill().unwrap();
    child.wait().unwrap();
    identity.unwrap()
}

fn marker_with_reused_pid() -> String {
    let mut identity: Value =
        serde_json::from_str(&agents::process_identity_json_for_test(std::process::id()).unwrap())
            .unwrap();
    let start = identity["start_time"].as_u64().unwrap();
    identity["start_time"] = Value::from(start + 1);
    identity.to_string()
}

fn reclaim_run(owner_marker: &[u8]) -> (Landed, PathBuf, Value, i32) {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "gui-data", PRIVATE_MODE);
    std::fs::write(data_dir.join(OWNER_MARKER_BASENAME), owner_marker).unwrap();
    let socket = data_dir.join(SOCKET_BASENAME);
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(socket.exists());
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");
    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, None));
    (landed, data_dir, reply, exit)
}

fn assert_reclaimed(owner_marker: &str) {
    let (landed, data_dir, reply, exit) = reclaim_run(owner_marker.as_bytes());
    assert_eq!(exit, 0, "{reply}");
    assert!(!data_dir.join(OWNER_MARKER_BASENAME).exists());
    assert!(!data_dir.join(SOCKET_BASENAME).exists());
    let removed = removed_branches(&reply);
    assert!(removed.len() >= MINIMUM_BRANCH_POPULATION, "{reply}");
    assert_eq!(removed.len(), landed.worktrees.len(), "{reply}");
}

#[test]
fn dead_owner_pid_marker_is_reclaimed_and_cleanup_proceeds() {
    assert_reclaimed(&marker_for_dead_process());
}

#[test]
fn dead_owner_marker_without_socket_is_reclaimed() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "gui-data", PRIVATE_MODE);
    std::fs::write(data_dir.join(OWNER_MARKER_BASENAME), marker_for_dead_process()).unwrap();
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, None));

    assert_eq!(exit, 0, "{reply}");
    assert!(!data_dir.join(OWNER_MARKER_BASENAME).exists());
    assert_eq!(removed_branches(&reply).len(), landed.worktrees.len(), "{reply}");
}

#[test]
fn reused_owner_pid_with_different_start_time_is_reclaimed() {
    assert_reclaimed(&marker_with_reused_pid());
}

#[test]
fn live_owner_with_refused_connection_fails_closed() {
    let live = agents::current_process_identity_json().unwrap();
    let (landed, data_dir, reply, exit) = reclaim_run(live.as_bytes());
    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "agent_lease_owner_stale", "unavailable");
    assert!(data_dir.join(OWNER_MARKER_BASENAME).is_file());
    assert_all_present(&landed.worktrees);
}

#[test]
fn empty_legacy_owner_marker_with_refused_connection_fails_closed() {
    let (landed, data_dir, reply, exit) = reclaim_run(b"");
    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "agent_lease_owner_stale", "unavailable");
    assert!(data_dir.join(OWNER_MARKER_BASENAME).is_file());
    assert_all_present(&landed.worktrees);
}

#[test]
fn gui_host_disappearing_after_discovery_is_stale() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "vanishing-gui-host", PRIVATE_MODE);
    std::fs::write(
        data_dir.join(OWNER_MARKER_BASENAME),
        agents::process_identity_json_for_test(std::process::id()).unwrap(),
    )
    .unwrap();
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");
    let socket = data_dir.join(SOCKET_BASENAME);
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let serving = std::thread::spawn(move || {
        let mut stream = accept_within_deadline(&listener);
        drop(listener);
        let mut request = Vec::new();
        stream.read_to_end(&mut request).unwrap();
        let request: Value = serde_json::from_slice(&request).unwrap();
        assert_eq!(request["method"], "ping");
        std::fs::remove_file(socket).unwrap();
        stream.write_all(HOST_ALIVE_RESPONSE).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
    });

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, None));
    serving.join().unwrap();

    assert!(!data_dir.join(SOCKET_BASENAME).exists());
    assert!(data_dir.join(OWNER_MARKER_BASENAME).is_file());
    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "agent_lease_owner_stale", "unavailable");
    assert!(reply.get("result").is_none(), "{reply}");
    assert!(!reply["message"].as_str().unwrap().contains(GUI_PROCESS_TEXT));
    assert_all_present(&landed.worktrees);
    assert_no_branches_cleaned(&landed);
}

#[test]
fn missing_gui_owner_and_no_daemon_leave_no_lease_to_protect_and_cleanup_proceeds() {
    let landed = landed();
    let data_dir = landed.fixture.temp.path().join("absent-gui-data");
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, None));

    assert_eq!(exit, 0, "{reply}");
    let removed = removed_branches(&reply);
    assert!(removed.len() >= MINIMUM_BRANCH_POPULATION, "{reply}");
    assert_eq!(removed.len(), landed.worktrees.len(), "{reply}");
}

#[test]
fn untrusted_lease_registry_directory_fails_closed_with_a_typed_non_zero_exit() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "open-gui-data", UNTRUSTED_MODE);
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, None));

    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "process_state_unavailable", "unavailable");
    let message = reply["message"].as_str().unwrap();
    assert!(message.contains(NOT_PRIVATE_TEXT), "{message}");
    assert!(!message.contains(GUI_PROCESS_TEXT), "{message}");
    assert_all_present(&landed.worktrees);
    assert!(landed.worktrees.len() >= MINIMUM_BRANCH_POPULATION);
}

#[test]
fn malformed_gui_ping_fails_closed_without_removing_anything() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "malformed-gui-data", PRIVATE_MODE);
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");
    let listener = std::os::unix::net::UnixListener::bind(data_dir.join(SOCKET_BASENAME)).unwrap();
    let serving = std::thread::spawn(move || {
        let mut stream = accept_within_deadline(&listener);
        let mut request = Vec::new();
        stream.read_to_end(&mut request).unwrap();
        assert!(!request.is_empty());
        stream.write_all(b"invalid-host-response").unwrap();
    });

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, None));
    serving.join().unwrap();

    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "process_state_unavailable", "unavailable");
    assert!(reply["message"].as_str().unwrap().contains("did not answer"), "{reply}");
    assert_all_present(&landed.worktrees);
}

#[test]
fn untrusted_discovered_daemon_runtime_fails_closed() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "daemon-data", PRIVATE_MODE);
    let runtime_base = directory(landed.fixture.temp.path(), "runtime-base", PRIVATE_MODE);
    let _runtime = directory(&runtime_base, "gv-untrusted", UNTRUSTED_MODE);

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &runtime_base, None));

    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "process_state_unavailable", "unavailable");
    assert_all_present(&landed.worktrees);
}

#[test]
fn invalid_discovered_daemon_token_fails_closed() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "token-data", PRIVATE_MODE);
    let runtime_base = directory(landed.fixture.temp.path(), "token-runtime-base", PRIVATE_MODE);
    let runtime = directory(&runtime_base, "gv-invalid-token", PRIVATE_MODE);
    let _listener =
        std::os::unix::net::UnixListener::bind(runtime.join(DAEMON_SOCKET_NAME)).unwrap();
    std::fs::write(runtime.join("token"), INVALID_SECRET).unwrap();

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &runtime_base, None));

    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
    assert_all_present(&landed.worktrees);
}

#[test]
fn dead_daemon_owner_fails_closed_without_removing_anything() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "dead-owner-data", PRIVATE_MODE);
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");
    let runtime = directory(landed.fixture.temp.path(), "dead-daemon", PRIVATE_MODE);
    std::fs::write(runtime.join("token"), SECRET).unwrap();
    drop(std::os::unix::net::UnixListener::bind(runtime.join(DAEMON_SOCKET_NAME)).unwrap());

    let (exit, reply) =
        run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, Some(&runtime)));

    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "agent_lease_owner_stale", "unavailable");
    assert!(reply.get("result").is_none(), "{reply}");
    assert!(!reply["message"].as_str().unwrap().contains(GUI_PROCESS_TEXT));
    assert_all_present(&landed.worktrees);
    assert_no_branches_cleaned(&landed);
}

struct PairRun {
    landed: Landed,
    exit: i32,
    reply: Value,
    leased_path: PathBuf,
    durable: workspace_runtime::repository_lease_admin::RepositoryLeaseHold,
}

fn run_pair_with_one_leased() -> PairRun {
    run_with_first_leased(&PAIR_BRANCHES)
}

fn run_with_first_leased(branches: &[&str]) -> PairRun {
    let landed = landed_branches(branches);
    let data_dir = directory(landed.fixture.temp.path(), "busy-gui-data", PRIVATE_MODE);
    let runtime_base = directory(landed.fixture.temp.path(), "busy-runtime-base", PRIVATE_MODE);
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&landed.fixture.path).unwrap(),
            &landed.fixture.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let leased_path = landed.worktrees[LEASED_INDEX].canonicalize().unwrap();
    let durable = hold_repository_lease(
        Arc::clone(&scope),
        Arc::new(scope.admit(&leased_path).unwrap()),
        OWNER,
        TASK,
    )
    .unwrap();

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &runtime_base, None));

    PairRun { landed, exit, reply, leased_path, durable }
}

#[test]
fn leased_worktree_is_skipped_busy_by_its_own_path_while_the_idle_one_is_removed() {
    let PairRun { landed, exit, reply, leased_path, durable } = run_pair_with_one_leased();
    let leased_index = LEASED_INDEX;
    let idle_index = IDLE_INDEX;
    let counts = &reply["result"]["counts"];
    let skipped = reply["result"]["skipped"].as_array().unwrap();
    let pair_skips: Vec<&Value> = skipped
        .iter()
        .filter(|skip| PAIR_BRANCHES.contains(&skip["branchName"].as_str().unwrap()))
        .collect();
    let base_skips = skipped.iter().filter(|skip| skip["skipReason"] == BASE_SKIP).count();
    let removed = removed_branches(&reply);
    let pair_removed: Vec<&str> =
        removed.iter().map(String::as_str).filter(|name| PAIR_BRANCHES.contains(name)).collect();
    let evaluated = pair_removed.len() + pair_skips.len();
    assert!(evaluated >= MINIMUM_BRANCH_POPULATION, "{reply}");
    assert_eq!(evaluated, PAIR_BRANCHES.len(), "{reply}");
    assert_eq!(pair_removed, [PAIR_BRANCHES[idle_index]], "{reply}");
    assert_eq!(pair_skips.len(), 1, "{reply}");
    assert_eq!(pair_skips[0]["branchName"], PAIR_BRANCHES[leased_index], "{reply}");
    assert_eq!(pair_skips[0]["skipReason"], BUSY_SKIP, "{reply}");
    let reported = Path::new(pair_skips[0]["worktreePath"].as_str().unwrap());
    assert_eq!(reported.canonicalize().unwrap(), leased_path, "{reply}");
    assert_eq!(base_skips, 1, "{reply}");
    assert_eq!(skipped.len(), pair_skips.len() + base_skips, "{reply}");
    assert_eq!(counts["removed"], removed.len(), "{reply}");
    assert_eq!(counts["skipped"], skipped.len(), "{reply}");
    assert_eq!(counts["failed"], 0, "{reply}");
    assert!(reply["result"]["failures"].as_array().unwrap().is_empty(), "{reply}");
    assert_eq!(exit, i32::from(EXIT_PARTIAL_BUSY), "{reply}");
    assert_ne!(exit, i32::from(EXIT_BUSY), "{reply}");
    assert!(landed.worktrees[leased_index].exists());
    assert!(
        landed
            .fixture
            .repo
            .find_branch(PAIR_BRANCHES[leased_index], git2::BranchType::Local)
            .is_ok()
    );
    assert!(!landed.worktrees[idle_index].exists());
    assert!(
        landed
            .fixture
            .repo
            .find_branch(PAIR_BRANCHES[idle_index], git2::BranchType::Local)
            .is_err()
    );
    durable.release().unwrap();
}

#[test]
fn hygiene_run_where_every_candidate_is_busy_exits_with_the_whole_run_busy_code() {
    let PairRun { landed, exit, reply, durable, .. } = run_with_first_leased(&SINGLE_BRANCH);
    let skipped_busy = reply["result"]["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|skip| skip["skipReason"] == BUSY_SKIP)
        .count();
    assert_eq!(landed.worktrees.len(), SINGLE_BRANCH.len());
    assert_eq!(skipped_busy, SINGLE_BRANCH.len(), "{reply}");
    assert!(removed_branches(&reply).is_empty(), "{reply}");
    assert_eq!(reply["result"]["counts"]["removed"], 0, "{reply}");
    assert_eq!(exit, i32::from(EXIT_BUSY), "{reply}");
    assert_ne!(exit, i32::from(EXIT_PARTIAL_BUSY), "{reply}");
    durable.release().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_owned_registry_cleans_unleased_worktrees_while_lease_is_held() {
    assert_daemon_owned_registry_cleanup(false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_hygiene_cleans_unleased_worktrees_while_lease_is_held() {
    assert_daemon_owned_registry_cleanup(true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn default_discovery_skips_dead_runtime_and_reaches_live_repository_owner() {
    assert_daemon_owned_registry_cleanup(false, true).await;
}

async fn assert_daemon_owned_registry_cleanup(remote: bool, discovered: bool) {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "daemon-gui-data", PRIVATE_MODE);
    let runtime_base = directory(landed.fixture.temp.path(), "runtime-base", PRIVATE_MODE);
    let runtime = if discovered {
        let stale = directory(&runtime_base, "gv-000-dead", PRIVATE_MODE);
        drop(std::os::unix::net::UnixListener::bind(stale.join(DAEMON_SOCKET_NAME)).unwrap());
        directory(&runtime_base, "gv-zzz-live", PRIVATE_MODE)
    } else {
        directory(landed.fixture.temp.path(), "live-daemon", PRIVATE_MODE)
    };
    std::fs::write(runtime.join("token"), SECRET).unwrap();

    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&landed.fixture.path).unwrap(),
            &landed.fixture.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let clock = Arc::new(TestLeaseClock::default());
    let leases = Arc::new(agents::LeaseService::new(DEFAULT_RUN_CAPACITY, clock.clone()).unwrap());
    let leased_index = 0;
    let leased_path = landed.worktrees[leased_index].canonicalize().unwrap();
    let session = leases.open_session(OWNER).unwrap();
    let worktree = LeaseMutationAdmission::new(Arc::clone(&scope), Arc::clone(&leases))
        .admit_worktree(Arc::new(scope.admit(&leased_path).unwrap()))
        .unwrap();
    let held = leases.acquire(&session, &worktree, TASK, LEASE_TTL).unwrap();
    let durable = hold_repository_lease(
        Arc::clone(&scope),
        Arc::new(scope.admit(&leased_path).unwrap()),
        OWNER,
        TASK,
    )
    .unwrap();

    let admission = Arc::new(scope.admit(&landed.fixture.path).unwrap());
    let binding = DaemonReadBinding::with_repositories(
        Arc::clone(&scope),
        GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        Arc::clone(&leases),
        std::env::temp_dir(),
        vec![(ProtocolText::try_from(LABEL.to_owned()).unwrap(), admission)],
    )
    .unwrap();
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(SECRET),
            RemoteIncarnationId::try_from(INCARNATION.to_owned()).unwrap(),
            ProtocolText::try_from(VERSION.to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let listener = UnixListener::bind(runtime.join(DAEMON_SOCKET_NAME)).unwrap();
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });

    let dry_command = daemon_hygiene_command(
        remote,
        discovered,
        &landed.fixture.path,
        &data_dir,
        &runtime_base,
        &runtime,
        true,
    );
    let (dry_exit, dry_reply) =
        tokio::task::spawn_blocking(move || run(dry_command)).await.unwrap();
    assert_eq!(dry_exit, 0, "{dry_reply}");
    let planned = dry_reply["result"]["planned"].as_array().unwrap();
    assert!(planned.len() >= MINIMUM_BRANCH_POPULATION, "{dry_reply}");
    assert_eq!(planned.len(), (landed.worktrees.len() - 1) * 2, "{dry_reply}");
    for (index, branch) in BRANCHES.iter().enumerate() {
        if index == leased_index {
            continue;
        }
        assert!(
            planned
                .iter()
                .any(|change| change["kind"] == "branch" && change["branchName"] == *branch),
            "{dry_reply}"
        );
    }
    assert!(!planned.iter().any(|change| change["branchName"] == BRANCHES[leased_index]));
    let skipped = dry_reply["result"]["skipped"].as_array().unwrap();
    assert!(
        skipped.iter().any(|skip| skip["branchName"] == BRANCHES[leased_index]
            && skip["skipReason"] == IN_USE_SKIP),
        "{dry_reply}"
    );
    assert_all_present(&landed.worktrees);

    let held_command = daemon_hygiene_command(
        remote,
        discovered,
        &landed.fixture.path,
        &data_dir,
        &runtime_base,
        &runtime,
        false,
    );
    let (held_exit, held_reply) =
        tokio::task::spawn_blocking(move || run(held_command)).await.unwrap();
    assert_eq!(held_exit, 0, "{held_reply}");
    let removed_while_held = removed_branches(&held_reply);
    assert!(removed_while_held.len() >= MINIMUM_BRANCH_POPULATION, "{held_reply}");
    assert_eq!(removed_while_held.len(), landed.worktrees.len() - 1, "{held_reply}");
    assert!(
        held_reply["result"]["skipped"].as_array().unwrap().iter().any(|skip| {
            skip["branchName"] == BRANCHES[leased_index] && skip["skipReason"] == IN_USE_SKIP
        }),
        "{held_reply}"
    );
    for (index, branch) in BRANCHES.iter().enumerate() {
        if index == leased_index {
            assert!(landed.worktrees[index].exists());
            assert!(landed.fixture.repo.find_branch(branch, git2::BranchType::Local).is_ok());
        } else {
            assert!(removed_while_held.iter().any(|name| name == branch), "{held_reply}");
            assert!(!landed.worktrees[index].exists());
            assert!(landed.fixture.repo.find_branch(branch, git2::BranchType::Local).is_err());
        }
    }

    drop(held);
    durable.release().unwrap();

    let closed = leases.acquire(&session, &worktree, TASK, LEASE_TTL).unwrap();
    drop(session);
    let closed_snapshot = leases.snapshot().unwrap();
    assert_eq!(closed_snapshot.len(), 1);
    assert_eq!(closed_snapshot[0].status, LeaseStatus::OwnerClosed);
    let closed_command = daemon_hygiene_command(
        remote,
        discovered,
        &landed.fixture.path,
        &data_dir,
        &runtime_base,
        &runtime,
        false,
    );
    let (closed_exit, closed_reply) =
        tokio::task::spawn_blocking(move || run(closed_command)).await.unwrap();
    assert_eq!(closed_exit, i32::from(EXIT_UNAVAILABLE), "{closed_reply}");
    assert_failure(&closed_reply, "agent_lease_owner_stale", "unavailable");
    assert!(closed_reply.get("result").is_none(), "{closed_reply}");
    assert!(landed.worktrees[leased_index].exists());
    drop(closed);
    assert_eq!(leases.snapshot().unwrap().len(), closed_snapshot.len() - 1);

    let expiring_session = leases.open_session(OWNER).unwrap();
    let expired = leases.acquire(&expiring_session, &worktree, TASK, LEASE_TTL).unwrap();
    clock.set(LEASE_TTL.as_secs());
    let expired_snapshot = leases.snapshot().unwrap();
    assert_eq!(expired_snapshot.len(), 1);
    assert_eq!(expired_snapshot[0].status, LeaseStatus::Expired);
    let expired_command = daemon_hygiene_command(
        remote,
        discovered,
        &landed.fixture.path,
        &data_dir,
        &runtime_base,
        &runtime,
        false,
    );
    let (expired_exit, expired_reply) =
        tokio::task::spawn_blocking(move || run(expired_command)).await.unwrap();
    assert_eq!(expired_exit, i32::from(EXIT_UNAVAILABLE), "{expired_reply}");
    assert_failure(&expired_reply, "agent_lease_owner_stale", "unavailable");
    assert!(expired_reply.get("result").is_none(), "{expired_reply}");
    assert!(landed.worktrees[leased_index].exists());
    drop(expired);

    let cleanup_command = daemon_hygiene_command(
        remote,
        discovered,
        &landed.fixture.path,
        &data_dir,
        &runtime_base,
        &runtime,
        false,
    );
    let (exit, reply) = tokio::task::spawn_blocking(move || run(cleanup_command)).await.unwrap();
    serving.abort();

    assert_eq!(exit, 0, "{reply}");
    let removed = removed_branches(&reply);
    assert!(!removed.is_empty(), "{reply}");
    assert_eq!(removed.len(), landed.worktrees.len() - removed_while_held.len(), "{reply}");
    assert_eq!(removed, vec![BRANCHES[leased_index].to_owned()], "{reply}");
    assert!(
        landed.fixture.repo.find_branch(BRANCHES[leased_index], git2::BranchType::Local).is_err()
    );
    for worktree in &landed.worktrees {
        assert!(!worktree.exists(), "{}", worktree.display());
    }
}

const REMOTE_CLEANUP_GRANT: &str = "remote-cleanup-grant";
const REMOTE_CLEANUP_HOST_GRANT: &str = "remote-cleanup-host-grant";
const REMOTE_CLEANUP_CAUSE: &str = "daemon cleanup rejected; complete cause retained";
const REMOTE_ONLY_DIRECTORY: &str = "daemon-only-repository";
const REMOTE_WORKTREE_DIRECTORY: &str = "daemon-worktrees";

struct RemoteCleanupHost {
    repository: String,
    preparation: BranchCleanupPreparation,
    branches: Vec<shared_types::BranchRef>,
    worktrees: Vec<shared_types::Worktree>,
    mutations: Arc<Mutex<Vec<String>>>,
}

impl ReadHandler for RemoteCleanupHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> shared_errors::Result<()> {
        Ok(())
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> shared_errors::Result<Option<RepositoryGrants>> {
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from(REMOTE_CLEANUP_HOST_GRANT.to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from(REMOTE_CLEANUP_GRANT.to_owned())?,
                label: ProtocolText::try_from(LABEL.to_owned())?,
                repository_path: self.repository.clone(),
            }],
        }))
    }

    fn resolve_grant(
        &self,
        request: &RpcRequest<Self::Operation>,
    ) -> shared_errors::Result<RemoteGrantId> {
        assert_eq!(request.grant_id.as_str(), REMOTE_CLEANUP_GRANT);
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        _: Cancellation,
    ) -> shared_errors::Result<Self::Output> {
        match request.params {
            RepositoryOperation::LeaseControl(LeaseControlOperation::ListRepository {}) => {
                Ok(RepositoryResult::LeaseControl(LeaseControlResult::Listed {
                    leases: Vec::<shared_types::AgentWorktreeLease>::new().try_into()?,
                }))
            }
            RepositoryOperation::Read(ReadOperation::PrepareBranchCleanup {
                base_ref,
                fresh_grace,
                include_ignored,
                leased_paths,
                ..
            }) => {
                assert_eq!(base_ref, "HEAD");
                assert_eq!(fresh_grace, workspace_runtime::branch_hygiene::DEFAULT_FRESH_GRACE);
                assert!(include_ignored);
                assert!(self.preparation.decisions.len() >= MINIMUM_BRANCH_POPULATION);
                assert!(leased_paths.is_empty());
                Ok(RepositoryResult::Read(ReadResult::PrepareBranchCleanup(
                    self.preparation.clone(),
                )))
            }
            RepositoryOperation::Read(ReadOperation::BranchHygiene { .. }) => Ok(
                RepositoryResult::Read(ReadResult::BranchHygiene(self.preparation.report.clone())),
            ),
            RepositoryOperation::Read(
                ReadOperation::Branches {} | ReadOperation::BranchRefs {},
            ) => Ok(RepositoryResult::Read(ReadResult::Branches(self.branches.clone()))),
            RepositoryOperation::Read(ReadOperation::Worktrees {}) => {
                Ok(RepositoryResult::Read(ReadResult::Worktrees(self.worktrees.clone())))
            }
            RepositoryOperation::Mutation(MutationOperation::CleanupBranch {
                candidate, ..
            }) => {
                self.mutations.lock().unwrap().push(candidate.branch_name.clone());
                assert_ne!(candidate.branch_name, BRANCHES[0]);
                if candidate.branch_name == BRANCHES[1] {
                    return Err(shared_errors::Error::BranchMutationRefused {
                        branch_name: candidate.branch_name,
                        detail: REMOTE_CLEANUP_CAUSE.to_owned(),
                    });
                }
                let entry = self
                    .preparation
                    .report
                    .entries
                    .iter()
                    .find(|entry| entry.branch_name == candidate.branch_name)
                    .unwrap();
                Ok(RepositoryResult::Mutation(MutationResult::CleanupBranch(
                    shared_types::MergeCleanup {
                        cleanup_recovery: Vec::new(),
                        branch_deleted: true,
                        worktree_removed: entry.worktree_path.clone(),
                        skipped_reason: None,
                    },
                )))
            }
            operation => panic!("unexpected cleanup operation: {operation:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_cleanup_uses_daemon_preparation_and_failure_presence() {
    for availability in [
        None,
        Some(shared_types::WorktreeUnavailableReason::Missing),
        Some(shared_types::WorktreeUnavailableReason::PermissionDenied),
        Some(shared_types::WorktreeUnavailableReason::InvalidRepository),
    ] {
        assert_remote_cleanup_uses_daemon_state(availability).await;
    }
}

async fn assert_remote_cleanup_uses_daemon_state(
    availability: Option<shared_types::WorktreeUnavailableReason>,
) {
    let landed = landed();
    let fixture = &landed.fixture;
    let root = fixture.path.to_str().unwrap();
    fixture
        .repo
        .config()
        .unwrap()
        .set_str(&format!("branch.{}.merge", BRANCHES[1]), &format!("refs/heads/{}", BRANCHES[0]))
        .unwrap();
    std::fs::write(fixture.repo.path().join("info/exclude"), ".DS_Store\n").unwrap();
    for worktree in &landed.worktrees {
        std::fs::write(worktree.join(".DS_Store"), "daemon ignored metadata").unwrap();
    }
    let mut preparation = workspace_runtime::branch_hygiene::prepare_cleanup(
        root,
        "HEAD",
        workspace_runtime::branch_hygiene::DEFAULT_STALE_AFTER_DAYS,
        true,
        Duration::ZERO,
        &Default::default(),
        false,
    )
    .unwrap();
    assert_eq!(preparation.decisions.len(), BRANCHES.len() + 1);
    assert_eq!(preparation.worktree_logical_bytes.len(), BRANCHES.len() - 1);
    assert!(preparation.measurement_errors.is_empty());
    let mut worktrees = git_engine::list_worktrees(root).unwrap();
    assert_eq!(worktrees.len(), landed.worktrees.len() + 1);
    let remote_root = fixture.temp.path().join(REMOTE_WORKTREE_DIRECTORY);
    let mut mapping = std::collections::HashMap::new();
    for (index, path) in landed.worktrees.iter().enumerate() {
        mapping.insert(
            path.to_str().unwrap().to_owned(),
            remote_root.join(BRANCHES[index]).to_str().unwrap().to_owned(),
        );
    }
    assert_eq!(mapping.len(), landed.worktrees.len());
    for entry in &mut preparation.report.entries {
        let remote = mapping.get(entry.worktree_path.as_ref().unwrap()).unwrap();
        entry.worktree_path = Some(remote.clone());
        entry.worktree_paths = vec![remote.clone()];
        entry.worktree.as_mut().unwrap().path = remote.clone();
        assert_eq!(entry.worktrees.len(), 1);
        entry.worktrees[0].path = remote.clone();
    }
    for decision in &mut preparation.decisions {
        if let BranchCleanupDecision::Remove { worktree_path: Some(path), .. } = decision {
            *path = mapping.get(path).unwrap().clone();
        }
    }
    preparation.worktree_logical_bytes = preparation
        .worktree_logical_bytes
        .into_iter()
        .map(|(path, bytes)| (mapping.get(&path).unwrap().clone(), bytes))
        .collect();
    for worktree in &mut worktrees {
        if let Some(remote) = mapping.get(&worktree.path) {
            worktree.path = remote.clone();
        }
        if worktree.branch_name.as_deref() == Some(BRANCHES[1]) {
            worktree.unavailable_reason = availability;
        }
    }
    if availability == Some(shared_types::WorktreeUnavailableReason::InvalidRepository) {
        worktrees.retain(|worktree| worktree.branch_name.as_deref() != Some(BRANCHES[1]));
    }
    let failed_path = remote_root.join(BRANCHES[1]);
    if availability.is_some() {
        std::fs::create_dir_all(&failed_path).unwrap();
    }
    assert_eq!(failed_path.exists(), availability.is_some());
    let removed_path = remote_root.join(BRANCHES[2]);
    std::fs::create_dir_all(&removed_path).unwrap();
    std::fs::write(removed_path.join("client-only"), "wrong host").unwrap();
    let removed_path = removed_path.to_str().unwrap().to_owned();
    let expected_bytes = preparation.worktree_logical_bytes[&removed_path];
    assert_ne!(
        expected_bytes,
        workspace_runtime::branch_hygiene::worktree_logical_bytes(Path::new(&removed_path))
            .unwrap()
    );
    let runtime = directory(fixture.temp.path(), "remote-cleanup-runtime", PRIVATE_MODE);
    let data_dir = directory(fixture.temp.path(), "remote-cleanup-data", PRIVATE_MODE);
    std::fs::write(runtime.join("token"), SECRET).unwrap();
    let repository = fixture.temp.path().join(REMOTE_ONLY_DIRECTORY);
    assert!(!repository.exists());
    let mutations = Arc::new(Mutex::new(Vec::new()));
    let server = RemoteServer::new(
        RemoteCleanupHost {
            repository: repository.to_str().unwrap().to_owned(),
            preparation,
            branches: git_engine::list_branches_with_checkpoint(root, &|| Ok(())).unwrap(),
            worktrees,
            mutations: Arc::clone(&mutations),
        },
        AuthSecret::from_bytes(SECRET),
        RemoteIncarnationId::try_from(INCARNATION.to_owned()).unwrap(),
        ProtocolText::try_from(VERSION.to_owned()).unwrap(),
        TransportLimits::default(),
    )
    .unwrap();
    let listener = UnixListener::bind(runtime.join(DAEMON_SOCKET_NAME)).unwrap();
    let serving = tokio::spawn(async move {
        for _ in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            server.serve_private_stream(stream).await.unwrap();
        }
    });
    for dry_run in [true, false] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
        command
            .env(DATA_DIRECTORY_ENV, &data_dir)
            .arg("--remote")
            .arg(&runtime)
            .arg("--grant")
            .arg(LABEL)
            .args(["--json", "branch", "hygiene", "--cleanup", "--include-ignored"]);
        if dry_run {
            command.arg("--dry-run");
        }
        let (exit, reply) = tokio::task::spawn_blocking(move || run(command)).await.unwrap();
        let result = &reply["result"];
        let skipped = result["skipped"].as_array().unwrap();
        assert_eq!(skipped.len(), 2, "{reply}");
        assert!(
            skipped
                .iter()
                .any(|entry| entry["branchName"] == BRANCHES[0]
                    && entry["code"] == "dependentWorktree"),
            "{reply}"
        );
        if dry_run {
            assert_eq!(exit, 0, "{reply}");
            assert_eq!(result["planned"].as_array().unwrap().len(), (BRANCHES.len() - 1) * 2);
            assert!(mutations.lock().unwrap().is_empty());
        } else {
            assert_ne!(exit, 0, "{reply}");
            let failures = result["failures"].as_array().unwrap();
            assert_eq!(failures.len(), 1, "{reply}");
            let failed = &failures[0];
            assert_eq!(failed["branchName"], BRANCHES[1]);
            assert_eq!(failed["branchPresent"], true);
            assert_eq!(
                failed["worktreeRegistered"],
                availability != Some(shared_types::WorktreeUnavailableReason::InvalidRepository)
            );
            let exists = match availability {
                None => Value::Bool(true),
                Some(shared_types::WorktreeUnavailableReason::Missing) => Value::Bool(false),
                Some(_) => Value::Null,
            };
            assert_eq!(failed["worktreeExists"], exists, "{reply}");
            assert!(failed["cause"].as_str().unwrap().contains(REMOTE_CLEANUP_CAUSE));
            let removed = result["removed"].as_array().unwrap();
            assert_eq!(removed.len(), 2);
            assert!(
                removed.iter().any(|change| change["worktreePath"] == removed_path
                    && change["logicalBytesEstimate"] == expected_bytes),
                "{reply}"
            );
            assert_eq!(*mutations.lock().unwrap(), BRANCHES[1..]);
        }
    }
    serving.await.unwrap();
}

#[test]
fn hygiene_preflight_separates_refusals_and_faults_and_continues() {
    for inject_fault in [false, true] {
        for json in [false, true] {
            let fixture = common::repository();
            let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
            let parent = fixture.repo.find_commit(fixture.head).unwrap();
            let mut builder = fixture.repo.treebuilder(Some(&parent.tree().unwrap())).unwrap();
            builder.insert("submodule", fixture.head, 0o160000).unwrap();
            let tree = fixture.repo.find_tree(builder.write().unwrap()).unwrap();
            fixture
                .repo
                .commit(Some("HEAD"), &signature, &signature, "submodule", &tree, &[&parent])
                .unwrap();
            let mut paths = Vec::new();
            for name in ["refused", "fault", "z-clean"] {
                create_contained_branch(&fixture, name);
                let branch = fixture.repo.find_branch(name, git2::BranchType::Local).unwrap();
                let path = fixture.temp.path().join(name);
                let mut options = git2::WorktreeAddOptions::new();
                options.reference(Some(branch.get()));
                fixture.repo.worktree(name, &path, Some(&options)).unwrap();
                paths.push(path);
            }
            assert_eq!(
                git_engine::list_worktrees(fixture.path.to_str().unwrap()).unwrap().len(),
                4
            );
            let refused = git2::Repository::open(&paths[0]).unwrap();
            let module =
                git2::Repository::init_bare(refused.path().join("modules/submodule")).unwrap();
            let empty =
                module.find_tree(module.treebuilder(None).unwrap().write().unwrap()).unwrap();
            module.commit(Some("HEAD"), &signature, &signature, "unpushed", &empty, &[]).unwrap();
            let fault = git2::Repository::open(&paths[1]).unwrap();
            std::fs::create_dir_all(fault.path().join("modules/submodule")).unwrap();
            if !inject_fault {
                fixture.repo.find_worktree("fault").unwrap().lock(Some("isolate refusal")).unwrap();
            }
            let data = directory(fixture.temp.path(), "preflight-data", PRIVATE_MODE);
            let runtime = fixture.temp.path().join("absent-runtime");
            let mut command = hygiene_command(&fixture.path, &data, &runtime, None);
            if !json {
                command = Command::new(env!("CARGO_BIN_EXE_gv"));
                command
                    .env(DATA_DIRECTORY_ENV, &data)
                    .env(RUNTIME_BASE_ENV, &runtime)
                    .env_remove(RUNTIME_DIRECTORY_ENV)
                    .arg("--repo")
                    .arg(&fixture.path)
                    .args(["branch", "hygiene", "--cleanup", "--fresh-grace", FRESH_GRACE_OFF]);
            }
            let output = command.output().unwrap();
            assert_eq!(
                output.status.code(),
                Some(if inject_fault { common::INTERNAL_EXIT } else { 0 }),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            if json {
                let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
                let result = &reply["result"];
                let skipped = result["skipped"].as_array().unwrap();
                assert!(skipped.len() >= 2, "{reply}");
                assert!(skipped.iter().any(|entry| entry["branchName"] == "refused" && entry["code"] == "refused"), "{reply}");
                let failures = result["failures"].as_array().unwrap();
                assert_eq!(failures.len(), usize::from(inject_fault), "{reply}");
                if inject_fault {
                    assert_eq!(failures[0]["branchName"], "fault");
                    assert_eq!(failures[0]["branchPresent"], true);
                    assert_eq!(failures[0]["worktreeRegistered"], true);
                    assert_eq!(failures[0]["worktreeExists"], true);
                }
                let removed = result["removed"].as_array().unwrap();
                assert_eq!(removed.len(), 2, "{reply}");
                assert!(removed.iter().any(|entry| entry["branchName"] == "z-clean"), "{reply}");
            } else {
                let text = String::from_utf8(output.stdout).unwrap();
                assert!(text.contains("refused"), "{text}");
                assert!(text.contains("z-clean"), "{text}");
                if inject_fault {
                    assert!(text.contains("Failed branch fault"), "{text}");
                }
            }
            for (name, path) in ["refused", "fault"].into_iter().zip(&paths) {
                assert!(path.is_dir());
                assert!(fixture.repo.find_branch(name, git2::BranchType::Local).is_ok());
                assert!(fixture.repo.find_worktree(name).is_ok());
            }
            assert!(!paths[2].exists());
            assert!(fixture.repo.find_branch("z-clean", git2::BranchType::Local).is_err());
            assert!(fixture.repo.find_worktree("z-clean").is_err());
        }
    }
}
