#![cfg(unix)]

use crate::common::{self, assert_failure, create_contained_branch, json_in};
use agents::SystemLeaseClock;
use daemon_binding::DaemonReadBinding;
use gitvane_cli::reply::EXIT_UNAVAILABLE;
use providers_remote::{AuthSecret, RemoteServer, TransportLimits};
use serde_json::Value;
use shared_types::remote_protocol::{ProtocolText, RemoteIncarnationId};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixListener;
use workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const BRANCHES: [&str; 3] = ["lease-topic-a", "lease-topic-b", "lease-topic-c"];
const MINIMUM_BRANCH_POPULATION: usize = 3;
const PRIVATE_MODE: u32 = 0o700;
const UNTRUSTED_MODE: u32 = 0o755;
const SECRET: [u8; 32] = [91; 32];
const LABEL: &str = "Hygiene lease fixture";
const INCARNATION: &str = "hygiene-lease-fixture";
const VERSION: &str = "fixture";
const OWNER: &str = "daemon-lease-owner";
const TASK: &str = "daemon-lease-task";
const LEASE_TTL: Duration = Duration::from_secs(600);
const GUI_PROCESS_TEXT: &str = "GitVane GUI process";
const NOT_PRIVATE_TEXT: &str = "not private";
const IN_USE_SKIP: &str = "inUse";
const FRESH_GRACE_OFF: &str = "0s";
const DAEMON_SOCKET_NAME: &str = "gitvane.sock";
const RUNTIME_BASE_ENV: &str = "GITVANE_DAEMON_RUNTIME_BASE";
const RUNTIME_DIRECTORY_ENV: &str = "GITVANE_DAEMON_RUNTIME_DIR";
const DATA_DIRECTORY_ENV: &str = "GITVANE_DATA_DIR";
const SOCKET_BASENAME: &str = "conflict-agent-host.sock";

struct Landed {
    fixture: common::Fixture,
    worktrees: Vec<PathBuf>,
}

fn landed() -> Landed {
    assert!(BRANCHES.len() >= MINIMUM_BRANCH_POPULATION);
    let fixture = common::repository();
    let mut worktrees = Vec::new();
    for name in BRANCHES {
        create_contained_branch(&fixture, name);
        let path = fixture.temp.path().join(name);
        let (exit, reply) =
            json_in(&fixture.path, ["worktree", "add", path.to_str().unwrap(), "--branch", name]);
        assert_eq!(exit, 0, "{reply}");
        worktrees.push(path);
    }
    assert_eq!(worktrees.len(), BRANCHES.len());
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
    assert!(!worktrees.is_empty());
    for worktree in worktrees {
        assert!(worktree.exists(), "{}", worktree.display());
    }
}

#[test]
fn stale_gui_owner_record_is_reclaimed_and_every_landed_worktree_is_cleaned() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "gui-data", PRIVATE_MODE);
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");
    let socket = data_dir.join(SOCKET_BASENAME);
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(std::os::unix::fs::FileTypeExt::is_socket(
        &std::fs::symlink_metadata(&socket).unwrap().file_type()
    ));

    let (exit, reply) = run(hygiene_command(&landed.fixture.path, &data_dir, &missing_base, None));

    assert_eq!(exit, 0, "{reply}");
    assert!(reply["result"].get("leaseError").is_none(), "{reply}");
    let removed = removed_branches(&reply);
    assert!(removed.len() >= MINIMUM_BRANCH_POPULATION, "{reply}");
    assert_eq!(removed.len(), BRANCHES.len(), "{reply}");
    for worktree in &landed.worktrees {
        assert!(!worktree.exists(), "{}", worktree.display());
    }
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
    assert_eq!(removed.len(), BRANCHES.len(), "{reply}");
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
    assert_eq!(landed.worktrees.len(), BRANCHES.len());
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

    assert_ne!(exit, 0, "{reply}");
    assert_eq!(reply["status"], "failure", "{reply}");
    assert!(reply.get("result").is_none(), "{reply}");
    assert!(!reply["message"].as_str().unwrap().contains(GUI_PROCESS_TEXT));
    assert_all_present(&landed.worktrees);
    assert_eq!(landed.worktrees.len(), BRANCHES.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_owned_registry_protects_a_leased_worktree_and_cleans_the_rest() {
    let landed = landed();
    let data_dir = directory(landed.fixture.temp.path(), "daemon-gui-data", PRIVATE_MODE);
    let missing_base = landed.fixture.temp.path().join("missing-runtime-base");
    let runtime = directory(landed.fixture.temp.path(), "live-daemon", PRIVATE_MODE);
    std::fs::write(runtime.join("token"), SECRET).unwrap();

    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&landed.fixture.path).unwrap(),
            &landed.fixture.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let leases = Arc::new(
        agents::LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .unwrap(),
    );
    let leased_index = 0;
    let leased_path = landed.worktrees[leased_index].canonicalize().unwrap();
    let session = leases.open_session(OWNER).unwrap();
    let worktree = LeaseMutationAdmission::new(Arc::clone(&scope), Arc::clone(&leases))
        .admit_worktree(Arc::new(scope.admit(&leased_path).unwrap()))
        .unwrap();
    let held = leases.acquire(&session, &worktree, TASK, LEASE_TTL).unwrap();

    let admission = Arc::new(scope.admit(&landed.fixture.path).unwrap());
    let binding = DaemonReadBinding::with_repositories(
        Arc::clone(&scope),
        GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        Arc::clone(&leases),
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

    let repository = landed.fixture.path.clone();
    let command_runtime = runtime.clone();
    let (exit, reply) = tokio::task::spawn_blocking(move || {
        run(hygiene_command(&repository, &data_dir, &missing_base, Some(&command_runtime)))
    })
    .await
    .unwrap();
    serving.abort();

    assert_eq!(exit, 0, "{reply}");
    let removed = removed_branches(&reply);
    assert!(removed.len() >= BRANCHES.len() - 1, "{reply}");
    assert_eq!(removed.len(), BRANCHES.len() - 1, "{reply}");
    assert!(!removed.iter().any(|name| name == BRANCHES[leased_index]), "{reply}");
    let skipped = reply["result"]["skipped"].as_array().unwrap();
    assert!(
        skipped.iter().any(|skip| skip["branchName"] == BRANCHES[leased_index]
            && skip["skipReason"] == IN_USE_SKIP),
        "{reply}"
    );
    assert!(leased_path.exists());
    for (index, worktree) in landed.worktrees.iter().enumerate() {
        assert_eq!(worktree.exists(), index == leased_index, "{}", worktree.display());
    }
    drop(held);
}
