#![cfg(unix)]

use agents::{
    LeaseError, LeaseService, PublicationPermit, RepositoryLeasePermit, SystemLeaseClock,
};
use shared_errors::Error;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::Arc;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::MutationAdmission;
#[cfg(feature = "lease-test-support")]
use workspace_runtime::repository_lease_admin::break_repository_lease_after;
use workspace_runtime::repository_lease_admin::{
    RepositoryLeaseState, break_repository_lease, hold_repository_lease, inspect_repository_lease,
    retire_broken_repository_lease,
};
use workspace_runtime::repository_leases::RepositoryLocalLeaseBackend;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};

const HOLD_OWNER: &str = "gv";
const HOLD_TASK: &str = "maintenance";
const SUCCESSOR_OWNER: &str = "successor";
const SUCCESSOR_TASK: &str = "recovery";
const UNKNOWN_LEASE_ID: &str = "ffffffffffffffffffffffffffffffff";
const LEASE_WORKERS: usize = 2;

fn setup() -> (tempfile::TempDir, Arc<RepositoryScope>, Arc<RepositoryAdmission>) {
    let root = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("fixture"), "fixture\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(std::path::Path::new("fixture")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let path: PathBuf = root.path().canonicalize().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&path).unwrap());
    (root, scope, admission)
}

#[test]
fn a_repository_that_was_never_leased_reports_no_lease() {
    let (_root, scope, admission) = setup();
    assert_eq!(inspect_repository_lease(scope, admission).unwrap(), None);
}

#[test]
fn a_held_lease_is_visible_and_refuses_contenders_until_released() {
    let (_root, scope, admission) = setup();
    let hold =
        hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK).unwrap();
    let held = hold.view().clone();
    assert_eq!(held.owner, HOLD_OWNER);
    assert_eq!(held.task_id, HOLD_TASK);
    assert_eq!(held.state, RepositoryLeaseState::Active);
    assert_eq!(held.worktree_path, admission.canonical());
    assert_eq!(inspect_repository_lease(scope.clone(), admission.clone()).unwrap(), Some(held));

    let contender = hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK);
    assert!(matches!(
        contender,
        Err(Error::WorktreeOccupiedByAgent { owner, task_id, .. })
            if owner == HOLD_OWNER && task_id == HOLD_TASK
    ));
    let leases =
        Arc::new(LeaseService::new(LEASE_WORKERS, Arc::new(SystemLeaseClock::default())).unwrap());
    let gate = LeaseMutationAdmission::new(scope.clone(), leases.clone());
    assert!(matches!(
        gate.acquire(admission.clone()),
        Err(Error::WorktreeOccupiedByAgent { owner, .. }) if owner == HOLD_OWNER
    ));

    hold.release().unwrap();
    let released = inspect_repository_lease(scope.clone(), admission.clone()).unwrap().unwrap();
    assert_eq!(released.state, RepositoryLeaseState::Released);
    assert!(LeaseMutationAdmission::new(scope, leases).acquire(admission).is_ok());
}

#[test]
fn breaking_a_lease_fences_its_holder() {
    let (_root, scope, admission) = setup();
    let hold =
        hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK).unwrap();
    let lease_id = hold.view().lease_id.clone();
    let broken = break_repository_lease(scope.clone(), admission.clone(), &lease_id).unwrap();
    assert_eq!(broken.lease_id, lease_id);
    assert_eq!(broken.state, RepositoryLeaseState::Broken);
    assert_eq!(broken.fence, hold.view().fence);
    assert!(hold.release().is_err());
    let observed = inspect_repository_lease(scope, admission).unwrap().unwrap();
    assert_eq!(observed.state, RepositoryLeaseState::Broken);
}

#[cfg(feature = "lease-test-support")]
#[test]
fn break_result_stays_bound_to_the_broken_lease_after_successor_acquisition() {
    let (_root, scope, admission) = setup();
    let first =
        hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK).unwrap();
    let first_view = first.view().clone();
    let backend = RepositoryLocalLeaseBackend::new(scope.clone(), admission.clone()).unwrap();
    let (broken, successor) =
        break_repository_lease_after(&backend, &admission, &first_view.lease_id, || {
            hold_repository_lease(scope, admission.clone(), SUCCESSOR_OWNER, SUCCESSOR_TASK)
                .unwrap()
        })
        .unwrap();
    assert_eq!(broken.lease_id, first_view.lease_id);
    assert_eq!(broken.fence, first_view.fence);
    assert_eq!(broken.state, RepositoryLeaseState::Broken);
    assert_eq!(successor.view().state, RepositoryLeaseState::Active);
    assert_ne!(broken.lease_id, successor.view().lease_id);
    successor.release().unwrap();
    assert!(first.release().is_err());
}

#[test]
fn broken_live_holder_does_not_block_successor_or_reclaim_its_lease() {
    let (_root, scope, admission) = setup();
    let first =
        hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK).unwrap();
    let first_fence = first.view().fence;
    let broken =
        break_repository_lease(scope.clone(), admission.clone(), &first.view().lease_id).unwrap();
    assert_eq!(broken.state, RepositoryLeaseState::Broken);

    let successor =
        hold_repository_lease(scope.clone(), admission.clone(), SUCCESSOR_OWNER, SUCCESSOR_TASK)
            .unwrap();
    assert!(successor.view().fence > first_fence);
    assert!(first.release().is_err());
    let active = inspect_repository_lease(scope.clone(), admission.clone()).unwrap().unwrap();
    assert_eq!(active.lease_id, successor.view().lease_id);
    assert_eq!(active.state, RepositoryLeaseState::Active);
    successor.release().unwrap();
    let next = hold_repository_lease(scope, admission, "next", "operation").unwrap();
    assert!(next.view().fence > active.fence);
    next.release().unwrap();
}

#[test]
fn retired_broken_lease_releases_its_record_without_overwriting_a_successor() {
    let (_root, scope, admission) = setup();
    let first =
        hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK).unwrap();
    let first_id = first.view().lease_id.clone();
    break_repository_lease(scope.clone(), admission.clone(), &first_id).unwrap();
    retire_broken_repository_lease(scope.clone(), admission.clone(), &first_id).unwrap();
    let retired = inspect_repository_lease(scope.clone(), admission.clone()).unwrap().unwrap();
    assert_eq!(retired.lease_id, first_id);
    assert_eq!(retired.state, RepositoryLeaseState::Released);
    let successor =
        hold_repository_lease(scope.clone(), admission.clone(), SUCCESSOR_OWNER, SUCCESSOR_TASK)
            .unwrap();
    retire_broken_repository_lease(scope.clone(), admission.clone(), &first_id).unwrap();
    let current = inspect_repository_lease(scope.clone(), admission.clone()).unwrap().unwrap();
    assert_eq!(current.lease_id, successor.view().lease_id);
    assert_eq!(current.state, RepositoryLeaseState::Active);
    drop(first);
    successor.release().unwrap();
}

#[test]
fn breaking_an_unknown_lease_is_not_found() {
    let (_root, scope, admission) = setup();
    let absent = break_repository_lease(scope.clone(), admission.clone(), UNKNOWN_LEASE_ID);
    assert!(
        matches!(absent, Err(Error::AgentLeaseNotFound { lease_id }) if lease_id == UNKNOWN_LEASE_ID)
    );
    let hold =
        hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK).unwrap();
    let mismatched = break_repository_lease(scope, admission, UNKNOWN_LEASE_ID);
    assert!(matches!(mismatched, Err(Error::AgentLeaseNotFound { .. })));
    hold.release().unwrap();
}

#[test]
fn inherited_handoff_uses_the_active_fence_and_closes_on_release() {
    let (_root, scope, admission) = setup();
    let hold =
        hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK).unwrap();
    let handoff = hold.handoff().unwrap();
    let backend = RepositoryLocalLeaseBackend::new(scope, admission.clone()).unwrap();
    let inherited =
        backend.inherit(handoff.descriptor(), handoff.fence(), handoff.common()).unwrap();
    assert_eq!(inherited.grant().record().fence().get(), handoff.fence());
    inherited.enter_publication().unwrap().checkpoint().unwrap();
    inherited.release().unwrap();
    hold.release().unwrap();
    assert!(matches!(
        backend.inherit(handoff.descriptor(), handoff.fence(), handoff.common()),
        Err(LeaseError::Fenced)
    ));
}

#[test]
fn inherited_handoff_refuses_forged_fd_wrong_fence_and_other_repository() {
    let (_root, scope, admission) = setup();
    let (_other_root, other_scope, other_admission) = setup();
    let hold =
        hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK).unwrap();
    let handoff = hold.handoff().unwrap();
    let forged = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(admission.common().join("gitvane-lease.lock"))
        .unwrap();
    let unrelated = std::fs::File::open(admission.common().join("HEAD")).unwrap();
    let other_hold =
        hold_repository_lease(other_scope.clone(), other_admission.clone(), HOLD_OWNER, HOLD_TASK)
            .unwrap();
    let other_common = other_admission.common().to_path_buf();
    let backend = RepositoryLocalLeaseBackend::new(scope, admission).unwrap();
    let other_backend = RepositoryLocalLeaseBackend::new(other_scope, other_admission).unwrap();
    assert!(matches!(
        backend.inherit(unrelated.as_raw_fd(), handoff.fence(), handoff.common()),
        Err(LeaseError::AuthorityRefused)
    ));
    assert!(matches!(
        other_backend.inherit(handoff.descriptor(), handoff.fence(), &other_common),
        Err(LeaseError::AuthorityRefused)
    ));
    assert!(matches!(
        backend.inherit(-1, handoff.fence(), handoff.common()),
        Err(LeaseError::AuthorityRefused)
    ));
    assert!(matches!(
        backend.inherit(forged.as_raw_fd(), handoff.fence(), handoff.common()),
        Err(LeaseError::AuthorityRefused)
    ));
    assert!(matches!(
        backend.inherit(handoff.descriptor(), handoff.fence() + 1, handoff.common()),
        Err(LeaseError::Fenced)
    ));
    assert!(matches!(
        other_backend.inherit(handoff.descriptor(), handoff.fence(), handoff.common()),
        Err(LeaseError::AuthorityRefused)
    ));
    other_hold.release().unwrap();
    hold.release().unwrap();
}

#[test]
fn dropped_hold_unlocks_while_a_duplicate_lock_descriptor_survives() {
    let (_root, scope, admission) = setup();
    let hold =
        hold_repository_lease(scope.clone(), admission.clone(), HOLD_OWNER, HOLD_TASK).unwrap();
    let fence = hold.view().fence;
    let duplicate = hold.in_process_handoff().unwrap();
    drop(hold);
    let next = hold_repository_lease(scope, admission, HOLD_OWNER, HOLD_TASK).unwrap();
    assert!(next.view().fence > fence);
    next.release().unwrap();
    drop(duplicate);
}
