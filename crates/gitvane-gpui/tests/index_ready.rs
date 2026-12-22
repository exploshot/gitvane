use std::cell::Cell;
use std::collections::HashMap;
use std::future::ready;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use gitvane_gpui::runtime::index_ready::{
    INDEX_READ_INTERVAL, INDEX_RETRY_INTERVAL, INDEX_WAIT_LIMIT, IndexSignal, read_indexed,
};
use shared_errors::Error;
use shared_types::repository_insights::{OwnershipGapUnavailability, OwnershipGaps};
use tokio::sync::watch;

const REPOSITORY: &str = "/own";
const OTHER_REPOSITORY: &str = "/other";
const DAEMON_WAIT: Duration = Duration::from_secs(25);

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
        IndexSignal::Local(Some(receiver)),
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
        IndexSignal::Local(Some(receiver)),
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
async fn missing_or_closed_progress_and_read_errors_are_reported() {
    let missing =
        read_indexed(IndexSignal::Local(None), || ready(Ok(false)), |ready| !ready, |_| Ok(()))
            .await;
    assert!(matches!(missing, Err(Error::HistoryIndexServiceStopped)));
    let (progress, receiver) = watch::channel(HashMap::new());
    drop(progress);
    let closed = read_indexed(
        IndexSignal::Local(Some(receiver)),
        || ready(Ok(false)),
        |ready| !ready,
        |_| Ok(()),
    )
    .await;
    assert!(matches!(closed, Err(Error::HistoryIndexServiceStopped)));
    let failed = read_indexed(
        IndexSignal::Local(None),
        || ready(Err::<bool, _>(Error::ReviewAnalysisCancelled)),
        |ready| !ready,
        |_| Ok(()),
    )
    .await;
    assert!(matches!(failed, Err(Error::ReviewAnalysisCancelled)));
    let complete =
        read_indexed(IndexSignal::Local(None), || ready(Ok(true)), |ready| !ready, |_| Ok(()))
            .await;
    assert!(matches!(complete, Ok(true)));
}

#[tokio::test(start_paused = true)]
async fn remote_wait_reads_once_per_daemon_answer_and_has_a_deadline() {
    let reads = Cell::new(0);
    let started = tokio::time::Instant::now();
    let outcome = read_indexed(
        IndexSignal::Remote(Box::new(|seen| {
            Box::pin(async move {
                tokio::time::sleep(DAEMON_WAIT).await;
                Ok(seen)
            })
        })),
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
    assert_eq!(reads.get(), INDEX_WAIT_LIMIT.as_secs() / DAEMON_WAIT.as_secs() + 1);
    assert_eq!(started.elapsed(), INDEX_WAIT_LIMIT);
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
            IndexSignal::Local(Some(receiver)),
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
