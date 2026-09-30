use std::sync::Arc;
use std::time::Duration;

use shared_types::{ReviewRepositoryPhase, ReviewRepositoryProgress};
use tokio::sync::{mpsc, Notify};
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
    queue
        .update_progress(
            "review",
            "old",
            ReviewRepositoryProgress {
                phase: ReviewRepositoryPhase::Analyzing,
                files_done: Some(1),
                files_total: Some(2),
                stacks_done: None,
                stacks_total: None,
                stacks_persisted: None,
            },
        )
        .expect("stale progress ignored");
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
