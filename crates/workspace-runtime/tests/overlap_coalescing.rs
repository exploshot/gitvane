use shared_errors::{Error, JobCancellationCause};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_runtime::overlap::{OverlapCoordinator, OverlapRequest};

const REPOSITORY: &str = "coalescing-repository";
const LINKED_ALIAS: &str = "linked-worktree";
const REQUEST_COUNT: usize = 16;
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
