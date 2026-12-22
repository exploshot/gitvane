use super::*;
use providers_remote::MAX_PENDING_WORKER_FRAMES;
use shared_types::flow::FlowPackage;
use shared_types::remote_workers::{WorkerOutcome, WorkerProfileLabel};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const CLONE_DESTINATION_EXTENSION: &str = "clone";
const WATCH_CLEANUP_FAILURE: &str = "native watcher cleanup failed";
const SUBTREE_PREFIX: &str = "vendor/imported";
const SUBTREE_SOURCE_FILE: &str = "library.txt";
const SUBTREE_REF: &str = "HEAD";
const SUBTREE_REMOTE_NAME: &str = "origin";
const SUBMODULE_PATH: &str = "vendor/library";
const SUBMODULE_NETWORK_URL: &str = "https://example.invalid/repo.git";
const PENDING_FRAME_GRANT: &str = "grant-pending-frame-123456789";
const PENDING_FRAME_LEASE: &str = "0123456789abcdef0123456789abcdef";
const REMOTE_BUILTIN_VERSION: u32 = 2;
#[tokio::test]
async fn revocation_of_pending_frame_keeps_terminal_sequence_contiguous() {
    let welcome = welcome("session-pending-frame-123456789");
    let mut stream = FrameStream {
        session_id: welcome.session_id,
        incarnation: welcome.incarnation,
        grant_id: RemoteGrantId::try_from(PENDING_FRAME_GRANT.to_owned()).unwrap(),
        lease: RemoteLeaseId::try_from(PENDING_FRAME_LEASE.to_owned()).unwrap(),
        sequence: 0,
    };
    let (sink, mut receiver) = worker_frame_channel();
    for _ in 0..MAX_PENDING_WORKER_FRAMES {
        stream.send(&sink, WorkerOutputUpdate::FrameLimitExceeded {}).await.unwrap();
    }
    assert_eq!(stream.sequence, MAX_PENDING_WORKER_FRAMES as u64);

    let mut pending = Box::pin(stream.send(&sink, WorkerOutputUpdate::FrameLimitExceeded {}));
    let first_poll =
        std::future::poll_fn(|context| std::task::Poll::Ready(pending.as_mut().poll(context)))
            .await;
    assert!(first_poll.is_pending());
    let revoked = Cancellation::default();
    revoked.request();
    tokio::select! {
        biased;
        _ = revoked.cancelled() => {},
        result = &mut pending => panic!("pending frame queued after revocation: {result:?}"),
    }
    drop(pending);

    let mut received = 0;
    for expected in 1..=MAX_PENDING_WORKER_FRAMES as u64 {
        let frame = receiver.next().await.unwrap();
        assert_eq!(frame.sequence().value(), expected);
        received += 1;
    }
    assert_eq!(received, MAX_PENDING_WORKER_FRAMES);
    assert_eq!(stream.sequence, received as u64);
    let terminal =
        stream.frame(WorkerOutputUpdate::Finished { outcome: WorkerOutcome::Fenced {} }).unwrap();
    sink.send_terminal(terminal, TerminalReceipt::new(|_| {})).await;
    let terminal = receiver.next().await.unwrap();
    assert_eq!(terminal.sequence().value(), received as u64 + 1);
    assert!(terminal.update().is_terminal());
}

fn commit_subtree_fixture(repository: &git2::Repository, path: &Path, body: &str) {
    std::fs::write(path.join(SUBTREE_SOURCE_FILE), body).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(SUBTREE_SOURCE_FILE)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let parents = match repository.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let parents: Vec<_> = parents.iter().collect();
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parents).unwrap();
}

struct NoopCloneProgressPublisher;

impl CloneProgressPublisher for NoopCloneProgressPublisher {
    fn publish(
        &self,
        _: RemoteCloneJobId,
        _: shared_types::remote_clone::CloneJobUpdate,
    ) -> Result<()> {
        Ok(())
    }
}

#[test]
fn cleanup_lock_surfaces_poisoned_mutex() {
    let mutex = Mutex::new(());
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = mutex.lock().unwrap();
        panic!("poison cleanup lock");
    }));
    assert!(poisoned.is_err());
    assert!(matches!(cleanup_lock(&mutex), Err(Error::RemoteCleanupLockPoisoned)));
}

#[tokio::test]
async fn poisoned_grants_lock_still_cancels_clone_and_surfaces_cleanup_error() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-close-poisoned-grants");
    binding.session_opened(&welcome).unwrap();
    let session = binding.session(&welcome.session_id).unwrap();
    let (handle_sender, handle_receiver) = std::sync::mpsc::channel();
    let destination = root.path().join("clone-running");
    let job_id = RemoteCloneJobId::try_from("running-clone-job-123456".to_owned()).unwrap();
    session
        .clone_jobs
        .start_with_run(
            job_id,
            clone_request(&destination),
            Arc::new(NoopCloneProgressPublisher),
            move |process, _| {
                let handle = process.cancel_handle();
                handle_sender.send(handle.clone()).map_err(|_| Error::RemoteCleanupLockPoisoned)?;
                while !handle.is_cancelled() {
                    std::thread::yield_now();
                }
                Err(Error::RemoteCleanupLockPoisoned)
            },
        )
        .unwrap();
    let clone_handle = handle_receiver.recv_timeout(DEADLINE).unwrap();
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = session.grants.lock().unwrap();
        panic!("poison session grants lock");
    }));
    assert!(poisoned.is_err());
    assert!(matches!(binding.shutdown_and_drain().await, Err(Error::RemoteCleanupLockPoisoned)));
    assert!(clone_handle.is_cancelled());
}

#[test]
fn cancellation_before_admission_preserves_clean_worker_completion() {
    let terminal = WorkerOutputUpdate::Finished { outcome: WorkerOutcome::LaunchFailed {} };
    assert!(terminal.is_terminal());
    let cancelled = Err(shared_errors::WorkerProcessWaitError {
        outcome: None,
        error: Box::new(WorkerError::Cancelled),
    });
    assert!(!worker_completion_failed(Some(&terminal), &cancelled));
    let fenced = Err(shared_errors::WorkerProcessWaitError {
        outcome: None,
        error: Box::new(WorkerError::Lease(LeaseError::Fenced)),
    });
    assert!(!worker_completion_failed(Some(&terminal), &fenced));
    let refused = Err(shared_errors::WorkerProcessWaitError {
        outcome: None,
        error: Box::new(WorkerError::Lease(LeaseError::AuthorityRefused)),
    });
    assert!(!worker_completion_failed(Some(&terminal), &refused));
    let join_failed = Err(shared_errors::WorkerProcessWaitError {
        outcome: None,
        error: Box::new(WorkerError::JoinFailed),
    });
    assert!(worker_completion_failed(Some(&terminal), &join_failed));
    assert!(worker_completion_failed(None, &cancelled));
}

#[test]
fn recorded_exit_does_not_hide_worker_failure() {
    let terminal = WorkerOutputUpdate::Finished { outcome: WorkerOutcome::Exited { code: 0 } };
    let failures = [
        WorkerError::StoppingFailed {
            cause: Box::new(WorkerError::Cancelled),
            completion: Box::new(WorkerError::JoinFailed),
        },
        WorkerError::JoinFailed,
        WorkerError::ReleaseFailed {
            cause: Box::new(WorkerError::JoinFailed),
            release: Box::new(WorkerError::Cancelled),
        },
    ];
    let expected = failures.len();
    assert!(expected > 0);
    let actual = failures
        .into_iter()
        .map(|error| {
            Err(shared_errors::WorkerProcessWaitError {
                outcome: Some(WorkerOutcome::Exited { code: 0 }),
                error: Box::new(error),
            })
        })
        .filter(|waited| worker_completion_failed(Some(&terminal), waited))
        .count();
    assert_eq!(actual, expected);
}

#[test]
fn nested_advisory_timeout_is_busy_only_when_every_leaf_times_out() {
    type Wrap = fn(WorkerError, WorkerError) -> WorkerError;
    let wrappers: [(&str, Wrap); 2] = [
        ("stopping", |cause, completion| WorkerError::StoppingFailed {
            cause: Box::new(cause),
            completion: Box::new(completion),
        }),
        ("release", |cause, release| WorkerError::ReleaseFailed {
            cause: Box::new(cause),
            release: Box::new(release),
        }),
    ];
    let teardown = || {
        WorkerError::Operation(Error::MicroVmTeardown {
            session_id: shared_errors::MicroVmSessionId::try_from(
                "0123456789abcdef0123456789abcdef".to_owned(),
            )
            .unwrap(),
            residue: vec![shared_errors::TeardownResidue {
                kind: shared_errors::microvm::ResidueKind::VmProcess,
                identifier: "vm-process".to_owned(),
            }],
        })
    };
    let mut mixed = Vec::new();
    let mut timeout_only = Vec::new();
    for (name, wrap) in wrappers.iter().copied() {
        mixed.push((name.to_owned(), wrap(WorkerError::AdvisoryLockTimedOut, teardown())));
        mixed.push((name.to_owned(), wrap(teardown(), WorkerError::AdvisoryLockTimedOut)));
        for (inner_name, inner) in wrappers.iter().copied() {
            mixed.push((
                format!("{name}/{inner_name}"),
                wrap(
                    WorkerError::AdvisoryLockTimedOut,
                    inner(WorkerError::AdvisoryLockTimedOut, teardown()),
                ),
            ));
            mixed.push((
                format!("{inner_name}/{name}"),
                wrap(
                    inner(teardown(), WorkerError::AdvisoryLockTimedOut),
                    WorkerError::AdvisoryLockTimedOut,
                ),
            ));
        }
        timeout_only.push((
            name,
            wrap(WorkerError::AdvisoryLockTimedOut, WorkerError::AdvisoryLockTimedOut),
        ));
    }
    assert_eq!(mixed.len(), 12);
    assert_eq!(timeout_only.len(), 2);
    for (name, error) in mixed {
        assert!(
            matches!(worker_error(error), Error::Agent { detail, .. }
                if detail.contains("microVM teardown failed")),
            "{name} hid VM teardown"
        );
    }
    for (name, error) in timeout_only {
        assert!(matches!(worker_error(error), Error::AgentLeaseAdvisoryBusy), "{name}");
    }

    let cancelled_with_timeout = WorkerError::StoppingFailed {
        cause: Box::new(WorkerError::Cancelled),
        completion: Box::new(WorkerError::AdvisoryLockTimedOut),
    };
    assert!(matches!(worker_error(cancelled_with_timeout), Error::Agent { .. }));
}

#[test]
fn nested_repository_loss_keeps_its_typed_error_during_worker_release() {
    const MISSING_REPOSITORY: &str = "/repositories/disappeared";
    type Wrap = fn(WorkerError, WorkerError) -> WorkerError;
    type RepositoryError = fn(std::path::PathBuf) -> Error;
    let wrappers: [(&str, Wrap); 2] = [
        ("stopping", |cause, completion| WorkerError::StoppingFailed {
            cause: Box::new(cause),
            completion: Box::new(completion),
        }),
        ("release", |cause, release| WorkerError::ReleaseFailed {
            cause: Box::new(cause),
            release: Box::new(release),
        }),
    ];
    let unavailable: [RepositoryError; 2] = [
        |path| Error::RepositoryPathUnavailable { path },
        |path| Error::RepositoryNotFound { path },
    ];
    let path = std::path::PathBuf::from(MISSING_REPOSITORY);
    let mut cases = Vec::new();
    for (name, wrap) in wrappers {
        for repository_error in unavailable {
            cases.push((
                name,
                wrap(
                    WorkerError::Cancelled,
                    WorkerError::Operation(repository_error(path.clone())),
                ),
                repository_error(path.clone()),
            ));
            cases.push((
                name,
                wrap(
                    WorkerError::Operation(repository_error(path.clone())),
                    WorkerError::Cancelled,
                ),
                repository_error(path.clone()),
            ));
        }
    }
    cases.push((
        "nested release",
        WorkerError::ReleaseFailed {
            cause: Box::new(WorkerError::Cancelled),
            release: Box::new(WorkerError::StoppingFailed {
                cause: Box::new(WorkerError::JoinFailed),
                completion: Box::new(WorkerError::Operation(Error::RepositoryPathUnavailable {
                    path: path.clone(),
                })),
            }),
        },
        Error::RepositoryPathUnavailable { path },
    ));
    assert_eq!(cases.len(), 9);
    for (name, error, expected) in cases {
        let actual = worker_error(error);
        assert_eq!(actual.code(), expected.code(), "{name}");
        match (actual, expected) {
            (
                Error::RepositoryPathUnavailable { path: actual },
                Error::RepositoryPathUnavailable { path: expected },
            )
            | (
                Error::RepositoryNotFound { path: actual },
                Error::RepositoryNotFound { path: expected },
            ) => assert_eq!(actual, expected, "{name}"),
            (actual, expected) => panic!("{name}: {actual:?} did not match {expected:?}"),
        }
    }
    assert!(matches!(
        worker_error(WorkerError::Operation(Error::RemotePeerClosed)),
        Error::RemotePeerClosed
    ));
}

fn leases() -> Arc<agents::LeaseService> {
    Arc::new(agents::LeaseService::new(4, Arc::new(agents::SystemLeaseClock)).unwrap())
}

#[tokio::test]
async fn failed_worker_launch_removes_its_repository_lease_entry() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-worker-launch-failed");
    binding.session_opened(&session).unwrap();
    let grant_id = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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

#[test]
fn failed_worker_launch_preserves_shared_repository_lease_entry() {
    let (root, scope, _, binding) = fixture();
    let admission = Arc::new(scope.admit(root.path()).unwrap());
    let task_id = WorkerTaskId::try_from("shared-launch-task".to_owned()).unwrap();
    let active =
        binding.worker_repository_lease(Arc::clone(&admission), "active-worker", &task_id).unwrap();
    let failed =
        binding.worker_repository_lease(Arc::clone(&admission), "failed-worker", &task_id).unwrap();
    assert!(Arc::ptr_eq(&active, &failed));

    remove_worker_repository_lease(&binding.worker_repository_leases, admission.common(), &failed)
        .unwrap();
    drop(failed);

    let entries = lock(&binding.worker_repository_leases.state).unwrap();
    assert_eq!(entries.held.len(), 1);
    drop(entries);

    let next = binding.worker_repository_lease(admission, "next-worker", &task_id).unwrap();
    assert!(Arc::ptr_eq(&active, &next));
}

#[test]
fn repository_lease_insert_prunes_dead_entries() {
    let (root, scope, _, binding) = fixture();
    let second_root = tempfile::tempdir().unwrap();
    git2::Repository::init(second_root.path()).unwrap();
    enroll(&scope, second_root.path());
    let roots = [root.path(), second_root.path()];
    let population = roots.len();
    assert!(population >= 2);
    let mut retained = None;
    for (index, path) in roots.iter().enumerate() {
        let task_id = WorkerTaskId::try_from(format!("lease-task-{index}")).unwrap();
        let lease = binding
            .worker_repository_lease(Arc::new(scope.admit(path).unwrap()), "worker", &task_id)
            .unwrap();
        if index + 1 == population {
            retained = Some(lease);
        } else {
            drop(lease);
        }
    }
    let entries = lock(&binding.worker_repository_leases.state).unwrap();
    let live = entries.held.values().filter(|lease| lease.strong_count() > 0).count();
    assert_eq!(live, 1);
    assert_eq!(entries.held.len(), 1);
    drop(entries);
    drop(retained);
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
const FLOW_STOP_RPC_DEADLINE: Duration = Duration::from_secs(5);
const SESSION_CLOSE_QUIET: Duration = Duration::from_millis(300);
const FLOW_STOP_COMPLETED_OUTCOME: &str = "completed";
const REVOCATION_WAIT: Duration = Duration::from_millis(50);
const CLONE_FIXTURE_URL: &str = "https://127.0.0.1:1/repo.git";

#[tokio::test]
async fn declared_session_limit_matches_native_watch_capacity() {
    assert_eq!(MAX_SESSIONS, MAX_SUBSCRIPTIONS);
    let (_, _, _, binding) = fixture();
    for index in 0..MAX_SESSIONS {
        binding.session_opened(&welcome(&format!("session-capacity-{index:08}"))).unwrap();
    }
    assert!(binding.session_opened(&welcome("session-capacity-overflow")).is_err());
}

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

#[tokio::test]
async fn preview_mapping_preserves_storage_initialization_failure_on_repeated_reads() {
    let (root, _, _, binding) = fixture();
    let binding = binding.with_preview_mapping_storage(Err(Error::Store {
        operation: "open_preview_store",
        table: "preview".to_owned(),
        detail: "initialization failed".to_owned(),
    }));
    let session = welcome("session-preview-storage-0001");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let mut first = request(&session, grant.clone(), 1);
    first.params = RepositoryOperation::PreviewMapping;
    let first_error = binding.execute(first, Cancellation::default()).await.unwrap_err();
    assert_eq!(first_error.code(), "store");
    assert!(first_error.to_string().contains("initialization failed"));
    let mut second = request(&session, grant, 2);
    second.params = RepositoryOperation::PreviewMapping;
    let second_error = binding.execute(second, Cancellation::default()).await.unwrap_err();
    assert_eq!(second_error.code(), first_error.code());
    assert_eq!(second_error.to_string(), first_error.to_string());
}

fn busy_then_ready_opener(
    busy_opens: usize,
    store: Arc<SqlStore>,
) -> (Arc<AtomicUsize>, impl Fn() -> Result<Arc<SqlStore>> + Send + Sync + 'static) {
    let opens = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&opens);
    let opener = move || {
        if counted.fetch_add(1, Ordering::SeqCst) < busy_opens {
            Err(Error::StoreBusy { operation: "open_preview_store", table: "state".to_owned() })
        } else {
            Ok(Arc::clone(&store))
        }
    };
    (opens, opener)
}

async fn preview_mapping(
    binding: &DaemonReadBinding,
    session: &ServerWelcome,
    grant: RemoteGrantId,
    number: u64,
) -> Result<RepositoryResult> {
    let mut mapping = request(session, grant, number);
    mapping.params = RepositoryOperation::PreviewMapping;
    binding.execute(mapping, Cancellation::default()).await
}

#[tokio::test]
async fn preview_mapping_retries_a_busy_first_open_and_caches_the_store() {
    let (root, _, _, binding) = fixture();
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let (opens, opener) = busy_then_ready_opener(1, store);
    let binding = binding.with_preview_mapping_opener(opener);
    let session = welcome("session-preview-busy-open-01");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let first = preview_mapping(&binding, &session, grant.clone(), 1).await;
    assert!(matches!(first, Ok(RepositoryResult::PreviewMapping(_))), "{first:?}");
    assert_eq!(opens.load(Ordering::SeqCst), 2);
    let second = preview_mapping(&binding, &session, grant, 2).await;
    assert!(matches!(second, Ok(RepositoryResult::PreviewMapping(_))), "{second:?}");
    assert_eq!(opens.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn preview_mapping_does_not_cache_an_exhausted_busy_open() {
    let (root, _, _, binding) = fixture();
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let busy_opens = usize::try_from(store::STORE_BUSY_RETRIES).unwrap() + 1;
    let (opens, opener) = busy_then_ready_opener(busy_opens, store);
    let binding = binding.with_preview_mapping_opener(opener);
    let session = welcome("session-preview-busy-open-02");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let first = preview_mapping(&binding, &session, grant.clone(), 1).await;
    assert!(matches!(first, Err(Error::StoreBusy { .. })), "{first:?}");
    assert_eq!(opens.load(Ordering::SeqCst), busy_opens);
    let second = preview_mapping(&binding, &session, grant, 2).await;
    assert!(matches!(second, Ok(RepositoryResult::PreviewMapping(_))), "{second:?}");
    assert_eq!(opens.load(Ordering::SeqCst), busy_opens + 1);
}

#[tokio::test]
async fn conflict_dispatch_uses_the_authenticated_persistent_host() {
    let (root, scope, scheduler, binding) = fixture();
    let session = welcome("session-conflict-host-0001");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let request = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session.session_id,
        incarnation: session.incarnation,
        id: RequestId::new(1).unwrap(),
        grant_id: grant,
        method: RpcMethod::RepositoryConflictDispatch,
        params: RepositoryOperation::ConflictDispatch {
            operation_id: "missing-operation".to_owned(),
            branch_name: "feature".to_owned(),
            account_id: "account".to_owned(),
            model_id: "model".to_owned(),
        },
    };
    assert_eq!(binding.resolve_grant(&request).unwrap(), request.grant_id);
    let missing = binding.execute(request.clone(), Cancellation::default()).await.unwrap_err();
    assert_eq!(missing.code(), "agent_run_isolation_unavailable");
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let services = RunServices::new_isolated_no_accounts(
        scope,
        Arc::clone(&store),
        scheduler,
        leases(),
        workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY,
        workspace_runtime::agent_run_launch::RunLaunchConfig::from_host_environment(),
    )
    .unwrap();
    let binding = binding.with_conflict_host(Arc::new(services), store);
    let refused = binding.execute(request, Cancellation::default()).await.unwrap_err();
    assert_eq!(refused.code(), "conflict_agent_refused");
}

#[tokio::test]
async fn flow_start_and_unknown_flow_history_list_empty_on_the_daemon_store() {
    let (root, scope, scheduler, binding) = fixture();
    let session = welcome("session-flow-start-0001");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let services = RunServices::new_isolated_no_accounts(
        Arc::clone(&scope),
        Arc::clone(&store),
        scheduler,
        leases(),
        workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY,
        workspace_runtime::agent_run_launch::RunLaunchConfig::from_host_environment(),
    )
    .unwrap();
    let host = Arc::new(AgentRunHost::new());
    host.ready(Arc::new(services.with_granted_scope()), Arc::clone(&store)).unwrap();
    let binding =
        binding.with_agent_run_host(host).with_preview_mapping_storage(Ok(Arc::clone(&store)));
    let flow_id = "locally-saved-flow-without-remote-start".to_owned();
    let mut local_definition = workspace_runtime::flows::built_in_definition();
    local_definition.id.clone_from(&flow_id);
    workspace_runtime::flows::validate_draft(&local_definition).unwrap();
    assert!(matches!(
        store.get_flow(flow_id.clone()).await,
        Err(Error::Flow { reason: shared_errors::FlowRejection::NotFound })
    ));
    let list = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session.session_id.clone(),
        incarnation: session.incarnation.clone(),
        id: RequestId::new(1).unwrap(),
        grant_id: grant.clone(),
        method: RpcMethod::RepositoryRead,
        params: RepositoryOperation::Flow(FlowOperation::List {
            flow_id: flow_id.clone(),
            offset: 0,
        }),
    };
    let listed = binding.execute(list, Cancellation::default()).await.unwrap();
    let RepositoryResult::Flow(FlowResult::List { executions: remote_history, next_offset }) =
        listed
    else {
        panic!("remote flow list result");
    };
    assert!(remote_history.is_empty());
    assert_eq!(next_offset, None);
    assert!(matches!(
        workspace_runtime::flow_service::list_flow_executions(&store, flow_id).await,
        Err(Error::Flow { reason: shared_errors::FlowRejection::NotFound })
    ));
    let source_directory = tempfile::tempdir().unwrap();
    let source = store::open_peer_sql_store(source_directory.path()).unwrap();
    workspace_runtime::flows::ensure_builtin(&source).await.unwrap();
    let mut local_builtin = workspace_runtime::flows::built_in_definition();
    local_builtin.name = "Locally saved built-in version two".to_owned();
    source.save_flow_draft(local_builtin.clone()).await.unwrap();
    let saved = source
        .save_flow_version(local_builtin.id, workspace_runtime::flows::validate)
        .await
        .unwrap();
    assert_eq!(saved.number, REMOTE_BUILTIN_VERSION);
    let request = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session.session_id.clone(),
        incarnation: session.incarnation.clone(),
        id: RequestId::new(2).unwrap(),
        grant_id: grant,
        method: RpcMethod::RepositoryMutation,
        params: RepositoryOperation::Flow(FlowOperation::Start {
            flow_id: workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
            version: saved.number,
            package: FlowPackage {
                repository_path: "/untrusted/client/path".to_owned(),
                title: "Implement issue".to_owned(),
                brief: "Change code".to_owned(),
                target_branch: "main".to_owned(),
                plan: Some(vec!["Change code".to_owned()]),
                multiplan_approval: None,
            },
            definition: Some(Box::new(saved.definition.clone())),
        }),
    };
    assert_eq!(binding.resolve_grant(&request).unwrap(), request.grant_id);
    let mut omitted = request.clone();
    let RepositoryOperation::Flow(FlowOperation::Start { definition, .. }) = &mut omitted.params
    else {
        panic!("daemon flow start request");
    };
    *definition = None;
    assert!(matches!(
        binding.execute(omitted, Cancellation::default()).await,
        Err(Error::Flow { reason: shared_errors::FlowRejection::Identity })
    ));
    let result = binding.execute(request, Cancellation::default()).await.unwrap();
    let RepositoryResult::Flow(FlowResult::Execution(execution)) = result else {
        panic!("daemon flow execution result");
    };
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    assert_eq!(execution.package.repository_path, canonical.to_str().unwrap());
    assert_eq!(execution.state, shared_types::flow::FlowExecutionState::Running);
    assert_eq!(execution.revision, 0);
    assert_eq!(execution.version, REMOTE_BUILTIN_VERSION);
    assert_eq!(execution.definition, saved.definition);
    let catalog = store.get_flow(execution.flow_id.clone()).await.unwrap();
    assert_eq!(catalog.versions.len(), 1);
    assert_eq!(catalog.versions[0].number, REMOTE_BUILTIN_VERSION);
    let persisted = store.get_flow_execution(execution.id.clone()).await.unwrap();
    assert_eq!(persisted.id, execution.id);
    assert!(!persisted.nodes.is_empty());
    let other = tempfile::tempdir().unwrap();
    git2::Repository::init(other.path()).unwrap();
    enroll(&scope, other.path());
    let other_grant = binding.grant_repository(&session.session_id, other.path()).await.unwrap();
    let read = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session.session_id,
        incarnation: session.incarnation,
        id: RequestId::new(3).unwrap(),
        grant_id: other_grant,
        method: RpcMethod::RepositoryRead,
        params: RepositoryOperation::Flow(FlowOperation::Get { id: execution.id }),
    };
    assert!(matches!(
        binding.execute(read, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
}

#[tokio::test]
async fn flow_history_reads_succeed_while_agent_host_is_unavailable() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-flow-history-0001");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let data_directory = root.path().join("data");
    let store = Arc::new(store::open_app_sql_store(&data_directory).unwrap());
    workspace_runtime::flows::ensure_builtin(&store).await.unwrap();
    let definition = workspace_runtime::flows::built_in_definition();
    let execution_id = shared_types::agent_runtime::AgentRunId::generate().unwrap().to_hex();
    let run_id = shared_types::agent_runtime::AgentRunId::generate().unwrap().to_hex();
    let package = FlowPackage {
        repository_path: std::fs::canonicalize(root.path()).unwrap().to_str().unwrap().to_owned(),
        title: "Stored flow".to_owned(),
        brief: "Read during host recovery".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Read history".to_owned()]),
        multiplan_approval: None,
    };
    let execution = workspace_runtime::flow_execution::start(
        execution_id.clone(),
        1,
        definition.clone(),
        package.clone(),
        1,
    )
    .unwrap();
    let created = store.create_flow_execution(execution).await.unwrap();
    let mut with_run = created.clone();
    with_run.revision = created.revision + 1;
    let worker = with_run.nodes.iter_mut().find(|node| node.node_id == "implement").unwrap();
    worker.runs.push(shared_types::flow::FlowNodeRun::new(
        run_id.clone(),
        shared_types::flow::FlowNodeRunRole::Author,
    ));
    store.update_flow_execution(with_run, created.revision).await.unwrap();
    for index in 0..store::FLOW_EXECUTION_PAGE_SIZE {
        let created_at_ms = i64::try_from(index).unwrap() + 2;
        let id = shared_types::agent_runtime::AgentRunId::generate().unwrap().to_hex();
        let execution = workspace_runtime::flow_execution::start(
            id,
            1,
            definition.clone(),
            package.clone(),
            created_at_ms,
        )
        .unwrap();
        store.create_flow_execution(execution).await.unwrap();
    }
    let host = Arc::new(AgentRunHost::new());
    host.unavailable(&Error::Validation { reason: "host initialization failed".to_owned() })
        .unwrap();
    assert!(matches!(host.current(), Err(Error::AgentRunHostUnavailable { .. })));
    let binding = binding.with_agent_run_host(host).with_preview_mapping_opener(move || {
        store::open_peer_sql_store(&data_directory).map(Arc::new)
    });
    let read = |sequence: u64, operation| RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session.session_id.clone(),
        incarnation: session.incarnation.clone(),
        id: RequestId::new(sequence).unwrap(),
        grant_id: grant.clone(),
        method: RpcMethod::RepositoryRead,
        params: RepositoryOperation::Flow(operation),
    };
    let get = binding
        .execute(read(1, FlowOperation::Get { id: execution_id.clone() }), Cancellation::default())
        .await
        .unwrap();
    let RepositoryResult::Flow(FlowResult::Execution(found)) = get else {
        panic!("stored flow get result");
    };
    assert_eq!(found.id, execution_id);
    let list = binding
        .execute(
            read(2, FlowOperation::List { flow_id: found.flow_id.clone(), offset: 0 }),
            Cancellation::default(),
        )
        .await
        .unwrap();
    let RepositoryResult::Flow(FlowResult::List { executions: listed, next_offset }) = list else {
        panic!("stored flow list result");
    };
    assert_eq!(listed.len(), store::FLOW_EXECUTION_PAGE_SIZE);
    assert_eq!(next_offset, Some(store::FLOW_EXECUTION_PAGE_SIZE as u64));
    let second = binding
        .execute(
            read(3, FlowOperation::List { flow_id: found.flow_id, offset: next_offset.unwrap() }),
            Cancellation::default(),
        )
        .await
        .unwrap();
    let RepositoryResult::Flow(FlowResult::List { executions: second, next_offset }) = second
    else {
        panic!("stored flow second page result");
    };
    assert_eq!(second.len(), 1);
    assert_eq!(next_offset, None);
    assert_eq!(second[0].id, execution_id);
    let live = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session.session_id.clone(),
        incarnation: session.incarnation.clone(),
        id: RequestId::new(5).unwrap(),
        grant_id: binding.host_grant(&session.session_id).unwrap(),
        method: RpcMethod::HostLiveControl,
        params: RepositoryOperation::LiveControl(LiveOperation::Flow {
            grant_id: grant.clone(),
            repository_path: package.repository_path,
            operation: FlowOperation::Get { id: execution_id.clone() },
        }),
    };
    let live_result = binding.execute(live.clone(), Cancellation::default()).await.unwrap();
    assert!(live_result.matches(&live.params));
    let RepositoryResult::LiveControl(LiveResult::Flow(live_result)) = live_result else {
        panic!("live flow get result");
    };
    let FlowResult::Execution(live_execution) = *live_result else {
        panic!("live flow get result");
    };
    assert_eq!(live_execution.id, execution_id);
    let mut invalid_live = live;
    let RepositoryOperation::LiveControl(LiveOperation::Flow { grant_id, .. }) =
        &mut invalid_live.params
    else {
        panic!("live flow request");
    };
    *grant_id = RemoteGrantId::try_from("missing-grant-00000001".to_owned()).unwrap();
    assert!(binding.execute(invalid_live, Cancellation::default()).await.is_err());
    let for_run = binding
        .execute(read(4, FlowOperation::ForRun { run_id }), Cancellation::default())
        .await
        .unwrap();
    let RepositoryResult::Flow(FlowResult::ForRun(Some(linked))) = for_run else {
        panic!("stored flow for-run result");
    };
    assert_eq!(linked.id, execution_id);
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
async fn flow_stop_rpc_returns_after_driver_cleanup_is_persisted() {
    let (root, scope, scheduler, binding) = fixture();
    let session = welcome("session-flow-stop-0001");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let services = RunServices::new_isolated_no_accounts(
        scope,
        Arc::clone(&store),
        scheduler,
        leases(),
        workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY,
        workspace_runtime::agent_run_launch::RunLaunchConfig::from_host_environment(),
    )
    .unwrap();
    let host = Arc::new(AgentRunHost::new());
    host.ready(Arc::new(services.with_granted_scope()), Arc::clone(&store)).unwrap();
    let binding = binding.with_agent_run_host(host);
    let runner = Arc::new(PendingFlowCancellation {
        entered: Notify::new(),
        cancellation_started: Notify::new(),
        release: Notify::new(),
    });
    let service = FlowService::new(Arc::clone(&store), runner.clone());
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
    tokio::time::timeout(DEADLINE, runner.entered.notified()).await.unwrap();
    let active = store.get_flow_execution(execution.id).await.unwrap();
    let stop = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session.session_id,
        incarnation: session.incarnation,
        id: RequestId::new(1).unwrap(),
        grant_id: grant,
        method: RpcMethod::RepositoryMutation,
        params: RepositoryOperation::Flow(FlowOperation::Stop {
            id: active.id.clone(),
            expected_revision: active.revision,
        }),
    };
    let response =
        tokio::spawn(async move { binding.execute(stop, Cancellation::default()).await });
    tokio::time::timeout(DEADLINE, runner.cancellation_started.notified()).await.unwrap();
    assert!(!response.is_finished());
    assert_eq!(
        store.get_flow_execution(active.id.clone()).await.unwrap().state,
        shared_types::flow::FlowExecutionState::Running
    );
    runner.release.notify_one();
    let response = tokio::time::timeout(FLOW_STOP_RPC_DEADLINE, response)
        .await
        .expect("stop RPC returned before client timeout")
        .expect("stop task completed")
        .expect("stop RPC accepted");
    let RepositoryResult::Flow(FlowResult::Execution(acknowledged)) = response else {
        panic!("daemon flow stop result");
    };
    assert_eq!(acknowledged.id, active.id);
    assert_eq!(acknowledged.state, shared_types::flow::FlowExecutionState::Stopped);
    assert_eq!(store.get_flow_execution(active.id).await.unwrap(), acknowledged);
}

#[tokio::test]
async fn flow_dispatch_refuses_replaced_repository_admission() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-flow-replaced-repository");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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
async fn flow_start_refuses_invalid_packages_without_synchronizing_definitions() {
    assert_remote_flow_start_refusal(false).await;
}

#[tokio::test]
async fn flow_start_refuses_conflicting_builtin_definition_without_catalog_changes() {
    assert_remote_flow_start_refusal(true).await;
}

async fn assert_remote_flow_start_refusal(forge_builtin: bool) {
    let (root, scope, scheduler, binding) = fixture();
    let session = welcome("session-flow-refusal-0001");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    workspace_runtime::flows::ensure_builtin(&store).await.unwrap();
    let canonical = workspace_runtime::flows::built_in_definition();
    let original = store.get_flow(canonical.id.clone()).await.unwrap();
    assert_eq!(original.versions.len(), 1);
    let mut definition = canonical.clone();
    if forge_builtin {
        definition.name = "Forged built-in".to_owned();
    } else {
        definition.id = "invalid-package-custom-flow".to_owned();
    }
    let flow_id = definition.id.clone();
    let services = RunServices::new_isolated_no_accounts(
        scope,
        Arc::clone(&store),
        scheduler,
        leases(),
        workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY,
        workspace_runtime::agent_run_launch::RunLaunchConfig::from_host_environment(),
    )
    .unwrap();
    let host = Arc::new(AgentRunHost::new());
    host.ready(Arc::new(services.with_granted_scope()), Arc::clone(&store)).unwrap();
    let binding = binding.with_agent_run_host(host);
    let request = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: session.session_id,
        incarnation: session.incarnation,
        id: RequestId::new(1).unwrap(),
        grant_id: grant,
        method: RpcMethod::RepositoryMutation,
        params: RepositoryOperation::Flow(FlowOperation::Start {
            flow_id: flow_id.clone(),
            version: 1,
            package: FlowPackage {
                repository_path: "/untrusted/client/path".to_owned(),
                title: if forge_builtin { "Valid package".to_owned() } else { String::new() },
                brief: "Change code".to_owned(),
                target_branch: "main".to_owned(),
                plan: Some(vec!["Change code".to_owned()]),
                multiplan_approval: None,
            },
            definition: Some(Box::new(definition)),
        }),
    };
    let error = binding.execute(request, Cancellation::default()).await.unwrap_err();
    if forge_builtin {
        assert!(matches!(
            error,
            Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged }
        ));
        let retained = store.get_flow(flow_id).await.unwrap();
        assert_eq!(retained.versions.len(), original.versions.len());
        assert_eq!(retained.versions[0].definition, canonical);
        assert_eq!(retained.draft, original.draft);
    } else {
        assert!(matches!(error, Error::Flow { reason: shared_errors::FlowRejection::Package }));
        assert!(matches!(
            store.get_flow(flow_id).await,
            Err(Error::Flow { reason: shared_errors::FlowRejection::NotFound })
        ));
    }
}

#[tokio::test]
async fn conflict_dispatch_checkpoint_fences_revocation_and_request_cancellation() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-conflict-fence-0001");
    binding.session_opened(&welcome).unwrap();
    let grant_id = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
    let bound =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant_id).unwrap();
    let operation = GrantOperation::begin(Arc::clone(&bound.grant)).unwrap();
    let cancellation = Cancellation::default();
    let stop = RequestStop {
        job: job_id(&bound.session, "conflict-fence"),
        cancellation: cancellation.clone(),
    };
    assert!(conflict_dispatch_checkpoint(&bound.session, &operation, &stop).is_ok());
    cancellation.request();
    assert!(matches!(
        conflict_dispatch_checkpoint(&bound.session, &operation, &stop),
        Err(Error::JobCancelled { .. })
    ));
    let revoker = binding;
    let session_id = welcome.session_id;
    let revoking = tokio::spawn(async move { revoker.revoke_grant(&session_id, &grant_id).await });
    tokio::time::timeout(DEADLINE, async {
        while bound.grant.active.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        conflict_dispatch_checkpoint(&bound.session, &operation, &stop),
        Err(Error::RepositoryNotInSession { .. })
    ));
    drop(operation);
    assert!(revoking.await.unwrap().unwrap());
}

#[tokio::test]
async fn revocation_deactivates_grant_before_waiting_for_worker_slots() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-revoke-before-cancel-0001");
    binding.session_opened(&welcome).unwrap();
    let grant_id = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
    let session = binding.session(&welcome.session_id).unwrap();
    let grant = lock(&session.grants).unwrap().get(&grant_id).cloned().unwrap();
    let bound =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant_id).unwrap();
    let slots = lock(&session.workers).unwrap();
    let revoking_session = Arc::clone(&session);
    let revoking_grant = Arc::clone(&grant);
    let revoking_id = grant_id;
    let revoking = std::thread::spawn(move || {
        cancel_workers(&revoking_session, Some(&revoking_id), Some(&revoking_grant))
    });
    let deadline = std::time::Instant::now() + DEADLINE;
    while grant.active.load(Ordering::SeqCst) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    let stop = RequestStop {
        job: job_id(&session, "revoke-before-cancel"),
        cancellation: Cancellation::default(),
    };
    assert!(matches!(
        launch_checkpoint(&bound, &LaunchAbort::default(), &stop),
        Err(Error::RemoteGrantRevoked)
    ));
    drop(slots);
    revoking.join().unwrap().unwrap();
}

#[tokio::test]
async fn preview_mapping_after_grant_revocation_reports_typed_unavailability() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-preview-grant-revoked");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
    assert!(binding.revoke_grant(&welcome.session_id, &grant).await.unwrap());
    let mut mapping = request(&welcome, grant, 1);
    mapping.params = RepositoryOperation::PreviewMapping;
    assert!(matches!(
        binding.execute(mapping, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
}

#[tokio::test]
async fn preview_mapping_after_session_close_reports_typed_unavailability() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-preview-closed-1234");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
    binding.close_session(&welcome.session_id).unwrap();
    let mut mapping = request(&welcome, grant, 1);
    mapping.params = RepositoryOperation::PreviewMapping;
    assert!(matches!(
        binding.execute(mapping, Cancellation::default()).await,
        Err(Error::ProcessStateUnavailable { .. })
    ));
}

#[tokio::test]
async fn explicit_grants_are_session_and_incarnation_bound_and_reads_use_real_runtime() {
    let (root, _, _, binding) = fixture();
    let first = welcome("session-first-12345678");
    let second = welcome("session-second-1234567");
    binding.session_opened(&first).unwrap();
    binding.session_opened(&second).unwrap();
    let grant = binding.grant_repository(&first.session_id, root.path()).await.unwrap();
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
    let old = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let identity = repository_identity_from_directory(root.path()).unwrap();
    assert!(scope.remove(&identity).unwrap().is_some());
    enroll(&scope, root.path());
    assert!(matches!(
        binding.execute(request(&session, old.clone(), 1), Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert!(binding.revoke_grant(&session.session_id, &old).await.unwrap());
    let fresh = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    assert_ne!(old, fresh);
    assert!(binding.resolve_grant(&request(&session, old, 2)).is_err());
    assert!(matches!(
        binding.execute(request(&session, fresh, 3), Cancellation::default()).await.unwrap(),
        RepositoryResult::Read(ReadResult::Branches(_))
    ));
}

#[tokio::test]
async fn closing_one_session_keeps_other_session_authority_and_global_enrollment() {
    let (root, scope, _, binding) = fixture();
    let first = welcome("session-first-12345678");
    let second = welcome("session-second-1234567");
    binding.session_opened(&first).unwrap();
    binding.session_opened(&second).unwrap();
    let first_grant = binding.grant_repository(&first.session_id, root.path()).await.unwrap();
    let second_grant = binding.grant_repository(&second.session_id, root.path()).await.unwrap();
    binding.close_session(&first.session_id).unwrap();
    assert!(binding.resolve_grant(&request(&first, first_grant, 1)).is_err());
    assert!(matches!(
        binding.execute(request(&second, second_grant, 1), Cancellation::default()).await.unwrap(),
        RepositoryResult::Read(ReadResult::Branches(_))
    ));
    scope.validate_repository_admission(&scope.admit(root.path()).unwrap()).unwrap();
}

#[tokio::test]
async fn pre_cancelled_reads_do_not_register_a_scheduler_job() {
    let (root, _, scheduler, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let cancelled = Cancellation::default();
    cancelled.request();
    let job = job_id(&binding.session(&session.session_id).unwrap(), "1");
    assert!(binding.execute(request(&session, grant, 1), cancelled).await.is_err());
    assert!(matches!(scheduler.poll(&job), Err(Error::JobNotFound { .. })));
}

#[tokio::test]
async fn session_close_cancels_queued_read_and_keeps_worker_permits_until_completion() {
    let (root, scope, scheduler, binding) = fixture();
    let common = scope.admit(root.path()).unwrap().common().to_path_buf();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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
    assert!(binding.grant_repository(&session.session_id, other.path()).await.is_err());
    binding.close_session(&session.session_id).unwrap();
    assert!(binding.grant_repository(&session.session_id, other.path()).await.is_err());
}

#[tokio::test]
async fn closed_session_cancels_host_grant_while_initial_admission_is_queued() {
    let (root, _, scheduler, binding) = fixture();
    let welcome = welcome("session-first-12345678");
    binding.session_opened(&welcome).unwrap();
    let mut held = Vec::new();
    let mut releases = Vec::new();
    let read_workers = scheduler.interactive_read_capacity();
    assert!(read_workers > 0);
    for index in 0..read_workers {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let current = scheduler.clone();
        held.push(tokio::spawn(async move {
            current
                .run(
                    GitOperationKind::Read,
                    None,
                    Some(
                        workspace_runtime::jobs::named_job(&format!("test-scheduler-job-{index}"))
                            .expect("test job"),
                    ),
                    move |_| {
                        entered.send(()).unwrap();
                        wait.recv_timeout(DEADLINE).unwrap();
                        Ok(())
                    },
                )
                .await
        }));
        tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
        releases.push(release);
    }
    let session = binding.session(&welcome.session_id).unwrap();
    let current = binding.clone();
    let id = welcome.session_id.clone();
    let path = root.path().to_path_buf();
    let admission = tokio::spawn(async move { current.grant_repository(&id, &path).await });
    tokio::time::timeout(DEADLINE, async {
        loop {
            let key = lock(&session.jobs).unwrap().keys().next().cloned();
            if let Some(key) = key
                && let Ok(progress) = scheduler.poll(&job_id(&session, &key))
            {
                assert_eq!(progress.phase, JobPhase::Queued);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    binding.close_session(&welcome.session_id).unwrap();
    assert!(matches!(
        tokio::time::timeout(DEADLINE, admission).await.unwrap().unwrap(),
        Err(Error::JobCancelled { .. })
    ));
    assert_eq!(lock(&session.grants).unwrap().len(), 0);
    for release in releases {
        release.send(()).unwrap();
    }
    for worker in held {
        worker.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn captured_watcher_authority_signals_revocation_without_rebinding_old_grant() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-first-12345678");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
    let captured =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant).unwrap();
    captured.checkpoint().unwrap();
    assert!(binding.revoke_grant(&welcome.session_id, &grant).await.unwrap());
    tokio::time::timeout(DEADLINE, captured.revoked()).await.unwrap();
    assert!(matches!(captured.checkpoint(), Err(Error::RepositoryNotInSession { .. })));
    let fresh = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
    let captured =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &fresh).unwrap();
    binding.close_session(&welcome.session_id).unwrap();
    tokio::time::timeout(DEADLINE, captured.revoked()).await.unwrap();
    assert!(matches!(captured.checkpoint(), Err(Error::ProcessStateUnavailable { .. })));
}

#[tokio::test]
async fn notification_receiver_is_taken_once_and_rejects_a_foreign_incarnation() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let bound = binding.capture_grant(&session.session_id, &session.incarnation, &grant).unwrap();
    assert!(bound.invalidations().is_ok());
    let mut wrong = session.clone();
    wrong.incarnation = RemoteIncarnationId::try_from("other-daemon-123456789".to_owned()).unwrap();
    assert!(binding.take_invalidations(&wrong).is_err());
    assert!(binding.take_invalidations(&session).unwrap().is_some());
    assert!(binding.take_invalidations(&session).unwrap().is_none());
    binding.close_session(&session.session_id).unwrap();
    assert!(bound.invalidations().is_err());
    assert!(binding.take_invalidations(&session).is_err());
}

#[tokio::test]
async fn configured_catalog_keeps_original_admissions_and_new_session_ids() {
    let (root, scope, scheduler, _) = fixture();
    let admission = Arc::new(scope.admit(root.path()).unwrap());
    let binding = DaemonReadBinding::with_repositories(
        Arc::clone(&scope),
        scheduler,
        ReadServices::default(),
        leases(),
        root.path().join(".git/data"),
        vec![(ProtocolText::try_from("Repository".to_owned()).unwrap(), admission)],
    )
    .unwrap();
    let first = welcome("session-first-12345678");
    let second = welcome("session-second-1234567");
    binding.session_opened(&first).unwrap();
    binding.session_opened(&second).unwrap();
    let a = binding.repository_grants(&first).unwrap().unwrap();
    let b = binding.repository_grants(&second).unwrap().unwrap();
    assert_eq!(a.repositories.len(), 1);
    assert_eq!(b.repositories.len(), 1);
    assert_ne!(a.repositories[0].grant_id, b.repositories[0].grant_id);
    let identity = repository_identity_from_directory(root.path()).unwrap();
    scope.remove(&identity).unwrap();
    enroll(&scope, root.path());
    assert!(
        binding
            .execute(
                request(&first, a.repositories[0].grant_id.clone(), 1),
                Cancellation::default()
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn terminal_shutdown_waits_until_tracked_blocking_worker_finishes() {
    let (_, _, scheduler, binding) = fixture();
    let welcome = welcome("session-first-12345678");
    binding.session_opened(&welcome).unwrap();
    let session = binding.session(&welcome.session_id).unwrap();
    let job = job_id(&session, "held");
    let cancellation = Cancellation::default();
    let lease = job_lease(Arc::clone(&binding.lifecycle), session, "held".to_owned(), cancellation)
        .unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let worker = tokio::spawn(async move {
        let _lease = lease;
        scheduler
            .run(GitOperationKind::Read, None, Some(job), move |_| {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE).unwrap();
                Ok(())
            })
            .await
    });
    started.await.unwrap();
    let current = binding.clone();
    let shutdown = tokio::spawn(async move { current.shutdown_and_drain().await });
    tokio::time::timeout(DEADLINE, async {
        while !binding.lifecycle.closed.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!shutdown.is_finished());
    assert!(binding.session_opened(&welcome).is_err());
    release.send(()).unwrap();
    let _result = worker.await.unwrap();
    tokio::time::timeout(DEADLINE, shutdown).await.unwrap().unwrap().unwrap();
    assert_eq!(binding.lifecycle.jobs.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn closing_sessions_during_watch_initialization_drains_every_native_owner() {
    let (root, scope, scheduler, _) = fixture();
    let admission = Arc::new(scope.admit(root.path()).unwrap());
    let binding = DaemonReadBinding::with_repositories_and_watches(
        scope,
        scheduler,
        ReadServices::default(),
        leases(),
        root.path().join(".git/data"),
        vec![(ProtocolText::try_from("Repository".to_owned()).unwrap(), admission)],
    )
    .unwrap();
    for number in 0..4 {
        let session = welcome(&format!("session-race-12345678-{number}"));
        binding.session_opened(&session).unwrap();
        binding.close_session(&session.session_id).unwrap();
    }
    tokio::time::timeout(DEADLINE, binding.shutdown_and_drain()).await.unwrap().unwrap();
    assert_eq!(binding.lifecycle.watches.load(Ordering::Acquire), 0);
    assert_eq!(binding.lifecycle.jobs.load(Ordering::Acquire), 0);
    assert!(!binding.lifecycle.watch_failed.load(Ordering::Acquire));
    assert!(binding.session_opened(&welcome("session-late-12345678")).is_err());
}

#[tokio::test(start_paused = true)]
async fn failed_watcher_retries_with_capped_backoff_then_reports_exhaustion() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-watch-retry-12345678");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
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
async fn healthy_watcher_failure_resets_retry_budget_before_exhaustion() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-watch-healthy-error-12345678");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
    let repository =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant).unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&attempts);
    let worker = tokio::spawn(async move {
        run_watch_with_retry(&repository, move || {
            let attempt = observed.fetch_add(1, Ordering::AcqRel) + 1;
            async move {
                if attempt > WATCH_RETRY_MAX_ATTEMPTS as usize {
                    return Ok(WatchOutcome::Revoked);
                }
                if attempt == WATCH_RETRY_MAX_ATTEMPTS as usize {
                    tokio::time::sleep(WATCH_RETRY_HEALTHY_INTERVAL).await;
                }
                Err(Error::Validation { reason: WATCH_FAILED.to_owned() })
            }
        })
        .await
    });
    tokio::task::yield_now().await;
    for _ in 1..WATCH_RETRY_MAX_ATTEMPTS {
        tokio::time::advance(WATCH_RETRY_MAX_BACKOFF).await;
        tokio::task::yield_now().await;
    }
    assert_eq!(attempts.load(Ordering::Acquire), WATCH_RETRY_MAX_ATTEMPTS as usize);
    tokio::time::advance(WATCH_RETRY_HEALTHY_INTERVAL).await;
    tokio::task::yield_now().await;
    tokio::time::advance(WATCH_RETRY_INITIAL_BACKOFF).await;
    tokio::task::yield_now().await;
    assert!(worker.await.unwrap().is_ok());
    assert_eq!(attempts.load(Ordering::Acquire), WATCH_RETRY_MAX_ATTEMPTS as usize + 1);
}

#[tokio::test(start_paused = true)]
async fn clean_watcher_restarts_discard_an_earlier_failure_reason() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-watch-clean-restart-12345678");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
    let repository =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant).unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&attempts);
    let worker = tokio::spawn(async move {
        run_watch_with_retry(&repository, move || {
            let attempt = observed.fetch_add(1, Ordering::AcqRel) + 1;
            async move {
                if attempt == 1 {
                    Err(Error::Validation { reason: "earlier watcher failure".to_owned() })
                } else {
                    Ok(WatchOutcome::Restart)
                }
            }
        })
        .await
    });
    tokio::task::yield_now().await;
    for _ in 1..WATCH_RETRY_MAX_ATTEMPTS {
        tokio::time::advance(WATCH_RETRY_MAX_BACKOFF).await;
        tokio::task::yield_now().await;
    }
    assert_eq!(attempts.load(Ordering::Acquire), WATCH_RETRY_MAX_ATTEMPTS as usize);
    assert!(matches!(
        worker.await.unwrap(),
        Err(Error::RemoteWatchRetriesExhausted {
            attempts: WATCH_RETRY_MAX_ATTEMPTS,
            reason,
        }) if reason == WATCH_RESTARTED
    ));
}

#[tokio::test(start_paused = true)]
async fn watcher_revocation_cancels_pending_backoff() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-watch-revoke-12345678");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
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

#[tokio::test]
async fn watcher_cleanup_error_after_revocation_is_propagated() {
    let (root, _, _, binding) = fixture();
    let welcome = welcome("session-watch-cleanup-revoke-123456");
    binding.session_opened(&welcome).unwrap();
    let grant = binding.grant_repository(&welcome.session_id, root.path()).await.unwrap();
    let repository =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant).unwrap();
    let cancelled = repository.clone();
    let (entered, started) = tokio::sync::oneshot::channel();
    let mut entered = Some(entered);
    let worker = tokio::spawn(async move {
        run_watch_with_retry(&repository, move || {
            let cancelled = cancelled.clone();
            let entered = entered.take();
            async move {
                if let Some(entered) = entered {
                    let _ = entered.send(());
                }
                cancelled.revoked().await;
                Err(Error::Validation { reason: WATCH_CLEANUP_FAILURE.to_owned() })
            }
        })
        .await
    });
    started.await.unwrap();
    assert!(binding.revoke_grant(&welcome.session_id, &grant).await.unwrap());
    assert!(matches!(
        worker.await.unwrap(),
        Err(Error::Validation { reason }) if reason == WATCH_CLEANUP_FAILURE
    ));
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

#[tokio::test]
async fn subtree_add_and_pull_require_a_separate_session_grant_for_local_source() {
    use shared_types::{SubtreeAddRequest, SubtreePullRequest};
    use workspace_runtime::mutations::{MutationOperation, MutationResult};

    let (destination, scope, _, binding) = fixture();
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
        binding.grant_repository(&session.session_id, destination.path()).await.unwrap();
    let source_url = source.path().to_str().unwrap().to_owned();
    let add = || MutationOperation::AddSubtree {
        request: SubtreeAddRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: source_url.clone(),
            git_ref: SUBTREE_REF.to_owned(),
            squash: true,
            configured_remote: None,
        },
    };
    let denied = mutation_request(&session, destination_grant.clone(), 1, add());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert!(!destination.path().join(SUBTREE_PREFIX).exists());

    let missing = mutation_request(
        &session,
        destination_grant.clone(),
        6,
        MutationOperation::AddSubtree {
            request: SubtreeAddRequest {
                prefix: SUBTREE_PREFIX.to_owned(),
                remote_url: source.path().join("missing").to_str().unwrap().to_owned(),
                git_ref: SUBTREE_REF.to_owned(),
                squash: true,
                configured_remote: None,
            },
        },
    );
    assert!(matches!(
        binding.execute(missing, Cancellation::default()).await,
        Err(Error::RepositoryPathUnavailable { .. })
    ));

    let file_url = format!("file://{source_url}");
    let denied_file = mutation_request(
        &session,
        destination_grant.clone(),
        5,
        MutationOperation::AddSubtree {
            request: SubtreeAddRequest {
                prefix: SUBTREE_PREFIX.to_owned(),
                remote_url: file_url,
                git_ref: SUBTREE_REF.to_owned(),
                squash: true,
                configured_remote: None,
            },
        },
    );
    assert!(matches!(
        binding.execute(denied_file, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));

    let source_grant = binding.grant_repository(&session.session_id, source.path()).await.unwrap();
    let allowed = mutation_request(&session, destination_grant.clone(), 2, add());
    assert!(matches!(
        binding.execute(allowed, Cancellation::default()).await.unwrap(),
        RepositoryResult::Mutation(MutationResult::AddSubtree(_))
    ));
    assert_eq!(
        std::fs::read_to_string(destination.path().join(SUBTREE_PREFIX).join(SUBTREE_SOURCE_FILE))
            .unwrap(),
        "first\n"
    );

    commit_subtree_fixture(&source_repo, source.path(), "second\n");
    let pull = || MutationOperation::PullSubtree {
        request: SubtreePullRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: source_url.clone(),
            git_ref: SUBTREE_REF.to_owned(),
            squash: true,
            configured_remote: None,
        },
    };
    assert!(binding.revoke_grant(&session.session_id, &source_grant).await.unwrap());
    let denied = mutation_request(&session, destination_grant.clone(), 3, pull());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert_eq!(
        std::fs::read_to_string(destination.path().join(SUBTREE_PREFIX).join(SUBTREE_SOURCE_FILE))
            .unwrap(),
        "first\n"
    );
    binding.grant_repository(&session.session_id, source.path()).await.unwrap();
    let allowed = mutation_request(&session, destination_grant, 4, pull());
    assert!(matches!(
        binding.execute(allowed, Cancellation::default()).await.unwrap(),
        RepositoryResult::Mutation(MutationResult::PullSubtree(_))
    ));
    assert_eq!(
        std::fs::read_to_string(destination.path().join(SUBTREE_PREFIX).join(SUBTREE_SOURCE_FILE))
            .unwrap(),
        "second\n"
    );
}

#[tokio::test]
async fn subtree_remote_name_binds_configured_source_for_add_and_pull() {
    use shared_types::{SubtreeAddRequest, SubtreePullRequest};
    use workspace_runtime::mutations::{MutationOperation, MutationResult};

    let (destination, scope, _, binding) = fixture();
    let source = tempfile::tempdir().unwrap();
    let destination_repo = git2::Repository::open(destination.path()).unwrap();
    let source_repo = git2::Repository::init(source.path()).unwrap();
    commit_subtree_fixture(&destination_repo, destination.path(), "destination\n");
    commit_subtree_fixture(&source_repo, source.path(), "first\n");
    destination_repo.config().unwrap().set_str("user.name", "Fixture").unwrap();
    destination_repo.config().unwrap().set_str("user.email", "fixture@example.test").unwrap();
    destination_repo.remote(SUBTREE_REMOTE_NAME, source.path().to_str().unwrap()).unwrap();
    enroll(&scope, source.path());
    let session = welcome("subtree-configured-source");
    binding.session_opened(&session).unwrap();
    let destination_grant =
        binding.grant_repository(&session.session_id, destination.path()).await.unwrap();
    let add = || MutationOperation::AddSubtree {
        request: SubtreeAddRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: SUBTREE_REMOTE_NAME.to_owned(),
            git_ref: SUBTREE_REF.to_owned(),
            squash: true,
            configured_remote: None,
        },
    };
    let denied = mutation_request(&session, destination_grant.clone(), 1, add());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    let source_grant = binding.grant_repository(&session.session_id, source.path()).await.unwrap();
    let allowed = mutation_request(&session, destination_grant.clone(), 2, add());
    assert!(matches!(
        binding.execute(allowed, Cancellation::default()).await.unwrap(),
        RepositoryResult::Mutation(MutationResult::AddSubtree(_))
    ));
    assert_eq!(
        std::fs::read_to_string(destination.path().join(SUBTREE_PREFIX).join(SUBTREE_SOURCE_FILE))
            .unwrap(),
        "first\n"
    );

    commit_subtree_fixture(&source_repo, source.path(), "second\n");
    let pull = || MutationOperation::PullSubtree {
        request: SubtreePullRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: SUBTREE_REMOTE_NAME.to_owned(),
            git_ref: SUBTREE_REF.to_owned(),
            squash: true,
            configured_remote: None,
        },
    };
    assert!(binding.revoke_grant(&session.session_id, &source_grant).await.unwrap());
    let denied = mutation_request(&session, destination_grant.clone(), 3, pull());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    binding.grant_repository(&session.session_id, source.path()).await.unwrap();
    let allowed = mutation_request(&session, destination_grant, 4, pull());
    assert!(matches!(
        binding.execute(allowed, Cancellation::default()).await.unwrap(),
        RepositoryResult::Mutation(MutationResult::PullSubtree(_))
    ));
    assert_eq!(
        std::fs::read_to_string(destination.path().join(SUBTREE_PREFIX).join(SUBTREE_SOURCE_FILE))
            .unwrap(),
        "second\n"
    );
}

#[tokio::test]
async fn subtree_remote_name_retains_configured_http_source_for_add_and_pull() {
    use shared_types::{SubtreeAddRequest, SubtreePullRequest};
    use workspace_runtime::mutations::MutationOperation;

    const REMOTE_URL: &str = "https://example.invalid/subtree.git";
    const EXTRA_HEADER: &str = "Authorization: Bearer subtree-secret";
    let (destination, _, _, binding) = fixture();
    let repository = git2::Repository::open(destination.path()).unwrap();
    repository.remote(SUBTREE_REMOTE_NAME, REMOTE_URL).unwrap();
    repository.config().unwrap().set_str("http.extraHeader", EXTRA_HEADER).unwrap();
    let welcome = welcome("subtree-configured-http-source");
    binding.session_opened(&welcome).unwrap();
    let grant_id = binding.grant_repository(&welcome.session_id, destination.path()).await.unwrap();
    let bound =
        binding.capture_grant(&welcome.session_id, &welcome.incarnation, &grant_id).unwrap();
    let operations = [
        MutationOperation::AddSubtree {
            request: SubtreeAddRequest {
                prefix: SUBTREE_PREFIX.to_owned(),
                remote_url: SUBTREE_REMOTE_NAME.to_owned(),
                git_ref: SUBTREE_REF.to_owned(),
                squash: true,
                configured_remote: None,
            },
        },
        MutationOperation::PullSubtree {
            request: SubtreePullRequest {
                prefix: SUBTREE_PREFIX.to_owned(),
                remote_url: SUBTREE_REMOTE_NAME.to_owned(),
                git_ref: SUBTREE_REF.to_owned(),
                squash: true,
                configured_remote: None,
            },
        },
    ];
    let population = operations.len();
    assert_eq!(population, 2);
    for operation in operations {
        let mut operation = RepositoryOperation::Mutation(operation);
        let source =
            binding.mutation_source_grant(&bound.session, &bound.grant, &mut operation).unwrap();
        assert!(source.is_none());
        let configured = match operation {
            RepositoryOperation::Mutation(MutationOperation::AddSubtree { request }) => {
                assert_eq!(request.remote_url, REMOTE_URL);
                request.configured_remote
            }
            RepositoryOperation::Mutation(MutationOperation::PullSubtree { request }) => {
                assert_eq!(request.remote_url, REMOTE_URL);
                request.configured_remote
            }
            _ => panic!("subtree operation expected"),
        };
        let configured = configured.unwrap();
        assert_eq!(configured.name, SUBTREE_REMOTE_NAME);
        assert_eq!(configured.url, REMOTE_URL);
    }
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
        binding.grant_repository(&session.session_id, destination.path()).await.unwrap();
    let update = || MutationOperation::UpdateSubmoduleToRecordedCommit {
        submodule_path: SUBMODULE_PATH.to_owned(),
    };
    let denied = mutation_request(&session, destination_grant.clone(), 1, update());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert_eq!(child.head().unwrap().target(), Some(newer));

    let source_grant = binding.grant_repository(&session.session_id, source.path()).await.unwrap();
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
        Err(Error::Validation { reason }) if reason == LOCAL_SOURCE_REFUSED
    ));

    child.remote_delete("origin").unwrap();
    let denied = mutation_request(&session, destination_grant.clone(), 5, update());
    assert!(matches!(
        binding.execute(denied, Cancellation::default()).await,
        Err(Error::Validation { reason }) if reason == LOCAL_SOURCE_REFUSED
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
async fn submodule_update_passes_bound_source_to_guarded_mutation_for_clone() {
    use workspace_runtime::mutations::{MutationOperation, MutationResult};

    let (destination, scope, _, binding) = fixture();
    let source = tempfile::tempdir().unwrap();
    let destination_repo = git2::Repository::open(destination.path()).unwrap();
    let source_repo = git2::Repository::init(source.path()).unwrap();
    commit_subtree_fixture(&destination_repo, destination.path(), "destination\n");
    commit_subtree_fixture(&source_repo, source.path(), "source\n");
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
    std::fs::remove_dir_all(destination.path().join(SUBMODULE_PATH)).unwrap();

    enroll(&scope, source.path());
    let session = welcome("bound-submodule-clone");
    binding.session_opened(&session).unwrap();
    let destination_grant =
        binding.grant_repository(&session.session_id, destination.path()).await.unwrap();
    binding.grant_repository(&session.session_id, source.path()).await.unwrap();
    let request = mutation_request(
        &session,
        destination_grant,
        1,
        MutationOperation::UpdateSubmoduleToRecordedCommit {
            submodule_path: SUBMODULE_PATH.to_owned(),
        },
    );

    assert!(matches!(
        binding.execute(request, Cancellation::default()).await.unwrap(),
        RepositoryResult::Mutation(MutationResult::UpdateSubmoduleToRecordedCommit(()))
    ));
    let child = git2::Repository::open(destination.path().join(SUBMODULE_PATH)).unwrap();
    assert_eq!(child.head().unwrap().target(), Some(recorded));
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
        binding.grant_repository(&session.session_id, destination.path()).await.unwrap();
    binding.grant_repository(&session.session_id, source.path()).await.unwrap();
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
    let grant = binding.grant_repository(&session.session_id, repository.path()).await.unwrap();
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
    let working_file = git_engine::read_working_file(path, "change.txt").unwrap();
    let WorkingFileRead::Editable { version, .. } = working_file else {
        panic!("expected editable working file: {working_file:?}");
    };
    let session = welcome("session-save-revoke-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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
async fn remote_repository_settings_set_uses_the_mutation_lease() {
    use shared_types::repository_settings::RepositorySettingsOperation;

    let (root, _, _, binding) = fixture();
    let data = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(data.path()).unwrap());
    let binding = binding.with_preview_mapping_storage(Ok(Arc::clone(&store)));
    let session = welcome("session-settings-lease-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let admission = binding
        .capture_grant(&session.session_id, &session.incarnation, &grant)
        .unwrap()
        .admission();
    let gate = LeaseMutationAdmission::new(Arc::clone(&binding.scope), Arc::clone(&binding.leases));
    let worktree = gate.admit_worktree(Arc::clone(&admission)).unwrap();
    let owner = binding.leases.open_session("Agent fixture").unwrap();
    let worker =
        binding.leases.acquire(&owner, &worktree, "fixture-task", Duration::from_secs(30)).unwrap();
    let mut occupied = request(&session, grant.clone(), 1);
    occupied.method = RpcMethod::RepositoryMutation;
    occupied.params = RepositoryOperation::Settings(
        RepositorySettingsOperation::SetStructuralMergeEnabled(false),
    );
    assert!(matches!(
        binding.execute(occupied, Cancellation::default()).await,
        Err(Error::WorktreeOccupiedByAgent { .. })
    ));
    assert!(
        workspace_runtime::repository_settings::read(&store, admission.common())
            .unwrap()
            .structural_merge()
    );
    drop(worker);
    let mut available = request(&session, grant, 2);
    available.method = RpcMethod::RepositoryMutation;
    available.params = RepositoryOperation::Settings(
        RepositorySettingsOperation::SetStructuralMergeEnabled(false),
    );
    assert!(matches!(
        binding.execute(available, Cancellation::default()).await.unwrap(),
        RepositoryResult::Settings(settings) if !settings.structural_merge()
    ));
    assert!(
        !workspace_runtime::repository_settings::read(&store, admission.common())
            .unwrap()
            .structural_merge()
    );
}

#[tokio::test]
async fn queued_remote_mutation_cannot_inherit_a_reenrolled_original_grant() {
    use workspace_runtime::mutations::MutationOperation;
    let (root, scope, scheduler, binding) = fixture();
    std::fs::write(root.path().join("change.txt"), "change\n").unwrap();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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

#[tokio::test]
async fn queued_mutation_cancellation_releases_only_the_cancelled_request() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                None,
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
    let job = JobId { query_key: "queued-mutation-fixture".to_owned(), sequence: 1 };
    let cancellation = Cancellation::default();
    let ran = Arc::new(AtomicBool::new(false));
    let effect = Arc::clone(&ran);
    let current_scheduler = scheduler.clone();
    let current_job = job.clone();
    let current_cancel = cancellation.clone();
    let execution = tokio::spawn(async move {
        let future = current_scheduler.run(
            GitOperationKind::Mutation,
            None,
            Some(current_job.clone()),
            move |_| {
                effect.store(true, Ordering::Release);
                Ok(())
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
    cancellation.request();
    assert!(matches!(
        tokio::time::timeout(DEADLINE, execution).await.unwrap().unwrap(),
        Err(Error::JobCancelled { .. })
    ));
    assert!(!ran.load(Ordering::Acquire));
    assert!(!held.is_finished());
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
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
async fn host_clone_start_dispatches_through_execute_with_the_session_host_grant() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let host_grant = binding.host_grant(&session.session_id).unwrap();
    let destination = root.path().with_extension(CLONE_DESTINATION_EXTENSION);
    assert!(!destination.exists());
    let operation = CloneOperation::Start(clone_request(&destination));
    let request = host_clone_request(&session, host_grant.clone(), 1, operation);
    assert_eq!(binding.resolve_grant(&request).unwrap(), host_grant);
    let result = binding.execute(request, Cancellation::default()).await.unwrap();
    assert!(matches!(
        result,
        RepositoryResult::HostClone(CloneResult::Start(ref outcome))
            if outcome.destination.as_str() == destination.to_str().unwrap()
    ));
}

#[tokio::test]
async fn host_clone_rejects_destination_inside_an_admitted_repository() {
    let (root, _, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let host_grant = binding.host_grant(&session.session_id).unwrap();
    binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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
        binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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
async fn host_clone_cancel_of_an_unknown_job_reports_not_accepted() {
    let (_, _, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let host_grant = binding.host_grant(&session.session_id).unwrap();
    let unknown_job =
        RemoteCloneJobId::try_from("unknown-clone-job-1234567890".to_owned()).unwrap();
    let request =
        host_clone_request(&session, host_grant, 1, CloneOperation::Cancel(unknown_job.clone()));
    let result = binding.execute(request, Cancellation::default()).await.unwrap();
    assert!(matches!(
        result,
        RepositoryResult::HostClone(CloneResult::Cancel(ref outcome))
            if outcome.job_id == unknown_job && !outcome.accepted
    ));
}

#[tokio::test]
async fn clone_progress_receiver_is_taken_once_and_rejects_a_foreign_incarnation() {
    let (_, _, _, binding) = fixture();
    let session = welcome("session-first-12345678");
    binding.session_opened(&session).unwrap();
    let mut wrong = session.clone();
    wrong.incarnation = RemoteIncarnationId::try_from("other-daemon-123456789".to_owned()).unwrap();
    assert!(binding.take_clone_progress(&wrong).is_err());
    assert!(binding.take_clone_progress(&session).unwrap().is_some());
    assert!(binding.take_clone_progress(&session).unwrap().is_none());
    binding.close_session(&session.session_id).unwrap();
    assert!(binding.take_clone_progress(&session).is_err());
}

#[tokio::test]
async fn repository_transport_uses_exact_session_grant_and_real_fetch() {
    let (root, _, _, binding) = fixture();
    let binding =
        binding.with_transport_credentials(Arc::new(providers_remote::HostSshAgent::disabled()));
    let remote_root = tempfile::tempdir().unwrap();
    let remote = git2::Repository::init_bare(remote_root.path()).unwrap();
    let tree_id = remote.treebuilder(None).unwrap().write().unwrap();
    let tree = remote.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tip = remote
        .commit(Some("refs/heads/main"), &signature, &signature, "fixture", &tree, &[])
        .unwrap();
    let local = git2::Repository::open(root.path()).unwrap();
    local.remote("origin", remote_root.path().to_str().unwrap()).unwrap();
    let first = welcome("transport-session-first");
    let second = welcome("transport-session-second");
    binding.session_opened(&first).unwrap();
    binding.session_opened(&second).unwrap();
    let grant = binding.grant_repository(&first.session_id, root.path()).await.unwrap();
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
async fn remote_job_identity_survives_its_session_and_is_scoped_to_its_worktree() {
    let (root, _, _, binding) = fixture();
    let repository = git2::Repository::open(root.path()).unwrap();
    commit_subtree_fixture(&repository, root.path(), "linked worktree fixture");
    let linked_parent = tempfile::tempdir().unwrap();
    let linked = linked_parent.path().join("linked-checkout");
    repository.worktree("linked", &linked, None).unwrap();

    let origin = welcome("job-origin-session-0001");
    binding.session_opened(&origin).unwrap();
    let origin_grant = binding.grant_repository(&origin.session_id, root.path()).await.unwrap();
    let submitted = request(&origin, origin_grant, 17);
    assert!(matches!(
        binding.execute(submitted, Cancellation::default()).await.unwrap(),
        RepositoryResult::Read(_)
    ));
    let job = job_id(&binding.session(&origin.session_id).unwrap(), "17");
    assert_eq!(job.query_key, format!("remote:{}:17", origin.session_id.as_str()));
    binding.close_session(&origin.session_id).unwrap();

    let observer = welcome("job-observer-session-0001");
    binding.session_opened(&observer).unwrap();
    let same = binding.grant_repository(&observer.session_id, root.path()).await.unwrap();
    let other = binding.grant_repository(&observer.session_id, &linked).await.unwrap();
    let same_admission = binding.grant(&request(&observer, same.clone(), 18)).unwrap().1;
    let other_admission = binding.grant(&request(&observer, other.clone(), 19)).unwrap().1;
    assert_eq!(same_admission.admission.common(), other_admission.admission.common());

    let mut progress = request(&observer, same, 20);
    progress.method = RpcMethod::RepositoryJobProgress;
    progress.params = RepositoryOperation::JobProgress(job.clone());
    assert!(matches!(
        binding.execute(progress, Cancellation::default()).await.unwrap(),
        RepositoryResult::JobProgress(value) if value.job == job
    ));

    let mut foreign = request(&observer, other.clone(), 21);
    foreign.method = RpcMethod::RepositoryJobProgress;
    foreign.params = RepositoryOperation::JobProgress(job.clone());
    assert!(matches!(
        binding.execute(foreign, Cancellation::default()).await,
        Err(Error::JobNotFound { .. })
    ));

    let mut cancel = request(&observer, other, 22);
    cancel.method = RpcMethod::RepositoryJobCancel;
    cancel.params = RepositoryOperation::JobCancel(JobCancelRequest {
        job,
        reason: JobCancellationReason::RequestedByUser,
    });
    assert!(matches!(
        binding.execute(cancel, Cancellation::default()).await,
        Err(Error::JobNotFound { .. })
    ));
}

#[tokio::test]
async fn remote_job_control_refuses_missing_and_replaced_repository_admissions() {
    for replaced in [false, true] {
        let (root, _, _, binding) = fixture();
        let origin = welcome("job-admission-origin-session");
        binding.session_opened(&origin).unwrap();
        let grant = binding.grant_repository(&origin.session_id, root.path()).await.unwrap();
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

#[tokio::test]
async fn remote_job_control_refuses_a_new_grant_at_the_same_worktree_path() {
    let (root, scope, _, binding) = fixture();
    let origin = welcome("job-generation-origin-session");
    binding.session_opened(&origin).unwrap();
    let original = binding.grant_repository(&origin.session_id, root.path()).await.unwrap();
    assert!(matches!(
        binding.execute(request(&origin, original, 41), Cancellation::default()).await,
        Ok(RepositoryResult::Read(_))
    ));
    let job = job_id(&binding.session(&origin.session_id).unwrap(), "41");
    let identity = repository_identity_from_directory(root.path()).unwrap();
    assert!(scope.remove(&identity).unwrap().is_some());
    enroll(&scope, root.path());

    let observer = welcome("job-generation-observer-session");
    binding.session_opened(&observer).unwrap();
    let replacement = binding.grant_repository(&observer.session_id, root.path()).await.unwrap();
    let mut progress = request(&observer, replacement.clone(), 42);
    progress.method = RpcMethod::RepositoryJobProgress;
    progress.params = RepositoryOperation::JobProgress(job.clone());
    assert!(matches!(
        binding.execute(progress, Cancellation::default()).await,
        Err(Error::JobNotFound { .. })
    ));
    let mut cancel = request(&observer, replacement, 43);
    cancel.method = RpcMethod::RepositoryJobCancel;
    cancel.params = RepositoryOperation::JobCancel(JobCancelRequest {
        job,
        reason: JobCancellationReason::RequestedByUser,
    });
    assert!(matches!(
        binding.execute(cancel, Cancellation::default()).await,
        Err(Error::JobNotFound { .. })
    ));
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
async fn local_check_definitions_round_trip_and_remain_scoped_to_the_grant() {
    let (root, scope, _, binding) = fixture();
    let other = tempfile::tempdir().unwrap();
    git2::Repository::init(other.path()).unwrap();
    enroll(&scope, other.path());
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let binding = binding.with_preview_mapping_storage(Ok(Arc::clone(&store)));
    let session = welcome("session-check-definitions-0001");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
    let other_grant = binding.grant_repository(&session.session_id, other.path()).await.unwrap();
    let set = local_check_request(
        &session,
        grant.clone(),
        LocalCheckOperation::Set { definition: check_definition() },
    );
    assert!(matches!(
        binding.execute(set, Cancellation::default()).await.unwrap(),
        RepositoryResult::LocalCheck(LocalCheckResult::Set)
    ));
    let list = local_check_request(&session, grant.clone(), LocalCheckOperation::List);
    let RepositoryResult::LocalCheck(LocalCheckResult::List(definitions)) =
        binding.execute(list, Cancellation::default()).await.unwrap()
    else {
        panic!("local check list result");
    };
    assert!(!definitions.is_empty());
    assert_eq!(definitions, vec![check_definition()]);
    let other_list = local_check_request(&session, other_grant, LocalCheckOperation::List);
    let RepositoryResult::LocalCheck(LocalCheckResult::List(other_definitions)) =
        binding.execute(other_list, Cancellation::default()).await.unwrap()
    else {
        panic!("local check list result");
    };
    assert!(!definitions.is_empty());
    assert!(other_definitions.is_empty());
    let remove = local_check_request(
        &session,
        grant.clone(),
        LocalCheckOperation::Remove { name: "verify".to_owned() },
    );
    assert!(matches!(
        binding.execute(remove.clone(), Cancellation::default()).await.unwrap(),
        RepositoryResult::LocalCheck(LocalCheckResult::Remove(true))
    ));
    assert!(matches!(
        binding.execute(remove, Cancellation::default()).await.unwrap(),
        RepositoryResult::LocalCheck(LocalCheckResult::Remove(false))
    ));
}

#[tokio::test]
async fn local_check_definition_mutations_refuse_cancelled_invalid_and_revoked_requests() {
    let (root, _, _, binding) = fixture();
    let store = Arc::new(store::open_app_sql_store(&root.path().join("data")).unwrap());
    let binding = binding.with_preview_mapping_storage(Ok(Arc::clone(&store)));
    let session = welcome("session-check-refusals-0001");
    binding.session_opened(&session).unwrap();
    let grant = binding.grant_repository(&session.session_id, root.path()).await.unwrap();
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
async fn binding_fixture_data_directories_do_not_share_files() {
    let (first_root, _, _, first) = fixture();
    let (second_root, _, _, second) = fixture();
    let first_data = first.data_dir.path().expect("first data directory");
    let second_data = second.data_dir.path().expect("second data directory");
    assert!(first_data.starts_with(first_root.path()));
    assert!(second_data.starts_with(second_root.path()));
    assert_ne!(first_data, second_data);
    std::fs::create_dir_all(first_data).expect("first data directory");
    std::fs::create_dir_all(second_data).expect("second data directory");
    let record = "fixture-record";
    std::fs::write(first_data.join(record), "first fixture").expect("first record");
    assert!(!second_data.join(record).exists());
}

#[tokio::test]
async fn local_subtree_push_respects_destination_publication_lease() {
    let (source, scope, _, binding) = fixture();
    let binding =
        binding.with_transport_credentials(Arc::new(providers_remote::HostSshAgent::disabled()));
    let destination = tempfile::tempdir().unwrap();
    let target = git2::Repository::init(destination.path()).unwrap();
    commit_subtree_fixture(&target, destination.path(), "library\n");
    let repository = git2::Repository::open(source.path()).unwrap();
    commit_subtree_fixture(&repository, source.path(), "source\n");
    repository.config().unwrap().set_str("user.name", "Fixture").unwrap();
    repository.config().unwrap().set_str("user.email", "fixture@example.test").unwrap();
    git_engine::add_subtree_with_remote(
        source.path().to_str().unwrap(),
        &shared_types::SubtreeAddRequest {
            prefix: SUBTREE_PREFIX.to_owned(),
            remote_url: destination.path().to_str().unwrap().to_owned(),
            git_ref: "HEAD".to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    enroll(&scope, destination.path());
    let session = welcome("subtree-push-destination-lease");
    binding.session_opened(&session).unwrap();
    let source_grant = binding.grant_repository(&session.session_id, source.path()).await.unwrap();
    binding.grant_repository(&session.session_id, destination.path()).await.unwrap();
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
        },
    });
    let error = binding.execute(push.clone(), Cancellation::default()).await.unwrap_err();
    assert!(matches!(error, Error::WorktreeOccupiedByAgent { .. }), "{error:?}");
    assert!(target.find_reference("refs/heads/exported").is_err());
    drop(lease);
    push.id = RequestId::new(2).unwrap();
    binding.execute(push, Cancellation::default()).await.unwrap();
    assert!(target.find_reference("refs/heads/exported").is_ok());
}
