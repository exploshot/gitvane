#![cfg(unix)]

use crate::common;
use agents::{
    AgentRunFuture, AgentRunner, DirectProcessRunner, LeaseService, MicroVmBackendHandle,
    RunContext, RunHandle, RunnerExitEvidence, RunnerLiveness, RunnerStopReport, SystemLeaseClock,
};
use clap::Parser;
use daemon_binding::DaemonReadBinding;
use gitvane_cli::{Cli, commands};
use providers_remote::{AuthSecret, RemoteServer, TransportLimits};
use shared_errors::{Error, MicroVmSessionId, RemoteConnectError};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
    RunState,
};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::microvm::{GuestExit, SessionEvent, TeardownReport};
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
};
use shared_types::remote_protocol::{ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteIncarnationId};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_run_remote::AgentRunOperation;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const SECRET: [u8; 32] = [87; 32];
const LABEL: &str = "Fixture repository";
const TASK_REF: &str = "daemon-agent-test";
const PROGRAM: &str = "/bin/sh";
const PROGRAM_ARGUMENT: &str = "read -r task || :; trap 'exit 0' TERM; while :; do sleep 1; done";
const RUN_SEED: u8 = 81;
const GUI_RUN_SEED: u8 = 82;
const FOREIGN_RUN_SEED: u8 = 83;
const DETAIL_ARTIFACT_KIND: &str = "remote-detail-test";
const DETAIL_ARTIFACT_BYTES: &[u8] = b"remote detail";
const PRIVATE_RUNTIME_MODE: u32 = 0o700;
const REMOTE_FOREIGN_RUN_SEED: u8 = 87;
const FORWARDED_RUN_SEED: u8 = 88;
const DAEMON_VERSION: &str = "fixture";
const SSH_HOST: &str = "forwarded.example.test";
const SSH_USER: &str = "operator";
const SSH_PORT: u16 = 22;
const HOST_KEY: &str = "SHA256:+Oh9yVB9ixpLLRKWGnX8zluLofSMTdiPB4tjU+olebk";
const SHA256_HEX_LENGTH: usize = 64;
const GUEST_PROGRAM: &str = "codex";
const AUTHOR_TITLE: &str = "Remote author";
const AUTHOR_FILE: &str = "remote-author.txt";
const MICROVM_EVENT_CAPACITY: usize = 1;
const MICROVM_EXIT_SEQUENCE: u64 = 1;
const MICROVM_SUCCESS_CODE: i32 = 0;
const RUN_SETTLEMENT_DEADLINE: Duration = Duration::from_secs(10);

struct Fixture {
    repository: common::Fixture,
    runtime: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    scope: Arc<RepositoryScope>,
    services: Arc<RunServices>,
    server: JoinHandle<()>,
    local_daemon_lock: Option<std::fs::File>,
}

struct FakeMicroVmRunner;

struct FakeMicroVmHandle {
    session_id: MicroVmSessionId,
    status: watch::Sender<RunnerLiveness>,
    events: Mutex<Option<mpsc::Receiver<SessionEvent>>>,
    _sender: mpsc::Sender<SessionEvent>,
}

impl MicroVmBackendHandle for FakeMicroVmHandle {
    fn session_id(&self) -> MicroVmSessionId {
        self.session_id.clone()
    }

    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.subscribe()
    }

    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        Box::pin(async { Ok(true) })
    }

    fn take_events(&self) -> shared_errors::Result<mpsc::Receiver<SessionEvent>> {
        self.events
            .lock()
            .unwrap()
            .take()
            .ok_or(Error::AgentRun { reason: shared_errors::AgentRunError::Persistence })
    }

    fn cancel(&self) {}

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let session_id = self.session_id.clone();
        self.status.send_replace(RunnerLiveness::Fenced);
        Box::pin(async move {
            Ok(TeardownReport {
                session_id,
                scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
                guest_stopped: true,
                sidecars_reaped: true,
                mounts_released: true,
                overlay_removed: true,
                residue: Vec::new(),
            })
        })
    }
}

impl AgentRunner for FakeMicroVmRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        Box::pin(async move {
            let author =
                context.task.starts_with(workspace_runtime::agent_author::NEW_AUTHOR_PREFIX);
            if author {
                let repository = git2::Repository::open(&context.worktree.canonical_path).unwrap();
                let parent = repository.head().unwrap().peel_to_commit().unwrap();
                std::fs::write(
                    context.worktree.canonical_path.join(AUTHOR_FILE),
                    context.run_id.to_hex(),
                )
                .unwrap();
                let mut index = repository.index().unwrap();
                index.add_path(std::path::Path::new(AUTHOR_FILE)).unwrap();
                index.write().unwrap();
                let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
                let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
                repository
                    .commit(Some("HEAD"), &signature, &signature, AUTHOR_TITLE, &tree, &[&parent])
                    .unwrap();
            }
            let (status, _) = watch::channel(RunnerLiveness::Alive);
            let (sender, receiver) = mpsc::channel(MICROVM_EVENT_CAPACITY);
            let handle = RunHandle::micro_vm(
                context.run_id,
                context.attempt,
                Box::new(FakeMicroVmHandle {
                    session_id: MicroVmSessionId::try_from(context.run_id.to_hex())?,
                    status: status.clone(),
                    events: Mutex::new(Some(receiver)),
                    _sender: sender.clone(),
                }),
            )?;
            if author {
                tokio::spawn(async move {
                    sender
                        .send(SessionEvent::Exited {
                            sequence: MICROVM_EXIT_SEQUENCE,
                            outcome: GuestExit::Code { code: MICROVM_SUCCESS_CODE },
                        })
                        .await
                        .unwrap();
                    status.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                        GuestExit::Code { code: MICROVM_SUCCESS_CODE },
                    )));
                });
            }
            Ok(handle)
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        handle.inspect_micro_vm()
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        handle.stop_micro_vm()
    }

    test_support::recover_nothing!();
}

fn launch(micro_vm: bool) -> RunLaunchConfig {
    let mut launch = RunLaunchConfig::default();
    launch.register_local_task_ref(TASK_REF.to_owned()).unwrap();
    launch
        .insert(
            LOCAL_TASK_PROFILE.to_owned(),
            PROGRAM.into(),
            vec![OsString::from("-c"), OsString::from(PROGRAM_ARGUMENT)],
            vec![(OsString::from("PATH"), std::env::var_os("PATH").unwrap())],
        )
        .unwrap();
    if micro_vm {
        launch
            .insert_guest(
                LOCAL_TASK_PROFILE.to_owned(),
                GUEST_PROGRAM.to_owned(),
                Vec::new(),
                Vec::new(),
            )
            .unwrap();
    }
    launch
}

async fn fixture() -> Fixture {
    fixture_with_options(None, true, false).await
}

async fn fixture_with_options(
    mapping_error: Option<shared_errors::Error>,
    run_host: bool,
    micro_vm: bool,
) -> Fixture {
    let repository = common::repository();
    let runtime_base = repository.temp.path().join("runtime-base");
    std::fs::create_dir(&runtime_base).unwrap();
    std::fs::set_permissions(&runtime_base, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    let runtime = tempfile::Builder::new().prefix("gv-").tempdir_in(runtime_base).unwrap();
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    std::fs::write(runtime.path().join("token"), SECRET).unwrap();
    let store = Arc::new(store::open_app_sql_store(&repository.temp.path().join("data")).unwrap());
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository.path).unwrap(),
            &repository.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&repository.path).unwrap());
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let leases =
        Arc::new(LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock)).unwrap());
    let runner: Arc<dyn AgentRunner> = if micro_vm {
        Arc::new(FakeMicroVmRunner)
    } else {
        Arc::new(DirectProcessRunner::new(Arc::clone(&leases), Arc::clone(&store)))
    };
    let services = RunServices::new(
        Arc::clone(&scope),
        Arc::clone(&store),
        scheduler.clone(),
        Arc::clone(&leases),
        DEFAULT_RUN_CAPACITY,
        launch(micro_vm),
    )
    .unwrap()
    .with_history_root(repository.temp.path().join("data"))
    .with_runner_for_test(runner);
    services.reconcile().await.unwrap();
    let services = Arc::new(services);
    let mapping_storage = match mapping_error {
        Some(error) => Err(error),
        None => Ok(Arc::clone(&store)),
    };
    let binding = DaemonReadBinding::with_repositories(
        Arc::clone(&scope),
        scheduler,
        ReadServices::default(),
        leases,
        repository.temp.path().join("data"),
        vec![(ProtocolText::try_from(LABEL.to_owned()).unwrap(), admission)],
    )
    .unwrap()
    .with_preview_mapping_storage(mapping_storage);
    let binding = if run_host { binding.with_agent_runs(Arc::clone(&services)) } else { binding };
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(SECRET),
            RemoteIncarnationId::try_from("agent-daemon-fixture".to_owned()).unwrap(),
            ProtocolText::try_from(DAEMON_VERSION.to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).unwrap();
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });
    let token = std::fs::File::open(runtime.path().join("token")).unwrap();
    rustix::fs::flock(&token, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    Fixture {
        repository,
        runtime,
        store,
        scope,
        services,
        server: serving,
        local_daemon_lock: Some(token),
    }
}

async fn call_remote(fixture: &Fixture, arguments: &[String]) -> serde_json::Value {
    let output = call_remote_output(fixture, arguments, true).await;
    serde_json::from_slice(&output.stdout).unwrap()
}

async fn call_remote_output(
    fixture: &Fixture,
    arguments: &[String],
    json: bool,
) -> std::process::Output {
    let runtime = fixture.runtime.path().to_path_buf();
    let arguments = arguments.to_vec();
    tokio::task::spawn_blocking(move || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
        command.arg("--remote").arg(runtime).args(["--grant", LABEL]);
        if json {
            command.arg("--json");
        }
        command.args(["agent", "run"]).args(arguments).output()
    })
    .await
    .unwrap()
    .unwrap()
}

async fn wait_for_running(fixture: &Fixture, run_id: AgentRunId) -> AgentRun {
    tokio::time::timeout(RUN_SETTLEMENT_DEADLINE, async {
        loop {
            let run = fixture.services.get(run_id).await.unwrap();
            if run.state == RunState::Running {
                break run;
            }
            assert!(matches!(run.state, RunState::Queued | RunState::Preparing), "{run:?}");
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("run launch deadline")
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_inspection_reads_refuse_a_foreign_repository_run() {
    let fixture = fixture().await;
    let foreign = common::repository();
    fixture
        .scope
        .grant_repository_identity(
            repository_identity_from_directory(&foreign.path).unwrap(),
            &foreign.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let run_id = AgentRunId::from_bytes([REMOTE_FOREIGN_RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        foreign.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let running = fixture.services.submit_external(request).await.unwrap();
    assert_eq!(fixture.services.get(run_id).await.unwrap(), running);
    let artifact = workspace_runtime::agent_history::AgentHistoryService::new(
        Arc::clone(&fixture.store),
        fixture.repository.temp.path().join("data"),
    )
    .record_artifact(
        run_id,
        None,
        DETAIL_ARTIFACT_KIND.to_owned(),
        DETAIL_ARTIFACT_BYTES.to_vec(),
        running.created_at_ms,
    )
    .await
    .unwrap();
    let artifact_read =
        call_remote(&fixture, &["artifact".to_owned(), run_id.to_hex(), artifact.id]).await;
    assert_eq!(artifact_read["code"], "repository_not_in_session");
    assert_eq!(artifact_read["class"], "refused");
    let author = call_remote(&fixture, &["author".to_owned(), run_id.to_hex()]).await;
    assert_eq!(author["code"], "repository_not_in_session");
    assert_eq!(author["class"], "refused");
    let publish = call_remote(&fixture, &["publish".to_owned(), run_id.to_hex()]).await;
    assert_eq!(publish["code"], "repository_not_in_session");
    assert_eq!(publish["class"], "refused");
    let session = call_remote(&fixture, &["session".to_owned(), run_id.to_hex()]).await;
    assert_eq!(session["code"], "repository_not_in_session");
    assert_eq!(session["class"], "refused");
    let current = fixture.services.get(run_id).await.unwrap();
    fixture.services.cancel(run_id, current.revision).await.unwrap();
    fixture.server.abort();
}

async fn call_bare(fixture: &Fixture, arguments: &[String]) -> serde_json::Value {
    let repository = fixture.repository.path.clone();
    let runtime_base = fixture.runtime.path().parent().unwrap().to_path_buf();
    let arguments = arguments.to_vec();
    let output = tokio::task::spawn_blocking(move || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
        command
            .arg("--repo")
            .arg(repository)
            .args(["--json", "agent", "run"])
            .args(arguments)
            .env("GITVANE_DAEMON_RUNTIME_BASE", runtime_base)
            .env_remove("GITVANE_DAEMON_RUNTIME_DIR");
        command.output()
    })
    .await
    .unwrap()
    .unwrap();
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_target_checks_path_existence_in_the_granted_repository() {
    let fixture = fixture().await;
    let directory = "tracked-directory";
    let nested = format!("{directory}/nested.txt");
    let empty_directory = "empty-directory";
    std::fs::create_dir(fixture.repository.path.join(directory)).expect("tracked directory");
    std::fs::create_dir(fixture.repository.path.join(empty_directory)).expect("empty directory");
    std::fs::write(fixture.repository.path.join(&nested), "nested\n").expect("tracked file");
    let mut index = fixture.repository.repo.index().expect("repository index");
    index.add_path(std::path::Path::new(&nested)).expect("stage nested file");
    index.write().expect("write index");
    let tree = fixture
        .repository
        .repo
        .find_tree(index.write_tree().expect("index tree"))
        .expect("tracked tree");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let parent = fixture.repository.repo.find_commit(fixture.repository.head).expect("parent");
    fixture
        .repository
        .repo
        .commit(Some("HEAD"), &signature, &signature, "nested", &tree, &[&parent])
        .expect("nested commit");
    let runtime = fixture.runtime.path().to_str().expect("remote runtime path");
    let cli = Cli::parse_from(["gv", "--remote", runtime, "--grant", LABEL, "diff"]);
    let target = gitvane_cli::target::Target::open(&cli.global).await.expect("remote target");
    assert!(target.path_exists("tracked.txt").await.expect("remote tracked path"));
    assert!(target.path_exists(directory).await.expect("remote tracked directory"));
    assert!(target.path_exists(empty_directory).await.expect("remote empty directory"));
    assert!(!target.path_exists("missing.txt").await.expect("remote missing path"));
    target.close().await.expect("remote close");
    let runtime = fixture.runtime.path().to_path_buf();
    std::fs::write(fixture.repository.path.join(common::TRACKED), "changed\n")
        .expect("updated tracked file");
    let mut index = fixture.repository.repo.index().expect("repository index");
    index.add_path(std::path::Path::new(common::TRACKED)).expect("stage tracked file");
    index.write().expect("write index");
    let tree = fixture
        .repository
        .repo
        .find_tree(index.write_tree().expect("index tree"))
        .expect("updated tree");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let head = fixture.repository.repo.head().expect("current head").target().expect("head oid");
    let parent = fixture.repository.repo.find_commit(head).expect("parent");
    let old_revision = parent.id().to_string();
    let new_revision = fixture
        .repository
        .repo
        .commit(Some("HEAD"), &signature, &signature, "update tracked", &tree, &[&parent])
        .expect("updated commit")
        .to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--remote", runtime.to_str().expect("remote runtime path"), "--grant", LABEL])
        .args(["--json", "diff", &old_revision, &new_revision])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().expect("diff files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], common::TRACKED);
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_socket_starts_lists_replays_pauses_resumes_and_cancels_cli_run() {
    let fixture = fixture().await;
    let run_id = AgentRunId::from_bytes([RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let started = call_bare(
        &fixture,
        &["start".to_owned(), "--request".to_owned(), serde_json::to_string(&request).unwrap()],
    )
    .await;
    assert_eq!(started["status"], "success");
    let admitted: AgentRun = serde_json::from_value(started["result"].clone()).unwrap();
    assert_eq!(admitted.run_id, run_id);
    assert_eq!(admitted.state, RunState::Queued);
    let running = wait_for_running(&fixture, run_id).await;
    assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run, running);
    let shown = call_bare(&fixture, &["show".to_owned(), run_id.to_hex()]).await;
    assert_eq!(shown["result"]["runId"], run_id.to_hex());
    let listed = call_bare(&fixture, &["list".to_owned()]).await;
    assert_eq!(listed["result"]["rows"].as_array().unwrap().len(), 1);
    let replayed = call_bare(&fixture, &["replay".to_owned()]).await;
    assert!(!replayed["result"]["events"].as_array().unwrap().is_empty());
    let stale_fence = fixture.store.get_agent_run(run_id).await.unwrap().lease_fence.unwrap();
    let paused = call_bare(
        &fixture,
        &[
            "pause".to_owned(),
            run_id.to_hex(),
            "--revision".to_owned(),
            running.revision.to_string(),
        ],
    )
    .await;
    let paused: AgentRun = serde_json::from_value(paused["result"].clone()).unwrap();
    assert_eq!(paused.state, RunState::Paused);
    fixture.services.read_validated_output(run_id).await.unwrap();
    assert!(!fixture.store.agent_run_has_unread_output(run_id).await.unwrap());
    let resumed = call_bare(
        &fixture,
        &[
            "resume".to_owned(),
            run_id.to_hex(),
            "--revision".to_owned(),
            paused.revision.to_string(),
        ],
    )
    .await;
    let resumed: AgentRun = serde_json::from_value(resumed["result"].clone()).unwrap();
    assert_eq!(resumed.state, RunState::Running);
    let next_fence = fixture.store.get_agent_run(run_id).await.unwrap().lease_fence.unwrap();
    assert_ne!(stale_fence, next_fence);
    let cli = Cli::try_parse_from([
        "gv",
        "--remote",
        fixture.runtime.path().to_str().unwrap(),
        "--grant",
        LABEL,
        "agent",
        "run",
        "show",
        &run_id.to_hex(),
    ])
    .unwrap();
    let target = gitvane_cli::Target::open(&cli.global).await.unwrap();
    let stale = target
        .agent_run(AgentRunOperation::Cancel {
            run_id,
            revision: resumed.revision,
            expected_fence: Some(stale_fence),
        })
        .await
        .unwrap_err();
    assert_eq!(stale.code(), "agent_run_lease_fenced");
    let cancelled = call_bare(
        &fixture,
        &[
            "cancel".to_owned(),
            run_id.to_hex(),
            "--revision".to_owned(),
            resumed.revision.to_string(),
        ],
    )
    .await;
    let cancelled: AgentRun = serde_json::from_value(cancelled["result"].clone()).unwrap();
    assert_eq!(cancelled.state, RunState::Cancelled);
    fixture.server.abort();
}

#[tokio::test]
async fn daemon_refuses_to_control_gui_owned_run() {
    let fixture = fixture().await;
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&fixture.repository.path).unwrap(),
            &fixture.repository.path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let leases =
        Arc::new(LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock)).unwrap());
    let gui = RunServices::new(
        scope,
        Arc::clone(&fixture.store),
        GitScheduler::new(Default::default()).unwrap(),
        Arc::clone(&leases),
        DEFAULT_RUN_CAPACITY,
        launch(false),
    )
    .unwrap()
    .with_history_root(fixture.repository.temp.path().join("data"))
    .with_runner_for_test(Arc::new(DirectProcessRunner::new(leases, Arc::clone(&fixture.store))));
    gui.reconcile().await.unwrap();
    let run_id = AgentRunId::from_bytes([GUI_RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let running = gui.submit_external(request).await.unwrap();
    let cli = Cli::try_parse_from([
        "gv",
        "--remote",
        fixture.runtime.path().to_str().unwrap(),
        "--grant",
        LABEL,
        "agent",
        "run",
        "pause",
        &run_id.to_hex(),
        "--revision",
        &running.revision.to_string(),
    ])
    .unwrap();
    let refusal = commands::run(cli.command, &cli.global).await.unwrap_err();
    assert_eq!(refusal.code(), "agent_run_lease_occupied");
    assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run, running);
    gui.cancel(run_id, running.revision).await.unwrap();
    fixture.server.abort();
}

#[tokio::test]
async fn daemon_rejects_run_start_outside_the_authenticated_grant() {
    let fixture = fixture().await;
    let foreign = common::repository();
    let request = AgentRunRequest::new(
        AgentRunId::from_bytes([FOREIGN_RUN_SEED; 16]),
        foreign.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let arguments = vec![
        "gv".to_owned(),
        "--remote".to_owned(),
        fixture.runtime.path().display().to_string(),
        "--grant".to_owned(),
        LABEL.to_owned(),
        "agent".to_owned(),
        "run".to_owned(),
        "start".to_owned(),
        "--request".to_owned(),
        serde_json::to_string(&request).unwrap(),
    ];
    let cli = Cli::try_parse_from(arguments).unwrap();
    let refusal = commands::run(cli.command, &cli.global).await.unwrap_err();
    assert_eq!(refusal.code(), "repository_not_in_session");
    assert!(matches!(
        fixture.store.get_agent_run(request.run_id).await,
        Err(shared_errors::Error::AgentRun {
            reason: shared_errors::AgentRunError::NotFound { .. }
        })
    ));
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn forwarded_socket_starts_an_agent_only_with_a_consent_for_that_computer() {
    let mut fixture = fixture().await;
    drop(fixture.local_daemon_lock.take());
    let computer = tempfile::tempdir().unwrap();
    let request = AgentRunRequest::new(
        AgentRunId::from_bytes([FORWARDED_RUN_SEED; 16]),
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let ssh = computer.path().join("ssh");
    std::fs::write(&ssh, fake_ssh_script()).unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE)).unwrap();
    let ssh_directory = computer.path().join(".ssh");
    std::fs::create_dir(&ssh_directory).unwrap();
    let private = std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE);
    std::fs::set_permissions(&ssh_directory, private).unwrap();
    std::fs::write(ssh_directory.join("known_hosts"), "fixture host key\n").unwrap();

    let refused = start_forwarded(&fixture, computer.path(), &request).await;
    let reply: serde_json::Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(reply["code"], RemoteConnectError::ConsentMissing.typed_code_class().0);
    assert!(fixture.store.get_agent_run(request.run_id).await.is_err());

    grant_forwarded_consent(&computer.path().join("data")).await;
    let started = start_forwarded(&fixture, computer.path(), &request).await;
    assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stdout));
    let running = wait_for_running(&fixture, request.run_id).await;
    fixture.services.cancel(request.run_id, running.revision).await.unwrap();
    fixture.server.abort();
}

fn fake_ssh_script() -> String {
    format!(
        "#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname {SSH_HOST}\\nuser {SSH_USER}\\nport 22\\n'; exit 0; fi\nfor argument in \"$@\"; do [ \"$previous\" = -E ] && log=$argument; previous=$argument; done\nprintf 'Host key fingerprint is: {HOST_KEY}\\r\\n' >>\"$log\"\nprintf 'GITVANE_HOST_V2\\nlinux\\nx86_64\\n1000\\n/home/operator\\n/tmp/gv-1000\\n'\n"
    )
}

async fn grant_forwarded_consent(data_directory: &std::path::Path) {
    let target =
        RemoteDeploymentTarget::new(SSH_HOST.to_owned(), Some(SSH_USER.to_owned()), SSH_PORT)
            .unwrap();
    let artifact = RemoteConsentArtifact {
        target: DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        binary_version: DAEMON_VERSION.to_owned(),
        protocol_version: REMOTE_PROTOCOL_VERSION,
        sha256: "a".repeat(SHA256_HEX_LENGTH),
        byte_length: 1,
    };
    let request = RemoteDeploymentConsentRequest::new(target, vec![artifact])
        .unwrap()
        .with_host_keys(vec![HOST_KEY.to_owned()])
        .unwrap();
    let database = store::open_peer_sql_store(data_directory).unwrap();
    store::record_remote_deployment_consent(&database, store::DurableGrantee::Cli, &request)
        .unwrap();
    database.close().await.unwrap();
}

async fn start_forwarded(
    fixture: &Fixture,
    computer: &std::path::Path,
    request: &AgentRunRequest,
) -> std::process::Output {
    let runtime = fixture.runtime.path().to_path_buf();
    let computer = computer.to_path_buf();
    let request = serde_json::to_string(request).unwrap();
    tokio::task::spawn_blocking(move || {
        let inherited = std::env::var_os("PATH").unwrap();
        let search = std::iter::once(computer.clone()).chain(std::env::split_paths(&inherited));
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", LABEL, "--json", "--ssh-host"])
            .arg(format!("{SSH_USER}@{SSH_HOST}"))
            .args(["agent", "run", "start", "--request", &request])
            .env("PATH", std::env::join_paths(search).unwrap())
            .env("HOME", &computer)
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, computer.join("data"))
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}
