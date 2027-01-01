use super::*;
use shared_types::flow::FlowPackage;
use shared_types::remote_workers::WorkerProfileLabel;
use test_support::commit_blob_tree;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const SUBTREE_PREFIX: &str = "vendor/imported";
const SUBTREE_SOURCE_FILE: &str = "library.txt";
const SUBTREE_REF: &str = "HEAD";
const SUBMODULE_PATH: &str = "vendor/library";
const SUBMODULE_NETWORK_URL: &str = "https://example.invalid/repo.git";
fn commit_subtree_fixture(repository: &git2::Repository, path: &Path, body: &str) {
    std::fs::write(path.join(SUBTREE_SOURCE_FILE), body).unwrap();
    test_support::stage(repository, SUBTREE_SOURCE_FILE);
    let signature = test_support::signature("Fixture", "fixture@example.test");
    test_support::commit_index(repository, "fixture", &signature);
}

fn leases() -> Arc<agents::LeaseService> {
    Arc::new(agents::LeaseService::new(4, Arc::new(agents::SystemLeaseClock)).unwrap())
}

#[tokio::test]
async fn failed_worker_launch_removes_its_repository_lease_entry() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-worker-launch-failed");
    binding.session_opened(&session).unwrap();
    let grant_id = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let profile_id = WorkerProfileId::try_from("failed-launch".to_owned()).unwrap();
    let profile = WorkerProfile {
        profile_id: profile_id.clone(),
        label: WorkerProfileLabel::try_from("failed-launch".to_owned()).unwrap(),
    };
    let process =
        WorkerProcessProfile::new(PathBuf::from("/bin/sh"), Vec::new(), Vec::new()).unwrap();
    let host = WorkerHost::new(
        vec![(profile, process)],
        WorkerProcessLimits {
            max_runtime: Duration::from_secs(1),
            termination_grace: Duration::from_secs(1),
            drain_deadline: Duration::from_secs(1),
            output_updates: agents::MAX_WORKER_OUTPUT_UPDATES,
        },
        Duration::ZERO,
        Duration::from_secs(1),
    )
    .unwrap();
    let binding = binding.with_worker_host(host);
    let task_id = WorkerTaskId::try_from("failed-launch-task".to_owned()).unwrap();
    let request = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session.session_id,
        incarnation: session.incarnation,
        id: RequestId::new(1).unwrap(),
        grant_id,
        method: RpcMethod::RepositoryWorkerControl,
        params: RepositoryOperation::WorkerControl(WorkerControlOperation::Launch {
            profile_id,
            task_id,
            input: WorkerTaskInput::try_from("input".to_owned()).unwrap(),
        }),
    };
    let requests = [request];
    let launch_population = requests.len();
    assert!(launch_population >= 1);
    for request in requests {
        assert!(binding.execute(request, Cancellation::default()).await.is_err());
    }
    let entries = lock(&binding.worker_repository_leases.state).unwrap();
    assert_eq!(entries.held.len(), 0);
}

use shared_types::JobPhase;
use shared_types::remote_clone::{
    CloneCredentialMode, CloneDepthMode, CloneDestination, CloneTransport, CloneUrl,
    RemoteCloneRequest,
};
use shared_types::remote_protocol::{
    HandshakeNonce, JsonRpcVersion, ProtocolText, RequestId, RpcMethod,
};
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;
use workspace_runtime::repository_scope::{GrantSource, repository_identity_from_directory};
const DEADLINE: Duration = Duration::from_secs(10);
const SESSION_CLOSE_QUIET: Duration = Duration::from_millis(300);
const FLOW_STOP_COMPLETED_OUTCOME: &str = "completed";
const REVOCATION_WAIT: Duration = Duration::from_millis(50);
const CLONE_FIXTURE_URL: &str = "https://127.0.0.1:1/repo.git";

fn welcome(id: &str) -> ServerWelcome {
    ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("nonce-1234567890123456".to_owned()).unwrap(),
        session_id: RemoteSessionId::try_from(id.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("daemon-1234567890123456".to_owned()).unwrap(),
        daemon_version: ProtocolText::try_from("test".to_owned()).unwrap(),
        request_bytes: 4096,
        response_bytes: 4096,
    }
}
fn request(
    welcome: &ServerWelcome,
    grant_id: RemoteGrantId,
    number: u64,
) -> RpcRequest<RepositoryOperation> {
    RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        id: RequestId::new(number).unwrap(),
        grant_id,
        method: RpcMethod::RepositoryRead,
        params: ReadOperation::Branches {}.into(),
    }
}
fn fixture() -> (tempfile::TempDir, Arc<RepositoryScope>, GitScheduler, DaemonReadBinding) {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    enroll(&scope, root.path());
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let binding = DaemonReadBinding::new(
        Arc::clone(&scope),
        scheduler.clone(),
        ReadServices::default(),
        leases(),
        root.path().join(".git/data"),
    );
    (root, scope, scheduler, binding)
}
fn enroll(scope: &RepositoryScope, path: &Path) {
    scope
        .grant_repository_identity(
            repository_identity_from_directory(path).unwrap(),
            path,
            GrantSource::UserDialog,
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn index_progress_answers_when_an_index_moves() {
    let (root, scope, scheduler, mut binding) = fixture();
    let repository = git2::Repository::open(root.path()).unwrap();
    commit_subtree_fixture(&repository, root.path(), "content");
    let history = Arc::new(workspace_runtime::history_index::HistoryIndexService::new(
        Arc::new(store::open_in_memory().unwrap()),
        scope,
        scheduler,
        tokio::runtime::Handle::current(),
        Arc::new(|_| Ok(())),
    ));
    binding.services.history_index = Some(Arc::clone(&history));
    let session = welcome("session-index-progress");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let mut wait = request(&session, grant.clone(), 1);
    wait.params = RepositoryOperation::IndexProgress { seen: Some(0) };
    let mut read = request(&session, grant, 2);
    read.params = ReadOperation::MessageInsights { message: None }.into();
    let (progress, insights) = tokio::join!(
        binding.execute(wait, Cancellation::default()),
        binding.execute(read, Cancellation::default()),
    );
    insights.unwrap();
    assert!(matches!(progress.unwrap(), RepositoryResult::IndexProgress { generation: Some(1..) }));
    tokio::task::spawn_blocking(move || history.shutdown()).await.unwrap().unwrap();
}

struct PendingFlowCancellation {
    entered: Notify,
    cancellation_started: Notify,
    release: Notify,
}

impl workspace_runtime::flow_execution::FlowNodeRunner for PendingFlowCancellation {
    fn execute<'a>(
        &'a self,
        node: &'a shared_types::flow::FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn workspace_runtime::flow_execution::FlowProgress,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<workspace_runtime::flow_execution::FlowNodeResult>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            if node.kind == shared_types::flow::FlowNodeType::AgentsPlan {
                let mut result = workspace_runtime::flow_execution::FlowNodeResult::new(
                    FLOW_STOP_COMPLETED_OUTCOME,
                );
                result.plan = execution.package.plan.clone();
                return Ok(result);
            }
            if node.kind == shared_types::flow::FlowNodeType::AgentsRun {
                self.entered.notify_one();
                progress.cancelled().await;
                self.cancellation_started.notify_one();
                self.release.notified().await;
                return Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged });
            }
            Ok(workspace_runtime::flow_execution::FlowNodeResult::new(FLOW_STOP_COMPLETED_OUTCOME))
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn workspace_runtime::flow_execution::FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn flow_dispatch_refuses_replaced_repository_admission() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-flow-replaced-repository");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    std::fs::rename(root.path().join(".git"), root.path().join(".git-parked")).unwrap();
    git2::Repository::init(root.path()).unwrap();
    let mut read = request(&session, grant.clone(), 1);
    read.params = RepositoryOperation::Flow(FlowOperation::Get { id: "missing".to_owned() });
    assert!(matches!(
        binding.execute(read, Cancellation::default()).await,
        Err(Error::RepositoryPathUnavailable { .. } | Error::RepositoryNotInSession { .. })
    ));
    let mut start = request(&session, grant, 2);
    start.method = RpcMethod::RepositoryMutation;
    start.params = RepositoryOperation::Flow(FlowOperation::Start {
        flow_id: workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
        version: 1,
        package: FlowPackage {
            repository_path: root.path().to_str().unwrap().to_owned(),
            title: "Implement issue".to_owned(),
            brief: "Change code".to_owned(),
            target_branch: "main".to_owned(),
            plan: Some(vec!["Change code".to_owned()]),
            multiplan_approval: None,
        },
        definition: Some(Box::new(workspace_runtime::flows::built_in_definition())),
    });
    assert!(matches!(
        binding.execute(start, Cancellation::default()).await,
        Err(Error::RepositoryPathUnavailable { .. } | Error::RepositoryNotInSession { .. })
    ));
}

#[tokio::test]
async fn revoking_grant_waits_for_admitted_flow_driver_to_stop() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-flow-revocation-driver");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let bound = binding.capture_grant(&session.session_id, &session.incarnation, &grant).unwrap();
    let operation = GrantOperation::begin(Arc::clone(&bound.grant)).unwrap();
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let blocked = Arc::new(PendingFlowCancellation {
        entered: Notify::new(),
        cancellation_started: Notify::new(),
        release: Notify::new(),
    });
    let runner = Arc::new(DaemonFlowRunner {
        inner: blocked.clone(),
        lifecycle: Arc::clone(&binding.lifecycle),
        operation,
        _running: Arc::clone(&binding.lifecycle.flow_runners),
    });
    let service = FlowService::new(Arc::clone(&store), runner);
    let execution = service
        .start_remote(
            workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
            1,
            FlowPackage {
                repository_path: std::fs::canonicalize(root.path())
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned(),
                title: "Implement issue".to_owned(),
                brief: "Change code".to_owned(),
                target_branch: "main".to_owned(),
                plan: Some(vec!["Change code".to_owned()]),
                multiplan_approval: None,
            },
            None,
        )
        .await
        .unwrap();
    drop(service);
    tokio::time::timeout(DEADLINE, blocked.entered.notified()).await.unwrap();
    let revoker = binding;
    let session_id = session.session_id;
    let revoking = tokio::spawn(async move { revoker.revoke_grant(&session_id, &grant).await });
    tokio::time::timeout(DEADLINE, blocked.cancellation_started.notified()).await.unwrap();
    assert!(!revoking.is_finished());
    assert_eq!(
        store.get_flow_execution(execution.id.clone()).await.unwrap().state,
        shared_types::flow::FlowExecutionState::Running
    );
    blocked.release.notify_one();
    assert!(tokio::time::timeout(DEADLINE, revoking).await.unwrap().unwrap().unwrap());
    assert_eq!(
        store.get_flow_execution(execution.id).await.unwrap().state,
        shared_types::flow::FlowExecutionState::Unavailable
    );
}

#[tokio::test]
async fn closing_the_client_session_keeps_an_admitted_flow_running() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-flow-detached-driver");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let bound = binding.capture_grant(&session.session_id, &session.incarnation, &grant).unwrap();
    let operation = GrantOperation::begin(Arc::clone(&bound.grant)).unwrap();
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let blocked = Arc::new(PendingFlowCancellation {
        entered: Notify::new(),
        cancellation_started: Notify::new(),
        release: Notify::new(),
    });
    let runner = Arc::new(DaemonFlowRunner {
        inner: blocked.clone(),
        lifecycle: Arc::clone(&binding.lifecycle),
        operation,
        _running: Arc::clone(&binding.lifecycle.flow_runners),
    });
    let service = FlowService::new(Arc::clone(&store), runner);
    let execution = service
        .start_remote(
            workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
            1,
            FlowPackage {
                repository_path: std::fs::canonicalize(root.path())
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned(),
                title: "Implement issue".to_owned(),
                brief: "Change code".to_owned(),
                target_branch: "main".to_owned(),
                plan: Some(vec!["Change code".to_owned()]),
                multiplan_approval: None,
            },
            None,
        )
        .await
        .unwrap();
    drop(service);
    tokio::time::timeout(DEADLINE, blocked.entered.notified()).await.unwrap();
    drop(bound);
    binding.close_session(&session.session_id).unwrap();
    assert!(
        tokio::time::timeout(SESSION_CLOSE_QUIET, blocked.cancellation_started.notified())
            .await
            .is_err()
    );
    assert_eq!(
        store.get_flow_execution(execution.id).await.unwrap().state,
        shared_types::flow::FlowExecutionState::Running
    );
}

#[tokio::test]
async fn explicit_grants_are_session_and_incarnation_bound_and_reads_use_real_runtime() {
    let (root, _, _, binding) = fixture();
    let first = welcome("session-first-12345678");
    let second = welcome("session-second-1234567");
    binding.session_opened(&first).unwrap();
    binding.session_opened(&second).unwrap();
    let grant = binding.grant_labelled(&first.session_id, root.path(), None).await.unwrap();
    let valid = request(&first, grant.clone(), 1);
    assert_eq!(binding.resolve_grant(&valid).unwrap(), grant);
    assert!(matches!(
        binding.execute(valid, Cancellation::default()).await.unwrap(),
        RepositoryResult::Read(ReadResult::Branches(_))
    ));
    assert!(binding.resolve_grant(&request(&second, grant.clone(), 1)).is_err());
    let mut wrong = request(&first, grant, 2);
    wrong.incarnation = RemoteIncarnationId::try_from("other-daemon-123456789".to_owned()).unwrap();
    assert!(binding.resolve_grant(&wrong).is_err());
}

#[tokio::test]
async fn old_remote_grant_never_inherits_a_reenrolled_scope_generation() {
    let (root, scope, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let old = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let identity = repository_identity_from_directory(root.path()).unwrap();
    assert!(scope.remove(&identity).unwrap().is_some());
    enroll(&scope, root.path());
    assert!(matches!(
        binding.execute(request(&session, old.clone(), 1), Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert!(binding.revoke_grant(&session.session_id, &old).await.unwrap());
    let fresh = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    assert_ne!(old, fresh);
    assert!(binding.resolve_grant(&request(&session, old, 2)).is_err());
    assert!(matches!(
        binding.execute(request(&session, fresh, 3), Cancellation::default()).await.unwrap(),
        RepositoryResult::Read(ReadResult::Branches(_))
    ));
}

#[tokio::test]
async fn session_close_cancels_queued_read_and_keeps_worker_permits_until_completion() {
    let (root, scope, scheduler, binding) = fixture();
    let common = scope.admit(root.path()).unwrap().common().to_path_buf();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::InitialGraph,
                Some(common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let job = job_id(&binding.session(&session.session_id).unwrap(), "1");
    let mut pending = request(&session, grant, 1);
    pending.params = ReadOperation::CommitGraph { seed_filter: None }.into();
    let worker_binding = binding.clone();
    let worker =
        tokio::spawn(async move { worker_binding.execute(pending, Cancellation::default()).await });
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = scheduler.poll(&job) {
                assert_eq!(progress.phase, JobPhase::Queued);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    binding.close_session(&session.session_id).unwrap();
    assert!(matches!(
        tokio::time::timeout(DEADLINE, worker).await.unwrap().unwrap(),
        Err(Error::JobCancelled { .. })
    ));
    assert!(!held.is_finished(), "session cancellation must not release an unrelated worker");
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
}

#[tokio::test]
async fn explicit_host_grant_refuses_unenrolled_paths_and_closed_sessions() {
    let (_, _, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let other = tempfile::tempdir().unwrap();
    git2::Repository::init(other.path()).unwrap();
    assert!(binding.grant_labelled(&session.session_id, other.path(), None).await.is_err());
    binding.close_session(&session.session_id).unwrap();
    assert!(binding.grant_labelled(&session.session_id, other.path(), None).await.is_err());
}

#[tokio::test]
async fn captured_watcher_authority_signals_revocation_without_rebinding_old_grant() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-first-12345678");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_labelled(&welcome.session_id, root.path(), None).await.unwrap();
    let captured =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant).unwrap();
    captured.checkpoint().unwrap();
    assert!(binding.revoke_grant(&welcome.session_id, &grant).await.unwrap());
    tokio::time::timeout(DEADLINE, captured.revoked()).await.unwrap();
    assert!(matches!(captured.checkpoint(), Err(Error::RepositoryNotInSession { .. })));
    let fresh = binding.grant_labelled(&welcome.session_id, root.path(), None).await.unwrap();
    let captured =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &fresh).unwrap();
    binding.close_session(&welcome.session_id).unwrap();
    tokio::time::timeout(DEADLINE, captured.revoked()).await.unwrap();
    assert!(matches!(captured.checkpoint(), Err(Error::ProcessStateUnavailable { .. })));
}

#[tokio::test(start_paused = true)]
async fn failed_watcher_retries_with_capped_backoff_then_reports_exhaustion() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-watch-retry-12345678");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_labelled(&welcome.session_id, root.path(), None).await.unwrap();
    let repository =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant).unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&attempts);
    let worker = tokio::spawn(async move {
        run_watch_with_retry(&repository, move || {
            let attempt = observed.fetch_add(1, Ordering::AcqRel) + 1;
            async move { Err(Error::Validation { reason: format!("watcher failure {attempt}") }) }
        })
        .await
    });
    tokio::task::yield_now().await;
    assert_eq!(attempts.load(Ordering::Acquire), 1);
    let delays_ms = [100, 200, 400, 800, 1_600, 2_000, 2_000];
    assert_eq!(delays_ms.len(), WATCH_RETRY_MAX_ATTEMPTS as usize - 1);
    for (index, delay_ms) in delays_ms.into_iter().enumerate() {
        tokio::time::advance(Duration::from_millis(delay_ms - 1)).await;
        assert_eq!(attempts.load(Ordering::Acquire), index + 1);
        tokio::time::advance(Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(attempts.load(Ordering::Acquire), index + 2);
    }
    assert!(matches!(
        worker.await.unwrap(),
        Err(Error::RemoteWatchRetriesExhausted {
            attempts: WATCH_RETRY_MAX_ATTEMPTS,
            reason,
        }) if reason == (Error::Validation {
            reason: format!("watcher failure {WATCH_RETRY_MAX_ATTEMPTS}"),
        }).to_string()
    ));
    assert_eq!(attempts.load(Ordering::Acquire), WATCH_RETRY_MAX_ATTEMPTS as usize);
}

#[tokio::test(start_paused = true)]
async fn watcher_revocation_cancels_pending_backoff() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-watch-revoke-12345678");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_labelled(&welcome.session_id, root.path(), None).await.unwrap();
    let repository =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant).unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&attempts);
    let worker = tokio::spawn(async move {
        run_watch_with_retry(&repository, move || {
            observed.fetch_add(1, Ordering::AcqRel);
            async { Ok(WatchOutcome::Restart) }
        })
        .await
    });
    tokio::task::yield_now().await;
    assert_eq!(attempts.load(Ordering::Acquire), 1);
    assert!(binding.revoke_grant(&welcome.session_id, &grant).await.unwrap());
    assert!(worker.await.unwrap().is_ok());
    tokio::time::advance(WATCH_RETRY_MAX_BACKOFF).await;
    assert_eq!(attempts.load(Ordering::Acquire), 1);
}

fn mutation_request(
    welcome: &ServerWelcome,
    grant: RemoteGrantId,
    number: u64,
    operation: workspace_runtime::mutations::MutationOperation,
) -> RpcRequest<RepositoryOperation> {
    let mut request = request(welcome, grant, number);
    request.method = RpcMethod::RepositoryMutation;
    request.params = operation.into();
    request
}

fn subtree_request(
    welcome: &ServerWelcome,
    grant: RemoteGrantId,
    number: u64,
    operation: TransportOperation,
) -> RpcRequest<RepositoryOperation> {
    let mut request = request(welcome, grant, number);
    request.method = RpcMethod::RepositoryTransport;
    request.params = RepositoryOperation::Transport(operation);
    request
}

#[tokio::test]
async fn subtree_add_and_pull_require_a_separate_session_grant_for_local_source() {
    use shared_types::{SubtreeAddRequest, SubtreePullRequest};
    use workspace_runtime::transport::TransportResult;

    let (destination, scope, _, binding) = fixture();
    let binding =
        binding.with_transport_credentials(Arc::new(providers_remote::HostSshAgent::disabled()));
    let source = tempfile::tempdir().unwrap();
    let destination_repo = git2::Repository::open(destination.path()).unwrap();
    let source_repo = git2::Repository::init(source.path()).unwrap();
    commit_subtree_fixture(&destination_repo, destination.path(), "destination\n");
    commit_subtree_fixture(&source_repo, source.path(), "first\n");
    destination_repo.config().unwrap().set_str("user.name", "Fixture").unwrap();
    destination_repo.config().unwrap().set_str("user.email", "fixture@example.test").unwrap();
    enroll(&scope, source.path());
    let session = welcome("subtree-source-grants");
    binding.session_opened(&session).unwrap();
    let destination_grant =
        binding.grant_labelled(&session.session_id, destination.path(), None).await.unwrap();
    let source_url = source.path().to_str().unwrap().to_owned();
    let add = || TransportOperation::AddSubtree {
        request: SubtreeAddRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: source_url.clone(),
            git_ref: SUBTREE_REF.to_owned(),
            squash: true,
            address_confirmed: false,
            configured_remote: None,
        },
    };
    let denied = subtree_request(&session, destination_grant.clone(), 1, add());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert!(!destination.path().join(SUBTREE_PREFIX).exists());

    let missing = subtree_request(
        &session,
        destination_grant.clone(),
        6,
        TransportOperation::AddSubtree {
            request: SubtreeAddRequest {
                prefix: SUBTREE_PREFIX.to_owned(),
                remote_url: source.path().join("missing").to_str().unwrap().to_owned(),
                git_ref: SUBTREE_REF.to_owned(),
                squash: true,
                address_confirmed: false,
                configured_remote: None,
            },
        },
    );
    assert!(matches!(
        binding.execute(missing, Cancellation::default()).await,
        Err(Error::RepositoryPathUnavailable { .. })
    ));

    let file_url = format!("file://{source_url}");
    let denied_file = subtree_request(
        &session,
        destination_grant.clone(),
        5,
        TransportOperation::AddSubtree {
            request: SubtreeAddRequest {
                prefix: SUBTREE_PREFIX.to_owned(),
                remote_url: file_url,
                git_ref: SUBTREE_REF.to_owned(),
                squash: true,
                address_confirmed: false,
                configured_remote: None,
            },
        },
    );
    assert!(matches!(
        binding.execute(denied_file, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));

    let source_grant =
        binding.grant_labelled(&session.session_id, source.path(), None).await.unwrap();
    let allowed = subtree_request(&session, destination_grant.clone(), 2, add());
    assert!(matches!(
        binding.execute(allowed, Cancellation::default()).await.unwrap(),
        RepositoryResult::Transport(TransportResult::AddSubtree(_))
    ));
    assert_eq!(
        std::fs::read_to_string(destination.path().join(SUBTREE_PREFIX).join(SUBTREE_SOURCE_FILE))
            .unwrap(),
        "first\n"
    );

    commit_subtree_fixture(&source_repo, source.path(), "second\n");
    let pull = || TransportOperation::PullSubtree {
        request: SubtreePullRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: source_url.clone(),
            git_ref: SUBTREE_REF.to_owned(),
            squash: true,
            address_confirmed: false,
            configured_remote: None,
        },
    };
    assert!(binding.revoke_grant(&session.session_id, &source_grant).await.unwrap());
    let denied = subtree_request(&session, destination_grant.clone(), 3, pull());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert_eq!(
        std::fs::read_to_string(destination.path().join(SUBTREE_PREFIX).join(SUBTREE_SOURCE_FILE))
            .unwrap(),
        "first\n"
    );
    binding.grant_labelled(&session.session_id, source.path(), None).await.unwrap();
    let allowed = subtree_request(&session, destination_grant, 4, pull());
    assert!(matches!(
        binding.execute(allowed, Cancellation::default()).await.unwrap(),
        RepositoryResult::Transport(TransportResult::PullSubtree(_))
    ));
    assert_eq!(
        std::fs::read_to_string(destination.path().join(SUBTREE_PREFIX).join(SUBTREE_SOURCE_FILE))
            .unwrap(),
        "second\n"
    );
}

#[tokio::test]
async fn submodule_update_requires_a_separate_session_grant_for_local_source() {
    use workspace_runtime::mutations::{MutationOperation, MutationResult};

    let (destination, scope, _, binding) = fixture();
    let source = tempfile::tempdir().unwrap();
    let destination_repo = git2::Repository::open(destination.path()).unwrap();
    let source_repo = git2::Repository::init(source.path()).unwrap();
    commit_subtree_fixture(&destination_repo, destination.path(), "destination\n");
    commit_subtree_fixture(&source_repo, source.path(), "first\n");
    let recorded = source_repo.head().unwrap().target().unwrap();
    let source_url = source.path().to_str().unwrap();
    let mut submodule =
        destination_repo.submodule(source_url, Path::new(SUBMODULE_PATH), true).unwrap();
    std::fs::remove_dir_all(destination.path().join(SUBMODULE_PATH)).unwrap();
    git2::Repository::clone(source_url, destination.path().join(SUBMODULE_PATH)).unwrap();
    submodule.add_to_index(false).unwrap();
    submodule.add_finalize().unwrap();
    let mut index = destination_repo.index().unwrap();
    index.add_path(Path::new(".gitmodules")).unwrap();
    index.write().unwrap();
    let tree = destination_repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let parent = destination_repo.head().unwrap().peel_to_commit().unwrap();
    destination_repo
        .commit(Some("HEAD"), &signature, &signature, "submodule", &tree, &[&parent])
        .unwrap();
    commit_subtree_fixture(&source_repo, source.path(), "second\n");
    std::fs::remove_dir_all(destination.path().join(SUBMODULE_PATH)).unwrap();
    git2::Repository::clone(source_url, destination.path().join(SUBMODULE_PATH)).unwrap();
    let child = git2::Repository::open(destination.path().join(SUBMODULE_PATH)).unwrap();
    let newer = child.head().unwrap().target().unwrap();
    assert_ne!(newer, recorded);

    enroll(&scope, source.path());
    let session = welcome("submodule-source-grants");
    binding.session_opened(&session).unwrap();
    let destination_grant =
        binding.grant_labelled(&session.session_id, destination.path(), None).await.unwrap();
    let update = || MutationOperation::UpdateSubmoduleToRecordedCommit {
        submodule_path: SUBMODULE_PATH.to_owned(),
    };
    let denied = mutation_request(&session, destination_grant.clone(), 1, update());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert_eq!(child.head().unwrap().target(), Some(newer));

    let source_grant =
        binding.grant_labelled(&session.session_id, source.path(), None).await.unwrap();
    let alternate = tempfile::tempdir().unwrap();
    git2::Repository::init(alternate.path()).unwrap();
    enroll(&scope, alternate.path());
    child.remote_set_url("origin", alternate.path().to_str().unwrap()).unwrap();
    let denied = mutation_request(&session, destination_grant.clone(), 2, update());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert_eq!(child.head().unwrap().target(), Some(newer));

    child.remote_set_url("origin", source_url).unwrap();
    let allowed = mutation_request(&session, destination_grant.clone(), 3, update());
    assert!(matches!(
        binding.execute(allowed, Cancellation::default()).await.unwrap(),
        RepositoryResult::Mutation(MutationResult::UpdateSubmoduleToRecordedCommit(()))
    ));
    assert_eq!(child.head().unwrap().target(), Some(recorded));

    child.remote_set_url("origin", SUBMODULE_NETWORK_URL).unwrap();
    let denied = mutation_request(&session, destination_grant.clone(), 4, update());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::Validation { reason }) if reason == copy::LOCAL_SOURCE_REFUSED
    ));

    child.remote_delete("origin").unwrap();
    let denied = mutation_request(&session, destination_grant.clone(), 5, update());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::Validation { reason }) if reason == copy::LOCAL_SOURCE_REFUSED
    ));

    std::fs::remove_dir_all(destination.path().join(SUBMODULE_PATH)).unwrap();
    assert!(binding.revoke_grant(&session.session_id, &source_grant).await.unwrap());
    let denied = mutation_request(&session, destination_grant, 6, update());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert!(!destination.path().join(SUBMODULE_PATH).exists());
}

#[tokio::test]
async fn submodule_update_fetches_from_admitted_source_after_alias_is_retargeted() {
    use workspace_runtime::mutations::{MutationOperation, MutationResult};

    let (destination, scope, scheduler, binding) = fixture();
    let source = tempfile::tempdir().unwrap();
    let alternate = tempfile::tempdir().unwrap();
    let alias_root = tempfile::tempdir().unwrap();
    let alias = alias_root.path().join("source-alias");
    let destination_repo = git2::Repository::open(destination.path()).unwrap();
    let source_repo = git2::Repository::init(source.path()).unwrap();
    let alternate_repo = git2::Repository::init(alternate.path()).unwrap();
    commit_subtree_fixture(&destination_repo, destination.path(), "destination\n");
    commit_subtree_fixture(&source_repo, source.path(), "first\n");
    commit_subtree_fixture(&alternate_repo, alternate.path(), "alternate\n");
    std::os::unix::fs::symlink(source.path(), &alias).unwrap();
    let alias_url = alias.to_str().unwrap();
    let mut submodule =
        destination_repo.submodule(alias_url, Path::new(SUBMODULE_PATH), true).unwrap();
    std::fs::remove_dir_all(destination.path().join(SUBMODULE_PATH)).unwrap();
    git2::Repository::clone(alias_url, destination.path().join(SUBMODULE_PATH)).unwrap();
    submodule.add_to_index(false).unwrap();
    submodule.add_finalize().unwrap();
    let child = git2::Repository::open(destination.path().join(SUBMODULE_PATH)).unwrap();
    commit_subtree_fixture(&source_repo, source.path(), "recorded\n");
    let recorded = source_repo.head().unwrap().target().unwrap();
    assert!(child.find_commit(recorded).is_err());
    let mut index = destination_repo.index().unwrap();
    index.add_path(Path::new(".gitmodules")).unwrap();
    let mut entry = index.get_path(Path::new(SUBMODULE_PATH), 0).unwrap();
    entry.id = recorded;
    index.add(&entry).unwrap();
    index.write().unwrap();
    let tree = destination_repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let parent = destination_repo.head().unwrap().peel_to_commit().unwrap();
    destination_repo
        .commit(Some("HEAD"), &signature, &signature, "submodule", &tree, &[&parent])
        .unwrap();

    enroll(&scope, source.path());
    let session = welcome("submodule-source-swap");
    binding.session_opened(&session).unwrap();
    let destination_grant =
        binding.grant_labelled(&session.session_id, destination.path(), None).await.unwrap();
    binding.grant_labelled(&session.session_id, source.path(), None).await.unwrap();
    let common = scope.admit(destination.path()).unwrap().common().to_path_buf();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    started.await.unwrap();
    let job = job_id(&binding.session(&session.session_id).unwrap(), "1");
    let request = mutation_request(
        &session,
        destination_grant,
        1,
        MutationOperation::UpdateSubmoduleToRecordedCommit {
            submodule_path: SUBMODULE_PATH.to_owned(),
        },
    );
    let executor = binding;
    let mutation =
        tokio::spawn(async move { executor.execute(request, Cancellation::default()).await });
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = scheduler.poll(&job) {
                assert_eq!(progress.phase, JobPhase::Queued);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(alternate.path(), &alias).unwrap();
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert!(matches!(
        mutation.await.unwrap().unwrap(),
        RepositoryResult::Mutation(MutationResult::UpdateSubmoduleToRecordedCommit(()))
    ));
    assert_eq!(child.head().unwrap().target(), Some(recorded));
    assert!(child.find_commit(alternate_repo.head().unwrap().target().unwrap()).is_err());
}

#[tokio::test]
async fn remote_submodule_mutations_reject_symlink_components_on_host() {
    use workspace_runtime::mutations::MutationOperation;

    let (repository, _, _, binding) = fixture();
    std::fs::create_dir(repository.path().join("vendor")).unwrap();
    std::os::unix::fs::symlink("vendor", repository.path().join("alias")).unwrap();
    let session = welcome("submodule-alias-grant");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, repository.path(), None).await.unwrap();
    let alias = "alias/library".to_owned();
    for (number, operation) in [
        MutationOperation::InitSubmodule { submodule_path: alias.clone() },
        MutationOperation::SyncSubmoduleUrl { submodule_path: alias.clone() },
        MutationOperation::UpdateSubmoduleToRecordedCommit { submodule_path: alias },
    ]
    .into_iter()
    .enumerate()
    {
        let request = mutation_request(&session, grant.clone(), number as u64 + 1, operation);
        assert!(matches!(
            binding.execute(request, Cancellation::default()).await,
            Err(Error::Validation { reason }) if reason == "subproject path contains a symlink component"
        ));
    }
}

#[tokio::test]
async fn revocation_drains_an_admitted_save_before_returning() {
    use shared_types::{WorkingFileRead, WorkingFileSaveRequest};
    use workspace_runtime::mutations::MutationOperation;

    let (root, scope, scheduler, binding) = fixture();
    let file = root.path().join("change.txt");
    std::fs::write(&file, "before\n").unwrap();
    let path = root.path().to_str().unwrap();
    let working_file = engine_git::read_working_file(path, "change.txt").unwrap();
    let WorkingFileRead::Editable { version, .. } = working_file else {
        panic!("expected editable working file: {working_file:?}");
    };
    let session = welcome("session-save-revoke-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let common = scope.admit(root.path()).unwrap().common().to_path_buf();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    started.await.unwrap();
    let job = job_id(&binding.session(&session.session_id).unwrap(), "1");
    let pending = mutation_request(
        &session,
        grant.clone(),
        1,
        MutationOperation::SaveWorkingFile {
            request: WorkingFileSaveRequest {
                path: "change.txt".to_owned(),
                content: "after\n".to_owned(),
                version,
            },
        },
    );
    let executor = binding.clone();
    let mutation =
        tokio::spawn(async move { executor.execute(pending, Cancellation::default()).await });
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = scheduler.poll(&job) {
                assert_eq!(progress.phase, JobPhase::Queued);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let revoker = binding;
    let session_id = session.session_id.clone();
    let mut revocation =
        tokio::spawn(async move { revoker.revoke_grant(&session_id, &grant).await });
    assert!(tokio::time::timeout(REVOCATION_WAIT, &mut revocation).await.is_err());
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert!(mutation.await.unwrap().is_err());
    assert!(revocation.await.unwrap().unwrap());
    assert_eq!(std::fs::read_to_string(file).unwrap(), "before\n");
}

#[tokio::test]
async fn remote_mutation_uses_the_same_lease_service_and_rejects_a_forged_read_method() {
    use workspace_runtime::mutations::{MutationOperation, MutationResult};
    let (root, _, _, binding) = fixture();
    std::fs::write(root.path().join("change.txt"), "change\n").unwrap();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let admission = binding
        .capture_grant(&session.session_id, &session.incarnation, &grant)
        .unwrap()
        .admission();
    let gate = LeaseMutationAdmission::new(Arc::clone(&binding.scope), Arc::clone(&binding.leases));
    let worktree = gate.admit_worktree(admission).unwrap();
    let owner = binding.leases.open_session("Agent fixture").unwrap();
    let worker =
        binding.leases.acquire(&owner, &worktree, "fixture-task", Duration::from_secs(30)).unwrap();
    let operation = MutationOperation::StageFile { path: "change.txt".to_owned() };
    let mut forged = mutation_request(&session, grant.clone(), 1, operation.clone());
    forged.method = RpcMethod::RepositoryRead;
    assert!(binding.resolve_grant(&forged).is_err());
    assert!(matches!(
        binding
            .execute(
                mutation_request(&session, grant.clone(), 2, operation.clone()),
                Cancellation::default()
            )
            .await,
        Err(Error::WorktreeOccupiedByAgent { .. })
    ));
    let repository = git2::Repository::open(root.path()).unwrap();
    assert!(repository.index().unwrap().get_path(Path::new("change.txt"), 0).is_none());
    drop(worker);
    assert!(matches!(
        binding
            .execute(mutation_request(&session, grant, 3, operation), Cancellation::default())
            .await
            .unwrap(),
        RepositoryResult::Mutation(MutationResult::StageFile(()))
    ));
    let mut index = repository.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new("change.txt"), 0).is_some());
}

#[tokio::test]
async fn queued_remote_mutation_cannot_inherit_a_reenrolled_original_grant() {
    use workspace_runtime::mutations::MutationOperation;
    let (root, scope, scheduler, binding) = fixture();
    std::fs::write(root.path().join("change.txt"), "change\n").unwrap();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let common = scope.admit(root.path()).unwrap().common().to_path_buf();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    started.await.unwrap();
    let job = job_id(&binding.session(&session.session_id).unwrap(), "1");
    let current = binding;
    let pending = mutation_request(
        &session,
        grant,
        1,
        MutationOperation::StageFile { path: "change.txt".to_owned() },
    );
    let mutation =
        tokio::spawn(async move { current.execute(pending, Cancellation::default()).await });
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = scheduler.poll(&job) {
                assert_eq!(progress.phase, JobPhase::Queued);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let identity = repository_identity_from_directory(root.path()).unwrap();
    scope.remove(&identity).unwrap();
    enroll(&scope, root.path());
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert!(matches!(mutation.await.unwrap(), Err(Error::RepositoryNotInSession { .. })));
    assert!(
        git2::Repository::open(root.path())
            .unwrap()
            .index()
            .unwrap()
            .get_path(Path::new("change.txt"), 0)
            .is_none()
    );
}

#[tokio::test]
async fn running_mutation_cancellation_preserves_its_actual_successful_completion() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let job = JobId { query_key: "running-mutation-fixture".to_owned(), sequence: 1 };
    let cancellation = Cancellation::default();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let current_scheduler = scheduler.clone();
    let current_job = job.clone();
    let current_cancel = cancellation.clone();
    let execution = tokio::spawn(async move {
        let future = current_scheduler.run(
            GitOperationKind::Mutation,
            None,
            Some(current_job.clone()),
            move |_| {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE).unwrap();
                Ok(42u32)
            },
        );
        cancellable(
            &current_scheduler,
            &current_job,
            RpcMethod::RepositoryMutation,
            false,
            current_cancel,
            future,
        )
        .await
    });
    started.await.unwrap();
    cancellation.request();
    assert_eq!(
        scheduler.cancel_queued_mutation(&job).unwrap(),
        workspace_runtime::jobs::MutationCancellation::AlreadyRunningOrFinished
    );
    release.send(()).unwrap();
    assert_eq!(execution.await.unwrap().unwrap(), 42);
}

fn host_clone_request(
    welcome: &ServerWelcome,
    grant: RemoteGrantId,
    number: u64,
    operation: CloneOperation,
) -> RpcRequest<RepositoryOperation> {
    let mut request = request(welcome, grant, number);
    request.method = RpcMethod::HostClone;
    request.params = operation.into();
    request
}

fn existing_destination(root: &Path) -> PathBuf {
    let destination = root.join("already-exists");
    std::fs::create_dir(&destination).unwrap();
    destination
}

fn clone_request(destination: &Path) -> RemoteCloneRequest {
    RemoteCloneRequest::new(
        CloneUrl::try_from(CLONE_FIXTURE_URL.to_owned()).unwrap(),
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .unwrap()
}

#[tokio::test]
async fn host_clone_rejects_destination_inside_an_admitted_repository() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let host_grant = binding.host_grant(&session.session_id).unwrap();
    binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let destination = root.path().join("nested-clone");
    let operation = CloneOperation::Start(clone_request(&destination));
    let request = host_clone_request(&session, host_grant, 1, operation);

    assert!(matches!(
        binding.execute(request, Cancellation::default()).await,
        Err(Error::RemoteClone { reason: shared_errors::RemoteCloneRefusal::InvalidDestination })
    ));
    assert!(!destination.exists());
}

#[tokio::test]
async fn host_clone_start_refuses_a_local_transport_source() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let host_grant = binding.host_grant(&session.session_id).unwrap();
    let destination = root.path().join("local-source-clone");
    let source = CloneUrl::try_from(root.path().to_str().unwrap().to_owned()).unwrap();
    assert_eq!(source.transport(), CloneTransport::Local);
    let clone_request = RemoteCloneRequest::new(
        source,
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .unwrap();
    let operation = CloneOperation::Start(clone_request);
    let request = host_clone_request(&session, host_grant, 1, operation);
    let result = binding.execute(request, Cancellation::default()).await;
    assert!(matches!(
        result,
        Err(Error::RemoteClone { reason: shared_errors::RemoteCloneRefusal::UnsupportedTransport })
    ));
    assert!(!destination.exists());
}

#[tokio::test]
async fn host_clone_rejects_a_repository_grant_in_place_of_the_host_grant() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let repository_grant =
        binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let destination = existing_destination(root.path());
    let operation = CloneOperation::Start(clone_request(&destination));
    let request = host_clone_request(&session, repository_grant, 1, operation);
    assert!(binding.resolve_grant(&request).is_err());
    assert!(binding.execute(request, Cancellation::default()).await.is_err());
}

#[tokio::test]
async fn host_clone_rejects_a_foreign_session_and_incarnation() {
    let (root, _, _, binding) = fixture();
    let first = welcome("session-first-12345678");
    let second = welcome("session-second-1234567");
    binding.session_opened(&first).unwrap();
    binding.session_opened(&second).unwrap();
    let host_grant = binding.host_grant(&first.session_id).unwrap();
    let destination = existing_destination(root.path());
    let operation = CloneOperation::Start(clone_request(&destination));
    assert!(
        binding
            .resolve_grant(&host_clone_request(&second, host_grant.clone(), 1, operation.clone()))
            .is_err()
    );
    let mut wrong_incarnation = host_clone_request(&first, host_grant, 2, operation);
    wrong_incarnation.incarnation =
        RemoteIncarnationId::try_from("other-daemon-123456789".to_owned()).unwrap();
    assert!(binding.resolve_grant(&wrong_incarnation).is_err());
}

#[tokio::test]
async fn repository_transport_uses_exact_session_grant_and_real_fetch() {
    let (root, _, _, binding) = fixture();
    let binding =
        binding.with_transport_credentials(Arc::new(providers_remote::HostSshAgent::disabled()));
    let remote_root = tempfile::tempdir().unwrap();
    let remote = git2::Repository::init_bare(remote_root.path()).unwrap();
    let signature = test_support::signature("Fixture", "fixture@example.test");
    let tip = commit_blob_tree(&remote, Some("refs/heads/main"), &[], &[], "fixture", &signature);
    let local = git2::Repository::open(root.path()).unwrap();
    local.remote("origin", remote_root.path().to_str().unwrap()).unwrap();
    let first = welcome("transport-session-first");
    let second = welcome("transport-session-second");
    binding.session_opened(&first).unwrap();
    binding.session_opened(&second).unwrap();
    let grant = binding.grant_labelled(&first.session_id, root.path(), None).await.unwrap();
    let transport_request = |session: &ServerWelcome, number| {
        let mut call = request(session, grant.clone(), number);
        call.method = RpcMethod::RepositoryTransport;
        call.params = RepositoryOperation::Transport(TransportOperation::Fetch {
            request: shared_types::FetchRequest {
                remote_name: "origin".into(),
                refspecs: vec!["refs/heads/main:refs/remotes/origin/main".into()],
                prune: false,
                download_tags: false,
            },
        });
        call
    };
    let mut wrong_incarnation = transport_request(&first, 2);
    wrong_incarnation.incarnation =
        RemoteIncarnationId::try_from("wrong-incarnation".to_owned()).unwrap();
    for call in [transport_request(&second, 1), wrong_incarnation] {
        assert!(binding.execute(call, Cancellation::default()).await.is_err());
        assert!(local.find_commit(tip).is_err());
    }
    let result =
        binding.execute(transport_request(&first, 3), Cancellation::default()).await.unwrap();
    assert!(matches!(
        result,
        RepositoryResult::Transport(workspace_runtime::transport::TransportResult::Fetch(_))
    ));
    assert_eq!(local.refname_to_id("refs/remotes/origin/main").unwrap(), tip);
    assert!(binding.revoke_grant(&first.session_id, &grant).await.unwrap());
    assert!(binding.execute(transport_request(&first, 4), Cancellation::default()).await.is_err());
}

#[tokio::test]
async fn remote_job_control_refuses_missing_and_replaced_repository_admissions() {
    for replaced in [false, true] {
        let (root, _, _, binding) = fixture();
        let origin = welcome("job-admission-origin-session");
        binding.session_opened(&origin).unwrap();
        let grant = binding.grant_labelled(&origin.session_id, root.path(), None).await.unwrap();
        assert!(matches!(
            binding.execute(request(&origin, grant.clone(), 31), Cancellation::default()).await,
            Ok(RepositoryResult::Read(_))
        ));
        let job = job_id(&binding.session(&origin.session_id).unwrap(), "31");
        std::fs::rename(root.path().join(".git"), root.path().join(".git-parked")).unwrap();
        if replaced {
            git2::Repository::init(root.path()).unwrap();
        }
        let mut progress = request(&origin, grant.clone(), 32);
        progress.method = RpcMethod::RepositoryJobProgress;
        progress.params = RepositoryOperation::JobProgress(job.clone());
        assert!(matches!(
            binding.execute(progress, Cancellation::default()).await,
            Err(error) if shared_errors::is_repository_unavailable_code(error.code())
        ));
        let mut cancel = request(&origin, grant, 33);
        cancel.method = RpcMethod::RepositoryJobCancel;
        cancel.params = RepositoryOperation::JobCancel(JobCancelRequest {
            job,
            reason: JobCancellationReason::RequestedByUser,
        });
        assert!(matches!(
            binding.execute(cancel, Cancellation::default()).await,
            Err(error) if shared_errors::is_repository_unavailable_code(error.code())
        ));
    }
}

fn local_check_request(
    session: &ServerWelcome,
    grant: RemoteGrantId,
    operation: LocalCheckOperation,
) -> RpcRequest<RepositoryOperation> {
    let mut request = request(session, grant, 1);
    request.method = operation.method();
    request.params = RepositoryOperation::LocalCheck(operation);
    request
}

fn check_definition() -> shared_types::LocalCheckDefinition {
    shared_types::LocalCheckDefinition {
        name: "verify".to_owned(),
        program: "sh".to_owned(),
        args: vec!["-c".to_owned(), "exit 0".to_owned()],
        timeout_secs: shared_types::MAX_LOCAL_CHECK_TIMEOUT_SECS,
    }
}

#[tokio::test]
async fn local_check_definition_mutations_refuse_cancelled_invalid_and_revoked_requests() {
    let (root, _, _, binding) = fixture();
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let binding = binding.with_preview_mapping_opener(move || Ok(Arc::clone(&store)));
    let session = welcome("session-check-refusals-0001");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_labelled(&session.session_id, root.path(), None).await.unwrap();
    let set = local_check_request(
        &session,
        grant.clone(),
        LocalCheckOperation::Set { definition: check_definition() },
    );
    let cancellation = Cancellation::default();
    cancellation.request();
    assert!(matches!(
        binding.execute(set.clone(), cancellation).await,
        Err(Error::JobCancelled { .. })
    ));
    let mut invalid = check_definition();
    invalid.program.clear();
    let invalid = local_check_request(
        &session,
        grant.clone(),
        LocalCheckOperation::Set { definition: invalid },
    );
    assert!(matches!(
        binding.execute(invalid, Cancellation::default()).await,
        Err(Error::Validation { .. })
    ));
    let remove = local_check_request(
        &session,
        grant.clone(),
        LocalCheckOperation::Remove { name: "verify".to_owned() },
    );
    assert!(matches!(
        binding.execute(remove, Cancellation::default()).await.unwrap(),
        RepositoryResult::LocalCheck(LocalCheckResult::Remove(false))
    ));
    assert!(binding.revoke_grant(&session.session_id, &grant).await.unwrap());
    assert!(binding.execute(set, Cancellation::default()).await.is_err());
}

#[test]
fn agent_run_host_preserves_incompatible_schema_refusal() {
    let host = AgentRunHost::new();
    host.unavailable(&Error::PeerDatabaseNewer { version_found: 126, version_expected: 125 })
        .expect("record incompatibility");
    let error = match host.current() {
        Ok(_) => panic!("incompatible host admitted work"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        Error::PeerDatabaseNewer { version_found: 126, version_expected: 125 }
    ));
    host.unavailable(&Error::StoreBusy { operation: "open", table: "state".to_owned() })
        .expect("record busy state");
    assert!(matches!(
        host.current(),
        Err(Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::StoreBusy })
    ));
}

#[tokio::test]
async fn local_subtree_push_respects_destination_publication_lease() {
    let (source, scope, _, binding) = fixture();
    let binding =
        binding.with_transport_credentials(Arc::new(providers_remote::HostSshAgent::disabled()));
    let library = tempfile::tempdir().unwrap();
    commit_subtree_fixture(
        &git2::Repository::init(library.path()).unwrap(),
        library.path(),
        "library\n",
    );
    let destination = tempfile::tempdir().unwrap();
    let target = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(library.path().to_str().unwrap(), destination.path())
        .unwrap();
    let repository = git2::Repository::open(source.path()).unwrap();
    commit_subtree_fixture(&repository, source.path(), "source\n");
    repository.config().unwrap().set_str("user.name", "Fixture").unwrap();
    repository.config().unwrap().set_str("user.email", "fixture@example.test").unwrap();
    engine_git::add_subtree_with_remote(
        source.path().to_str().unwrap(),
        &shared_types::SubtreeAddRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: destination.path().to_str().unwrap().to_owned(),
            git_ref: "HEAD".to_owned(),
            squash: true,
            address_confirmed: false,
            configured_remote: None,
        },
        &engine_git::MissingCredentialSource,
        engine_git::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    enroll(&scope, destination.path());
    let session = welcome("subtree-push-destination-lease");
    binding.session_opened(&session).unwrap();
    let source_grant =
        binding.grant_labelled(&session.session_id, source.path(), None).await.unwrap();
    binding.grant_labelled(&session.session_id, destination.path(), None).await.unwrap();
    let lease = hold_repository_lease(
        Arc::clone(&scope),
        Arc::new(scope.admit(destination.path()).unwrap()),
        "worker",
        "destination",
    )
    .unwrap();
    let mut push = request(&session, source_grant.clone(), 1);
    push.method = RpcMethod::RepositoryTransport;
    push.params = RepositoryOperation::Transport(TransportOperation::PushSubtree {
        request: shared_types::SubtreePushRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: destination.path().to_str().unwrap().to_owned(),
            git_ref: "exported".to_owned(),
            configured_remote: None,
            lfs_allowed: Vec::new(),
        },
    });
    let error = binding.execute(push.clone(), Cancellation::default()).await.unwrap_err();
    assert!(matches!(error, Error::RepositoryScopeBusy), "{error:?}");
    assert!(target.find_reference("refs/heads/exported").is_err());
    drop(lease);
    push.id = RequestId::new(2).unwrap();
    binding.execute(push, Cancellation::default()).await.unwrap();
    assert!(target.find_reference("refs/heads/exported").is_ok());
}

#[tokio::test]
async fn submodule_address_change_and_transport_update_require_a_grant_for_a_local_source() {
    use workspace_runtime::mutations::{MutationOperation, MutationResult};
    use workspace_runtime::transport::TransportResult;

    let (destination, scope, _, binding) = fixture();
    let binding =
        binding.with_transport_credentials(Arc::new(providers_remote::HostSshAgent::disabled()));
    let source = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let destination_repo = git2::Repository::open(destination.path()).unwrap();
    commit_subtree_fixture(&destination_repo, destination.path(), "destination\n");
    for folder in [source.path(), other.path()] {
        let repository = git2::Repository::init(folder).unwrap();
        commit_subtree_fixture(&repository, folder, "library\n");
    }
    engine_git::add_submodule(
        destination.path().to_str().unwrap(),
        &shared_types::SubmoduleAddRequest {
            url: source.path().canonicalize().unwrap().to_str().unwrap().to_owned(),
            path: SUBMODULE_PATH.to_owned(),
            branch: None,
            resolved_url: None,
        },
        &engine_git::MissingCredentialSource,
        &|_, _| Ok(()),
        &|_| Ok(()),
    )
    .unwrap();
    let declarations = destination.path().join(".gitmodules");
    let before = std::fs::read_to_string(&declarations).unwrap();
    enroll(&scope, other.path());
    let session = welcome("submodule-address-grants");
    binding.session_opened(&session).unwrap();
    let destination_grant =
        binding.grant_labelled(&session.session_id, destination.path(), None).await.unwrap();
    let change = || MutationOperation::SetSubmoduleUrl {
        submodule_path: SUBMODULE_PATH.to_owned(),
        url: other.path().to_str().unwrap().to_owned(),
        resolved_url: None,
    };
    let denied = mutation_request(&session, destination_grant.clone(), 1, change());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert_eq!(std::fs::read_to_string(&declarations).unwrap(), before);

    let other_grant =
        binding.grant_labelled(&session.session_id, other.path(), None).await.unwrap();
    let allowed = mutation_request(&session, destination_grant.clone(), 2, change());
    assert!(matches!(
        binding.execute(allowed, Cancellation::default()).await.unwrap(),
        RepositoryResult::Mutation(MutationResult::SetSubmoduleUrl(()))
    ));

    let update =
        || TransportOperation::UpdateSubmodule { submodule_path: SUBMODULE_PATH.to_owned() };
    assert!(binding.revoke_grant(&session.session_id, &other_grant).await.unwrap());
    let denied = subtree_request(&session, destination_grant.clone(), 3, update());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));

    binding.grant_labelled(&session.session_id, other.path(), None).await.unwrap();
    let allowed = subtree_request(&session, destination_grant, 4, update());
    assert!(matches!(
        binding.execute(allowed, Cancellation::default()).await.unwrap(),
        RepositoryResult::Transport(TransportResult::UpdateSubmodule(()))
    ));
}
