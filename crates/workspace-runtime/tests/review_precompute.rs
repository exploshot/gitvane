use shared_types::ReviewRepositoryPhase;
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::task::Poll;
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use workspace_runtime::review_precompute::ReviewPrecomputeQueue;

const TEST_DEADLINE: Duration = Duration::from_secs(2);

#[tokio::test]
async fn account_queue_serializes_work_and_keeps_other_accounts_independent() {
    let queue = ReviewPrecomputeQueue::default();
    let gate = Arc::new(Notify::new());
    let (started, mut received) = mpsc::unbounded_channel();
    let first_gate = Arc::clone(&gate);
    let first_started = started.clone();
    queue
        .enqueue("one".into(), "first".into(), "head-one".into(), async move {
            first_started.send("first").expect("start receiver");
            first_gate.notified().await;
            Ok(())
        })
        .expect("enqueue first");
    let second_started = started.clone();
    queue
        .enqueue("one".into(), "second".into(), "head-two".into(), async move {
            second_started.send("second").expect("start receiver");
            Ok(())
        })
        .expect("enqueue second");
    queue
        .enqueue("two".into(), "third".into(), "head-three".into(), async move {
            started.send("third").expect("start receiver");
            Ok(())
        })
        .expect("enqueue third");
    let mut early = vec![
        tokio::time::timeout(TEST_DEADLINE, received.recv())
            .await
            .expect("first start")
            .expect("first item"),
        tokio::time::timeout(TEST_DEADLINE, received.recv())
            .await
            .expect("second start")
            .expect("second item"),
    ];
    early.sort();
    assert_eq!(early, ["first", "third"]);
    assert!(received.try_recv().is_err());
    gate.notify_one();
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("next start"),
        Some("second")
    );
}

#[tokio::test]
async fn replacing_head_cancels_running_work_and_skips_obsolete_queue_entries() {
    let queue = ReviewPrecomputeQueue::default();
    let (started, mut received) = mpsc::unbounded_channel();
    let blocked = Arc::new(Notify::new());
    let wait = Arc::clone(&blocked);
    let first_started = started.clone();
    queue
        .enqueue("account".into(), "review".into(), "old".into(), async move {
            first_started.send("old").expect("start receiver");
            wait.notified().await;
            Ok(())
        })
        .expect("enqueue old");
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("old start"),
        Some("old")
    );
    let final_gate = Arc::new(Notify::new());
    let final_wait = Arc::clone(&final_gate);
    queue
        .enqueue("account".into(), "review".into(), "new".into(), async move {
            started.send("new").expect("start receiver");
            final_wait.notified().await;
            Ok(())
        })
        .expect("enqueue new");
    assert_eq!(
        queue.progress("review", "new").expect("new progress").expect("queued progress").phase,
        ReviewRepositoryPhase::Resolving,
    );
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("new start"),
        Some("new")
    );
    final_gate.notify_one();
}

#[tokio::test]
async fn panicked_job_releases_its_account_for_later_work() {
    let queue = ReviewPrecomputeQueue::default();
    queue
        .enqueue(
            "account".into(),
            "panicked".into(),
            "head".into(),
            std::future::poll_fn(|_| -> Poll<shared_errors::Result<()>> {
                std::panic::panic_any("precompute failure")
            }),
        )
        .expect("enqueue panicking job");
    let (completed, received) = std_mpsc::channel();
    queue
        .enqueue("account".into(), "next".into(), "head".into(), async move {
            completed.send(()).expect("completion receiver");
            Ok(())
        })
        .expect("enqueue later account work");

    tokio::task::spawn_blocking(move || received.recv_timeout(TEST_DEADLINE))
        .await
        .expect("completion waiter")
        .expect("later job runs after panic");
    assert!(queue.failure("panicked", "head").expect("panic failure is recorded").is_some());
    tokio::time::timeout(TEST_DEADLINE, queue.shutdown_and_drain())
        .await
        .expect("drain after panic")
        .expect("queue drains after panic");
}

#[tokio::test]
async fn shutdown_rejects_new_work_after_running_jobs_drain() {
    let queue = ReviewPrecomputeQueue::default();
    let (release, wait) = tokio::sync::oneshot::channel::<()>();
    queue
        .enqueue("one".into(), "review".into(), "head".into(), async move {
            wait.await.expect("release running review");
            Ok(())
        })
        .expect("admit");
    let drain_queue = queue.clone();
    let drain = tokio::spawn(async move { drain_queue.shutdown_and_drain().await });
    tokio::task::yield_now().await;
    assert!(!drain.is_finished());
    release.send(()).expect("release review");
    tokio::time::timeout(TEST_DEADLINE, drain)
        .await
        .expect("bounded drain")
        .expect("join drain")
        .expect("drain");
    assert!(queue.enqueue("one".into(), "next".into(), "head".into(), async { Ok(()) },).is_err());
}
