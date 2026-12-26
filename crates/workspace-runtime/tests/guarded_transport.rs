#![cfg(unix)]
use agents::{LeaseService, SystemLeaseClock};
use git_engine::{CredentialRequest, CredentialSource, GitCredential, TransportCheckpointPhase};
use git_fixtures::commit_blobs;
use shared_errors::Error;
use shared_types::{FetchRequest, PullPolicy, PullRequest, PullStatus, PushRequest};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{MutationAdmission, MutationOperation};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::transport::{
    TransportAuthority, TransportOperation, execute_admitted_guarded_transport,
    execute_guarded_transport,
};

const WAIT: Duration = Duration::from_secs(10);
const TTL: Duration = Duration::from_secs(60);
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
        TransportOperation::Pull {
            request: PullRequest {
                target: None,
                expected_branch: None,
                policy: PullPolicy::FastForwardOnly,
            },
        }
    }
    fn push() -> TransportOperation {
        TransportOperation::Push {
            request: PushRequest {
                remote_name: "origin".into(),
                branch_name: "main".into(),
                lfs_allowed: Vec::new(),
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
fn is_revoked_scope_refusal(error: &Error, expected: &std::path::Path) -> bool {
    matches!(error, Error::RepositoryNotInSession { path: Some(path) } if path == expected)
}
fn is_revoked_scope_settlement<T>(result: &Result<T, Error>, expected: &std::path::Path) -> bool {
    matches!(result, Err(Error::LeaseSettlement { primary, cleanup, .. })
        if is_revoked_scope_refusal(primary, expected)
            && is_revoked_scope_refusal(cleanup, expected))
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
