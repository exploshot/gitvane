use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use shared_errors::Error;
use workspace_runtime::overlap::{OverlapCoordinator, OverlapRequest};

const REPOSITORY: &str = "coalescing-repository";
const LINKED_ALIAS: &str = "linked-worktree";
const REQUEST_COUNT: usize = 16;
const MAX_ASSESSMENTS: usize = 2;

fn request(coordinator: &OverlapCoordinator, alias: &str) -> OverlapRequest {
    let sequence = coordinator.begin(alias).unwrap();
    coordinator.request(alias, PathBuf::from(REPOSITORY), sequence).unwrap()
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
    assert!(matches!(first.checkpoint(), Err(Error::JobCancelled { .. })));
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
    assert!(matches!(request.checkpoint(), Err(Error::JobCancelled { .. })));
}

#[tokio::test]
async fn watch_invalidation_cancels_identity_lookup_before_alias_registration() {
    let coordinator = OverlapCoordinator::default();
    let stale = coordinator.begin(REPOSITORY).unwrap();
    coordinator.invalidate(REPOSITORY).unwrap();
    assert!(matches!(
        coordinator.request(REPOSITORY, PathBuf::from(REPOSITORY), stale),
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
    coordinator.invalidate(REPOSITORY).unwrap();
    assert!(matches!(linked.checkpoint(), Err(Error::JobCancelled { .. })));
}

#[tokio::test]
async fn slower_identity_lookup_cannot_supersede_a_newer_request() {
    let coordinator = OverlapCoordinator::default();
    let stale = coordinator.begin(REPOSITORY).unwrap();
    let newest = coordinator.begin(LINKED_ALIAS).unwrap();
    let current = coordinator.request(LINKED_ALIAS, PathBuf::from(REPOSITORY), newest).unwrap();
    let assessment = current.enter().await.unwrap();
    drop(assessment);
    drop(current);
    assert!(matches!(
        coordinator.request(REPOSITORY, PathBuf::from(REPOSITORY), stale),
        Err(Error::JobCancelled { .. })
    ));
}
