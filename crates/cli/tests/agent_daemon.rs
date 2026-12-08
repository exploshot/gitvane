#![cfg(unix)]

use crate::common;
use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::{
    AgentRunFuture, AgentRunner, DirectProcessRunner, LeaseService, MicroVmBackendHandle,
    RunContext, RunHandle, RunnerExitEvidence, RunnerLiveness, RunnerStopReport, SystemLeaseClock,
};
use clap::Parser;
use daemon_binding::DaemonReadBinding;
use gitvane_cli::commands::agent::{
    OwnershipFieldResult, OwnershipPage, RunCommand, run_with_services,
};
use gitvane_cli::target::Local;
use gitvane_cli::{Cli, commands};
use providers_remote::{AuthSecret, RemoteServer, TransportLimits};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId};
use shared_types::agent_history::AgentRunDetail;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt,
    RunKind, RunState,
};
use shared_types::microvm::{
    GuestArchitecture, GuestExit, SessionDescription, SessionEvent, TeardownReport,
};
use shared_types::remote_protocol::{ProtocolText, RemoteIncarnationId};
use std::ffi::OsString;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::NewMicroVmRecord;
use tokio::net::UnixListener;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use workspace_runtime::agent_author::{AuthorArtifact, AuthorPublishOutcome};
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
const DETAIL_RUN_SEED: u8 = 84;
const DETAIL_PAGE_LIMIT: u32 = 1;
const DETAIL_ARTIFACT_COUNT: usize = 2;
const DETAIL_ARTIFACT_KIND: &str = "remote-detail-test";
const DETAIL_ARTIFACT_BYTES: &[u8] = b"remote detail";
const BINARY_ARTIFACT_KIND: &str = "remote-binary-test";
const BINARY_ARTIFACT_BYTES: &[u8] = &[b'a', 0xff, b'b'];
const BINARY_ARTIFACT_OFFSET: &str = "not valid UTF-8 at byte offset 1";
const PRIVATE_RUNTIME_MODE: u32 = 0o700;
const MICROVM_RUN_SEED: u8 = 85;
const AUTHOR_RUN_SEED: u8 = 86;
const REMOTE_FOREIGN_RUN_SEED: u8 = 87;
const GUEST_PROGRAM: &str = "codex";
const AUTHOR_TITLE: &str = "Remote author";
const AUTHOR_FILE: &str = "remote-author.txt";
const MICROVM_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MICROVM_BASE_BYTES: &[u8] = b"remote microVM base";
const MICROVM_SCRATCH_BYTES: u64 = 4096;
const MICROVM_SCRATCH_USED_BYTES: u64 = 0;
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

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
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

async fn microvm_fixture() -> Fixture {
    fixture_with_options(None, true, true).await
}

async fn fixture_with_mapping_error(mapping_error: Option<shared_errors::Error>) -> Fixture {
    fixture_with_options(mapping_error, true, false).await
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
        std::env::temp_dir(),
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
            ProtocolText::try_from("fixture".to_owned()).unwrap(),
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
    Fixture { repository, runtime, store, scope, services, server: serving }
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
async fn remote_artifact_and_ownership_reads_are_bounded() {
    let fixture = fixture().await;
    let run_id = AgentRunId::from_bytes([DETAIL_RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let started = call_remote(
        &fixture,
        &["start".to_owned(), "--request".to_owned(), serde_json::to_string(&request).unwrap()],
    )
    .await;
    assert_eq!(started["status"], "success");
    let admitted: AgentRun = serde_json::from_value(started["result"].clone()).unwrap();
    assert_eq!(admitted.run_id, run_id);
    assert_eq!(admitted.state, RunState::Queued);
    let running = wait_for_running(&fixture, run_id).await;
    let history = workspace_runtime::agent_history::AgentHistoryService::new(
        Arc::clone(&fixture.store),
        fixture.repository.temp.path().join("data"),
    );
    let artifact = history
        .record_artifact(
            run_id,
            None,
            DETAIL_ARTIFACT_KIND.to_owned(),
            DETAIL_ARTIFACT_BYTES.to_vec(),
            running.created_at_ms,
        )
        .await
        .unwrap();
    let chunk = call_remote(
        &fixture,
        &[
            "artifact".to_owned(),
            run_id.to_hex(),
            artifact.id.clone(),
            "--max-bytes".to_owned(),
            DETAIL_ARTIFACT_BYTES.len().to_string(),
        ],
    )
    .await;
    assert_eq!(chunk["status"], "success");
    assert_eq!(chunk["command"], "agent.run.artifact");
    assert_eq!(chunk["result"]["bytes"], serde_json::json!(DETAIL_ARTIFACT_BYTES));
    let artifact_arguments = [
        "artifact".to_owned(),
        run_id.to_hex(),
        artifact.id.clone(),
        "--max-bytes".to_owned(),
        DETAIL_ARTIFACT_BYTES.len().to_string(),
    ];
    let remote_text = call_remote_output(&fixture, &artifact_arguments, false).await;
    assert!(remote_text.status.success());
    let local = Local::open(
        fixture.repository.path.clone(),
        fixture.repository.path.clone(),
        fixture.repository.path.clone(),
        false,
        false,
        None,
    )
    .unwrap();
    let local_text = run_with_services(
        RunCommand::Artifact {
            run_id: run_id.to_hex(),
            artifact_id: artifact.id.clone(),
            offset: 0,
            max_bytes: DETAIL_ARTIFACT_BYTES.len() as u32,
        },
        &local,
        Arc::clone(&fixture.store),
        &fixture.services,
    )
    .await
    .unwrap();
    assert_eq!(remote_text.stdout, local_text.text.as_bytes());
    assert!(local_text.text.ends_with(std::str::from_utf8(DETAIL_ARTIFACT_BYTES).unwrap()));

    let binary = history
        .record_artifact(
            run_id,
            None,
            BINARY_ARTIFACT_KIND.to_owned(),
            BINARY_ARTIFACT_BYTES.to_vec(),
            running.created_at_ms,
        )
        .await
        .unwrap();
    let binary_arguments = [
        "artifact".to_owned(),
        run_id.to_hex(),
        binary.id,
        "--max-bytes".to_owned(),
        BINARY_ARTIFACT_BYTES.len().to_string(),
    ];
    let binary_json = call_remote(&fixture, &binary_arguments).await;
    assert_eq!(binary_json["status"], "success");
    assert_eq!(binary_json["result"]["bytes"], serde_json::json!(BINARY_ARTIFACT_BYTES));
    let binary_text = call_remote_output(&fixture, &binary_arguments, false).await;
    assert!(!binary_text.status.success());
    assert!(String::from_utf8_lossy(&binary_text.stderr).contains(BINARY_ARTIFACT_OFFSET));
    let oversized = call_remote(
        &fixture,
        &[
            "artifact".to_owned(),
            run_id.to_hex(),
            artifact.id,
            "--max-bytes".to_owned(),
            (workspace_runtime::agent_runs::AGENT_ARTIFACT_CHUNK_BYTES + 1).to_string(),
        ],
    )
    .await;
    assert_eq!(oversized["code"], "agent_history_invalid_request");
    let owners = call_remote(&fixture, &["owners".to_owned()]).await;
    assert_eq!(owners["status"], "success");
    let page: OwnershipPage = serde_json::from_value(owners["result"].clone()).unwrap();
    let OwnershipPage::AvailablePage { rows, .. } = page else {
        panic!("expected available ownership page");
    };
    assert!(!rows.is_empty());
    let cursor = rows[0].path_cursor.clone();
    let field = call_remote(
        &fixture,
        &[
            "owner-field".to_owned(),
            "--cursor".to_owned(),
            cursor,
            "--field".to_owned(),
            "path".to_owned(),
        ],
    )
    .await;
    let result: OwnershipFieldResult = serde_json::from_value(field["result"].clone()).unwrap();
    assert!(matches!(result, OwnershipFieldResult::Available { chunk, .. } if !chunk.is_empty()));
    let invalid = call_remote(
        &fixture,
        &[
            "owner-field".to_owned(),
            "--cursor".to_owned(),
            "invalid".to_owned(),
            "--field".to_owned(),
            "path".to_owned(),
        ],
    )
    .await;
    assert_eq!(invalid["code"], "validation");
    let current = fixture.services.get(run_id).await.unwrap();
    fixture.services.cancel(run_id, current.revision).await.unwrap();
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_microvm_author_and_session_reads_succeed() {
    let fixture = microvm_fixture().await;
    let run_id = AgentRunId::from_bytes([MICROVM_RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let started = call_remote(
        &fixture,
        &["start".to_owned(), "--request".to_owned(), serde_json::to_string(&request).unwrap()],
    )
    .await;
    assert_eq!(started["status"], "success");
    let admitted: AgentRun = serde_json::from_value(started["result"].clone()).unwrap();
    assert_eq!(admitted.run_id, run_id);
    assert_eq!(admitted.state, RunState::Queued);
    let running = wait_for_running(&fixture, run_id).await;
    assert_eq!(running.required_isolation, IsolationClass::MicroVm);
    assert_eq!(running.actual_isolation, Some(IsolationClass::MicroVm));

    let mut description = serde_json::to_value(
        SessionDescription::new(
            run_id,
            IsolationClass::MicroVm,
            GuestArchitecture::X86_64,
            MICROVM_DIGEST.to_owned(),
        )
        .unwrap(),
    )
    .unwrap();
    description["sessionId"] = serde_json::json!(run_id.to_hex());
    let description: SessionDescription = serde_json::from_value(description).unwrap();
    let base_path = fixture.repository.temp.path().join("remote-microvm-base.img");
    std::fs::write(&base_path, MICROVM_BASE_BYTES).unwrap();
    std::fs::set_permissions(&base_path, std::fs::Permissions::from_mode(0o444)).unwrap();
    let scratch_path = fixture.repository.temp.path().join("remote-microvm-scratch");
    std::fs::create_dir(&scratch_path).unwrap();
    std::fs::set_permissions(&scratch_path, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    let layer = match ScratchLayer::create(
        &description.session_id,
        &ScratchRoot::new(scratch_path.clone()).unwrap(),
        &BaseImage::new(base_path, Sha256::digest(MICROVM_BASE_BYTES).into()),
        ScratchQuota::new(MICROVM_SCRATCH_BYTES).unwrap(),
    ) {
        Ok(layer) => layer,
        Err(error) => {
            assert!(
                matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::DiskLimit, .. }),
                "{error:?}"
            );
            assert!(filesystem_cannot_reserve(&scratch_path, MICROVM_SCRATCH_BYTES));
            let current = fixture.services.get(run_id).await.unwrap();
            fixture.services.cancel(run_id, current.revision).await.unwrap();
            fixture.server.abort();
            return;
        }
    };
    let record = fixture.store.get_agent_run(run_id).await.unwrap();
    fixture
        .store
        .record_microvm_preparing(NewMicroVmRecord {
            session: description.clone(),
            run_fence: record.lease_fence.unwrap(),
            sidecar_digest: None,
            process_identity: "remote-microvm-fixture".to_owned(),
            scratch_path: layer.scratch_path().to_str().unwrap().to_owned(),
            worktree_identity: "remote-microvm-worktree".to_owned(),
            user_layer: None,
        })
        .await
        .unwrap();
    let session = call_remote(&fixture, &["session".to_owned(), run_id.to_hex()]).await;
    assert_eq!(session["status"], "success");
    assert_eq!(session["command"], "agent.run.session");
    let returned: SessionDescription = serde_json::from_value(session["result"].clone()).unwrap();
    assert_eq!(returned, description.with_scratch_used_bytes(Some(MICROVM_SCRATCH_USED_BYTES)));
    let current = fixture.services.get(run_id).await.unwrap();
    let cancelled = fixture.services.cancel(run_id, current.revision).await.unwrap();
    assert_eq!(cancelled.state, RunState::Cancelled);

    let author_id = AgentRunId::from_bytes([AUTHOR_RUN_SEED; 16]);
    let base = fixture.repository.head.to_string();
    let author_request = AgentRunRequest::new(
        author_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::Author,
        format!("author:{base}:{AUTHOR_TITLE}"),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Author change".to_owned()).unwrap(), Vec::new())
            .unwrap(),
    )
    .unwrap();
    let started = call_remote(
        &fixture,
        &[
            "start".to_owned(),
            "--request".to_owned(),
            serde_json::to_string(&author_request).unwrap(),
        ],
    )
    .await;
    assert_eq!(started["status"], "success");
    tokio::time::timeout(RUN_SETTLEMENT_DEADLINE, async {
        loop {
            let run = fixture.services.get(author_id).await.unwrap();
            if run.state == RunState::Completed {
                break;
            }
            assert!(!matches!(run.state, RunState::Failed | RunState::Cancelled));
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let author = call_remote(&fixture, &["author".to_owned(), author_id.to_hex()]).await;
    assert_eq!(author["status"], "success");
    assert_eq!(author["command"], "agent.run.author");
    let artifact: AuthorArtifact = serde_json::from_value(author["result"].clone()).unwrap();
    assert!(matches!(artifact, AuthorArtifact::New { title, base_oid, head_oid, .. }
        if title == AUTHOR_TITLE && base_oid == base && head_oid != base));
    let published = call_remote(&fixture, &["publish".to_owned(), author_id.to_hex()]).await;
    assert_eq!(published["status"], "success");
    assert_eq!(published["command"], "agent.run.publish");
    let outcome: AuthorPublishOutcome =
        serde_json::from_value(published["result"].clone()).unwrap();
    let record = match outcome {
        AuthorPublishOutcome::Published { record } => record,
        other => panic!("expected published remote author review: {other:?}"),
    };
    assert_eq!(record.title, AUTHOR_TITLE);
    let projected = fixture
        .store
        .get_local_pull_request_projection(record.repository_identity.clone(), record.id.clone())
        .await
        .unwrap()
        .expect("remote review projection");
    assert_eq!(projected.record.revision_oid, record.revision_oid);
    let repeated = call_remote(&fixture, &["publish".to_owned(), author_id.to_hex()]).await;
    assert_eq!(repeated["status"], "success");
    let repeated: AuthorPublishOutcome =
        serde_json::from_value(repeated["result"].clone()).unwrap();
    assert!(matches!(repeated, AuthorPublishOutcome::Published { record: repeat }
        if repeat.revision_oid == record.revision_oid));

    fixture.server.abort();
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

#[tokio::test(flavor = "multi_thread")]
async fn remote_detail_pages_steps_and_artifacts_and_refuses_without_a_run_host() {
    let fixture = fixture().await;
    let run_id = AgentRunId::from_bytes([DETAIL_RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let started = call_remote(
        &fixture,
        &["start".to_owned(), "--request".to_owned(), serde_json::to_string(&request).unwrap()],
    )
    .await;
    assert_eq!(started["status"], "success");
    let admitted: AgentRun = serde_json::from_value(started["result"].clone()).unwrap();
    assert_eq!(admitted.run_id, run_id);
    assert_eq!(admitted.state, RunState::Queued);
    let running = wait_for_running(&fixture, run_id).await;
    let history = workspace_runtime::agent_history::AgentHistoryService::new(
        Arc::clone(&fixture.store),
        fixture.repository.temp.path().join("data"),
    );
    for _ in 0..DETAIL_ARTIFACT_COUNT {
        history
            .record_artifact(
                run_id,
                None,
                DETAIL_ARTIFACT_KIND.to_owned(),
                DETAIL_ARTIFACT_BYTES.to_vec(),
                running.created_at_ms,
            )
            .await
            .unwrap();
    }
    let first = call_remote(
        &fixture,
        &[
            "detail".to_owned(),
            run_id.to_hex(),
            "--limit".to_owned(),
            DETAIL_PAGE_LIMIT.to_string(),
        ],
    )
    .await;
    assert_eq!(first["status"], "success");
    assert_eq!(first["command"], "agent.run.detail");
    let detail: AgentRunDetail = serde_json::from_value(first["result"].clone()).unwrap();
    assert_eq!(detail.run.run_id, run_id);
    assert_eq!(detail.steps.len(), DETAIL_PAGE_LIMIT as usize);
    assert_eq!(detail.artifacts.len(), DETAIL_PAGE_LIMIT as usize);
    let cursor = detail.next_artifact_id.unwrap();
    let second = call_remote(
        &fixture,
        &[
            "detail".to_owned(),
            run_id.to_hex(),
            "--after-artifact-id".to_owned(),
            cursor.clone(),
            "--limit".to_owned(),
            DETAIL_PAGE_LIMIT.to_string(),
        ],
    )
    .await;
    assert_eq!(second["status"], "success");
    let detail: AgentRunDetail = serde_json::from_value(second["result"].clone()).unwrap();
    assert_eq!(detail.artifacts.len(), DETAIL_PAGE_LIMIT as usize);
    assert_ne!(detail.artifacts[0].id, cursor);
    let current = fixture.services.get(run_id).await.unwrap();
    fixture.services.cancel(run_id, current.revision).await.unwrap();
    fixture.server.abort();

    let without_runtime = fixture_with_options(None, false, false).await;
    let refused = call_remote(&without_runtime, &["detail".to_owned(), run_id.to_hex()]).await;
    assert_eq!(refused["code"], "agent_run_isolation_unavailable");
    assert_eq!(refused["class"], "refused");
    without_runtime.server.abort();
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
async fn daemon_preview_mapping_read_returns_a_typed_unavailable_session() {
    let fixture = fixture().await;
    let runtime = fixture.runtime.path().to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .args([
                "--remote",
                runtime.to_str().expect("runtime path"),
                "--grant",
                LABEL,
                "preview",
                "mapping",
                "--json",
            ])
            .output()
            .expect("remote preview CLI")
    })
    .await
    .expect("remote preview join");
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let result: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote preview response");
    assert_eq!(result["result"], serde_json::json!({"kind": "unavailable", "value": "session"}));
    fixture.server.abort();
}

#[tokio::test]
async fn preview_mapping_after_repository_grant_loses_scope_is_remote_authorization_unavailable() {
    let fixture = fixture().await;
    let runtime = fixture.runtime.path().to_str().expect("remote runtime path");
    let cli = Cli::parse_from(["gv", "--remote", runtime, "--grant", LABEL, "preview", "mapping"]);
    let target = gitvane_cli::target::Target::open(&cli.global).await.expect("remote target");
    let identity =
        repository_identity_from_directory(&fixture.repository.path).expect("repository identity");
    assert!(fixture.scope.remove(&identity).expect("remove repository grant").is_some());
    assert_eq!(
        target.preview_mapping().await.expect("preview mapping"),
        shared_types::preview::PreviewMappingOutcome::Unavailable(
            shared_types::preview::PreviewMappingUnavailable::RemoteAuthorization
        )
    );
    target.close().await.expect("remote close");
    fixture.server.abort();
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
async fn remote_diff_treats_a_blob_tag_range_token_as_a_path() {
    let fixture = fixture().await;
    let path = "blobtag..HEAD";
    let blob = fixture.repository.repo.blob(b"blob").expect("blob object");
    let object = fixture.repository.repo.find_object(blob, None).expect("blob lookup");
    fixture.repository.repo.tag_lightweight("blobtag", &object, false).expect("blob tag");
    std::fs::write(fixture.repository.path.join(path), "before\n").expect("path file");
    let mut index = fixture.repository.repo.index().expect("repository index");
    index.add_path(std::path::Path::new(path)).expect("stage path");
    index.write().expect("write index");
    std::fs::write(fixture.repository.path.join(path), "after\n").expect("changed path");

    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", path])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_success(&reply, "diff", "diffFile");
    assert_eq!(reply["result"]["data"]["newPath"], path);
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_rejects_a_path_below_a_regular_file() {
    let fixture = fixture().await;
    let argument = format!("{}/missing.txt", common::TRACKED);
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", &argument])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().expect("error message");
    assert!(message.contains(&argument), "{message}");
    assert!(message.contains("--range <old>..<new>"), "{message}");
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_rejects_a_missing_path_below_a_symlink() {
    let fixture = fixture().await;
    let link = "broken-link";
    symlink("absent-target", fixture.repository.path.join(link)).expect("broken symlink");
    let argument = format!("{link}/missing.txt");
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", &argument])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().expect("error message");
    assert!(message.contains(&argument), "{message}");
    assert!(message.contains("--range <old>..<new>"), "{message}");
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_rejects_a_trailing_slash_on_a_file() {
    let fixture = fixture().await;
    let argument = format!("{}/", common::TRACKED);
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", &argument])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().expect("error message");
    assert!(message.contains(&argument), "{message}");
    assert!(message.contains("--range <old>..<new>"), "{message}");
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_accepts_an_untracked_broken_symlink_filter() {
    let fixture = fixture().await;
    let link = "broken-link";
    symlink("absent-target", fixture.repository.path.join(link)).expect("broken symlink");
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", "--name-only", "--include-untracked", link])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_success(&reply, "diff", "diffFiles");
    let files = reply["result"]["data"].as_array().expect("diff files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], link);
    fixture.server.abort();
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_accepts_path_hidden_from_client_filesystem() {
    let fixture = fixture().await;
    let profile = format!(
        "(version 1) (allow default) (deny file-read* (subpath \"{}\"))",
        fixture.repository.path.display()
    );
    let denied = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &profile, "/bin/test", "-e"])
        .arg(fixture.repository.path.join(common::TRACKED))
        .output()
        .expect("sandboxed path probe");
    assert!(!denied.status.success());
    let output = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &profile, env!("CARGO_BIN_EXE_gv"), "--remote"])
        .arg(fixture.runtime.path())
        .args(["--grant", LABEL, "--json", "diff", common::TRACKED])
        .output()
        .expect("sandboxed remote diff");
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_success(&reply, "diff", "diff");
    assert_eq!(reply["result"]["data"], serde_json::json!([]));
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_preview_mapping_refused_authorization_is_typed_unavailable() {
    let fixture = fixture().await;
    std::fs::write(fixture.runtime.path().join("token"), [88; 32])
        .expect("replace local client token");
    let runtime = fixture.runtime.path().to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", LABEL, "preview", "mapping", "--json"])
            .output()
            .expect("remote preview CLI")
    })
    .await
    .expect("remote preview join");
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let result: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote preview response");
    assert_eq!(
        result["result"],
        serde_json::json!({"kind": "unavailable", "value": "remoteAuthorization"})
    );
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_preview_mapping_storage_failure_keeps_its_typed_error_in_gv() {
    let fixture = fixture_with_mapping_error(Some(shared_errors::Error::Store {
        operation: "open_preview_store",
        table: "preview".to_owned(),
        detail: "initialization failed".to_owned(),
    }))
    .await;
    let runtime = fixture.runtime.path().to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", LABEL, "preview", "mapping", "--json"])
            .output()
            .expect("remote preview CLI")
    })
    .await
    .expect("remote preview join");
    assert_eq!(output.status.code(), Some(common::INTERNAL_EXIT));
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote preview failure");
    assert_eq!(reply["code"], "store");
    assert_eq!(reply["class"], "internal");
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn discovery_skips_unrelated_invalid_candidates() {
    let fixture = fixture().await;
    let runtime_base = fixture.runtime.path().parent().unwrap();
    let invalid_directory = runtime_base.join("gv-invalid-directory");
    std::fs::create_dir(&invalid_directory).unwrap();
    std::fs::set_permissions(&invalid_directory, std::fs::Permissions::from_mode(0o755)).unwrap();
    let invalid_token = runtime_base.join("gv-invalid-token");
    std::fs::create_dir(&invalid_token).unwrap();
    std::fs::set_permissions(&invalid_token, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    symlink(fixture.runtime.path().join("gitvane.sock"), invalid_token.join("gitvane.sock"))
        .unwrap();
    std::fs::write(invalid_token.join("token"), b"invalid").unwrap();
    let invalid_handshake = runtime_base.join("gv-invalid-handshake");
    std::fs::create_dir(&invalid_handshake).unwrap();
    std::fs::set_permissions(
        &invalid_handshake,
        std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE),
    )
    .unwrap();
    symlink(fixture.runtime.path().join("gitvane.sock"), invalid_handshake.join("gitvane.sock"))
        .unwrap();
    std::fs::write(invalid_handshake.join("token"), [SECRET[0] + 1; SECRET.len()]).unwrap();
    let listed = call_bare(&fixture, &["list".to_owned()]).await;
    assert_eq!(listed["status"], "success");
    assert_eq!(listed["result"]["rows"].as_array().unwrap().len(), 0);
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

const STAT_BLOCK_BYTES: u64 = 512;

fn filesystem_cannot_reserve(directory: &std::path::Path, bytes: u64) -> bool {
    use std::os::unix::fs::MetadataExt;
    let probe_path = directory.join("reservation-probe");
    let probe = std::fs::File::create(&probe_path).unwrap();
    let reserved = reserve_probe(&probe, bytes);
    let short = reserved && {
        probe.sync_all().unwrap();
        probe.set_len(bytes).unwrap();
        probe.metadata().unwrap().blocks() * STAT_BLOCK_BYTES < bytes
    };
    std::fs::remove_file(&probe_path).unwrap();
    !reserved || short
}

#[cfg(target_os = "macos")]
fn reserve_probe(file: &std::fs::File, bytes: u64) -> bool {
    use std::os::fd::AsRawFd;
    let mut allocation: libc::fstore_t = unsafe { std::mem::zeroed() };
    allocation.fst_flags = libc::F_ALLOCATEALL;
    allocation.fst_posmode = libc::F_PEOFPOSMODE;
    allocation.fst_length = libc::off_t::try_from(bytes).unwrap();
    unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &mut allocation) == 0 }
}

#[cfg(not(target_os = "macos"))]
fn reserve_probe(file: &std::fs::File, bytes: u64) -> bool {
    rustix::fs::fallocate(file, rustix::fs::FallocateFlags::empty(), 0, bytes).is_ok()
}
