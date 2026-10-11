#![cfg(unix)]
use agents::{LeaseService, SystemLeaseClock};
use shared_errors::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use workspace_runtime::jobs::{GitScheduler, MutationInterruption};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_lease_admin::{RepositoryLeaseState, inspect_repository_lease};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::stack_mutation::execute_guarded_stack_mutation;

const TTL: Duration = Duration::from_secs(60);
const OWNER: &str = "worker";
const TASK: &str = "task";
const OUTCOME: u32 = 7;
const INTERRUPTIONS: [MutationInterruption; 2] =
    [MutationInterruption::Unsupported, MutationInterruption::ResumableAtSafePoint];

struct Fixture {
    _root: tempfile::TempDir,
    path: PathBuf,
    identity: String,
    scope: Arc<RepositoryScope>,
    leases: Arc<LeaseService>,
    gate: Arc<LeaseMutationAdmission>,
    scheduler: GitScheduler,
    calls: Arc<AtomicUsize>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(root.path().join("repo")).unwrap();
        let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        let tree = repo.find_tree(repo.index().unwrap().write_tree().unwrap()).unwrap();
        repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).unwrap();
        let path = root.path().join("repo").canonicalize().unwrap();
        let scope = Arc::new(RepositoryScope::default());
        let identity = repository_identity_from_directory(&path).unwrap();
        let recorded = identity.as_str().to_owned();
        scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
        let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock::default())).unwrap());
        let gate = Arc::new(LeaseMutationAdmission::new(scope.clone(), leases.clone()));
        Self {
            _root: root,
            path,
            identity: recorded,
            scope,
            leases,
            gate,
            scheduler: GitScheduler::new(Default::default()).unwrap(),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    async fn run(&self, interruption: MutationInterruption) -> Result<(PathBuf, u32), Error> {
        let calls = Arc::clone(&self.calls);
        execute_guarded_stack_mutation(
            &self.scheduler,
            self.scope.clone(),
            Arc::new(self.scope.admit(&self.path)?),
            self.gate.clone(),
            interruption,
            None,
            move |canonical, context| {
                context.checkpoint()?;
                calls.fetch_add(1, Ordering::SeqCst);
                Ok((canonical, OUTCOME))
            },
        )
        .await
    }
}

#[tokio::test]
async fn free_worktree_runs_the_operation_once_on_the_canonical_path() {
    let fixture = Fixture::new();
    for interruption in INTERRUPTIONS {
        assert_eq!(fixture.run(interruption).await.unwrap(), (fixture.path.clone(), OUTCOME));
    }
    assert_eq!(fixture.calls.load(Ordering::SeqCst), INTERRUPTIONS.len());
}

#[tokio::test]
async fn held_lease_refuses_before_the_operation_runs_until_the_permit_drains() {
    let fixture = Fixture::new();
    let worktree =
        fixture.gate.admit_worktree(Arc::new(fixture.scope.admit(&fixture.path).unwrap())).unwrap();
    let owner = fixture.leases.open_session(OWNER).unwrap();
    let worker = fixture.leases.acquire(&owner, &worktree, TASK, TTL).unwrap();
    let permit = worker.begin_mutation().unwrap();
    let mut failures = Vec::new();
    for interruption in INTERRUPTIONS {
        failures.push(fixture.run(interruption).await.unwrap_err());
    }
    assert_eq!(failures.len(), INTERRUPTIONS.len());
    for error in &failures {
        assert!(matches!(error, Error::WorktreeOccupiedByAgent { worktree_path, owner, task_id }
            if worktree_path == fixture.path.to_str().unwrap() && owner == OWNER && task_id == TASK));
    }
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    fixture.leases.break_lease(worker.id()).unwrap();
    drop(worker);
    drop(permit);
    assert_eq!(
        fixture.run(MutationInterruption::Unsupported).await.unwrap(),
        (fixture.path.clone(), OUTCOME)
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn revoked_grant_refuses_before_the_operation_runs() {
    let fixture = Fixture::new();
    let admission = Arc::new(fixture.scope.admit(&fixture.path).unwrap());
    assert!(fixture.scope.remove_repository_grant(&fixture.identity).unwrap());
    let calls = Arc::clone(&fixture.calls);
    let error = execute_guarded_stack_mutation(
        &fixture.scheduler,
        fixture.scope.clone(),
        admission,
        fixture.gate.clone(),
        MutationInterruption::Unsupported,
        None,
        move |canonical, _context| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(canonical)
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(error, Error::RepositoryNotInSession { .. }), "{error:?}");
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_finished_stack_mutation_leaves_the_repository_lease_released() {
    let fixture = Fixture::new();
    let mut records = Vec::new();
    for interruption in INTERRUPTIONS {
        fixture.run(interruption).await.unwrap();
        let admission = Arc::new(fixture.scope.admit(&fixture.path).unwrap());
        records.push(inspect_repository_lease(fixture.scope.clone(), admission).unwrap().unwrap());
    }
    assert_eq!(records.len(), INTERRUPTIONS.len());
    assert_eq!(fixture.calls.load(Ordering::SeqCst), INTERRUPTIONS.len());
    for record in &records {
        assert_eq!(record.state, RepositoryLeaseState::Released, "{record:?}");
    }
}
