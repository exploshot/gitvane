use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use shared_errors::{Error, JobCancellationCause};
use workspace_runtime::overlap::{MAX_IDLE_OVERLAP_SEQUENCES, OverlapCoordinator, OverlapRequest};

const REPOSITORY: &str = "coalescing-repository";
const LINKED_ALIAS: &str = "linked-worktree";
const REQUEST_COUNT: usize = 16;
const CLOSED_REPOSITORY_COUNT: usize = MAX_IDLE_OVERLAP_SEQUENCES * 2;
const MAX_ASSESSMENTS: usize = 2;

fn request(coordinator: &OverlapCoordinator, alias: &str) -> OverlapRequest {
    let pending = coordinator.begin(alias).unwrap();
    pending.request(alias, PathBuf::from(REPOSITORY)).unwrap()
}

#[tokio::test]
async fn newer_overlap_requests_cancel_queued_assessments_and_leave_only_the_latest() {
    let coordinator = Arc::new(OverlapCoordinator::default());
    let first = request(&coordinator, REPOSITORY);
    let first_assessment = first.enter().await.unwrap();
    let assessments = Arc::new(AtomicUsize::new(1));
    let mut queued = Vec::new();
    for _ in 0..REQUEST_COUNT {
        let request = request(&coordinator, REPOSITORY);
        let assessments = Arc::clone(&assessments);
        queued.push(tokio::spawn(async move {
            match request.enter().await {
                Ok(_assessment) => {
                    assessments.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
                Err(error) => Err(error),
            }
        }));
    }
    assert!(matches!(
        first.checkpoint(),
        Err(Error::JobCancelled { cause: JobCancellationCause::SupersededByNewerRequest, .. })
    ));
    drop(first_assessment);
    assert_eq!(queued.len(), REQUEST_COUNT);
    let mut completed = 0;
    for assessment in queued {
        match assessment.await.unwrap() {
            Ok(()) => completed += 1,
            Err(Error::JobCancelled { .. }) => {}
            Err(error) => panic!("unexpected overlap error: {error}"),
        }
    }
    assert_eq!(completed, 1);
    assert_eq!(assessments.load(Ordering::SeqCst), MAX_ASSESSMENTS);
}

#[tokio::test]
async fn watch_invalidation_cancels_an_active_overlap_at_its_next_checkpoint() {
    let coordinator = OverlapCoordinator::default();
    let request = request(&coordinator, REPOSITORY);
    let _assessment = request.enter().await.unwrap();
    coordinator.invalidate(REPOSITORY).unwrap();
    assert!(matches!(
        request.checkpoint(),
        Err(Error::JobCancelled { cause: JobCancellationCause::Other, .. })
    ));
}

#[tokio::test]
async fn watch_invalidation_cancels_identity_lookup_before_alias_registration() {
    let coordinator = OverlapCoordinator::default();
    let stale = coordinator.begin(REPOSITORY).unwrap();
    coordinator.invalidate(REPOSITORY).unwrap();
    assert!(matches!(
        stale.request(REPOSITORY, PathBuf::from(REPOSITORY)),
        Err(Error::JobCancelled { .. })
    ));
    let current = request(&coordinator, REPOSITORY);
    assert!(current.checkpoint().is_ok());
}

#[tokio::test]
async fn linked_worktree_aliases_share_one_repository_assessment() {
    let coordinator = OverlapCoordinator::default();
    let first = request(&coordinator, REPOSITORY);
    let assessment = first.enter().await.unwrap();
    let linked = request(&coordinator, LINKED_ALIAS);
    assert!(matches!(first.checkpoint(), Err(Error::JobCancelled { .. })));
    drop(assessment);
    let _linked_assessment = linked.enter().await.unwrap();
    assert_eq!(coordinator.retained_counts().unwrap(), (1, 2, 0));
    coordinator.invalidate(REPOSITORY).unwrap();
    assert!(matches!(linked.checkpoint(), Err(Error::JobCancelled { .. })));
    drop(first);
    drop(linked);
    assert_eq!(coordinator.retained_counts().unwrap(), (0, 0, 0));
}

#[tokio::test]
async fn slower_identity_lookup_cannot_supersede_a_newer_request() {
    let coordinator = OverlapCoordinator::default();
    let stale = coordinator.begin(REPOSITORY).unwrap();
    let newest = coordinator.begin(LINKED_ALIAS).unwrap();
    let current = newest.request(LINKED_ALIAS, PathBuf::from(REPOSITORY)).unwrap();
    let assessment = current.enter().await.unwrap();
    drop(assessment);
    drop(current);
    assert!(matches!(
        stale.request(REPOSITORY, PathBuf::from(REPOSITORY)),
        Err(Error::JobCancelled { .. })
    ));
}

#[test]
fn newer_alias_request_rejects_an_older_lookup_with_a_different_identity() {
    let coordinator = OverlapCoordinator::default();
    let stale = coordinator.begin(REPOSITORY).unwrap();
    let newest = coordinator.begin(REPOSITORY).unwrap();
    let current = newest.request(REPOSITORY, PathBuf::from(LINKED_ALIAS)).unwrap();
    drop(current);
    assert!(matches!(
        stale.request(REPOSITORY, PathBuf::from(REPOSITORY)),
        Err(Error::JobCancelled { .. })
    ));
}

#[test]
fn closed_repositories_release_entries_and_aliases_while_unrelated_lookup_is_pending() {
    let coordinator = OverlapCoordinator::default();
    let unrelated = coordinator.begin(REPOSITORY).unwrap();
    for index in 0..CLOSED_REPOSITORY_COUNT {
        let path = format!("closed-repository-{index}");
        let pending = coordinator.begin(&path).unwrap();
        let closed = pending.request(&path, PathBuf::from(path.as_str())).unwrap();
        drop(closed);
        let counts = coordinator.retained_counts().unwrap();
        assert_eq!((counts.0, counts.1), (0, 0));
        assert!(counts.2 <= MAX_IDLE_OVERLAP_SEQUENCES);
    }
    drop(unrelated);
    assert_eq!(coordinator.retained_counts().unwrap(), (0, 0, 0));
}

#[test]
fn evicted_idle_sequence_still_rejects_a_stale_linked_lookup() {
    let coordinator = OverlapCoordinator::default();
    let stale = coordinator.begin(LINKED_ALIAS).unwrap();
    let newest = request(&coordinator, REPOSITORY);
    drop(newest);
    for index in 0..CLOSED_REPOSITORY_COUNT {
        let path = format!("closed-repository-{index}");
        let closed =
            coordinator.begin(&path).unwrap().request(&path, PathBuf::from(path.as_str())).unwrap();
        drop(closed);
    }
    assert_eq!(coordinator.retained_counts().unwrap().2, MAX_IDLE_OVERLAP_SEQUENCES);
    assert!(matches!(
        stale.request(LINKED_ALIAS, PathBuf::from(REPOSITORY)),
        Err(Error::JobCancelled { .. })
    ));
}

#[test]
fn unrelated_pending_lookup_succeeds_after_idle_sequence_eviction() {
    let coordinator = OverlapCoordinator::default();
    let pending = coordinator.begin(REPOSITORY).unwrap();
    for index in 0..CLOSED_REPOSITORY_COUNT {
        let path = format!("closed-repository-{index}");
        let closed =
            coordinator.begin(&path).unwrap().request(&path, PathBuf::from(path.as_str())).unwrap();
        drop(closed);
    }
    assert_eq!(coordinator.retained_counts().unwrap().2, MAX_IDLE_OVERLAP_SEQUENCES);
    let current = pending.request(REPOSITORY, PathBuf::from(REPOSITORY)).unwrap();
    current.checkpoint().unwrap();
}

#[test]
fn invalidation_cancels_a_pending_alias_after_its_repository_is_evicted() {
    let coordinator = OverlapCoordinator::default();
    let closed = request(&coordinator, REPOSITORY);
    let pending = coordinator.begin(REPOSITORY).unwrap();
    drop(closed);
    assert_eq!(coordinator.retained_counts().unwrap().0, 0);
    coordinator.invalidate(REPOSITORY).unwrap();
    assert!(matches!(
        pending.request(REPOSITORY, PathBuf::from(REPOSITORY)),
        Err(Error::JobCancelled { .. })
    ));
}
