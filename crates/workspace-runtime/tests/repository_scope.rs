use shared_errors::Error;
use shared_types::{JobId, JobPhase};
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::Path;
#[cfg(unix)]
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler};
use workspace_runtime::repository_scope::{
    repository_identity_from_directory, GrantSource, RepositoryScope, RestoredGrant,
};

const DEADLINE: Duration = Duration::from_secs(10);

fn enroll(scope: &RepositoryScope, path: &Path) -> String {
    let identity = repository_identity_from_directory(path).unwrap();
    let recorded = identity.as_str().to_owned();
    scope.grant_repository_identity(identity, path, GrantSource::UserDialog).unwrap();
    recorded
}

#[cfg(unix)]
#[test]
fn clone_spawn_guard_allows_overlapping_grant_after_release() {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let parent = root.path().canonicalize().unwrap();
    let destination = parent.join("clone");
    let parent_fd: OwnedFd = std::fs::File::open(&parent).unwrap().into();
    let scope = Arc::new(RepositoryScope::default());
    let guard = scope.guard_clone_destination(&destination, &parent_fd).unwrap();
    let released = Arc::new(AtomicU8::new(0));
    let (attempted, ready) = std::sync::mpsc::channel();
    let (proceed, start_grant) = std::sync::mpsc::sync_channel(0);
    let (completed, result) = std::sync::mpsc::channel();
    let worker_scope = Arc::clone(&scope);
    let worker_parent = parent.clone();
    let worker_released = Arc::clone(&released);
    let worker = std::thread::spawn(move || {
        let identity = repository_identity_from_directory(&worker_parent).unwrap();
        attempted.send(()).unwrap();
        start_grant.recv_timeout(DEADLINE).unwrap();
        let outcome = worker_scope.grant_repository_identity(
            identity,
            &worker_parent,
            GrantSource::UserDialog,
        );
        let observed_release = worker_released.load(Ordering::Acquire);
        completed.send((outcome, observed_release)).unwrap();
    });
    ready.recv_timeout(DEADLINE).unwrap();
    proceed.send(()).unwrap();
    released.store(1, Ordering::Release);
    drop(guard);
    let (outcome, observed_release) = result.recv_timeout(DEADLINE).unwrap();
    outcome.unwrap();
    assert_eq!(observed_release, 1);
    worker.join().unwrap();
    let expected_grants = 1;
    assert_eq!(scope.list().unwrap().len(), expected_grants);
    assert!(matches!(
        scope.guard_clone_destination(&destination, &parent_fd),
        Err(Error::RemoteClone { .. })
    ));
}

#[cfg(unix)]
#[test]
fn clone_spawn_guard_refuses_a_parent_replaced_after_open() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    std::fs::create_dir(&parent).unwrap();
    let parent_fd: OwnedFd = std::fs::File::open(&parent).unwrap().into();
    std::fs::rename(&parent, root.path().join("moved")).unwrap();
    std::fs::create_dir(&parent).unwrap();
    let scope = RepositoryScope::default();
    assert!(matches!(
        scope.guard_clone_destination(&parent.join("clone"), &parent_fd),
        Err(Error::RemoteClone { .. })
    ));
}

#[test]
fn admissions_are_bound_to_the_issuing_scope_not_just_inode_and_generation() {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let first = RepositoryScope::default();
    let other = RepositoryScope::default();
    assert!(matches!(first.admit(root.path()), Err(Error::RepositoryNotInSession { .. })));
    assert_eq!(enroll(&first, root.path()), enroll(&other, root.path()));
    let admission = first.admit(root.path()).unwrap();
    first.validate_repository_admission(&admission).unwrap();
    assert!(matches!(
        other.validate_repository_admission(&admission),
        Err(Error::RepositoryNotInSession { .. })
    ));
    other.validate_repository_admission(&other.admit(root.path()).unwrap()).unwrap();
}

#[test]
fn restoration_requires_exact_identity_and_is_scoped_to_the_receiving_instance() {
    let root = tempfile::tempdir().unwrap();
    let original = root.path().join("original");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&original).unwrap();
    git2::Repository::init(&replacement).unwrap();
    let recorded = repository_identity_from_directory(&original).unwrap();
    let scope = RepositoryScope::default();
    assert_eq!(
        scope.restore_repository_grant(recorded.as_str(), &replacement).unwrap(),
        RestoredGrant::IdentityMismatch
    );
    assert_eq!(
        scope.restore_repository_grant(recorded.as_str(), &root.path().join("missing")).unwrap(),
        RestoredGrant::Unavailable
    );
    assert_eq!(scope.list().unwrap().len(), 0);
    assert_eq!(
        scope.restore_repository_grant(recorded.as_str(), &original).unwrap(),
        RestoredGrant::Granted
    );
    assert_eq!(scope.list().unwrap().len(), 1);
    scope.validate_repository_admission(&scope.admit(&original).unwrap()).unwrap();
    assert!(matches!(
        RepositoryScope::default().admit(&original),
        Err(Error::RepositoryNotInSession { .. })
    ));
}

#[derive(Clone, Copy)]
enum Change {
    Revoke,
    Replace,
    Regrant,
}

async fn queued_change(change: Change) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    git2::Repository::init(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = enroll(&scope, &path);
    let admission = scope.admit(&path).unwrap();
    let common = admission.common().to_path_buf();
    let scheduler = GitScheduler::default();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held_common = common.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(GitOperationKind::Mutation, Some(held_common), None, move |_| {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE).unwrap();
                Ok(())
            })
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let job = JobId { query_key: "queued-scope".to_owned(), sequence: 1 };
    let queued_job = job.clone();
    let queued_scheduler = scheduler.clone();
    let queued_scope = Arc::clone(&scope);
    let marker = path.join("unauthorized-effect");
    let queued_marker = marker.clone();
    let queued = tokio::spawn(async move {
        queued_scheduler
            .run(GitOperationKind::Mutation, Some(common.clone()), Some(queued_job), move |_| {
                queued_scope.validate_repository_admission(&admission)?;
                std::fs::write(queued_marker, "effect").unwrap();
                Ok(())
            })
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
    match change {
        Change::Revoke => {
            assert!(scope.remove_repository_grant(&identity).unwrap());
        }
        Change::Regrant => {
            assert!(scope.remove_repository_grant(&identity).unwrap());
            assert_eq!(enroll(&scope, &path), identity);
        }
        Change::Replace => {
            let old = root.path().join("old");
            std::fs::rename(&path, &old).unwrap();
            std::fs::create_dir(&path).unwrap();
            std::fs::rename(old.join(".git"), path.join(".git")).unwrap();
            assert_ne!(enroll(&scope, &path), identity);
        }
    }
    release.send(()).unwrap();
    tokio::time::timeout(DEADLINE, held).await.unwrap().unwrap().unwrap();
    let error = tokio::time::timeout(DEADLINE, queued).await.unwrap().unwrap().unwrap_err();
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
    assert!(!marker.exists(), "stale admission must never execute its operation");
    assert!(matches!(scheduler.poll(&job).unwrap().phase, JobPhase::Failed { .. }));
    if !matches!(change, Change::Revoke) {
        scope.validate_repository_admission(&scope.admit(&path).unwrap()).unwrap();
    }
}

#[tokio::test]
async fn queued_revocation_refuses_execution() {
    queued_change(Change::Revoke).await;
}
#[tokio::test]
async fn queued_inode_replacement_refuses_execution() {
    queued_change(Change::Replace).await;
}
#[tokio::test]
async fn queued_same_inode_regrant_refuses_execution() {
    queued_change(Change::Regrant).await;
}
