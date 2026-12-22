#![cfg(unix)]
use agents::LeaseClock;
use agents::LeaseError;
use agents::LeaseId;
use agents::LeaseService;
use agents::RepositoryLeaseAcquire;
use agents::RepositoryLeaseBackend;
use agents::RepositoryLeaseHolder;
use agents::RepositoryLeasePermit;
use agents::RepositoryLeaseStatus;
use agents::SystemLeaseClock;
use agents::WorkerTiming;
use agents::start_owned_worker;
use shared_errors::Error;
use shared_types::history_purge::PathMatcher;
use shared_types::history_purge::PruneEmpty;
use shared_types::history_purge::PurgeRequest;
use shared_types::history_purge::RefScope;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::MutationAdmission;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::mutations::execute_guarded_mutation;
use workspace_runtime::repository_lease_admin::break_repository_lease;
use workspace_runtime::repository_lease_admin::hold_repository_lease;
use workspace_runtime::repository_leases::RepositoryLocalLeaseBackend;
use workspace_runtime::repository_scope::GrantSource;
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::repository_scope::repository_identity_from_directory;

const REF_ONLY_BRANCH: &str = "ref-only-target";
const LEASED_SIBLING: &str = "agent-leased-sibling";
const IDLE_OWN_WORKTREE_BRANCH: &str = "idle-own-worktree";
use crate::stored_devices::CONTROL_HEADER_SIZE;
use crate::stored_devices::LOCK_SLOT_SIZE;
use crate::stored_devices::rewrite_stored_devices;

const MINIMUM_WORKTREE_POPULATION: usize = 3;
const INCUMBENT_LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const INCUMBENT_OWNER: &str = "incumbent";
const INCUMBENT_TASK: &str = "incumbent-task";
const REQUESTER_OWNER: &str = "runtime";
const SECOND_RUN_ID: &str = "0123456789abcdef0123456789abcdee";
const PUBLICATION_SWAP_CLOCK_CALL: usize = 2;
const PUBLICATION_OBSERVATION_CLOCK_CALL: usize = 4;
const PUBLICATION_SWAP_TIMEOUT: Duration = Duration::from_secs(5);
const PUBLICATION_WORKER_TTL: Duration = Duration::from_secs(60);
const PUBLICATION_HEARTBEAT: Duration = Duration::from_secs(20);
const PUBLICATION_ADVISORY_FILE: &str = "gitvane-lease.json";

struct PublicationSwapClock {
    calls: AtomicUsize,
    entered: mpsc::Sender<usize>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl LeaseClock for PublicationSwapClock {
    fn now(&self) -> agents::LeaseResult<Duration> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == PUBLICATION_SWAP_CLOCK_CALL || call == PUBLICATION_OBSERVATION_CLOCK_CALL {
            self.entered.send(call).unwrap();
            self.release.lock().unwrap().recv().unwrap();
        }
        Ok(Duration::ZERO)
    }
}

#[tokio::test]
async fn launch_publishes_to_admitted_gitdir_after_publication_time_path_swap() {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    let replacement = root.path().join("replacement");
    let parked = root.path().join("parked");
    git2::Repository::init(&repository).unwrap();
    git2::Repository::init(&replacement).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository).unwrap(),
            &repository,
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&repository).unwrap());
    let (entered_sender, entered_receiver) = mpsc::channel();
    let (release_sender, release_receiver) = mpsc::channel();
    let clock = PublicationSwapClock {
        calls: AtomicUsize::new(0),
        entered: entered_sender,
        release: Mutex::new(release_receiver),
    };
    let leases = Arc::new(LeaseService::new(1, Arc::new(clock)).unwrap());
    let gate = LeaseMutationAdmission::new(scope, Arc::clone(&leases));
    let worktree = gate.admit_worktree(admission).unwrap();
    let (launched_sender, launched_receiver) = mpsc::channel();
    let launch = std::thread::spawn(move || {
        let worker = start_owned_worker(
            leases,
            worktree,
            "worker",
            "task",
            WorkerTiming { ttl: PUBLICATION_WORKER_TTL, heartbeat_interval: PUBLICATION_HEARTBEAT },
            |_| Ok(()),
        );
        launched_sender.send(worker).unwrap();
    });

    assert_eq!(
        entered_receiver.recv_timeout(PUBLICATION_SWAP_TIMEOUT).unwrap(),
        PUBLICATION_SWAP_CLOCK_CALL
    );
    std::fs::rename(&repository, &parked).unwrap();
    std::fs::rename(&replacement, &repository).unwrap();
    release_sender.send(()).unwrap();
    assert_eq!(
        entered_receiver.recv_timeout(PUBLICATION_SWAP_TIMEOUT).unwrap(),
        PUBLICATION_OBSERVATION_CLOCK_CALL
    );
    assert!(parked.join(".git").join(PUBLICATION_ADVISORY_FILE).is_file());
    assert!(!repository.join(".git").join(PUBLICATION_ADVISORY_FILE).exists());
    release_sender.send(()).unwrap();
    let worker = launched_receiver.recv_timeout(PUBLICATION_SWAP_TIMEOUT).unwrap().unwrap();
    assert!(worker.wait().await.is_err());
    launch.join().unwrap();
}

#[test]
fn agent_run_leases_are_worktree_scoped_and_checkout_exclusive() {
    let root = tempfile::tempdir().expect("repository fixture");
    let _repository = git2::Repository::init(root.path()).expect("repository initialized");
    let path = root.path().canonicalize().expect("repository path");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let admission = Arc::new(scope.admit(&path).expect("repository admission"));
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).expect("lease service"));
    let gate = LeaseMutationAdmission::new(Arc::clone(&scope), leases);
    let agent_root = admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY);
    let first_path = agent_root.join(INCUMBENT_LEASE_ID);
    let second_path = agent_root.join(SECOND_RUN_ID);
    let mut first = gate
        .acquire_run_lease(Arc::clone(&admission), INCUMBENT_OWNER, INCUMBENT_TASK, &first_path)
        .expect("first run lease");
    let mut second = gate
        .acquire_run_lease(Arc::clone(&admission), REQUESTER_OWNER, INCUMBENT_TASK, &second_path)
        .expect("second run lease");
    assert_ne!(first.grant().record().worktree_path(), second.grant().record().worktree_path());
    assert!(matches!(
        gate.acquire_run_lease(
            Arc::clone(&admission),
            REQUESTER_OWNER,
            INCUMBENT_TASK,
            &first_path
        ),
        Err(Error::WorktreeOccupiedByAgent { .. })
    ));
    first.release_checkout_coordination().expect("first worktree created");
    second.release_checkout_coordination().expect("second worktree created");
    let checkout = hold_repository_lease(
        Arc::clone(&scope),
        Arc::clone(&admission),
        REQUESTER_OWNER,
        INCUMBENT_TASK,
    )
    .expect("checkout during active runs");
    checkout.release().expect("release checkout");
    let guard = gate.acquire(Arc::clone(&admission)).expect("mutation during active runs");
    guard.execute_with_publication(&mut |_| Ok(())).expect("publish during active runs");
    assert!(matches!(
        gate.acquire_run_lease(
            Arc::clone(&admission),
            REQUESTER_OWNER,
            INCUMBENT_TASK,
            &first_path
        ),
        Err(Error::WorktreeOccupiedByAgent { .. })
    ));
    first.release().expect("release first run");
    second.release().expect("release second run");
    let checkout = hold_repository_lease(
        Arc::clone(&scope),
        Arc::clone(&admission),
        REQUESTER_OWNER,
        INCUMBENT_TASK,
    )
    .expect("checkout lease");
    assert!(matches!(
        gate.acquire_run_lease(
            Arc::clone(&admission),
            INCUMBENT_OWNER,
            INCUMBENT_TASK,
            &first_path
        ),
        Err(Error::WorktreeOccupiedByAgent {
            worktree_path,
            owner,
            task_id,
        }) if worktree_path == path.display().to_string()
            && owner == REQUESTER_OWNER
            && task_id == INCUMBENT_TASK
    ));
    checkout.release().expect("release checkout");

    let incumbent = hold_repository_lease(
        Arc::clone(&scope),
        Arc::clone(&admission),
        INCUMBENT_OWNER,
        INCUMBENT_TASK,
    )
    .expect("incumbent checkout lease");
    let broken = break_repository_lease(
        Arc::clone(&scope),
        Arc::clone(&admission),
        &incumbent.view().lease_id,
    )
    .expect("break root lease");
    assert_eq!(
        broken.state,
        workspace_runtime::repository_lease_admin::RepositoryLeaseState::Broken
    );
    assert!(incumbent.release().is_err());
    let mut run = gate
        .acquire_run_lease(Arc::clone(&admission), INCUMBENT_OWNER, INCUMBENT_TASK, &first_path)
        .expect("run lease after broken root");
    run.release_checkout_coordination().expect("worktree created after broken root");
    let checkout = hold_repository_lease(
        Arc::clone(&scope),
        Arc::clone(&admission),
        REQUESTER_OWNER,
        INCUMBENT_TASK,
    )
    .expect("checkout during active recovered run");
    checkout.release().expect("release checkout");
    run.release().expect("release run");
    let checkout = hold_repository_lease(scope, admission, REQUESTER_OWNER, INCUMBENT_TASK)
        .expect("checkout after run");
    checkout.release().expect("release checkout");
}

#[test]
fn repository_reservation_modes_scope_refusal_by_operation() {
    let root = tempfile::tempdir().expect("repository fixture");
    let _repository = git2::Repository::init(root.path()).expect("repository initialized");
    let path = root.path().canonicalize().expect("repository path");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let admission = Arc::new(scope.admit(&path).expect("repository admission"));
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).expect("lease service"));
    let gate = LeaseMutationAdmission::new(Arc::clone(&scope), leases);
    let run_path =
        admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(INCUMBENT_LEASE_ID);
    let other_path =
        admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(SECOND_RUN_ID);
    let mut run = gate
        .acquire_run_lease(Arc::clone(&admission), INCUMBENT_OWNER, INCUMBENT_TASK, &run_path)
        .expect("run lease");
    run.release_checkout_coordination().expect("run worktree created");
    let removals = [
        MutationOperation::RemoveWorktree {
            worktree_path: run_path.display().to_string(),
            force: 0,
        },
        MutationOperation::RemoveWorktreeRegistration {
            worktree_path: run_path.display().to_string(),
        },
        MutationOperation::RemoveWorktreeWithBranch {
            request: shared_types::WorktreeRemoveWithBranchRequest {
                worktree_path: run_path.display().to_string(),
                branch_name: REF_ONLY_BRANCH.to_owned(),
            },
            force: 0,
        },
        MutationOperation::WorktreeLock {
            request: shared_types::WorktreeLockRequest {
                worktree_path: run_path.display().to_string(),
                locked: true,
                reason: None,
            },
        },
    ];
    assert_eq!(removals.len(), 4);
    for operation in &removals {
        assert!(
            matches!(
                gate.acquire_for_operation(Arc::clone(&admission), operation),
                Err(Error::WorktreeOccupiedByAgent { .. })
            ),
            "{} must be refused on a live run checkout",
            operation.command_name()
        );
    }
    let unrelated = MutationOperation::RemoveWorktree {
        worktree_path: other_path.display().to_string(),
        force: 0,
    };
    gate.acquire_for_operation(Arc::clone(&admission), &unrelated)
        .expect("removal of an unleased path is admitted")
        .execute_with_publication(&mut |_| Ok(()))
        .expect("publish unrelated removal");
    let purge = MutationOperation::PurgeHistory {
        request: PurgeRequest {
            paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
            refs: RefScope::All,
            replace_text: Vec::new(),
            prune_empty: PruneEmpty::Drop,
            dry_run: false,
            add_to_gitignore: false,
            expected_plan_fingerprint: None,
        },
    };
    assert!(matches!(
        gate.acquire_for_operation(Arc::clone(&admission), &purge),
        Err(Error::RepositoryLeaseBusy { .. })
    ));
    assert!(matches!(
        gate.acquire_for_operation(
            Arc::clone(&admission),
            &MutationOperation::PruneWorktrees { abandon_cleanup: None }
        ),
        Err(Error::RepositoryLeaseBusy { .. })
    ));
    gate.acquire_for_operation(
        Arc::clone(&admission),
        &MutationOperation::IgnoreFile { file: "target".to_owned() },
    )
    .expect("user checkout mutation admitted during a run")
    .execute_with_publication(&mut |_| Ok(()))
    .expect("publish user checkout mutation");
    run.release().expect("release run");
    gate.acquire_for_operation(Arc::clone(&admission), &purge)
        .expect("purge admitted after the run lease is released");
}

#[test]
fn cleanup_guard_and_independent_worker_lease_exclude_each_other() {
    let root = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("fixture"), "fixture\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("fixture")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let tip =
        repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let main = root.path().canonicalize().unwrap();
    let branch = "cleanup-target";
    git_engine::add_worktree(
        main.to_str().unwrap(),
        branch,
        branch,
        branch,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let target = main.join(branch).canonicalize().unwrap();
    let sibling_name = "mutation-sibling";
    git_engine::add_worktree(
        main.to_str().unwrap(),
        sibling_name,
        sibling_name,
        sibling_name,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let sibling = main.join(sibling_name).canonicalize().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    for path in [&main, &target, &sibling] {
        scope
            .grant_repository_identity(
                repository_identity_from_directory(path).unwrap(),
                path,
                GrantSource::UserDialog,
            )
            .unwrap();
    }
    let cleanup_leases = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let worker_leases = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let cleanup_gate = LeaseMutationAdmission::new(Arc::clone(&scope), Arc::clone(&cleanup_leases));
    let worker_gate = LeaseMutationAdmission::new(Arc::clone(&scope), Arc::clone(&worker_leases));
    let main_admission = Arc::new(scope.admit(&main).unwrap());
    let target_admission = Arc::new(scope.admit(&target).unwrap());
    let sibling_admission = Arc::new(scope.admit(&sibling).unwrap());
    let worktree = worker_gate.admit_worktree(Arc::clone(&target_admission)).unwrap();
    let sibling_worktree = cleanup_gate.admit_worktree(Arc::clone(&sibling_admission)).unwrap();
    let sibling_owner = cleanup_leases.open_session("sibling-worker").unwrap();
    let owner = worker_leases.open_session("worker").unwrap();
    let operation = MutationOperation::CleanupBranch {
        candidate: git_engine::MergeCleanupCandidate {
            branch_name: branch.to_owned(),
            tip_oid: tip.to_string(),
        },
        condition: git_engine::BranchCleanupCondition::Head,
    };
    let durable = hold_repository_lease(
        Arc::clone(&scope),
        Arc::clone(&target_admission),
        INCUMBENT_OWNER,
        INCUMBENT_TASK,
    )
    .unwrap();
    assert!(matches!(
        cleanup_gate.acquire_for_operation(Arc::clone(&main_admission), &operation),
        Err(Error::WorktreeOccupiedByAgent { owner, task_id, .. })
            if owner == INCUMBENT_OWNER && task_id == INCUMBENT_TASK
    ));
    durable.release().unwrap();
    let mutation = worker_gate.acquire(sibling_admission).unwrap();
    assert!(matches!(
        cleanup_gate.acquire_for_operation(Arc::clone(&main_admission), &operation),
        Err(Error::RepositoryLeaseBusy { .. })
    ));
    mutation.release().unwrap();
    let held = worker_leases.acquire(&owner, &worktree, "task", Duration::from_secs(60)).unwrap();
    assert!(matches!(
        cleanup_gate.acquire_for_operation(Arc::clone(&main_admission), &operation),
        Err(Error::AgentLeaseAdvisoryBusy)
    ));
    drop(held);

    let backend =
        RepositoryLocalLeaseBackend::new(Arc::clone(&scope), Arc::clone(&main_admission)).unwrap();
    assert!(backend.live_record().unwrap().is_none());
    let cleanup = cleanup_gate.acquire_for_operation(main_admission, &operation).unwrap();
    assert!(matches!(
        cleanup_leases.acquire(&sibling_owner, &sibling_worktree, "task", Duration::from_secs(60)),
        Err(LeaseError::Occupied)
    ));
    assert!(matches!(
        worker_leases.acquire(&owner, &worktree, "task", Duration::from_secs(60)),
        Err(LeaseError::Occupied)
    ));
    assert!(matches!(
        hold_repository_lease(
            Arc::clone(&scope),
            Arc::clone(&target_admission),
            INCUMBENT_OWNER,
            INCUMBENT_TASK,
        ),
        Err(Error::RepositoryScopeBusy)
    ));
    cleanup.release().unwrap();
    hold_repository_lease(scope, target_admission, INCUMBENT_OWNER, INCUMBENT_TASK)
        .unwrap()
        .release()
        .unwrap();
    assert!(worker_leases.acquire(&owner, &worktree, "task", Duration::from_secs(60)).is_ok());
}

struct AgentLeaseElsewhere {
    _root: tempfile::TempDir,
    scope: Arc<RepositoryScope>,
    main: PathBuf,
    tip: String,
    gate: LeaseMutationAdmission,
    leased_path: PathBuf,
}

fn agent_lease_elsewhere()
-> (AgentLeaseElsewhere, workspace_runtime::repository_lease_admin::RepositoryLeaseHold) {
    let root = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("fixture"), "fixture\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("fixture")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let tip =
        repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    repository.branch(REF_ONLY_BRANCH, &repository.find_commit(tip).unwrap(), false).unwrap();
    let main = root.path().canonicalize().unwrap();
    for name in [LEASED_SIBLING, IDLE_OWN_WORKTREE_BRANCH] {
        git_engine::add_worktree(
            main.to_str().unwrap(),
            name,
            name,
            name,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    }
    let leased_path = main.join(LEASED_SIBLING).canonicalize().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let idle_path = main.join(IDLE_OWN_WORKTREE_BRANCH).canonicalize().unwrap();
    for path in [&main, &leased_path, &idle_path] {
        scope
            .grant_repository_identity(
                repository_identity_from_directory(path).unwrap(),
                path,
                GrantSource::UserDialog,
            )
            .unwrap();
    }
    let worktrees = git_engine::list_worktrees(main.to_str().unwrap()).unwrap();
    assert!(worktrees.len() >= MINIMUM_WORKTREE_POPULATION);
    assert_eq!(
        worktrees
            .iter()
            .filter(|worktree| worktree.branch_name.as_deref() == Some(REF_ONLY_BRANCH))
            .count(),
        0
    );
    let held = hold_repository_lease(
        Arc::clone(&scope),
        Arc::new(scope.admit(&leased_path).unwrap()),
        INCUMBENT_OWNER,
        INCUMBENT_TASK,
    )
    .unwrap();
    let gate = LeaseMutationAdmission::new(
        Arc::clone(&scope),
        Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap()),
    );
    (
        AgentLeaseElsewhere { _root: root, scope, main, tip: tip.to_string(), gate, leased_path },
        held,
    )
}

#[test]
fn non_runtime_agent_lease_on_another_worktree_never_fails_or_names_a_ref_only_branch() {
    let (fixture, held) = agent_lease_elsewhere();
    let admission = Arc::new(fixture.scope.admit(&fixture.main).unwrap());
    let operation = MutationOperation::CleanupBranch {
        candidate: git_engine::MergeCleanupCandidate {
            branch_name: REF_ONLY_BRANCH.to_owned(),
            tip_oid: fixture.tip.clone(),
        },
        condition: git_engine::BranchCleanupCondition::Head,
    };
    let refusal = fixture.gate.acquire_for_operation(admission, &operation);
    assert!(!matches!(
        &refusal,
        Err(Error::WorktreeOccupiedByAgent { worktree_path, .. })
            if *worktree_path == fixture.leased_path.display().to_string()
    ));
    assert!(matches!(refusal, Err(Error::RepositoryLeaseBusy { .. })));
    held.release().unwrap();
}

fn common_repository_path(scope: &RepositoryScope, path: &Path) -> PathBuf {
    let common = scope.admit(path).unwrap().common().to_path_buf();
    assert_ne!(common.as_path(), path);
    common
}

#[tokio::test]
async fn history_purge_refuses_when_repository_lease_is_held_elsewhere() {
    let root = tempfile::tempdir().unwrap();
    let _repo = git2::Repository::init(root.path()).unwrap();
    let path = root.path().canonicalize().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&path).unwrap());
    let backend = RepositoryLocalLeaseBackend::new(scope.clone(), admission.clone()).unwrap();
    let incumbent = RepositoryLeaseHolder::new(
        LeaseId::from_hex(INCUMBENT_LEASE_ID).unwrap(),
        INCUMBENT_OWNER.to_owned(),
        INCUMBENT_TASK.to_owned(),
    )
    .unwrap();
    let lease_request = RepositoryLeaseAcquire::new(
        admission.common().to_path_buf(),
        admission.canonical().to_path_buf(),
        incumbent,
    )
    .unwrap();
    let _permit = backend.try_acquire(lease_request).unwrap();
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = Arc::new(LeaseMutationAdmission::new(scope.clone(), leases));
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let error = execute_guarded_mutation(
        scope,
        &scheduler,
        path,
        MutationOperation::PurgeHistory { request },
        None,
        gate,
        workspace_runtime::mutations::GuardedMutationSettings {
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        Error::RepositoryLeaseBusy { owner, task_id, .. }
            if owner == INCUMBENT_OWNER && task_id == INCUMBENT_TASK
    ));
}

#[tokio::test]
async fn leased_worktree_delete_waits_for_broken_worker_and_effect_permit_to_drain() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("file.txt"), "fixture\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let path = root.path().canonicalize().unwrap();
    let target = path.join("agent-worktree");
    git_engine::add_worktree(
        path.to_str().unwrap(),
        "agent",
        "agent-worktree",
        "agent",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let scope = Arc::new(RepositoryScope::default());
    for enrolled in [&path, &target] {
        scope
            .grant_repository_identity(
                repository_identity_from_directory(enrolled).unwrap(),
                enrolled,
                GrantSource::UserDialog,
            )
            .unwrap();
    }
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = Arc::new(LeaseMutationAdmission::new(scope.clone(), leases.clone()));
    let worktree = gate.admit_worktree(Arc::new(scope.admit(&target).unwrap())).unwrap();
    let owner = leases.open_session("worker").unwrap();
    let worker = leases.acquire(&owner, &worktree, "task", Duration::from_secs(60)).unwrap();
    let permit = worker.begin_mutation().unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    for broken in [false, true] {
        if broken {
            leases.break_lease(worker.id()).unwrap();
        }
        let error = execute_guarded_mutation(
            scope.clone(),
            &scheduler,
            path.clone(),
            MutationOperation::RemoveWorktree {
                worktree_path: target.to_str().unwrap().into(),
                force: 0,
            },
            None,
            gate.clone(),
            workspace_runtime::mutations::GuardedMutationSettings {
                environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(error, Error::WorktreeOccupiedByAgent { owner, task_id, .. } if owner == "worker" && task_id == "task")
        );
        assert!(target.join("file.txt").is_file());
    }
    drop(worker);
    assert!(gate.acquire(Arc::new(scope.admit(&path).unwrap())).is_err());
    drop(permit);
    execute_guarded_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::RemoveWorktree {
            worktree_path: target.to_str().unwrap().into(),
            force: 0,
        },
        None,
        gate.clone(),
        workspace_runtime::mutations::GuardedMutationSettings {
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
    )
    .await
    .unwrap();
    assert!(!target.exists());
    let main = gate.admit_worktree(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let guard = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    assert!(matches!(
        leases.acquire(&owner, &main, "blocked", Duration::from_secs(60)),
        Err(LeaseError::Occupied)
    ));
    drop(guard);
    let live = leases.acquire(&owner, &main, "allowed", Duration::from_secs(60)).unwrap();
    assert!(live.checkpoint().is_ok());
}

#[tokio::test]
async fn pinned_scope_and_grant_generation_refuse_before_staging_and_after_revocation() {
    use workspace_runtime::mutations::execute_admitted_guarded_mutation;
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("file.txt"), "unchanged fixture\n").unwrap();
    let path = root.path().canonicalize().unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let foreign = RepositoryScope::default();
    for authority in [scope.as_ref(), &foreign] {
        authority
            .grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog)
            .unwrap();
        assert_eq!(
            authority.granted_repository_identities().unwrap(),
            vec![identity.as_str().to_owned()]
        );
    }
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = Arc::new(LeaseMutationAdmission::new(scope.clone(), leases.clone()));
    assert!(matches!(
        gate.admit_worktree(Arc::new(foreign.admit(&path).unwrap())),
        Err(Error::RepositoryNotInSession { .. })
    ));
    let admission = Arc::new(scope.admit(&path).unwrap());
    let guard = gate.acquire(admission.clone()).unwrap();
    guard.checkpoint().unwrap();
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    assert!(matches!(
        guard.checkpoint(),
        Err(Error::RepositoryNotInSession { path: Some(refused) }) if refused == path
    ));
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let mut refused = Vec::new();
    for regranted in [false, true] {
        if regranted {
            scope
                .grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog)
                .unwrap();
        }
        let result = execute_admitted_guarded_mutation(
            scope.clone(),
            &scheduler,
            admission.clone(),
            gate.clone(),
            workspace_runtime::mutations::AdmittedMutationRequest {
                operation: MutationOperation::StageFile { path: "file.txt".into() },
                job: None,
                environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                submodule_source: None,
                data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
            },
            || Ok(()),
        )
        .await;
        refused.push(result.unwrap_err());
        let mut index = repo.index().unwrap();
        index.read(true).unwrap();
        assert_eq!(index.len(), 0);
        assert_eq!(std::fs::read(path.join("file.txt")).unwrap(), b"unchanged fixture\n");
    }
    assert_eq!(refused.len(), 2);
    assert!(refused.into_iter().all(|error| matches!(error, Error::RepositoryNotInSession { .. })));
    assert!(matches!(
        guard.execute_with_publication(&mut |checkpoint| checkpoint()),
        Err(Error::LeaseSettlement { primary, cleanup, .. })
            if matches!(primary.as_ref(), Error::RepositoryNotInSession { path: Some(refused) } if refused == &path)
                && matches!(cleanup.as_ref(), Error::RepositoryNotInSession { path: Some(refused) } if refused == &path)
    ));
    let worktree = gate.admit_worktree(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let owner = leases.open_session("worker").unwrap();
    let worker = leases.acquire(&owner, &worktree, "task", Duration::from_secs(60)).unwrap();
    worker.checkpoint().unwrap();
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    assert!(matches!(worker.checkpoint(), Err(LeaseError::AuthorityRefused)));
    drop(worker);
    scope.grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog).unwrap();
    execute_admitted_guarded_mutation(
        scope.clone(),
        &scheduler,
        Arc::new(scope.admit(&path).unwrap()),
        gate.clone(),
        workspace_runtime::mutations::AdmittedMutationRequest {
            operation: MutationOperation::StageFile { path: "file.txt".into() },
            job: None,
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            submodule_source: None,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
        || Ok(()),
    )
    .await
    .unwrap();
    let common = common_repository_path(&scope, &path);
    let backend =
        RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(&path).unwrap()))
            .unwrap();
    assert_eq!(backend.inspect(&common).unwrap().status(), RepositoryLeaseStatus::Released);
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    let failed = execute_guarded_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::StageFile { path: "missing.txt".into() },
        None,
        gate,
        workspace_runtime::mutations::GuardedMutationSettings {
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
    )
    .await;
    assert!(
        matches!(failed.unwrap_err(), Error::RepositoryNotInSession { path: Some(refused) } if refused == path)
    );
    assert!(matches!(backend.inspect(&common), Err(LeaseError::AuthorityRefused)));
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let regranted =
        RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(&path).unwrap()))
            .unwrap();
    assert_eq!(regranted.inspect(&common).unwrap().status(), RepositoryLeaseStatus::Released);
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert_eq!(index.len(), 1);
    assert_eq!(index.get(0).unwrap().path, b"file.txt");
}

#[test]
fn publication_unwind_releases_and_revoked_release_stays_close_only() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    let path = root.path().canonicalize().unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope.grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog).unwrap();
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = LeaseMutationAdmission::new(scope.clone(), leases);
    let admission = Arc::new(scope.admit(&path).unwrap());
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let guard = gate.acquire(admission.clone()).unwrap();
        guard.execute_with_publication(&mut |_| -> Result<(), Error> {
            panic!("fixture publication panic")
        })
    }));
    assert!(panicked.is_err());
    let common = common_repository_path(&scope, &path);
    let backend =
        RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(&path).unwrap()))
            .unwrap();
    let released = backend.inspect(&common).unwrap();
    assert_eq!(released.status(), RepositoryLeaseStatus::Released);
    let released_fence = released.fence().get();
    let successor = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    successor.execute_with_publication(&mut |checkpoint| checkpoint()).unwrap();
    assert!(backend.inspect(&common).unwrap().fence().get() > released_fence);
    let revoked = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let active = backend.inspect(&common).unwrap();
    assert_eq!(active.status(), RepositoryLeaseStatus::Active);
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    assert!(matches!(
        revoked.execute_with_publication(&mut |checkpoint| checkpoint()),
        Err(Error::LeaseSettlement { primary, cleanup, .. })
            if matches!(primary.as_ref(), Error::RepositoryNotInSession { path: Some(refused) } if refused == &path)
                && matches!(cleanup.as_ref(), Error::RepositoryNotInSession { path: Some(refused) } if refused == &path)
    ));
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let current =
        RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(&path).unwrap()))
            .unwrap()
            .inspect(&common)
            .unwrap();
    assert_eq!(current.status(), RepositoryLeaseStatus::Released);
    assert_eq!(current.fence().get(), active.fence().get());
    drop(repo);
}

#[tokio::test]
async fn idle_runtime_admission_does_not_block_a_second_runtime_mutation() {
    const IGNORED_SECOND: &str = "second-owner.log";
    const IGNORED_THIRD: &str = "first-owner.log";
    const IDLE_MUTATION_BUDGET: Duration = Duration::from_secs(2);

    let root = tempfile::tempdir().unwrap();
    let _repo = git2::Repository::init(root.path()).unwrap();
    let path = root.path().canonicalize().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let idle_gate = Arc::new(LeaseMutationAdmission::new(
        scope.clone(),
        Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap()),
    ));
    let _idle_worktree = idle_gate.admit_worktree(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let _idle_backend =
        RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(&path).unwrap()))
            .unwrap();
    let second_gate = Arc::new(LeaseMutationAdmission::new(
        scope.clone(),
        Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap()),
    ));
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    for (gate, file) in [(second_gate, IGNORED_SECOND), (idle_gate, IGNORED_THIRD)] {
        let started = std::time::Instant::now();
        execute_guarded_mutation(
            scope.clone(),
            &scheduler,
            path.clone(),
            MutationOperation::IgnoreFile { file: file.to_owned() },
            None,
            gate,
            workspace_runtime::mutations::GuardedMutationSettings {
                environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
            },
        )
        .await
        .unwrap();
        assert!(started.elapsed() < IDLE_MUTATION_BUDGET);
    }
    let ignore = std::fs::read_to_string(path.join(".gitignore")).unwrap();
    assert!(ignore.contains(IGNORED_SECOND));
    assert!(ignore.contains(IGNORED_THIRD));
}

const RUN_LEASE_FILE_PREFIX: &str = "gitvane-lease-run-";
const RUN_LOCK_SUFFIX: &str = ".lock";
const RUN_CONTROL_SUFFIX: &str = "-control";
const BACKUP_MARKER: &str = ".backup-";
const MINIMUM_BACKUPS: usize = 1;
const LOCK_IDENTITIES_PER_SLOT: usize = 2;
const HEADER_IDENTITIES: usize = 1;

fn change_run_lease_devices(common: &Path, run_id: &str) {
    let open = |suffix: &str| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(common.join(format!("{RUN_LEASE_FILE_PREFIX}{run_id}{suffix}")))
            .unwrap()
    };
    let lock = open(RUN_LOCK_SUFFIX);
    for offset in [0, LOCK_SLOT_SIZE] {
        rewrite_stored_devices(&lock, offset, LOCK_SLOT_SIZE, LOCK_IDENTITIES_PER_SLOT).unwrap();
    }
    let control = open(RUN_CONTROL_SUFFIX);
    rewrite_stored_devices(&control, 0, CONTROL_HEADER_SIZE, HEADER_IDENTITIES).unwrap();
}

#[tokio::test]
async fn prune_from_a_linked_worktree_repairs_run_leases_with_a_stale_stored_device() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().canonicalize().unwrap().join("main");
    let repository = git2::Repository::init(&main).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let tree = repository.find_tree(repository.index().unwrap().write_tree().unwrap()).unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let linked = root.path().canonicalize().unwrap().join("linked");
    repository.worktree("linked", &linked, None).unwrap();
    let stale = root.path().canonicalize().unwrap().join("stale");
    repository.worktree("stale", &stale, None).unwrap();
    std::fs::remove_dir_all(&stale).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&main).unwrap(),
            &main,
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&main).unwrap());
    let gate = Arc::new(LeaseMutationAdmission::new(
        Arc::clone(&scope),
        Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap()),
    ));
    let run_path =
        admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(INCUMBENT_LEASE_ID);
    gate.acquire_run_lease(Arc::clone(&admission), INCUMBENT_OWNER, INCUMBENT_TASK, &run_path)
        .unwrap()
        .release()
        .unwrap();
    change_run_lease_devices(admission.common(), INCUMBENT_LEASE_ID);
    let scheduler = GitScheduler::new(Default::default()).unwrap();

    let pruned = execute_guarded_mutation(
        Arc::clone(&scope),
        &scheduler,
        linked.clone(),
        MutationOperation::PruneWorktrees { abandon_cleanup: None },
        None,
        Arc::clone(&gate) as Arc<dyn MutationAdmission>,
        workspace_runtime::mutations::GuardedMutationSettings {
            environment: git_engine::GitEnvironmentPolicy::HonourCaller,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
    )
    .await
    .unwrap()
    .into_prune_worktrees()
    .unwrap();

    assert_eq!(pruned.pruned_registrations.len(), 1);
    let backups = std::fs::read_dir(admission.common())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(RUN_LEASE_FILE_PREFIX) && name.contains(BACKUP_MARKER))
        .count();
    assert!(backups >= MINIMUM_BACKUPS);
}

fn release_failure_child(test: &str) -> bool {
    const CHILD: &str = "GITVANE_RELEASE_FILE_LIMIT_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8(output.stdout).unwrap().contains("1 passed; 0 failed"));
    false
}

fn failing_file_writes<T>(operation: impl FnOnce() -> T) -> T {
    struct Restore {
        limit: libc::rlimit,
        signal: libc::sighandler_t,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &self.limit) }, 0);
            assert_ne!(unsafe { libc::signal(libc::SIGXFSZ, self.signal) }, libc::SIG_ERR);
        }
    }
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_FSIZE, &mut limit) }, 0);
    let signal = unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
    assert_ne!(signal, libc::SIG_ERR);
    let restore = Restore { limit, signal };
    let limited = libc::rlimit { rlim_cur: 0, rlim_max: restore.limit.rlim_max };
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &limited) }, 0);
    let result = operation();
    drop(restore);
    result
}

#[test]
fn preframe_release_failure_allows_higher_fence_reacquisition() {
    if !release_failure_child(
        "lease_gate::preframe_release_failure_allows_higher_fence_reacquisition",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let _repo = git2::Repository::init(root.path()).unwrap();
    let path = root.path().canonicalize().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let backend =
        RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(&path).unwrap()))
            .unwrap();
    let common = common_repository_path(&scope, &path);
    let holder = RepositoryLeaseHolder::new(
        LeaseId::from_hex(INCUMBENT_LEASE_ID).unwrap(),
        INCUMBENT_OWNER.to_owned(),
        INCUMBENT_TASK.to_owned(),
    )
    .unwrap();
    let request =
        || RepositoryLeaseAcquire::new(common.clone(), path.clone(), holder.clone()).unwrap();
    let first = backend.try_acquire(request()).unwrap();
    let first_fence = first.grant().record().fence().get();
    let result = failing_file_writes(|| first.release());
    assert!(matches!(result, Err(LeaseError::StateUnavailable)));
    assert_eq!(backend.inspect(&common).unwrap().fence().get(), first_fence);
    let successor = backend.try_acquire(request()).unwrap();
    successor.release().unwrap();
    let record = backend.inspect(&common).unwrap();
    assert_eq!(record.status(), RepositoryLeaseStatus::Released);
    assert!(record.fence().get() > first_fence);
}

#[test]
fn failed_release_write_restores_capacity_after_mutation_drain_without_losing_fencing() {
    const TEST: &str = "lease_gate::failed_release_write_restores_capacity_after_mutation_drain_without_losing_fencing";
    const TTL: Duration = Duration::from_secs(3600);
    if !release_failure_child(TEST) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    for path in [root.path(), other.path()] {
        git2::Repository::init(path).unwrap();
        scope
            .grant_repository_identity(
                repository_identity_from_directory(path).unwrap(),
                path,
                GrantSource::UserDialog,
            )
            .unwrap();
    }
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let contender = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
    let gate = LeaseMutationAdmission::new(scope.clone(), service.clone());
    let rival_gate = LeaseMutationAdmission::new(scope.clone(), contender.clone());
    let owner = service.open_session(INCUMBENT_OWNER).unwrap();
    let rival = contender.open_session(REQUESTER_OWNER).unwrap();
    let worktree = gate.admit_worktree(Arc::new(scope.admit(root.path()).unwrap())).unwrap();
    let alias = rival_gate.admit_worktree(Arc::new(scope.admit(root.path()).unwrap())).unwrap();
    let spare = gate.admit_worktree(Arc::new(scope.admit(other.path()).unwrap())).unwrap();
    let worker = service.acquire(&owner, &worktree, "original", TTL).unwrap();
    let fence = worker.fence();
    let old_id = worker.id();
    let permit = worker.begin_mutation().unwrap();
    let ledger =
        store::lease_ledger::LeaseLedgerStore::open(worktree.common_repository_path()).unwrap();
    drop(worker);
    assert!(matches!(service.acquire(&owner, &spare, "early", TTL), Err(LeaseError::Capacity)));
    assert!(matches!(
        contender.acquire(&rival, &alias, "early", TTL),
        Err(LeaseError::OccupiedByAgent { .. })
    ));
    assert!(matches!(permit.checkpoint(), Err(LeaseError::Fenced)));
    let original = ledger.read().unwrap();
    assert_eq!(original.value.leases.len(), 1);
    failing_file_writes(|| drop(permit));
    let unreleased = ledger.read().unwrap();
    assert_eq!(unreleased.version, original.version);
    assert_eq!(unreleased.value, original.value);
    let replacement = service.acquire(&owner, &worktree, "replacement", TTL).unwrap();
    assert!(replacement.fence() > fence);
    assert!(matches!(service.break_lease(old_id), Err(LeaseError::NotFound)));
    replacement.checkpoint().unwrap();
    assert!(matches!(
        contender.acquire(&rival, &alias, "concurrent", TTL),
        Err(LeaseError::OccupiedByAgent { .. })
    ));
    assert!(matches!(
        service.acquire(&owner, &spare, "concurrent", TTL),
        Err(LeaseError::Capacity)
    ));
    let active = service.snapshot().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].lease_id, replacement.id());
    drop(replacement);
    assert!(service.snapshot().unwrap().is_empty());
}
