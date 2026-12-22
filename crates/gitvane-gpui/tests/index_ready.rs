use std::cell::Cell;
use std::future::{Future, ready};
use std::path::Path;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use gitvane_gpui::runtime::index_ready::{
    INDEX_READ_INTERVAL, INDEX_RETRY_INTERVAL, INDEX_WAIT_LIMIT, read_indexed, subscribed,
};
use shared_errors::Error;
use tokio::sync::watch;

const REPOSITORY: &str = "/own";
const OTHER_REPOSITORY: &str = "/other";
const REMOTE_REPOSITORY: &str = "remote://host/repository";
const VIEW_COUNT: usize = 3;

#[tokio::test(start_paused = true)]
async fn progress_wait_delivers_once_and_drops_its_subscription() {
    let (progress, receiver) = watch::channel(None);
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
    progress.send_replace(Some(OTHER_REPOSITORY.to_owned()));
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 1);
    progress.send_replace(Some(REPOSITORY.to_owned()));
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 1);
    tokio::time::advance(INDEX_READ_INTERVAL).await;
    assert!(work.as_mut().poll(&mut cx).is_pending());
    assert_eq!(reads.get(), 2);
    complete.set(true);
    for _ in 0..10 {
        progress.send_replace(Some(REPOSITORY.to_owned()));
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
    let (progress, receiver) = watch::channel(None);
    let reads = Cell::new(0);
    let published = Cell::new(0);
    let mut work = pin!(read_indexed(
        Some(receiver),
        Path::new(REPOSITORY),
        || {
            reads.set(reads.get() + 1);
            progress.send_replace(Some(REPOSITORY.to_owned()));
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
    let (progress, receiver) = watch::channel(None);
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
    let (progress, receiver) = watch::channel(None);
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let reading = started.clone();
    let (subscription, work) = subscribed(&tokio::runtime::Handle::current(), async move {
        read_indexed(
            Some(receiver),
            Path::new(REPOSITORY),
            || {
                reading.notify_one();
                ready(Ok(false))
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

#[tokio::test(start_paused = true)]
async fn missing_or_closed_progress_and_read_errors_are_reported() {
    let missing =
        read_indexed(None, Path::new(REPOSITORY), || ready(Ok(false)), |ready| !ready, |_| Ok(()))
            .await;
    assert!(matches!(missing, Err(Error::HistoryIndexServiceStopped)));
    let (progress, receiver) = watch::channel(None);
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
    let reads = Cell::new(0);
    let started = tokio::time::Instant::now();
    let outcome = read_indexed(
        None,
        Path::new(REMOTE_REPOSITORY),
        || {
            reads.set(reads.get() + 1);
            ready(Ok(false))
        },
        |ready| !ready,
        |_| Ok(()),
    )
    .await;
    assert!(matches!(outcome, Err(Error::HistoryIndexTimeout)));
    assert!(reads.get() > 1);
    assert!(reads.get() <= INDEX_WAIT_LIMIT.as_secs() + 1);
    assert_eq!(started.elapsed(), INDEX_WAIT_LIMIT);
}

#[tokio::test(start_paused = true)]
async fn refused_admission_retries_without_a_progress_event() {
    let (progress, receiver) = watch::channel(None);
    let reads = Cell::new(0);
    let started = tokio::time::Instant::now();
    let outcome = read_indexed(
        Some(receiver),
        Path::new(REPOSITORY),
        || {
            reads.set(reads.get() + 1);
            ready(if reads.get() == 1 {
                Err(Error::HistoryIndexRetry {
                    reason: shared_errors::HistoryIndexRetry::WorkersBusy,
                })
            } else if reads.get() == 2 {
                Err(Error::HistoryIndexRetry {
                    reason: shared_errors::HistoryIndexRetry::CapacityFull,
                })
            } else {
                Ok(true)
            })
        },
        |ready| !ready,
        |_| Ok(()),
    )
    .await;
    assert!(matches!(outcome, Ok(true)));
    assert_eq!(reads.get(), 3);
    assert_eq!(started.elapsed(), INDEX_RETRY_INTERVAL * 2);
    assert_eq!(progress.receiver_count(), 0);
}

#[test]
fn indexed_views_have_no_readiness_timers() {
    let views = [
        include_str!("../src/views/repository/insights.rs"),
        include_str!("../src/views/repository/ownership.rs"),
        include_str!("../src/views/review.rs"),
    ];
    struct Timers(usize);
    impl<'ast> syn::visit::Visit<'ast> for Timers {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            self.0 += usize::from(call.method == "timer");
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    assert_eq!(views.len(), VIEW_COUNT);
    let mut population = 0;
    for view in views {
        let parsed = syn::parse_file(view).expect("view syntax");
        let mut loaders = 0;
        let mut timers = Timers(0);
        for item in parsed.items {
            let syn::Item::Impl(item) = item else { continue };
            for member in item.items {
                let syn::ImplItem::Fn(method) = member else { continue };
                if matches!(
                    method.sig.ident.to_string().as_str(),
                    "load_insights" | "start_ownership_gaps" | "load_ownership_gaps"
                ) {
                    loaders += 1;
                    syn::visit::Visit::visit_impl_item_fn(&mut timers, &method);
                }
            }
        }
        assert!(loaders >= 1);
        population += loaders;
        assert_eq!(timers.0, 0);
        assert!(view.contains("_subscription = Some(subscription)"));
    }
    assert!(population >= VIEW_COUNT);
}
