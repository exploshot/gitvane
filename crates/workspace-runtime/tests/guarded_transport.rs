#![cfg(unix)]
use agents::{LeaseError, LeaseService, SystemLeaseClock};
use git_engine::{CredentialRequest, CredentialSource, GitCredential, TransportCheckpointPhase};
use git_fixtures::commit_blobs;
use shared_errors::Error;
use shared_types::{
    FetchRequest, JobCancelRequest, JobCancellationReason, JobId, JobPhase, PullPolicy,
    PullRequest, PullStatus, PushRequest,
};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{
    HeldPublication, MutationAdmission, MutationGuard, MutationOperation,
    MutationPublicationOperation, execute_guarded_mutation,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::transport::{
    TransportAuthority, TransportOperation, execute_admitted_guarded_transport,
    execute_guarded_transport,
};

const WAIT: Duration = Duration::from_secs(10);
const TTL: Duration = Duration::from_secs(60);
const GUARD_REFUSAL: &str = "fixture guard refused after fetched refs";
const CLEANUP_RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const REMOTE_MAIN_REFSPEC: &str = "+refs/heads/main:refs/remotes/origin/main";
#[derive(Default)]
struct Credentials(AtomicUsize);
impl CredentialSource for Credentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential, Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Error::MissingCredential {
            host: request.remote().host().to_owned(),
            username: request.username_from_url().map(str::to_owned),
        })
    }
}
fn commit(repo: &git2::Repository, parent: Option<git2::Oid>, body: &str) -> git2::Oid {
    commit_blobs(repo, Some("refs/heads/main"), parent, &[("file.txt", body)], body)
}
struct Fixture {
    _root: tempfile::TempDir,
    path: PathBuf,
    remote: git2::Repository,
    local: git2::Repository,
    initial: git2::Oid,
    advanced: git2::Oid,
    scope: Arc<RepositoryScope>,
    leases: Arc<LeaseService>,
    gate: Arc<LeaseMutationAdmission>,
    credentials: Arc<Credentials>,
    scheduler: GitScheduler,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let remote = git2::Repository::init_bare(root.path().join("remote.git")).unwrap();
        let initial = commit(&remote, None, "initial\n");
        remote.set_head("refs/heads/main").unwrap();
        let path = root.path().join("local");
        let local = git2::Repository::clone(remote.path().to_str().unwrap(), &path).unwrap();
        let path = path.canonicalize().unwrap();
        assert_eq!(local.remotes().unwrap().len(), 1);
        assert_eq!(std::fs::read(path.join("file.txt")).unwrap(), b"initial\n");
        let advanced = commit(&remote, Some(initial), "advanced\n");
        let scope = Arc::new(RepositoryScope::default());
        scope
            .grant_repository_identity(
                repository_identity_from_directory(&path).unwrap(),
                &path,
                GrantSource::UserDialog,
            )
            .unwrap();
        let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
        let gate = Arc::new(LeaseMutationAdmission::new(scope.clone(), leases.clone()));
        Self {
            _root: root,
            path,
            remote,
            local,
            initial,
            advanced,
            scope,
            leases,
            gate,
            credentials: Arc::new(Credentials::default()),
            scheduler: GitScheduler::new(Default::default()).unwrap(),
        }
    }
    fn fetch() -> TransportOperation {
        TransportOperation::Fetch {
            request: FetchRequest {
                remote_name: "origin".into(),
                refspecs: vec![REMOTE_MAIN_REFSPEC.into()],
                prune: false,
                download_tags: false,
            },
        }
    }
    fn pull() -> TransportOperation {
        TransportOperation::Pull { request: PullRequest { policy: PullPolicy::FastForwardOnly } }
    }
    fn push() -> TransportOperation {
        TransportOperation::Push {
            request: PushRequest {
                remote_name: "origin".into(),
                branch_name: "main".into(),
                force: false,
            },
        }
    }
    fn unchanged(&self) {
        assert_eq!(self.local.head().unwrap().target(), Some(self.initial));
        assert_eq!(self.local.refname_to_id("refs/remotes/origin/main").unwrap(), self.initial);
        assert_eq!(self.remote.refname_to_id("refs/heads/main").unwrap(), self.advanced);
        assert_eq!(std::fs::read(self.path.join("file.txt")).unwrap(), b"initial\n");
    }
}

#[tokio::test]
async fn fetch_succeeds_while_another_worktree_cleanup_is_held() {
    for run_id in [None, Some(CLEANUP_RUN_ID)] {
        let fixture = Fixture::new();
        let branch = "cleanup-target";
        let target = match run_id {
            Some(run_id) => {
                let target =
                    fixture.local.path().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(run_id);
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                fixture.local.worktree(branch, &target, None).unwrap();
                target.canonicalize().unwrap()
            }
            None => {
                git_engine::add_worktree(
                    fixture.path.to_str().unwrap(),
                    branch,
                    branch,
                    branch,
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                )
                .unwrap();
                fixture.path.join(branch).canonicalize().unwrap()
            }
        };
        fixture
            .scope
            .grant_repository_identity(
                repository_identity_from_directory(&target).unwrap(),
                &target,
                GrantSource::UserDialog,
            )
            .unwrap();
        let cleanup = fixture
            .gate
            .acquire_for_operation(
                Arc::new(fixture.scope.admit(&fixture.path).unwrap()),
                &MutationOperation::CleanupBranch {
                    candidate: git_engine::MergeCleanupCandidate {
                        branch_name: branch.into(),
                        tip_oid: fixture.initial.to_string(),
                    },
                    condition: git_engine::BranchCleanupCondition::Head,
                },
            )
            .unwrap();
        execute_guarded_transport(
            fixture.scope.clone(),
            &fixture.scheduler,
            fixture.credentials.clone(),
            crate::memory_key_vault::memory_vault(),
            fixture.gate.clone(),
            workspace_runtime::transport::TransportRequest {
                path: fixture.path.clone(),
                operation: Fixture::fetch(),
                job: None,
                environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                data_dir: fixture._root.path().join("data"),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            fixture.local.refname_to_id("refs/remotes/origin/main").unwrap(),
            fixture.advanced
        );
        let local_ref_fetch = TransportOperation::Fetch {
            request: FetchRequest {
                remote_name: "origin".into(),
                refspecs: vec![format!("+refs/heads/main:refs/heads/{branch}")],
                prune: false,
                download_tags: false,
            },
        };
        assert!(matches!(
            fixture.gate.acquire_for_transport(
                Arc::new(fixture.scope.admit(&fixture.path).unwrap()),
                &local_ref_fetch,
            ),
            Err(Error::RepositoryScopeBusy)
        ));
        assert_eq!(
            fixture.local.refname_to_id(&format!("refs/heads/{branch}")).unwrap(),
            fixture.initial
        );
        let mutation_gate = LeaseMutationAdmission::new(
            fixture.scope.clone(),
            Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap()),
        );
        assert!(matches!(
            mutation_gate.acquire_for_operation(
                Arc::new(fixture.scope.admit(&target).unwrap()),
                &MutationOperation::StageFile { path: "file.txt".into() },
            ),
            Err(Error::WorktreeOccupiedByAgent { .. })
        ));
        if run_id.is_some() {
            assert!(matches!(
                mutation_gate.acquire_run_lease(
                    Arc::new(fixture.scope.admit(&fixture.path).unwrap()),
                    "worker",
                    "task",
                    &target,
                ),
                Err(Error::WorktreeOccupiedByAgent { .. })
            ));
        }
        cleanup.checkpoint().unwrap();
        cleanup.release().unwrap();
        mutation_gate
            .acquire_for_operation(
                Arc::new(fixture.scope.admit(&target).unwrap()),
                &MutationOperation::StageFile { path: "file.txt".into() },
            )
            .unwrap()
            .release()
            .unwrap();
    }
}

#[tokio::test]
async fn occupied_and_broken_lease_refuse_all_transports_until_real_permit_drain() {
    let fixture = Fixture::new();
    let worktree =
        fixture.gate.admit_worktree(Arc::new(fixture.scope.admit(&fixture.path).unwrap())).unwrap();
    let owner = fixture.leases.open_session("worker").unwrap();
    let worker = fixture.leases.acquire(&owner, &worktree, "task", TTL).unwrap();
    let permit = worker.begin_mutation().unwrap();
    let mut failures = Vec::new();
    for operation in [Fixture::fetch(), Fixture::pull()] {
        failures.push(
            execute_guarded_transport(
                fixture.scope.clone(),
                &fixture.scheduler,
                fixture.credentials.clone(),
                crate::memory_key_vault::memory_vault(),
                fixture.gate.clone(),
                workspace_runtime::transport::TransportRequest {
                    path: fixture.path.clone(),
                    operation,
                    job: None,
                    environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                    data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
                },
            )
            .await
            .unwrap_err(),
        );
        fixture.unchanged();
    }
    fixture.leases.break_lease(worker.id()).unwrap();
    drop(worker);
    for operation in [Fixture::fetch(), Fixture::pull()] {
        failures.push(
            execute_guarded_transport(
                fixture.scope.clone(),
                &fixture.scheduler,
                fixture.credentials.clone(),
                crate::memory_key_vault::memory_vault(),
                fixture.gate.clone(),
                workspace_runtime::transport::TransportRequest {
                    path: fixture.path.clone(),
                    operation,
                    job: None,
                    environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                    data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
                },
            )
            .await
            .unwrap_err(),
        );
        fixture.unchanged();
    }
    assert_eq!(failures.len(), 4);
    for error in failures {
        assert!(matches!(error, Error::WorktreeOccupiedByAgent { worktree_path, owner, task_id }
            if worktree_path == fixture.path.to_str().unwrap() && owner == "worker" && task_id == "task"));
    }
    assert_eq!(fixture.credentials.0.load(Ordering::SeqCst), 0);
    drop(permit);
    let fetched = execute_guarded_transport(
        fixture.scope.clone(),
        &fixture.scheduler,
        fixture.credentials.clone(),
        crate::memory_key_vault::memory_vault(),
        fixture.gate.clone(),
        workspace_runtime::transport::TransportRequest {
            path: fixture.path.clone(),
            operation: Fixture::fetch(),
            job: None,
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
    )
    .await
    .unwrap()
    .into_fetch_remote()
    .unwrap();
    assert_eq!(fetched.updates.len(), 1);
    assert_eq!(fixture.local.refname_to_id("refs/remotes/origin/main").unwrap(), fixture.advanced);
    let pulled = execute_guarded_transport(
        fixture.scope.clone(),
        &fixture.scheduler,
        fixture.credentials.clone(),
        crate::memory_key_vault::memory_vault(),
        fixture.gate.clone(),
        workspace_runtime::transport::TransportRequest {
            path: fixture.path.clone(),
            operation: Fixture::pull(),
            job: None,
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
    )
    .await
    .unwrap()
    .into_pull_branch()
    .unwrap();
    assert_eq!(pulled.status, PullStatus::FastForwarded);
    assert_eq!(fixture.local.head().unwrap().target(), Some(fixture.advanced));
    assert_eq!(std::fs::read(fixture.path.join("file.txt")).unwrap(), b"advanced\n");
    let next = commit(&fixture.local, Some(fixture.advanced), "pushed\n");
    execute_guarded_transport(
        fixture.scope.clone(),
        &fixture.scheduler,
        fixture.credentials.clone(),
        crate::memory_key_vault::memory_vault(),
        fixture.gate.clone(),
        workspace_runtime::transport::TransportRequest {
            path: fixture.path.clone(),
            operation: Fixture::push(),
            job: None,
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
    )
    .await
    .unwrap();
    assert_eq!(fixture.remote.refname_to_id("refs/heads/main").unwrap(), next);
    assert_eq!(fixture.credentials.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn worker_held_and_broken_lease_refuse_a_fast_forwardable_push_at_pre_upload() {
    let fixture = Fixture::new();
    fixture.local.find_remote("origin").unwrap().fetch(&[REMOTE_MAIN_REFSPEC], None, None).unwrap();
    assert!(fixture.local.find_commit(fixture.advanced).is_ok());
    fixture
        .local
        .reference("refs/heads/main", fixture.advanced, true, "test: fast-forward to advanced")
        .unwrap();
    let local = commit(&fixture.local, Some(fixture.advanced), "local push\n");
    assert!(fixture.local.graph_descendant_of(local, fixture.advanced).unwrap());
    let worktree =
        fixture.gate.admit_worktree(Arc::new(fixture.scope.admit(&fixture.path).unwrap())).unwrap();
    let owner = fixture.leases.open_session("worker").unwrap();
    let worker = fixture.leases.acquire(&owner, &worktree, "task", TTL).unwrap();
    let permit = worker.begin_mutation().unwrap();
    let mut failures = Vec::new();
    for broken in [false, true] {
        if broken {
            fixture.leases.break_lease(worker.id()).unwrap();
        }
        failures.push(
            execute_guarded_transport(
                fixture.scope.clone(),
                &fixture.scheduler,
                fixture.credentials.clone(),
                crate::memory_key_vault::memory_vault(),
                fixture.gate.clone(),
                workspace_runtime::transport::TransportRequest {
                    path: fixture.path.clone(),
                    operation: Fixture::push(),
                    job: None,
                    environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                    data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
                },
            )
            .await
            .unwrap_err(),
        );
        assert_eq!(fixture.remote.refname_to_id("refs/heads/main").unwrap(), fixture.advanced);
    }
    assert_eq!(failures.len(), 2);
    for error in failures {
        assert!(matches!(error, Error::WorktreeOccupiedByAgent { worktree_path, owner, task_id }
            if worktree_path == fixture.path.to_str().unwrap() && owner == "worker" && task_id == "task"));
    }
    assert_eq!(fixture.credentials.0.load(Ordering::SeqCst), 0);
    drop(permit);
}

#[derive(Clone, Copy)]
enum Action {
    Continue,
    Refuse,
}
struct Hold {
    path: PathBuf,
    fetched: git2::Oid,
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
    dropped: AtomicUsize,
    action: Action,
}
struct ObservedGate {
    inner: Arc<LeaseMutationAdmission>,
    hold: Arc<Hold>,
}
struct ObservedGuard {
    inner: Box<dyn MutationGuard>,
    hold: Arc<Hold>,
}
fn observe(hold: &Hold) -> Result<(), Error> {
    let repo = git2::Repository::open(&hold.path).unwrap();
    if repo.refname_to_id("refs/remotes/origin/main").unwrap() == hold.fetched
        && let Some(entered) = hold.entered.lock().unwrap().take()
    {
        entered.send(()).unwrap();
        hold.release.lock().unwrap().recv_timeout(WAIT).unwrap();
        if matches!(hold.action, Action::Refuse) {
            return Err(Error::Validation { reason: GUARD_REFUSAL.into() });
        }
    }
    Ok(())
}
struct ObservedHeld {
    inner: Box<dyn HeldPublication>,
    hold: Arc<Hold>,
}
impl HeldPublication for ObservedHeld {
    fn checkpoint(&self) -> Result<(), Error> {
        self.inner.checkpoint()?;
        observe(&self.hold)
    }
    fn release(self: Box<Self>) -> Result<(), Error> {
        let ObservedHeld { inner, hold } = *self;
        let result = inner.release();
        hold.dropped.fetch_add(1, Ordering::SeqCst);
        result
    }
}
impl MutationGuard for ObservedGuard {
    fn checkpoint(&self) -> Result<(), Error> {
        self.inner.checkpoint()?;
        observe(&self.hold)
    }
    fn release(self: Box<Self>) -> Result<(), Error> {
        let ObservedGuard { inner, hold } = *self;
        let result = inner.release();
        hold.dropped.fetch_add(1, Ordering::SeqCst);
        result
    }
    fn enter_publication(self: Box<Self>) -> Result<Box<dyn HeldPublication>, Error> {
        let ObservedGuard { inner, hold } = *self;
        match inner.enter_publication() {
            Ok(inner) => Ok(Box::new(ObservedHeld { inner, hold })),
            Err(error) => {
                hold.dropped.fetch_add(1, Ordering::SeqCst);
                Err(error)
            }
        }
    }
    fn execute_with_publication(
        self: Box<Self>,
        operation: &mut MutationPublicationOperation<'_>,
    ) -> Result<(), Error> {
        let ObservedGuard { inner, hold } = *self;
        let result = inner.execute_with_publication(&mut |checkpoint| {
            operation(&|| {
                checkpoint()?;
                observe(&hold)
            })
        });
        hold.dropped.fetch_add(1, Ordering::SeqCst);
        result
    }
}
impl MutationAdmission for ObservedGate {
    fn acquire(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        Ok(Box::new(ObservedGuard {
            inner: self.inner.acquire(admission)?,
            hold: self.hold.clone(),
        }))
    }
}
fn is_revoked_scope_refusal(error: &Error, expected: &std::path::Path) -> bool {
    matches!(error, Error::RepositoryNotInSession { path: Some(path) } if path == expected)
}
fn is_revoked_scope_settlement<T>(result: &Result<T, Error>, expected: &std::path::Path) -> bool {
    matches!(result, Err(Error::LeaseSettlement { primary, cleanup, .. })
        if is_revoked_scope_refusal(primary, expected)
            && is_revoked_scope_refusal(cleanup, expected))
}
struct HeldPull {
    hold: Arc<Hold>,
    started: tokio::sync::oneshot::Receiver<()>,
    release: std::sync::mpsc::Sender<()>,
    task: tokio::task::JoinHandle<Result<workspace_runtime::transport::TransportResult, Error>>,
    job: JobId,
}
fn start_held(fixture: &Fixture, action: Action) -> HeldPull {
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let hold = Arc::new(Hold {
        path: fixture.path.clone(),
        fetched: fixture.advanced,
        entered: Mutex::new(Some(entered)),
        release: Mutex::new(wait),
        dropped: AtomicUsize::new(0),
        action,
    });
    let gate = Arc::new(ObservedGate { inner: fixture.gate.clone(), hold: hold.clone() });
    let scope = fixture.scope.clone();
    let path = fixture.path.clone();
    let scheduler = fixture.scheduler.clone();
    let credentials = fixture.credentials.clone();
    let job = JobId { query_key: "guarded-pull".into(), sequence: 1 };
    let requested_job = job.clone();
    let task = tokio::spawn(async move {
        execute_guarded_transport(
            scope,
            &scheduler,
            credentials,
            crate::memory_key_vault::memory_vault(),
            gate,
            workspace_runtime::transport::TransportRequest {
                path,
                operation: Fixture::pull(),
                job: Some(requested_job),
                environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
            },
        )
        .await
    });
    HeldPull { hold, started, release, task, job }
}

#[tokio::test]
async fn pull_preserves_guard_and_scope_errors_separately_from_requested_cancellation() {
    let mut observed = Vec::new();
    for mode in ["guard", "scope", "cancel"] {
        let fixture = Fixture::new();
        let action = if mode == "guard" { Action::Refuse } else { Action::Continue };
        let HeldPull { hold, started, release, task, job } = start_held(&fixture, action);
        tokio::time::timeout(WAIT, started).await.unwrap().unwrap();
        assert_eq!(
            fixture.local.refname_to_id("refs/remotes/origin/main").unwrap(),
            fixture.advanced
        );
        assert_eq!(fixture.local.head().unwrap().target(), Some(fixture.initial));
        assert_eq!(hold.dropped.load(Ordering::SeqCst), 0);
        let worktree = fixture
            .gate
            .admit_worktree(Arc::new(fixture.scope.admit(&fixture.path).unwrap()))
            .unwrap();
        let owner = fixture.leases.open_session("worker").unwrap();
        assert!(matches!(
            fixture.leases.acquire(&owner, &worktree, "blocked", TTL),
            Err(LeaseError::Occupied)
        ));
        if mode == "scope" {
            let identity = repository_identity_from_directory(&fixture.path).unwrap();
            assert!(fixture.scope.remove_repository_grant(identity.as_str()).unwrap());
        }
        if mode == "cancel" {
            fixture
                .scheduler
                .cancel(&JobCancelRequest {
                    job: job.clone(),
                    reason: JobCancellationReason::RequestedByUser,
                })
                .unwrap();
        }
        release.send(()).unwrap();
        let result = tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
        match mode {
            "guard" => assert!(
                matches!(result, Err(Error::Validation { reason }) if reason == GUARD_REFUSAL)
            ),
            "scope" => assert!(is_revoked_scope_settlement(&result, &fixture.path)),
            "cancel" => assert_eq!(
                result.unwrap().into_pull_branch().unwrap().status,
                PullStatus::Cancelled
            ),
            _ => panic!("unexpected fixture mode"),
        }
        let phase = fixture.scheduler.poll(&job).unwrap().phase;
        if mode == "cancel" {
            assert!(matches!(phase, JobPhase::Cancelled { .. }));
        } else {
            assert!(matches!(phase, JobPhase::Failed { .. }));
        }
        assert_eq!(fixture.local.head().unwrap().target(), Some(fixture.initial));
        assert_eq!(std::fs::read(fixture.path.join("file.txt")).unwrap(), b"initial\n");
        assert_eq!(fixture.credentials.0.load(Ordering::SeqCst), 0);
        assert_eq!(hold.dropped.load(Ordering::SeqCst), 1);
        observed.push(mode);
    }
    assert_eq!(observed, vec!["guard", "scope", "cancel"]);
}

#[tokio::test]
async fn abandoned_pull_waiter_keeps_real_reservation_until_operation_returns() {
    let fixture = Fixture::new();
    let HeldPull { hold, started, release, task, job } = start_held(&fixture, Action::Continue);
    tokio::time::timeout(WAIT, started).await.unwrap().unwrap();
    assert_eq!(fixture.local.refname_to_id("refs/remotes/origin/main").unwrap(), fixture.advanced);
    assert_eq!(fixture.local.head().unwrap().target(), Some(fixture.initial));
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let worktree =
        fixture.gate.admit_worktree(Arc::new(fixture.scope.admit(&fixture.path).unwrap())).unwrap();
    let owner = fixture.leases.open_session("worker").unwrap();
    assert_eq!(hold.dropped.load(Ordering::SeqCst), 0);
    assert!(matches!(
        fixture.leases.acquire(&owner, &worktree, "blocked", TTL),
        Err(LeaseError::Occupied)
    ));
    release.send(()).unwrap();
    tokio::time::timeout(WAIT, async {
        loop {
            let phase = fixture.scheduler.poll(&job).unwrap().phase;
            if !matches!(phase, JobPhase::Running) {
                assert_eq!(phase, JobPhase::Succeeded);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(WAIT, fixture.scheduler.shutdown_and_drain()).await.unwrap().unwrap();
    assert_eq!(fixture.local.head().unwrap().target(), Some(fixture.advanced));
    assert_eq!(std::fs::read(fixture.path.join("file.txt")).unwrap(), b"advanced\n");
    assert_eq!(hold.dropped.load(Ordering::SeqCst), 1);
    let worker = fixture.leases.acquire(&owner, &worktree, "allowed", TTL).unwrap();
    worker.checkpoint().unwrap();
    assert_eq!(fixture.credentials.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn admitted_transport_keeps_authority_and_the_existing_worker_lease_gate() {
    let fixture = Fixture::new();
    let admission = Arc::new(fixture.scope.admit(&fixture.path).unwrap());
    let authority = || {
        TransportAuthority::new(
            fixture.scope.clone(),
            admission.clone(),
            fixture.credentials.clone(),
            crate::memory_key_vault::memory_vault(),
            workspace_runtime::app_data::app_data_dir().unwrap(),
        )
    };
    let worktree = fixture.gate.admit_worktree(admission.clone()).unwrap();
    let owner = fixture.leases.open_session("remote-worker").unwrap();
    let worker = fixture.leases.acquire(&owner, &worktree, "owned-task", TTL).unwrap();
    let mut rejected = 0;
    for operation in [Fixture::fetch(), Fixture::pull()] {
        let error = execute_admitted_guarded_transport(
            authority(),
            &fixture.scheduler,
            operation,
            None,
            fixture.gate.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            |_| Ok(()),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, Error::WorktreeOccupiedByAgent { .. }));
        fixture.unchanged();
        rejected += 1;
    }
    assert!(rejected > 0);
    assert_eq!(rejected, 2);
    drop(worker);
    let mut revoked = 0;
    for operation in [Fixture::fetch(), Fixture::pull(), Fixture::push()] {
        let error = execute_admitted_guarded_transport(
            authority(),
            &fixture.scheduler,
            operation,
            None,
            fixture.gate.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            |_| Err(Error::Validation { reason: "grant revoked".into() }),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, Error::Validation { reason } if reason == "grant revoked"));
        fixture.unchanged();
        revoked += 1;
    }
    assert!(revoked > 0);
    assert_eq!(revoked, 3);
    execute_admitted_guarded_transport(
        authority(),
        &fixture.scheduler,
        Fixture::fetch(),
        None,
        fixture.gate.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |_| Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(fixture.local.refname_to_id("refs/remotes/origin/main").unwrap(), fixture.advanced);
    execute_admitted_guarded_transport(
        authority(),
        &fixture.scheduler,
        Fixture::pull(),
        None,
        fixture.gate.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |_| Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(fixture.local.head().unwrap().target(), Some(fixture.advanced));
    assert_eq!(std::fs::read(fixture.path.join("file.txt")).unwrap(), b"advanced\n");
    let pushed = commit(&fixture.local, Some(fixture.advanced), "pushed\n");
    execute_admitted_guarded_transport(
        authority(),
        &fixture.scheduler,
        Fixture::push(),
        None,
        fixture.gate.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |_| Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(fixture.remote.refname_to_id("refs/heads/main").unwrap(), pushed);
    assert_eq!(fixture.credentials.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn held_fetch_pre_tip_checkpoint_refuses_before_tracking_ref_publication() {
    let fixture = Fixture::new();
    let admission = Arc::new(fixture.scope.admit(&fixture.path).unwrap());
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let entered = Arc::new(Mutex::new(Some(entered)));
    let wait = Arc::new(Mutex::new(wait));
    let task_scope = fixture.scope.clone();
    let task_checkpoint_scope = fixture.scope.clone();
    let task_admission = admission.clone();
    let task_checkpoint_admission = admission.clone();
    let task_credentials = fixture.credentials.clone();
    let task_gate = fixture.gate.clone();
    let task_scheduler = fixture.scheduler.clone();
    let task_entered = entered.clone();
    let task_wait = wait.clone();
    let task = tokio::spawn(async move {
        execute_admitted_guarded_transport(
            TransportAuthority::new(
                task_scope,
                task_admission,
                task_credentials,
                crate::memory_key_vault::memory_vault(),
                workspace_runtime::app_data::app_data_dir().unwrap(),
            ),
            &task_scheduler,
            Fixture::fetch(),
            None,
            task_gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            move |phase| {
                if phase == TransportCheckpointPhase::FetchBeforeTipUpdate {
                    if let Some(entered) = task_entered.lock().unwrap().take() {
                        entered.send(()).unwrap();
                        task_wait.lock().unwrap().recv_timeout(WAIT).unwrap();
                        return Ok(());
                    }
                    return task_checkpoint_scope
                        .validate_repository_admission(&task_checkpoint_admission);
                }
                Ok(())
            },
        )
        .await
    });
    tokio::time::timeout(WAIT, started).await.unwrap().unwrap();
    assert!(matches!(fixture.gate.acquire(admission.clone()), Err(Error::RepositoryScopeBusy)));
    let identity = repository_identity_from_directory(&fixture.path).unwrap();
    assert!(fixture.scope.remove_repository_grant(identity.as_str()).unwrap());
    release.send(()).unwrap();
    let result = tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
    assert!(is_revoked_scope_settlement(&result, &fixture.path));
    assert_eq!(fixture.local.refname_to_id("refs/remotes/origin/main").unwrap(), fixture.initial);
    assert!(fixture.scope.validate_repository_admission(&admission).is_err());
    fixture
        .scope
        .grant_repository_identity(identity, &fixture.path, GrantSource::UserDialog)
        .unwrap();
    drop(fixture.gate.acquire(Arc::new(fixture.scope.admit(&fixture.path).unwrap())).unwrap());
}

#[tokio::test]
async fn held_push_pre_upload_checkpoint_refuses_before_remote_ref_publication() {
    let fixture = Fixture::new();
    fixture.local.find_remote("origin").unwrap().fetch(&[REMOTE_MAIN_REFSPEC], None, None).unwrap();
    assert!(fixture.local.find_commit(fixture.advanced).is_ok());
    fixture
        .local
        .reference("refs/heads/main", fixture.advanced, true, "test: fast-forward to advanced")
        .unwrap();
    let local = commit(&fixture.local, Some(fixture.advanced), "local push\n");
    assert!(fixture.local.graph_descendant_of(local, fixture.advanced).unwrap());
    let admission = Arc::new(fixture.scope.admit(&fixture.path).unwrap());
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let entered = Arc::new(Mutex::new(Some(entered)));
    let wait = Arc::new(Mutex::new(wait));
    let task_scope = fixture.scope.clone();
    let task_checkpoint_scope = fixture.scope.clone();
    let task_admission = admission.clone();
    let task_checkpoint_admission = admission.clone();
    let task_credentials = fixture.credentials.clone();
    let task_gate = fixture.gate.clone();
    let task_scheduler = fixture.scheduler.clone();
    let task_entered = entered.clone();
    let task_wait = wait.clone();
    let task = tokio::spawn(async move {
        execute_admitted_guarded_transport(
            TransportAuthority::new(
                task_scope,
                task_admission,
                task_credentials,
                crate::memory_key_vault::memory_vault(),
                workspace_runtime::app_data::app_data_dir().unwrap(),
            ),
            &task_scheduler,
            Fixture::push(),
            None,
            task_gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            move |phase| {
                if phase == TransportCheckpointPhase::PushBeforeUpload {
                    if let Some(entered) = task_entered.lock().unwrap().take() {
                        entered.send(()).unwrap();
                        task_wait.lock().unwrap().recv_timeout(WAIT).unwrap();
                        return Ok(());
                    }
                    return task_checkpoint_scope
                        .validate_repository_admission(&task_checkpoint_admission);
                }
                Ok(())
            },
        )
        .await
    });
    tokio::time::timeout(WAIT, started).await.unwrap().unwrap();
    assert!(matches!(
        fixture.gate.acquire(admission.clone()),
        Err(Error::WorktreeOccupiedByAgent { .. })
    ));
    let identity = repository_identity_from_directory(&fixture.path).unwrap();
    assert!(fixture.scope.remove_repository_grant(identity.as_str()).unwrap());
    release.send(()).unwrap();
    let result = tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
    assert!(is_revoked_scope_settlement(&result, &fixture.path));
    assert_eq!(fixture.remote.refname_to_id("refs/heads/main").unwrap(), fixture.advanced);
    assert_ne!(local, fixture.advanced);
    assert!(fixture.scope.validate_repository_admission(&admission).is_err());
    fixture
        .scope
        .grant_repository_identity(identity, &fixture.path, GrantSource::UserDialog)
        .unwrap();
    drop(fixture.gate.acquire(Arc::new(fixture.scope.admit(&fixture.path).unwrap())).unwrap());
}

const IGNORED_WHILE_BLOCKED: &str = "ignored-while-credentials-block.txt";
const INDEPENDENT_MUTATION_BUDGET: Duration = Duration::from_secs(2);

#[tokio::test]
async fn blocked_credential_phase_does_not_hold_the_lease_against_an_independent_gate() {
    let fixture = Fixture::new();
    let admission = Arc::new(fixture.scope.admit(&fixture.path).unwrap());
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let entered = Arc::new(Mutex::new(Some(entered)));
    let wait = Arc::new(Mutex::new(wait));
    let task_scope = fixture.scope.clone();
    let task_admission = admission.clone();
    let task_credentials = fixture.credentials.clone();
    let task_gate = fixture.gate.clone();
    let task_scheduler = fixture.scheduler.clone();
    let task = tokio::spawn(async move {
        execute_admitted_guarded_transport(
            TransportAuthority::new(
                task_scope,
                task_admission,
                task_credentials,
                crate::memory_key_vault::memory_vault(),
                workspace_runtime::app_data::app_data_dir().unwrap(),
            ),
            &task_scheduler,
            Fixture::fetch(),
            None,
            task_gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            move |phase| {
                if phase == TransportCheckpointPhase::BeforeDispatch
                    && let Some(entered) = entered.lock().unwrap().take()
                {
                    entered.send(()).unwrap();
                    wait.lock().unwrap().recv_timeout(WAIT).unwrap();
                }
                Ok(())
            },
        )
        .await
    });
    tokio::time::timeout(WAIT, started).await.unwrap().unwrap();
    let independent_scope = Arc::new(RepositoryScope::default());
    independent_scope
        .grant_repository_identity(
            repository_identity_from_directory(&fixture.path).unwrap(),
            &fixture.path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let independent_scheduler = GitScheduler::new(Default::default()).unwrap();
    let independent_gate = Arc::new(LeaseMutationAdmission::new(
        independent_scope.clone(),
        Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap()),
    ));
    let began = std::time::Instant::now();
    execute_guarded_mutation(
        independent_scope,
        &independent_scheduler,
        fixture.path.clone(),
        MutationOperation::IgnoreFile { file: IGNORED_WHILE_BLOCKED.to_owned() },
        None,
        independent_gate,
        workspace_runtime::mutations::GuardedMutationSettings {
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
    )
    .await
    .unwrap();
    assert!(began.elapsed() < INDEPENDENT_MUTATION_BUDGET);
    assert!(
        std::fs::read_to_string(fixture.path.join(".gitignore"))
            .unwrap()
            .contains(IGNORED_WHILE_BLOCKED)
    );
    assert_eq!(fixture.local.refname_to_id("refs/remotes/origin/main").unwrap(), fixture.initial);
    release.send(()).unwrap();
    tokio::time::timeout(WAIT, task).await.unwrap().unwrap().unwrap();
    assert_eq!(fixture.local.refname_to_id("refs/remotes/origin/main").unwrap(), fixture.advanced);
}
