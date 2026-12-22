use std::cell::Cell;
use std::collections::HashMap;
use std::future::{Future, ready};
use std::path::Path;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use gitvane_gpui::runtime::index_ready::{
    INDEX_READ_INTERVAL, INDEX_RETRY_INTERVAL, INDEX_WAIT_LIMIT, read_indexed, subscribed,
};
use shared_errors::Error;
use shared_types::repository_insights::{OwnershipGapUnavailability, OwnershipGaps};
use tokio::sync::watch;

const REPOSITORY: &str = "/own";
const OTHER_REPOSITORY: &str = "/other";
const REMOTE_REPOSITORY: &str = "remote://host/repository";

fn advance_generation(progress: &watch::Sender<HashMap<String, u64>>, repository: &str) {
    progress.send_modify(|generations| {
        *generations.entry(repository.to_owned()).or_default() += 1;
    });
}

#[tokio::test(start_paused = true)]
async fn progress_wait_delivers_once_and_drops_its_subscription() {
    let (progress, receiver) = watch::channel(HashMap::new());
    let reads = Cell::new(0);
    let complete = Cell::new(false);
    let mut work = pin!(read_indexed(
        Some(receiver),
        Path::new(REPOSITORY),
        || {
            reads.set(reads.get() + 1);
            ready(Ok(complete.get()))
        },
        |complete| !complete,
        |_| Ok(()),
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 1);
    advance_generation(&progress, OTHER_REPOSITORY);
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 1);
    tokio::time::advance(INDEX_READ_INTERVAL).await;
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 2);
    complete.set(true);
    for _ in 0..10 {
        advance_generation(&progress, REPOSITORY);
    }
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 2);
    tokio::time::advance(INDEX_READ_INTERVAL).await;
    assert!(matches!(work.as_mut().poll(&mut cx), Poll::Ready(Ok(true))));
    assert_eq!(reads.get(), 3);
    assert_eq!(progress.receiver_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn completion_during_the_read_is_not_lost() {
    let (progress, receiver) = watch::channel(HashMap::new());
    let reads = Cell::new(0);
    let published = Cell::new(0);
    let mut work = pin!(read_indexed(
        Some(receiver),
        Path::new(REPOSITORY),
        || {
            reads.set(reads.get() + 1);
            advance_generation(&progress, REPOSITORY);
            ready(Ok(reads.get() > 1))
        },
        |complete| !complete,
        |_| {
            published.set(published.get() + 1);
            Ok(())
        },
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(published.get(), 1);
    tokio::time::advance(INDEX_READ_INTERVAL).await;
    assert!(matches!(work.as_mut().poll(&mut cx), Poll::Ready(Ok(true))));
    assert_eq!(reads.get(), 2);
    assert_eq!(published.get(), 1);
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_wait_releases_the_receiver() {
    let (progress, receiver) = watch::channel(HashMap::new());
    let mut work = Box::pin(read_indexed(
        Some(receiver),
        Path::new(REPOSITORY),
        || ready(Ok(false)),
        |ready| !ready,
        |_| Ok(()),
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(progress.receiver_count(), 1);
    drop(work);
    assert_eq!(progress.receiver_count(), 0);
}

#[tokio::test]
async fn dropping_the_view_subscription_cancels_the_runtime_wait() {
    for (path, refused) in [(REPOSITORY, false), (REPOSITORY, true), (REMOTE_REPOSITORY, false)] {
        let (progress, receiver) = watch::channel(HashMap::new());
        let started = std::sync::Arc::new(tokio::sync::Notify::new());
        let reading = started.clone();
        let (subscription, work) = subscribed(&tokio::runtime::Handle::current(), async move {
            read_indexed(
                Some(receiver),
                Path::new(path),
                || {
                    reading.notify_one();
                    ready(if refused {
                        Err(Error::HistoryIndexRetry {
                            reason: shared_errors::HistoryIndexRetry::WorkersBusy,
                        })
                    } else {
                        Ok(false)
                    })
                },
                |ready| !ready,
                |_| Ok(()),
            )
            .await
        });
        started.notified().await;
        assert_eq!(progress.receiver_count(), 1);
        drop(subscription);
        assert!(matches!(work.await, Err(Error::HistoryIndexCancelled)));
        assert_eq!(progress.receiver_count(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn missing_or_closed_progress_and_read_errors_are_reported() {
    let missing =
        read_indexed(None, Path::new(REPOSITORY), || ready(Ok(false)), |ready| !ready, |_| Ok(()))
            .await;
    assert!(matches!(missing, Err(Error::HistoryIndexServiceStopped)));
    let (progress, receiver) = watch::channel(HashMap::new());
    drop(progress);
    let closed = read_indexed(
        Some(receiver),
        Path::new(REPOSITORY),
        || ready(Ok(false)),
        |ready| !ready,
        |_| Ok(()),
    )
    .await;
    assert!(matches!(closed, Err(Error::HistoryIndexServiceStopped)));
    let failed = read_indexed(
        None,
        Path::new(REPOSITORY),
        || ready(Err::<bool, _>(Error::ReviewAnalysisCancelled)),
        |ready| !ready,
        |_| Ok(()),
    )
    .await;
    assert!(matches!(failed, Err(Error::ReviewAnalysisCancelled)));
    let complete =
        read_indexed(None, Path::new(REPOSITORY), || ready(Ok(true)), |ready| !ready, |_| Ok(()))
            .await;
    assert!(matches!(complete, Ok(true)));
}

#[tokio::test(start_paused = true)]
async fn remote_wait_retries_without_local_progress_and_has_a_deadline() {
    let (_progress, receiver) = watch::channel(HashMap::new());
    let reads = Cell::new(0);
    let started = tokio::time::Instant::now();
    let outcome = read_indexed(
        Some(receiver),
        Path::new(REMOTE_REPOSITORY),
        || {
            reads.set(reads.get() + 1);
            ready(Ok(OwnershipGaps::IndexBuilding))
        },
        |gaps| matches!(gaps, OwnershipGaps::IndexBuilding | OwnershipGaps::SnapshotReplaced),
        |_| Ok(()),
    )
    .await;
    assert_eq!(
        outcome.expect("retain waiting ownership at deadline"),
        OwnershipGaps::IndexBuilding
    );
    assert!(reads.get() > 1);
    assert!(reads.get() <= INDEX_WAIT_LIMIT.as_secs() + 1);
    assert_eq!(started.elapsed(), INDEX_WAIT_LIMIT);
}

#[tokio::test(start_paused = true)]
async fn remote_wait_with_receiver_retries_and_completes_without_events() {
    let (_progress, receiver) = watch::channel(HashMap::new());
    let reads = Cell::new(0);
    let started = tokio::time::Instant::now();
    let outcome = read_indexed(
        Some(receiver),
        Path::new(REMOTE_REPOSITORY),
        || {
            reads.set(reads.get() + 1);
            let gaps = match reads.get() {
                1 => OwnershipGaps::SnapshotReplaced,
                2 => OwnershipGaps::IndexBuilding,
                _ => OwnershipGaps::Unavailable {
                    reason: OwnershipGapUnavailability::Limited("finished".to_owned()),
                },
            };
            let wire = serde_json::to_vec(&gaps).expect("serialize remote ownership");
            ready(Ok(serde_json::from_slice::<OwnershipGaps>(&wire).expect("remote result")))
        },
        |gaps| matches!(gaps, OwnershipGaps::IndexBuilding | OwnershipGaps::SnapshotReplaced),
        |_| Ok(()),
    )
    .await
    .expect("remote ownership completes");
    assert_eq!(
        outcome,
        OwnershipGaps::Unavailable {
            reason: OwnershipGapUnavailability::Limited("finished".to_owned())
        }
    );
    assert_eq!(reads.get(), 3);
    assert_eq!(started.elapsed(), INDEX_RETRY_INTERVAL * 2);
}

#[tokio::test(start_paused = true)]
async fn local_wait_has_no_deadline_or_periodic_reads() {
    let (progress, receiver) = watch::channel(HashMap::new());
    let reads = Cell::new(0);
    let mut work = pin!(read_indexed(
        Some(receiver),
        Path::new(REPOSITORY),
        || {
            reads.set(reads.get() + 1);
            ready(Ok(reads.get() > 1))
        },
        |complete| !complete,
        |_| Ok(()),
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(work.as_mut().poll(&mut cx).is_pending());
    tokio::time::advance(INDEX_WAIT_LIMIT + INDEX_RETRY_INTERVAL).await;
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 1);
    advance_generation(&progress, REPOSITORY);
    assert!(matches!(work.as_mut().poll(&mut cx), Poll::Ready(Ok(true))));
    assert_eq!(reads.get(), 2);
}

#[tokio::test(start_paused = true)]
async fn refused_admission_with_receiver_retries_on_other_repository_progress() {
    for refused in [
        Err(Error::HistoryIndexRetry { reason: shared_errors::HistoryIndexRetry::CapacityFull }),
        Err(Error::HistoryIndexRetry { reason: shared_errors::HistoryIndexRetry::WorkersBusy }),
        Ok(OwnershipGaps::IndexBuilding),
        Ok(OwnershipGaps::SnapshotReplaced),
    ] {
        let (progress, receiver) = watch::channel(HashMap::new());
        let reads = Cell::new(0);
        let available = Cell::new(false);
        let mut work = pin!(read_indexed(
            Some(receiver),
            Path::new(REPOSITORY),
            || {
                reads.set(reads.get() + 1);
                ready(if available.get() {
                    Ok(OwnershipGaps::Unavailable {
                        reason: OwnershipGapUnavailability::Limited("finished".to_owned()),
                    })
                } else {
                    refused.clone()
                })
            },
            |gaps| matches!(gaps, OwnershipGaps::IndexBuilding | OwnershipGaps::SnapshotReplaced),
            |_| Ok(()),
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(work.as_mut().poll(&mut cx).is_pending());
        tokio::time::advance(INDEX_WAIT_LIMIT + INDEX_RETRY_INTERVAL).await;
        assert!(work.as_mut().poll(&mut cx).is_pending());
        assert_eq!(reads.get(), 1);
        available.set(true);
        advance_generation(&progress, OTHER_REPOSITORY);
        assert!(matches!(
            work.as_mut().poll(&mut cx),
            Poll::Ready(Ok(OwnershipGaps::Unavailable { .. }))
        ));
        assert_eq!(reads.get(), 2);
    }
}

#[tokio::test(start_paused = true)]
async fn refused_admission_ends_when_progress_closes() {
    let (progress, receiver) = watch::channel(HashMap::new());
    let mut work = pin!(read_indexed(
        Some(receiver),
        Path::new(REPOSITORY),
        || ready(Err::<bool, _>(Error::HistoryIndexRetry {
            reason: shared_errors::HistoryIndexRetry::CapacityFull,
        })),
        |complete| !complete,
        |_| Ok(()),
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(work.as_mut().poll(&mut cx).is_pending());
    drop(progress);
    assert!(matches!(
        work.as_mut().poll(&mut cx),
        Poll::Ready(Err(Error::HistoryIndexServiceStopped))
    ));
}

#[tokio::test(start_paused = true)]
async fn remote_refused_admission_retries_without_progress_until_timeout() {
    let (_progress, receiver) = watch::channel(HashMap::new());
    let reads = Cell::new(0);
    let started = tokio::time::Instant::now();
    let reading = read_indexed(
        Some(receiver),
        Path::new(REMOTE_REPOSITORY),
        || {
            reads.set(reads.get() + 1);
            ready(Err::<bool, _>(Error::HistoryIndexRetry {
                reason: shared_errors::HistoryIndexRetry::WorkersBusy,
            }))
        },
        |complete| !complete,
        |_| panic!("refused admission has no partial result"),
    );
    let error = tokio::time::timeout(INDEX_WAIT_LIMIT + INDEX_RETRY_INTERVAL, reading)
        .await
        .expect("remote retry has its own deadline despite an idle progress receiver")
        .unwrap_err();
    assert!(matches!(error, Error::HistoryIndexTimeout));
    assert!(reads.get() > 1);
    assert!(reads.get() <= INDEX_WAIT_LIMIT.as_secs() / INDEX_RETRY_INTERVAL.as_secs() + 1);
    assert_eq!(started.elapsed(), INDEX_WAIT_LIMIT);
}
