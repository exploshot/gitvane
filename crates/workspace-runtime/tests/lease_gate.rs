#![cfg(unix)]
use agents::{
    LeaseClock, LeaseError, LeaseId, LeaseService, RepositoryLeaseAcquire, RepositoryLeaseBackend,
    RepositoryLeaseHolder, RepositoryLeasePermit, RepositoryLeaseStatus, SystemLeaseClock,
    WorkerTiming, start_owned_worker,
};
use sha2::Digest;
use shared_errors::Error;
use shared_types::history_purge::{PathMatcher, PruneEmpty, PurgeRequest, RefScope};
use shared_types::{BranchHygieneVerdict, BranchRemovalRequest};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{
    MutationAdmission, MutationOperation, execute_guarded_mutation, guarded_mutation_path,
};
use workspace_runtime::repository_lease_admin::{break_repository_lease, hold_repository_lease};
use workspace_runtime::repository_leases::{
    HANDOFF_COMMON_ENV, HANDOFF_FD_ENV, HANDOFF_FENCE_ENV, RepositoryLocalLeaseBackend,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const REF_ONLY_BRANCH: &str = "ref-only-target";
const LEASED_SIBLING: &str = "agent-leased-sibling";
const IDLE_OWN_WORKTREE_BRANCH: &str = "idle-own-worktree";
const MINIMUM_WORKTREE_POPULATION: usize = 3;
const INCUMBENT_LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const INCUMBENT_OWNER: &str = "incumbent";
const INCUMBENT_TASK: &str = "incumbent-task";
const REQUESTER_OWNER: &str = "runtime";
const INVALID_UTF8_BYTE: u8 = 0xff;
const HANDOFF_PARSE_TEST_CHILD: &str = "GITVANE_HANDOFF_PARSE_TEST_CHILD";
const HANDOFF_PARSE_TEST_NAME: &str =
    "lease_gate::handoff_numeric_values_propagate_parse_failures_as_typed_refusals";
const HANDOFF_PARSE_TEST_MARKER: &str = "handoff parse refusal checked";
const SECOND_RUN_ID: &str = "0123456789abcdef0123456789abcdee";
const PUBLICATION_SWAP_CLOCK_CALL: usize = 2;
const PUBLICATION_OBSERVATION_CLOCK_CALL: usize = 4;
const PUBLICATION_SWAP_TIMEOUT: Duration = Duration::from_secs(5);
const PUBLICATION_WORKER_TTL: Duration = Duration::from_secs(60);
const PUBLICATION_HEARTBEAT: Duration = Duration::from_secs(20);
const PUBLICATION_ADVISORY_FILE: &str = "gitvane-lease.json";
const RUN_LOCK_FILE_SUFFIX: &str = ".lock";
const RUN_CONTROL_FILE_SUFFIX: &str = "-control";
const LOCK_SLOT_BYTES: usize = 2048;
const HEADER_BYTES: usize = 512;
const LENGTH_BYTES: usize = size_of::<u32>();
const DEVICE_FIELD: &str = "dev";
const INODE_FIELD: &str = "ino";
const MINIMUM_SHIFTED_FIELDS: usize = 1;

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
        Err(Error::WorktreeOccupiedByAgent { .. })
    ));
    assert!(matches!(
        gate.acquire_for_operation(Arc::clone(&admission), &MutationOperation::PruneWorktrees {}),
        Err(Error::WorktreeOccupiedByAgent { .. })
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
fn occupied_repository_lease_reports_linked_holder_worktree() {
    let root = tempfile::tempdir().expect("repository fixture");
    let repository = git2::Repository::init(root.path()).expect("repository initialized");
    std::fs::write(root.path().join("fixture"), "fixture\n").expect("fixture written");
    let mut index = repository.index().expect("repository index");
    index.add_path(Path::new("fixture")).expect("fixture staged");
    index.write().expect("index written");
    let tree = repository.find_tree(index.write_tree().expect("tree written")).expect("tree found");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
    let requester_path = root.path().canonicalize().expect("requester path");
    let holder_name = "linked-holder";
    git_engine::add_worktree(
        requester_path.to_str().expect("requester UTF-8"),
        holder_name,
        holder_name,
        holder_name,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("holder worktree created");
    let holder_path = requester_path.join(holder_name).canonicalize().expect("holder path");
    assert_ne!(requester_path, holder_path);
    let scope = Arc::new(RepositoryScope::default());
    for path in [&requester_path, &holder_path] {
        scope
            .grant_repository_identity(
                repository_identity_from_directory(path).expect("repository identity"),
                path,
                GrantSource::UserDialog,
            )
            .expect("repository grant");
    }
    let requester = Arc::new(scope.admit(&requester_path).expect("requester admission"));
    let holder = Arc::new(scope.admit(&holder_path).expect("holder admission"));
    let held = hold_repository_lease(Arc::clone(&scope), holder, INCUMBENT_OWNER, INCUMBENT_TASK)
        .expect("holder lease");
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).expect("lease service"));
    let gate = LeaseMutationAdmission::new(scope, leases);
    let run_path =
        requester.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(SECOND_RUN_ID);
    assert!(matches!(
        gate.acquire_run_lease(
            Arc::clone(&requester),
            REQUESTER_OWNER,
            INCUMBENT_TASK,
            &run_path,
        ),
        Err(Error::WorktreeOccupiedByAgent { worktree_path, owner, task_id })
            if worktree_path == holder_path.display().to_string()
                && owner == INCUMBENT_OWNER
                && task_id == INCUMBENT_TASK
    ));
    assert!(matches!(
        gate.acquire(requester),
        Err(Error::WorktreeOccupiedByAgent { worktree_path, owner, task_id })
            if worktree_path == holder_path.display().to_string()
                && owner == INCUMBENT_OWNER
                && task_id == INCUMBENT_TASK
    ));
    held.release().expect("holder lease released");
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
        Err(Error::RepositoryLeaseBusy)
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
        Err(Error::RepositoryLeaseBusy)
    ));
    cleanup.release().unwrap();
    hold_repository_lease(scope, target_admission, INCUMBENT_OWNER, INCUMBENT_TASK)
        .unwrap()
        .release()
        .unwrap();
    assert!(worker_leases.acquire(&owner, &worktree, "task", Duration::from_secs(60)).is_ok());
}

#[test]
fn runtime_mutation_record_on_another_worktree_gives_neutral_cleanup_refusal() {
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
    let branch = "idle-cleanup-target";
    let busy_name = "mutating-sibling";
    for name in [branch, busy_name] {
        git_engine::add_worktree(
            main.to_str().unwrap(),
            name,
            name,
            name,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    }
    let busy_path = main.join(busy_name).canonicalize().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    for path in [&main, &busy_path] {
        scope
            .grant_repository_identity(
                repository_identity_from_directory(path).unwrap(),
                path,
                GrantSource::UserDialog,
            )
            .unwrap();
    }
    let cleanup_gate = LeaseMutationAdmission::new(
        Arc::clone(&scope),
        Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap()),
    );
    let mutating_gate = LeaseMutationAdmission::new(
        Arc::clone(&scope),
        Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap()),
    );
    let main_admission = Arc::new(scope.admit(&main).unwrap());
    let busy_admission = Arc::new(scope.admit(&busy_path).unwrap());
    let operation = MutationOperation::CleanupBranch {
        candidate: git_engine::MergeCleanupCandidate {
            branch_name: branch.to_owned(),
            tip_oid: tip.to_string(),
        },
        condition: git_engine::BranchCleanupCondition::Head,
    };

    let mutation = mutating_gate.acquire(busy_admission).unwrap();
    let refusal = cleanup_gate.acquire_for_operation(Arc::clone(&main_admission), &operation);
    assert!(!matches!(refusal, Err(Error::WorktreeOccupiedByAgent { .. })));
    assert!(matches!(refusal, Err(Error::RepositoryLeaseBusy)));
    mutation.release().unwrap();
    cleanup_gate.acquire_for_operation(main_admission, &operation).unwrap().release().unwrap();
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
    assert!(matches!(refusal, Err(Error::RepositoryLeaseBusy)));
    held.release().unwrap();
}

#[test]
fn ref_only_cleanup_is_busy_while_a_branch_with_its_own_worktree_proceeds() {
    let (fixture, held) = agent_lease_elsewhere();
    let admission = Arc::new(fixture.scope.admit(&fixture.main).unwrap());
    let worktrees = git_engine::list_worktrees(fixture.main.to_str().unwrap()).unwrap();
    let owning = |branch: &str| {
        worktrees.iter().filter(|worktree| worktree.branch_name.as_deref() == Some(branch)).count()
    };
    assert!(worktrees.len() >= MINIMUM_WORKTREE_POPULATION);
    assert_eq!(owning(REF_ONLY_BRANCH), 0);
    assert_eq!(owning(IDLE_OWN_WORKTREE_BRANCH), 1);
    let cleanup = |branch: &str| MutationOperation::CleanupBranch {
        candidate: git_engine::MergeCleanupCandidate {
            branch_name: branch.to_owned(),
            tip_oid: fixture.tip.clone(),
        },
        condition: git_engine::BranchCleanupCondition::Head,
    };
    let ref_only =
        fixture.gate.acquire_for_operation(Arc::clone(&admission), &cleanup(REF_ONLY_BRANCH));
    assert!(matches!(ref_only, Err(Error::RepositoryLeaseBusy)));
    let own =
        fixture.gate.acquire_for_operation(admission, &cleanup(IDLE_OWN_WORKTREE_BRANCH)).unwrap();
    own.release().unwrap();
    held.release().unwrap();
}

#[test]
fn remove_branch_and_worktree_with_a_lease_on_another_worktree_does_not_name_it() {
    let (fixture, held) = agent_lease_elsewhere();
    let admission = Arc::new(fixture.scope.admit(&fixture.main).unwrap());
    let removal = |branch: &str| MutationOperation::RemoveBranchAndWorktree {
        base_ref: "HEAD".to_owned(),
        request: BranchRemovalRequest {
            branch_name: branch.to_owned(),
            observed_tip_oid: fixture.tip.clone(),
            observed_verdict: BranchHygieneVerdict::Fresh,
        },
    };
    let ref_only =
        fixture.gate.acquire_for_operation(Arc::clone(&admission), &removal(REF_ONLY_BRANCH));
    assert!(!matches!(&ref_only, Err(Error::WorktreeOccupiedByAgent { .. })));
    assert!(matches!(ref_only, Err(Error::RepositoryLeaseBusy)));
    let idle =
        fixture.gate.acquire_for_operation(admission, &removal(IDLE_OWN_WORKTREE_BRANCH)).unwrap();
    idle.release().unwrap();
    held.release().unwrap();
}

#[cfg(feature = "lease-test-support")]
#[test]
fn created_run_worktree_unlocks_retained_checkout_coordination() {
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

    let mut run = gate
        .acquire_run_lease(Arc::clone(&admission), INCUMBENT_OWNER, INCUMBENT_TASK, &run_path)
        .expect("run lease");
    let inherited = run
        .clone_coordination_guard_for_test()
        .expect("duplicate coordination descriptor")
        .expect("run coordination descriptor");
    run.release_checkout_coordination().expect("worktree created");
    let checkout = hold_repository_lease(
        Arc::clone(&scope),
        Arc::clone(&admission),
        REQUESTER_OWNER,
        INCUMBENT_TASK,
    )
    .expect("checkout during run with retained descriptor");
    assert!(inherited.metadata().is_ok());
    checkout.release().expect("release checkout");
    run.release().expect("release run lease");

    let mut run = gate
        .acquire_run_lease(Arc::clone(&admission), INCUMBENT_OWNER, INCUMBENT_TASK, &run_path)
        .expect("run lease");
    let inherited = run
        .clone_coordination_guard_for_test()
        .expect("duplicate coordination descriptor")
        .expect("run coordination descriptor");
    run.release_checkout_coordination().expect("worktree created");
    let checkout = hold_repository_lease(scope, admission, REQUESTER_OWNER, INCUMBENT_TASK)
        .expect("checkout during run with retained descriptor");
    assert!(inherited.metadata().is_ok());
    checkout.release().expect("release checkout");
    drop(run);
}

fn assert_handoff_parse_child_refuses(executable: &Path, descriptor: &str, fence: &str) {
    let output = Command::new(executable)
        .args(["--exact", HANDOFF_PARSE_TEST_NAME, "--nocapture"])
        .env(HANDOFF_PARSE_TEST_CHILD, "1")
        .env(HANDOFF_FD_ENV, descriptor)
        .env(HANDOFF_FENCE_ENV, fence)
        .env(HANDOFF_COMMON_ENV, "/invalid-handoff")
        .output()
        .expect("handoff test child");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains(HANDOFF_PARSE_TEST_MARKER));
}

#[test]
fn handoff_numeric_values_propagate_parse_failures_as_typed_refusals() {
    if std::env::var_os(HANDOFF_PARSE_TEST_CHILD).is_some() {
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
        let leases =
            Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).expect("lease service"));
        let gate = LeaseMutationAdmission::new(scope, leases);
        assert!(matches!(gate.acquire(admission), Err(Error::RepositoryLeaseHandoffRefused)));
        println!("{HANDOFF_PARSE_TEST_MARKER}");
        return;
    }

    let executable = std::env::current_exe().expect("test executable");
    assert_handoff_parse_child_refuses(&executable, "invalid", "1");
    assert_handoff_parse_child_refuses(&executable, "3", "invalid");
}

fn common_repository_path(scope: &RepositoryScope, path: &Path) -> PathBuf {
    let common = scope.admit(path).unwrap().common().to_path_buf();
    assert_ne!(common.as_path(), path);
    common
}

#[test]
fn occupied_mutation_refusal_names_incumbent_repository_lease_owner() {
    assert_ne!(INCUMBENT_OWNER, REQUESTER_OWNER);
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
    let incumbent_backend =
        RepositoryLocalLeaseBackend::new(scope.clone(), admission.clone()).unwrap();
    let incumbent = RepositoryLeaseHolder::new(
        LeaseId::from_hex(INCUMBENT_LEASE_ID).unwrap(),
        INCUMBENT_OWNER.to_owned(),
        INCUMBENT_TASK.to_owned(),
    )
    .unwrap();
    let request = RepositoryLeaseAcquire::new(
        admission.common().to_path_buf(),
        admission.canonical().to_path_buf(),
        incumbent,
    )
    .unwrap();
    let _incumbent_permit = incumbent_backend.try_acquire(request).unwrap();
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = LeaseMutationAdmission::new(scope, leases);
    let error = match gate.acquire(admission) {
        Ok(_) => panic!("occupied repository lease was acquired"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        Error::WorktreeOccupiedByAgent { owner, task_id, .. }
            if owner == INCUMBENT_OWNER && task_id == INCUMBENT_TASK
    ));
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
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        Error::WorktreeOccupiedByAgent { owner, task_id, .. }
            if owner == INCUMBENT_OWNER && task_id == INCUMBENT_TASK
    ));
}

#[test]
fn non_utf8_mutation_path_settles_acquired_guard() {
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
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = LeaseMutationAdmission::new(scope.clone(), leases);
    let guard = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let invalid = PathBuf::from(std::ffi::OsString::from_vec(vec![INVALID_UTF8_BYTE]));
    let error = match guarded_mutation_path(&invalid, guard) {
        Ok(_) => panic!("non-UTF-8 mutation path accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, Error::Validation { .. }));
    let common = common_repository_path(&scope, &path);
    let backend =
        RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(&path).unwrap()))
            .unwrap();
    assert_eq!(backend.inspect(&common).unwrap().status(), RepositoryLeaseStatus::Released);
    let next = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    next.execute_with_publication(&mut |_| Ok(())).unwrap();
}

#[cfg(feature = "lease-test-support")]
struct PauseAcquisition {
    phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
    reached: std::sync::mpsc::Sender<()>,
    resume: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for PauseAcquisition {
    fn reached(&self, phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {
        if phase == self.phase {
            self.reached.send(()).unwrap();
            self.resume.lock().unwrap().recv().unwrap();
        }
    }
}

#[cfg(feature = "lease-test-support")]
#[test]
fn first_acquisition_contention_reports_repository_lease_busy() {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::ControlBoundWritten;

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
    let (reached, wait) = std::sync::mpsc::channel();
    let (resume, continue_acquire) = std::sync::mpsc::channel();
    let first_gate = Arc::new(
        LeaseMutationAdmission::new(
            scope.clone(),
            Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap()),
        )
        .with_test_hook(Arc::new(PauseAcquisition {
            phase: ControlBoundWritten,
            reached,
            resume: std::sync::Mutex::new(continue_acquire),
        })),
    );
    let contender_gate = LeaseMutationAdmission::new(
        scope.clone(),
        Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap()),
    );
    let admission = Arc::new(scope.admit(&path).unwrap());
    let acquiring = std::thread::spawn(move || first_gate.acquire(admission));
    wait.recv_timeout(std::time::Duration::from_secs(4)).unwrap();
    let result = contender_gate.acquire(Arc::new(scope.admit(&path).unwrap()));
    resume.send(()).unwrap();
    let first = acquiring.join().unwrap();
    let error = match result {
        Ok(_) => panic!("first acquisition window admitted a second holder"),
        Err(error) => error,
    };
    drop(first.unwrap());
    assert!(matches!(&error, Error::RepositoryLeaseBusy));
    assert_eq!(error.code(), "repository_lease_busy");
    assert!(error.to_string().contains("holder: unknown"));
    assert!(!error.to_string().contains("checkout coordination"));
    assert!(!error.to_string().contains("establishing"));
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
            git_engine::GitEnvironmentPolicy::ScrubInherited,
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
        git_engine::GitEnvironmentPolicy::ScrubInherited,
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
        git_engine::GitEnvironmentPolicy::ScrubInherited,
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

#[cfg(feature = "lease-test-support")]
struct ReleaseFailure(workspace_runtime::repository_leases::RepositoryLeaseTestPhase);

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for ReleaseFailure {
    fn reached(&self, _phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {}

    fn release_failure(
        &self,
        phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
    ) -> Option<LeaseError> {
        (phase == self.0).then_some(LeaseError::AuthorityRefused)
    }
}

#[cfg(feature = "lease-test-support")]
struct PublicationUnlockFailure;

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for PublicationUnlockFailure {
    fn reached(&self, _phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {}

    fn publication_unlock_failure(&self) -> Option<LeaseError> {
        Some(LeaseError::AuthorityRefused)
    }
}

#[cfg(feature = "lease-test-support")]
#[test]
fn publication_unlock_failure_is_returned_to_the_mutation_caller() {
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
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = LeaseMutationAdmission::new(scope.clone(), leases)
        .with_test_hook(Arc::new(PublicationUnlockFailure));
    let guard = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let error = guard.execute_with_publication(&mut |_| Ok(())).unwrap_err();
    assert!(
        matches!(error, Error::RepositoryNotInSession { path: Some(refused) } if refused == path)
    );
}

#[cfg(feature = "lease-test-support")]
#[test]
fn release_failure_preserves_callback_error_and_panic_payload() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    let path = root.path().canonicalize().unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = LeaseMutationAdmission::new(scope.clone(), leases).with_test_hook(Arc::new(
        ReleaseFailure(
            workspace_runtime::repository_leases::RepositoryLeaseTestPhase::BeforeReleaseUnlock,
        ),
    ));
    let callback = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let error = callback
        .execute_with_publication(&mut |_| {
            Err(Error::Git { operation: "callback", detail: "primary".to_owned() })
        })
        .unwrap_err();
    assert!(matches!(error.primary(), Some(Error::Git { operation: "callback", .. })));
    assert!(matches!(error.cleanup(), Some(Error::RepositoryNotInSession { .. })));
    let panic_guard = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        panic_guard.execute_with_publication(&mut |_| -> Result<(), Error> { panic!("original") })
    }))
    .unwrap_err();
    assert!(workspace_runtime::lease_gate::lease_panic_payload_is::<&'static str>(panic.as_ref()));
    assert!(matches!(
        workspace_runtime::lease_gate::lease_panic_cleanup(panic.as_ref()),
        Some(Error::RepositoryNotInSession { .. })
    ));
    drop(repo);
}

#[cfg(feature = "lease-test-support")]
#[test]
fn release_failure_settles_success_and_checkpoint_refusal() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    let path = root.path().canonicalize().unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope.grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog).unwrap();
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = LeaseMutationAdmission::new(scope.clone(), leases).with_test_hook(Arc::new(
        ReleaseFailure(
            workspace_runtime::repository_leases::RepositoryLeaseTestPhase::BeforeReleaseUnlock,
        ),
    ));
    let success = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let cleanup = success.execute_with_publication(&mut |_| Ok(())).unwrap_err();
    assert!(matches!(cleanup, Error::RepositoryNotInSession { .. }));
    let checkpoint = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let ran = std::sync::atomic::AtomicBool::new(false);
    let settled = checkpoint
        .execute_with_publication(&mut |publication| {
            ran.store(true, std::sync::atomic::Ordering::SeqCst);
            publication()?;
            Err(Error::RepositoryNotInSession { path: None })
        })
        .unwrap_err();
    assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
    assert!(matches!(settled.primary(), Some(Error::RepositoryNotInSession { .. })));
    assert!(matches!(settled.cleanup(), Some(Error::RepositoryNotInSession { .. })));
    drop(repo);
}

#[cfg(feature = "lease-test-support")]
#[test]
fn preframe_release_failure_allows_higher_fence_reacquisition() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    let path = root.path().canonicalize().unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let failing =
        LeaseMutationAdmission::new(scope.clone(), leases.clone())
            .with_test_hook(Arc::new(ReleaseFailure(
            workspace_runtime::repository_leases::RepositoryLeaseTestPhase::BeforeReleaseFrameWrite,
        )));
    let first = failing.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    assert!(first.execute_with_publication(&mut |_| Ok(())).is_err());
    let common = common_repository_path(&scope, &path);
    let backend =
        RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(&path).unwrap()))
            .unwrap();
    let stale = backend.inspect(&common).unwrap();
    assert_eq!(stale.status(), RepositoryLeaseStatus::Released);
    let succeeding = LeaseMutationAdmission::new(scope.clone(), leases);
    let next = succeeding.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    next.execute_with_publication(&mut |_| Ok(())).unwrap();
    assert!(backend.inspect(&common).unwrap().fence().get() > stale.fence().get());
    drop(repo);
}

#[cfg(feature = "lease-test-support")]
struct ClassifiedReleaseFailure(std::sync::Mutex<Option<LeaseError>>);

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for ClassifiedReleaseFailure {
    fn reached(&self, _phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {}

    fn release_failure(
        &self,
        phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
    ) -> Option<LeaseError> {
        if phase
            == workspace_runtime::repository_leases::RepositoryLeaseTestPhase::BeforeReleaseUnlock
        {
            self.0.lock().unwrap().take()
        } else {
            None
        }
    }
}

#[cfg(feature = "lease-test-support")]
#[test]
fn release_preserves_repository_lease_error_codes() {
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
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let cases = [
        (LeaseError::StateUnavailable, "repository_lease_state_unavailable"),
        (
            LeaseError::RepositoryLeaseClosed { lease_id: INCUMBENT_LEASE_ID.to_owned(), fence: 1 },
            "repository_lease_closed",
        ),
        (
            LeaseError::RepositoryLeasePending {
                lease_id: INCUMBENT_LEASE_ID.to_owned(),
                fence: 1,
            },
            "repository_lease_pending",
        ),
        (
            LeaseError::RepositoryLeaseFenced { lease_id: INCUMBENT_LEASE_ID.to_owned(), fence: 1 },
            "repository_lease_fenced",
        ),
        (
            LeaseError::RepositoryLeaseMalformedControlRecord { reason: "fixture" },
            "repository_lease_malformed_control_record",
        ),
        (LeaseError::NotFound, "repository_lease_not_found"),
        (LeaseError::ForeignOwner, "repository_lease_foreign_owner"),
        (LeaseError::Capacity, "repository_lease_capacity"),
        (LeaseError::InvalidInput, "repository_lease_invalid_input"),
        (LeaseError::InvalidClock, "repository_lease_invalid_clock"),
        (LeaseError::GenerationExhausted, "repository_lease_generation_exhausted"),
        (LeaseError::RandomUnavailable, "repository_lease_random_unavailable"),
    ];
    assert_eq!(cases.len(), 12);
    for (failure, expected_code) in cases {
        let gate = LeaseMutationAdmission::new(scope.clone(), leases.clone()).with_test_hook(
            Arc::new(ClassifiedReleaseFailure(std::sync::Mutex::new(Some(failure)))),
        );
        let guard = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
        let error = guard.execute_with_publication(&mut |_| Ok(())).unwrap_err();
        assert_eq!(error.code(), expected_code);
        assert_eq!(
            error.class() == shared_errors::ErrorClass::InvalidInput,
            expected_code == "repository_lease_invalid_input"
        );
    }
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
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap();
        assert!(started.elapsed() < IDLE_MUTATION_BUDGET);
    }
    let ignore = std::fs::read_to_string(path.join(".gitignore")).unwrap();
    assert!(ignore.contains(IGNORED_SECOND));
    assert!(ignore.contains(IGNORED_THIRD));
}

#[cfg(feature = "lease-test-support")]
#[test]
fn run_lease_taken_between_check_and_acquire_is_refused() {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::AfterRunLeaseCheck;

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
    let run_path =
        admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(SECOND_RUN_ID);
    let plain_gate = LeaseMutationAdmission::new(
        scope.clone(),
        Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap()),
    );
    let mut earlier_run = plain_gate
        .acquire_run_lease(Arc::clone(&admission), INCUMBENT_OWNER, INCUMBENT_TASK, &run_path)
        .unwrap();
    earlier_run.release_checkout_coordination().unwrap();
    earlier_run.release().unwrap();
    let (reached, wait) = std::sync::mpsc::channel();
    let (resume, continue_acquire) = std::sync::mpsc::channel();
    let hooked_gate = Arc::new(
        LeaseMutationAdmission::new(
            scope.clone(),
            Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap()),
        )
        .with_test_hook(Arc::new(PauseAcquisition {
            phase: AfterRunLeaseCheck,
            reached,
            resume: std::sync::Mutex::new(continue_acquire),
        })),
    );
    let mutation_admission = Arc::clone(&admission);
    let mutating = std::thread::spawn(move || {
        hooked_gate.acquire_for_operation(mutation_admission, &MutationOperation::PruneWorktrees {})
    });
    wait.recv_timeout(Duration::from_secs(4)).unwrap();
    let racing_run = plain_gate.acquire_run_lease(
        Arc::clone(&admission),
        REQUESTER_OWNER,
        INCUMBENT_TASK,
        &run_path,
    );
    resume.send(()).unwrap();
    let mutation = mutating.join().unwrap();
    assert!(
        racing_run.is_err(),
        "a run lease was granted after the live-run check and before the repository lease"
    );
    drop(mutation.unwrap());
}

fn shift_identity_field(value: &mut serde_json::Value, field: &str) -> usize {
    match value {
        serde_json::Value::Object(map) => {
            let own = match map.get_mut(field) {
                Some(number) => {
                    *number = serde_json::Value::from(number.as_u64().unwrap() + 1);
                    1
                }
                None => 0,
            };
            own + map.values_mut().map(|child| shift_identity_field(child, field)).sum::<usize>()
        }
        _ => 0,
    }
}

fn shift_identity_in_slots(file: &Path, slot_bytes: usize, field: &str) -> usize {
    let mut bytes = std::fs::read(file).unwrap();
    let mut shifted = 0;
    for slot in bytes.chunks_mut(slot_bytes).filter(|slot| slot.len() == slot_bytes) {
        let length = u32::from_be_bytes(slot[..LENGTH_BYTES].try_into().unwrap()) as usize;
        if length == 0 {
            continue;
        }
        let mut payload: serde_json::Value =
            serde_json::from_slice(&slot[LENGTH_BYTES..LENGTH_BYTES + length]).unwrap();
        let count = shift_identity_field(&mut payload, field);
        if count == 0 {
            continue;
        }
        let payload = serde_json::to_vec(&payload).unwrap();
        slot.fill(0);
        slot[..LENGTH_BYTES].copy_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        slot[LENGTH_BYTES..LENGTH_BYTES + payload.len()].copy_from_slice(&payload);
        let checksum = sha2::Sha256::digest(&payload);
        slot[LENGTH_BYTES + payload.len()..LENGTH_BYTES + payload.len() + checksum.len()]
            .copy_from_slice(&checksum);
        shifted += count;
    }
    std::fs::write(file, bytes).unwrap();
    shifted
}

fn shift_run_lease_identity(common: &Path, run_id: &str, field: &str) -> usize {
    let prefix = common.join(format!("gitvane-lease-run-{run_id}"));
    let lock = PathBuf::from(format!("{}{RUN_LOCK_FILE_SUFFIX}", prefix.display()));
    let control = PathBuf::from(format!("{}{RUN_CONTROL_FILE_SUFFIX}", prefix.display()));
    shift_identity_in_slots(&lock, LOCK_SLOT_BYTES, field)
        + shift_identity_in_slots(&control, HEADER_BYTES, field)
}

#[tokio::test]
async fn prune_from_a_linked_worktree_tolerates_renumbered_devices_and_refuses_foreign_records() {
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
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let prune = || {
        execute_guarded_mutation(
            Arc::clone(&scope),
            &scheduler,
            linked.clone(),
            MutationOperation::PruneWorktrees {},
            None,
            Arc::clone(&gate) as Arc<dyn MutationAdmission>,
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )
    };

    assert!(
        shift_run_lease_identity(admission.common(), INCUMBENT_LEASE_ID, DEVICE_FIELD)
            >= MINIMUM_SHIFTED_FIELDS
    );
    let pruned = prune().await.unwrap().into_prune_worktrees().unwrap();
    assert_eq!(pruned.pruned_registrations.len(), 1);

    assert!(
        shift_run_lease_identity(admission.common(), INCUMBENT_LEASE_ID, INODE_FIELD)
            >= MINIMUM_SHIFTED_FIELDS
    );
    assert!(matches!(prune().await, Err(Error::RepositoryLeaseForeignControlRecord)));
}
