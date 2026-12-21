use crate::common::{self, assert_failure};
use agents::{LeaseService, SystemLeaseClock};
use daemon_binding::DaemonReadBinding;
use providers_remote::{
    AuthSecret, Cancellation, ReadHandler, RemoteClient, RemoteServer, TransportLimits,
};
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION,
    RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RpcRequest, RpcResponse, ServerWelcome,
};
use shared_types::{JobCancellationPoint, JobCancellationReason, JobPhase, JobProgress};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::net::UnixListener;
use tokio::sync::Notify;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadServices};
use workspace_runtime::repository_operation::{
    RepositoryOperation, RepositoryResult, remote_job_id,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const TOKEN: [u8; 32] = [83; 32];
const GRANT: &str = "job-integration-grant";
const HOST_GRANT: &str = "job-integration-host-grant";
const INSTANCE: &str = "job-integration-instance";
const LABEL: &str = "job integration";
const QUERY_KEY: &str = "remote:job-integration-key";
const MISSING_KEY: &str = "missing-job-key";
const SEQUENCE: u32 = 1;
const COMPLETED: u32 = 4;
const TOTAL: u32 = 10;
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const LEASE_CAPACITY: usize = 1;

struct JobHost {
    repository: PathBuf,
    malformed_insights: Arc<AtomicBool>,
    valid_insights: Arc<AtomicBool>,
    indexing_insights: Arc<AtomicBool>,
    no_history_insights: Arc<AtomicBool>,
    disconnect_insights: Arc<AtomicBool>,
    disconnect: Arc<Notify>,
}

impl ReadHandler for JobHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        let canonical = self
            .repository
            .canonicalize()
            .map_err(|_| Error::RepositoryPathUnavailable { path: self.repository.clone() })?;
        let repository_path = canonical
            .to_str()
            .ok_or_else(|| Error::RepositoryPathUnavailable { path: canonical.clone() })?;
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from(HOST_GRANT.to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from(GRANT.to_owned())?,
                label: ProtocolText::try_from(LABEL.to_owned())?,
                repository_path: repository_path.to_owned(),
            }],
        }))
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        if request.grant_id.as_str() != GRANT {
            return Err(Error::Validation { reason: "unknown grant".to_owned() });
        }
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        _: Cancellation,
    ) -> Result<Self::Output> {
        let (job, phase, cancellation) = match request.params {
            RepositoryOperation::Read(ReadOperation::MessageInsightsSample {}) => {
                if self.disconnect_insights.load(Ordering::SeqCst) {
                    self.disconnect.notify_one();
                    return std::future::pending().await;
                }
                if self.indexing_insights.load(Ordering::SeqCst)
                    || self.no_history_insights.load(Ordering::SeqCst)
                {
                    let sample = workspace_runtime::message_insights::MessageInsightsSample {
                        bound: workspace_runtime::message_insights::SAMPLE_LIMIT,
                        history_complete: self.no_history_insights.load(Ordering::SeqCst),
                        subjects: Vec::new(),
                        staged_paths: Vec::new(),
                    };
                    return Ok(RepositoryResult::Read(
                        workspace_runtime::reads::ReadResult::MessageInsightsSample(sample),
                    ));
                }
                if self.valid_insights.load(Ordering::SeqCst) {
                    let sample = workspace_runtime::message_insights::MessageInsightsSample {
                        bound: workspace_runtime::message_insights::SAMPLE_LIMIT,
                        history_complete: true,
                        subjects: vec!["feat(editor): keep draft".to_owned()],
                        staged_paths: vec!["src/editor/composer.rs".to_owned()],
                    };
                    return Ok(RepositoryResult::Read(
                        workspace_runtime::reads::ReadResult::MessageInsightsSample(sample),
                    ));
                }
                if !self.malformed_insights.load(Ordering::SeqCst) {
                    return Err(Error::RemotePeerClosed);
                }
                let sample = workspace_runtime::message_insights::MessageInsightsSample {
                    bound: workspace_runtime::message_insights::SAMPLE_LIMIT + 1,
                    history_complete: true,
                    subjects: vec!["feat\nInjected: false".to_owned()],
                    staged_paths: Vec::new(),
                };
                return Ok(RepositoryResult::Read(
                    workspace_runtime::reads::ReadResult::MessageInsightsSample(sample),
                ));
            }
            RepositoryOperation::JobProgress(job) => (job, JobPhase::Running, false),
            RepositoryOperation::JobCancel(request) => (
                request.job,
                JobPhase::Cancelled {
                    reason: request.reason,
                    point: JobCancellationPoint::ReadCheckpoint,
                },
                true,
            ),
            _ => return Err(Error::Validation { reason: "unexpected operation".to_owned() }),
        };
        if job.query_key != QUERY_KEY || job.sequence != SEQUENCE {
            return Err(Error::JobNotFound { query_key: job.query_key, sequence: job.sequence });
        }
        if cancellation
            && !matches!(
                &phase,
                JobPhase::Cancelled { reason: JobCancellationReason::RequestedByUser, .. }
            )
        {
            return Err(Error::Validation { reason: "unexpected cancellation reason".to_owned() });
        }
        let progress =
            JobProgress { job, phase, completed_units: COMPLETED, total_units: Some(TOTAL) };
        Ok(if cancellation {
            RepositoryResult::JobCancel(progress)
        } else {
            RepositoryResult::JobProgress(progress)
        })
    }
}

fn command(runtime: &Path, operation: &str, query_key: &str, json: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--remote").arg(runtime).arg("--grant").arg(LABEL);
    if json {
        command.arg("--json");
    }
    command.args(["job", operation, query_key, "1"]).output().unwrap()
}

fn local_command(
    runtime: &Path,
    repository: &Path,
    operation: &str,
    query_key: &str,
    json: bool,
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(repository);
    command.env("GITVANE_DAEMON_RUNTIME_DIR", runtime);
    if json {
        command.arg("--json");
    }
    command.args(["job", operation, query_key, "1"]).output().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_job_progress_and_cancel_use_the_daemon_route_and_typed_replies() {
    let fixture = common::repository();
    let runtime = fixture.temp.path().join("daemon-runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    std::fs::write(runtime.join("token"), TOKEN).unwrap();
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    let malformed_insights = Arc::new(AtomicBool::new(false));
    let valid_insights = Arc::new(AtomicBool::new(false));
    let indexing_insights = Arc::new(AtomicBool::new(false));
    let no_history_insights = Arc::new(AtomicBool::new(false));
    let disconnect_insights = Arc::new(AtomicBool::new(false));
    let disconnect = Arc::new(Notify::new());
    let server = Arc::new(
        RemoteServer::new(
            JobHost {
                repository: fixture.path.clone(),
                malformed_insights: Arc::clone(&malformed_insights),
                valid_insights: Arc::clone(&valid_insights),
                indexing_insights: Arc::clone(&indexing_insights),
                no_history_insights: Arc::clone(&no_history_insights),
                disconnect_insights: Arc::clone(&disconnect_insights),
                disconnect: Arc::clone(&disconnect),
            },
            AuthSecret::from_bytes(TOKEN),
            RemoteIncarnationId::try_from(INSTANCE.to_owned()).unwrap(),
            ProtocolText::try_from("fixture-version".to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            let disconnect = Arc::clone(&disconnect);
            tokio::spawn(async move {
                tokio::select! {
                    _ = server.serve_private_stream(stream) => {},
                    _ = disconnect.notified() => {},
                }
            });
        }
    });

    for operation in ["progress", "cancel"] {
        let runtime_path = runtime.clone();
        let output =
            tokio::task::spawn_blocking(move || command(&runtime_path, operation, QUERY_KEY, true))
                .await
                .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        assert!(output.stderr.is_empty());
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["status"], "success");
        assert_eq!(reply["command"], format!("job.{operation}"));
        assert_eq!(reply["result"]["job"]["queryKey"], QUERY_KEY);
        if operation == "cancel" {
            assert_eq!(reply["result"]["phase"]["reason"], "requestedByUser");
        } else {
            assert_eq!(reply["result"]["phase"]["kind"], "running");
        }

        let runtime_path = runtime.clone();
        let human = tokio::task::spawn_blocking(move || {
            command(&runtime_path, operation, QUERY_KEY, false)
        })
        .await
        .unwrap();
        assert!(human.status.success());
        assert!(human.stderr.is_empty());
        let text = String::from_utf8(human.stdout).unwrap();
        assert!(text.contains("4/10"));

        let runtime_path = runtime.clone();
        let missing = tokio::task::spawn_blocking(move || {
            command(&runtime_path, operation, MISSING_KEY, true)
        })
        .await
        .unwrap();
        assert_eq!(missing.status.code(), Some(3));
        assert!(missing.stderr.is_empty());
        let reply: Value = serde_json::from_slice(&missing.stdout).unwrap();
        assert_failure(&reply, "job_not_found", "not_found");

        let runtime_path = runtime.clone();
        let repository = fixture.path.clone();
        let local = tokio::task::spawn_blocking(move || {
            local_command(&runtime_path, &repository, operation, QUERY_KEY, true)
        })
        .await
        .unwrap();
        assert!(local.status.success(), "{}", String::from_utf8_lossy(&local.stdout));
        let reply: Value = serde_json::from_slice(&local.stdout).unwrap();
        assert_eq!(reply["result"]["job"]["queryKey"], QUERY_KEY);

        let runtime_path = runtime.clone();
        let repository = fixture.path.clone();
        let human = tokio::task::spawn_blocking(move || {
            local_command(&runtime_path, &repository, operation, QUERY_KEY, false)
        })
        .await
        .unwrap();
        assert!(human.status.success());
        assert!(String::from_utf8(human.stdout).unwrap().contains("4/10"));
    }
    let runtime_path = runtime.clone();
    let unavailable = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .arg("--grant")
            .arg(LABEL)
            .args(["insights", "messages", "--json"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(unavailable.status.success());
    assert!(unavailable.stderr.is_empty());
    let report: Value = serde_json::from_slice(&unavailable.stdout).unwrap();
    assert_eq!(report["command"], "insights.messages");
    assert_eq!(report["result"]["availability"], "unavailable");
    assert_eq!(report["result"]["unavailableReason"], "remoteSession");
    let runtime_path = runtime.clone();
    let human = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .arg("--grant")
            .arg(LABEL)
            .args(["insights", "messages"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(human.status.success());
    assert!(human.stderr.is_empty());
    assert_eq!(String::from_utf8(human.stdout).unwrap(), "Commit-message guidance unavailable.\n");
    no_history_insights.store(true, Ordering::SeqCst);
    let runtime_path = runtime.clone();
    let no_history = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .arg("--grant")
            .arg(LABEL)
            .args(["insights", "messages"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(no_history.status.success());
    assert!(no_history.stderr.is_empty());
    assert_eq!(
        String::from_utf8(no_history.stdout).unwrap(),
        "No history: commit-message guidance unavailable.\n"
    );
    no_history_insights.store(false, Ordering::SeqCst);
    indexing_insights.store(true, Ordering::SeqCst);
    let runtime_path = runtime.clone();
    let indexing = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .arg("--grant")
            .arg(LABEL)
            .args(["insights", "messages"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(indexing.status.success());
    assert!(indexing.stderr.is_empty());
    assert_eq!(
        String::from_utf8(indexing.stdout).unwrap(),
        "Indexing: commit-message guidance unavailable.\n"
    );
    indexing_insights.store(false, Ordering::SeqCst);
    valid_insights.store(true, Ordering::SeqCst);
    let runtime_path = runtime.clone();
    let available = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .arg("--grant")
            .arg(LABEL)
            .args(["insights", "messages", "--json"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(available.status.success());
    assert!(available.stderr.is_empty());
    let report: Value = serde_json::from_slice(&available.stdout).unwrap();
    assert_eq!(report["result"]["availability"], "available");
    assert_eq!(report["result"]["sampledCommits"], 1);
    assert_eq!(report["result"]["suggestedScope"], "editor");
    valid_insights.store(false, Ordering::SeqCst);
    malformed_insights.store(true, Ordering::SeqCst);
    let runtime_path = runtime.clone();
    let malformed = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .arg("--grant")
            .arg(LABEL)
            .args(["insights", "messages", "--json"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(malformed.status.code(), Some(gitvane_cli::reply::EXIT_INVALID_INPUT.into()));
    assert!(malformed.stderr.is_empty());
    let report: Value = serde_json::from_slice(&malformed.stdout).unwrap();
    common::assert_failure(&report, "validation", "invalid_input");
    disconnect_insights.store(true, Ordering::SeqCst);
    let runtime_path = runtime.clone();
    let disconnected = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .arg("--grant")
            .arg(LABEL)
            .args(["insights", "messages", "--json"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(disconnected.status.success(), "{}", String::from_utf8_lossy(&disconnected.stdout));
    assert!(disconnected.stderr.is_empty());
    let report: Value = serde_json::from_slice(&disconnected.stdout).unwrap();
    assert_eq!(report["command"], "insights.messages");
    assert_eq!(report["result"]["availability"], "unavailable");
    assert_eq!(report["result"]["unavailableReason"], "remoteSession");
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn another_gv_process_resolves_a_real_daemon_job_after_its_session_closes() {
    let fixture = common::repository();
    let runtime = fixture.temp.path().join("real-job-runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    std::fs::write(runtime.join("token"), TOKEN).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&fixture.path).unwrap(),
            &fixture.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&fixture.path).unwrap());
    let binding = DaemonReadBinding::with_repositories(
        scope,
        GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        Arc::new(LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock)).unwrap()),
        fixture.temp.path().join("data"),
        vec![(ProtocolText::try_from(LABEL.to_owned()).unwrap(), admission)],
    )
    .unwrap();
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(TOKEN),
            RemoteIncarnationId::try_from(INSTANCE.to_owned()).unwrap(),
            ProtocolText::try_from("fixture-version".to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });
    let stream = tokio::net::UnixStream::connect(runtime.join("gitvane.sock")).await.unwrap();
    let client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        stream,
        &AuthSecret::from_bytes(TOKEN),
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: HandshakeNonce::try_from("job-fixture-nonce-0001".to_owned()).unwrap(),
            client_version: ProtocolText::try_from("fixture-version".to_owned()).unwrap(),
        },
        TransportLimits::default(),
    )
    .await
    .unwrap();
    let session = client.welcome().session_id.clone();
    let grant = client.repository_grants().repositories[0].grant_id.clone();
    let response =
        client.request(grant, RepositoryOperation::Read(ReadOperation::Branches {})).await.unwrap();
    let request_id = match response {
        RpcResponse::Success(success) => success.id,
        RpcResponse::Failure(failure) => panic!("read failed: {failure:?}"),
    };
    client.shutdown().await.unwrap();
    let query_key = remote_job_id(&session, &request_id.value().to_string()).query_key;
    for operation in ["progress", "cancel"] {
        let runtime_path = runtime.clone();
        let repository = fixture.path.clone();
        let command_query_key = query_key.clone();
        let output = tokio::task::spawn_blocking(move || {
            local_command(&runtime_path, &repository, operation, &command_query_key, true)
        })
        .await
        .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["result"]["job"]["queryKey"], query_key);
        assert_eq!(reply["result"]["phase"]["kind"], "succeeded");
    }
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_prints_file_progress_to_stderr() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(common::TRACKED), "remote diff\n").unwrap();
    let runtime = fixture.temp.path().join("remote-diff-runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    std::fs::write(runtime.join("token"), TOKEN).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&fixture.path).unwrap(),
            &fixture.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&fixture.path).unwrap());
    let binding = DaemonReadBinding::with_repositories(
        scope,
        GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        Arc::new(LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock)).unwrap()),
        fixture.temp.path().join("data"),
        vec![(ProtocolText::try_from(LABEL.to_owned()).unwrap(), admission)],
    )
    .unwrap();
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(TOKEN),
            RemoteIncarnationId::try_from(INSTANCE.to_owned()).unwrap(),
            ProtocolText::try_from("fixture-version".to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _result = server.serve_private_stream(stream).await;
            });
        }
    });
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .arg("--grant")
            .arg(LABEL)
            .arg("diff")
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    assert!(String::from_utf8(output.stderr).unwrap().contains("Diff progress: 1/1"));
    serving.abort();
}
