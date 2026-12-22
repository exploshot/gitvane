use std::cell::Cell;
use std::future::{Future, ready};
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use gitvane_gpui::runtime::index_ready::{read_indexed, subscribed};
use shared_errors::Error;
use tokio::sync::watch;

#[test]
fn progress_wait_delivers_once_and_drops_its_subscription() {
    let (progress, receiver) = watch::channel(0_u64);
    let reads = Cell::new(0);
    let complete = Cell::new(false);
    let mut work = pin!(read_indexed(
        Some(receiver),
        || {
            reads.set(reads.get() + 1);
            ready(Ok(complete.get()))
        },
        |complete| !complete,
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 1);
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 1);
    progress.send_replace(1);
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 2);
    complete.set(true);
    progress.send_replace(2);
    progress.send_replace(3);
    assert!(matches!(work.as_mut().poll(&mut cx), Poll::Ready(Ok(true))));
    assert_eq!(reads.get(), 3);
    assert_eq!(progress.receiver_count(), 0);
}

#[test]
fn completion_during_the_read_is_not_lost() {
    let (progress, receiver) = watch::channel(0_u64);
    let reads = Cell::new(0);
    let mut work = pin!(read_indexed(
        Some(receiver),
        || {
            reads.set(reads.get() + 1);
            progress.send_replace(1);
            ready(Ok(reads.get() > 1))
        },
        |complete| !complete,
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(work.as_mut().poll(&mut cx), Poll::Ready(Ok(true))));
    assert_eq!(reads.get(), 2);
}

#[test]
fn cancelling_a_wait_releases_the_receiver() {
    let (progress, receiver) = watch::channel(0_u64);
    let mut work = Box::pin(read_indexed(Some(receiver), || ready(Ok(false)), |ready| !ready));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(progress.receiver_count(), 1);
    drop(work);
    assert_eq!(progress.receiver_count(), 0);
}

#[tokio::test]
async fn dropping_the_view_subscription_cancels_the_runtime_wait() {
    let (progress, receiver) = watch::channel(0_u64);
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let reading = started.clone();
    let (subscription, work) = subscribed(&tokio::runtime::Handle::current(), async move {
        read_indexed(
            Some(receiver),
            || {
                reading.notify_one();
                ready(Ok(false))
            },
            |ready| !ready,
        )
        .await
    });
    started.notified().await;
    assert_eq!(progress.receiver_count(), 1);
    drop(subscription);
    assert!(matches!(work.await, Err(Error::HistoryIndexCancelled)));
    assert_eq!(progress.receiver_count(), 0);
}

#[test]
fn missing_or_closed_progress_and_read_errors_are_reported() {
    let mut cx = Context::from_waker(Waker::noop());
    let mut missing = pin!(read_indexed(None, || ready(Ok(false)), |ready| !ready));
    assert!(matches!(missing.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
    let (progress, receiver) = watch::channel(0_u64);
    drop(progress);
    let mut closed = pin!(read_indexed(Some(receiver), || ready(Ok(false)), |ready| !ready));
    assert!(matches!(closed.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
    let mut failed = pin!(read_indexed(
        None,
        || ready(Err::<bool, _>(Error::ReviewAnalysisCancelled)),
        |ready| !ready,
    ));
    assert!(matches!(
        failed.as_mut().poll(&mut cx),
        Poll::Ready(Err(Error::ReviewAnalysisCancelled))
    ));
    let mut complete = pin!(read_indexed(None, || ready(Ok(true)), |ready| !ready));
    assert!(matches!(complete.as_mut().poll(&mut cx), Poll::Ready(Ok(true))));
}
