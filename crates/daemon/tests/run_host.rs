#![cfg(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64")))]

use gitvane_core::run_host::{self, RunHost};
use sha2::{Digest, Sha256};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
    RunState,
};
use shared_types::daemon_artifact::{
    DAEMON_ARTIFACT_FILENAME, DAEMON_ARTIFACT_SCHEMA_VERSION, DaemonArtifactTarget,
};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::net::UnixStream;
use workspace_runtime::agent_run_remote::AgentRunOperation;
use workspace_runtime::daemon_runtime::{SOCKET_NAME, run_host_directory};

const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(20);
const TASK_REF: &str = "run-host-fixture";
const SHELL_SCRIPT: &str = "trap 'exit 0' TERM; while :; do /bin/sleep 1; done";

fn target() -> DaemonArtifactTarget {
    if cfg!(target_os = "macos") {
        DaemonArtifactTarget::Aarch64AppleDarwin
    } else if cfg!(target_arch = "aarch64") {
        DaemonArtifactTarget::Aarch64UnknownLinuxMusl
    } else {
        DaemonArtifactTarget::X86_64UnknownLinuxMusl
    }
}

fn install_daemon(resources: &Path) {
    let bundle = resources.join("daemon-bundles").join(target().as_str());
    std::fs::create_dir_all(&bundle).unwrap();
    let binary = std::fs::read(env!("CARGO_BIN_EXE_gitvane-daemon")).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_gitvane-daemon"), bundle.join(DAEMON_ARTIFACT_FILENAME))
        .unwrap();
    let manifest = serde_json::json!({
        "schemaVersion": DAEMON_ARTIFACT_SCHEMA_VERSION,
        "product": DAEMON_ARTIFACT_FILENAME,
        "binaryVersion": env!("CARGO_PKG_VERSION"),
        "protocolVersion": REMOTE_PROTOCOL_VERSION,
        "target": target(),
        "byteLength": binary.len(),
        "sha256": format!("{:x}", Sha256::digest(&binary)),
    });
    std::fs::write(bundle.join("manifest.json"), manifest.to_string()).unwrap();
}

fn repository_with_linked_worktree(root: &Path) -> (PathBuf, PathBuf) {
    let repository = git2::Repository::init(root.join("repository")).unwrap();
    let tree = repository.index().unwrap().write_tree().unwrap();
    let tree = repository.find_tree(tree).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "Fixture", &tree, &[]).unwrap();
    let linked = root.join("linked");
    repository.worktree("linked", &linked, None).unwrap();
    (repository.commondir().canonicalize().unwrap(), linked)
}

fn allow_local_tasks(data: &Path) {
    let store = store::open_app_sql_store(data).unwrap();
    store::put_local_task_launch_override(
        &store,
        &store::LocalTaskLaunchOverride {
            program: PathBuf::from("/bin/sh"),
            arguments: vec!["-c".to_owned(), SHELL_SCRIPT.to_owned()],
            environment_allowlist: Vec::new(),
            guest_program: None,
            guest_arguments: Vec::new(),
            guest_environment_names: Vec::new(),
        },
    )
    .unwrap();
}

fn set_environment(name: &str, value: impl AsRef<OsStr>) {
    unsafe { std::env::set_var(name, value) };
}

async fn wait_for(host: &RunHost, run_id: AgentRunId, state: RunState) -> AgentRun {
    tokio::time::timeout(DEADLINE, async {
        loop {
            let run = host.control(AgentRunOperation::Show { run_id }).await.unwrap();
            if run.state == state {
                return run;
            }
            assert!(run.failure.is_none(), "{run:?}");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap()
}

#[test]
fn a_run_started_from_a_linked_worktree_outlives_its_client_and_is_stopped_by_another() {
    let root = tempfile::Builder::new().prefix("gvh").tempdir_in("/tmp").unwrap();
    let root = root.path().canonicalize().unwrap();
    let (common, linked) = repository_with_linked_worktree(&root);
    install_daemon(&root.join("resources"));
    allow_local_tasks(&root.join("data"));
    set_environment("HOME", &root);
    set_environment("GITVANE_RESOURCE_DIR", root.join("resources"));
    set_environment("GITVANE_DATA_DIR", root.join("data"));
    set_environment("GITVANE_DAEMON_RUNTIME_BASE", root.join("run"));
    set_environment("GITVANE_TEST_DIRECT_AGENT_RUNNER", "1");
    set_environment("GITVANE_AGENT_LOCAL_TASK_REFS", serde_json::json!([TASK_REF]).to_string());
    unsafe { std::env::remove_var("SSH_AUTH_SOCK") };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        assert!(run_host::connect(&common).await.unwrap().is_none());
        let starter = run_host::ensure(&common).await.unwrap().unwrap();
        let run_id = AgentRunId::generate().unwrap();
        let request = AgentRunRequest::new(
            run_id,
            linked.to_str().unwrap().to_owned(),
            RunKind::LocalTask,
            TASK_REF.to_owned(),
            IsolationClass::DirectProcess,
            AgentRunInput::new(BoundedText::new("Wait".to_owned()).unwrap(), Vec::new()).unwrap(),
        )
        .unwrap();
        starter.control(AgentRunOperation::Start(Box::new(request))).await.unwrap();
        wait_for(&starter, run_id, RunState::Running).await;
        drop(starter);

        let other = run_host::connect(&common).await.unwrap().unwrap();
        let running = wait_for(&other, run_id, RunState::Running).await;
        let cancel =
            AgentRunOperation::Cancel { run_id, revision: running.revision, expected_fence: None };
        other.control(cancel).await.unwrap();
        wait_for(&other, run_id, RunState::Cancelled).await;
        drop(other);

        let runtime = run_host_directory(&common);
        let socket = UnixStream::connect(runtime.join(SOCKET_NAME)).await.unwrap();
        let pid = socket.peer_cred().unwrap().pid().unwrap();
        let pid = rustix::process::Pid::from_raw(pid).unwrap();
        drop(socket);
        rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
        tokio::time::timeout(DEADLINE, async {
            while runtime.exists() {
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap();
    });
}
