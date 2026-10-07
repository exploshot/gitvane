use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use shared_errors::Error;
use workspace_runtime::overlap::OverlapCoordinator;
use workspace_runtime::overlap_watch::OverlapWatchEpochs;
use workspace_runtime::repository_watch::RepositoryWatchEvent;

const REPOSITORY: &str = "watch-test-repository";
const DEBOUNCE: Duration = Duration::from_millis(250);
const BURST_GAP: Duration = Duration::from_millis(100);
const BURST_EVENTS: usize = 3;
const WATCH_EVENT_ID: u32 = 1;

#[tokio::test]
async fn failed_and_unavailable_watch_events_cancel_active_assessments() {
    let events = [
        (Some("watch failed".to_owned()), None),
        (None, Some(shared_types::RepositoryUnavailableReason::Missing)),
    ];
    assert_eq!(events.len(), 2);
    for (error, unavailable_reason) in events {
        let epochs = OverlapWatchEpochs::default();
        let coordinator = OverlapCoordinator::default();
        let sequence = coordinator.begin(REPOSITORY).unwrap();
        let request = coordinator.request(REPOSITORY, PathBuf::from(REPOSITORY), sequence).unwrap();
        let _assessment = request.enter().await.unwrap();
        let event = RepositoryWatchEvent {
            subscription: WATCH_EVENT_ID,
            repo_path: REPOSITORY.to_owned(),
            generation: WATCH_EVENT_ID,
            sequence: WATCH_EVENT_ID,
            error,
            unavailable_reason,
            ref_changes: None,
        };
        let epoch = epochs.advance_event(&event, || coordinator.invalidate(REPOSITORY)).unwrap();
        assert_eq!(epoch, None);
        assert!(matches!(request.checkpoint(), Err(Error::JobCancelled { .. })));
    }
}

#[tokio::test]
async fn terminal_watch_event_supersedes_in_flight_evaluation_before_publish() {
    let epochs = Arc::new(OverlapWatchEpochs::default());
    let published = Arc::new(AtomicBool::new(false));
    let evaluating = epochs.advance(REPOSITORY).unwrap();
    let (started_send, started_recv) = std::sync::mpsc::channel();
    let (resume_send, resume_recv) = std::sync::mpsc::channel();
    let task_epochs = Arc::clone(&epochs);
    let task_published = Arc::clone(&published);
    let evaluation = std::thread::spawn(move || {
        assert!(task_epochs.publish_if_latest(REPOSITORY, evaluating, || Ok(())).unwrap());
        started_send.send(()).unwrap();
        resume_recv.recv().unwrap();
        task_epochs
            .publish_if_latest(REPOSITORY, evaluating, || {
                task_published.store(true, Ordering::SeqCst);
                Ok(())
            })
            .unwrap()
    });
    started_recv.recv().unwrap();
    let terminal = epochs.advance(REPOSITORY).unwrap();
    resume_send.send(()).unwrap();
    assert!(!evaluation.join().unwrap());
    assert!(!published.load(Ordering::SeqCst));
    assert!(
        epochs
            .publish_if_latest(REPOSITORY, terminal, || {
                published.store(true, Ordering::SeqCst);
                Ok(())
            })
            .unwrap()
    );
    assert!(published.load(Ordering::SeqCst));
}

#[tokio::test]
async fn normal_watch_events_cancel_assessment_before_coalesced_replacement() {
    tokio::time::pause();
    let epochs = Arc::new(OverlapWatchEpochs::default());
    let coordinator = OverlapCoordinator::default();
    let sequence = coordinator.begin(REPOSITORY).unwrap();
    let request = coordinator.request(REPOSITORY, PathBuf::from(REPOSITORY), sequence).unwrap();
    let _assessment = request.enter().await.unwrap();
    let (cancelled, mut cancellation) = tokio::sync::mpsc::unbounded_channel();
    let event = RepositoryWatchEvent {
        subscription: WATCH_EVENT_ID,
        repo_path: REPOSITORY.to_owned(),
        generation: WATCH_EVENT_ID,
        sequence: WATCH_EVENT_ID,
        error: None,
        unavailable_reason: None,
        ref_changes: None,
    };
    let mut pending = Vec::new();
    for _ in 0..BURST_EVENTS {
        let epoch = epochs
            .advance_event(&event, || {
                coordinator.invalidate(REPOSITORY)?;
                assert!(cancelled.send(()).is_ok());
                Ok(())
            })
            .unwrap()
            .unwrap();
        assert!(cancellation.try_recv().is_ok());
        assert!(matches!(request.checkpoint(), Err(Error::JobCancelled { .. })));

        let (ready, started) = tokio::sync::oneshot::channel();
        let task_epochs = Arc::clone(&epochs);
        pending.push(tokio::spawn(async move {
            ready.send(()).unwrap();
            task_epochs.begin_replacement(REPOSITORY, epoch, DEBOUNCE).await
        }));
        started.await.unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(BURST_GAP).await;
    }
    tokio::time::advance(DEBOUNCE - BURST_GAP).await;

    let mut replacements = 0;
    for task in pending {
        if task.await.unwrap().unwrap() {
            replacements += 1;
        }
    }
    assert_eq!(replacements, 1);
}
