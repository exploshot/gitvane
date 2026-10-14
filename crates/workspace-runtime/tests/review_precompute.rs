use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc as std_mpsc;
use std::task::Poll;
use std::time::Duration;

use shared_types::pull_request_ipc::{PrSyncStatus, PrSyncSummary};
use shared_types::team_membership::PrTeamMembershipStatus;
use shared_types::{
    JobId, REVIEW_ANALYSIS_SCHEMA_VERSION, REVIEW_ORDER_RULE_TABLE_VERSION, ReviewAnalysis,
    ReviewAnalysisInventory, ReviewAnalysisManifest, ReviewAnalysisScope, ReviewChangeKind,
    ReviewFile, ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewLineUnavailableReason, ReviewNodeRanking, ReviewOrderRuleTable, ReviewPriority,
    ReviewRepositoryPhase, ReviewRepositoryProgress, ReviewStack, ReviewStackCohesion,
    ReviewStackTree, ReviewTree,
    provider::{ProviderKind, ProviderRepository},
};
use store::{
    CommitOid, CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestState, PullRequestSyncScope, RecordId, ReviewComparisonCapture,
    ReviewPublicationSelector, SqlStore, StoredDeployment, StoredProviderKind,
};
use tokio::sync::{Notify, Semaphore, mpsc};
use workspace_runtime::jobs::{GitOperationKind, GitScheduler, SchedulerLimits};
use workspace_runtime::review_precompute::{
    REVIEW_PRECOMPUTE_CAPACITY, REVIEW_PRECOMPUTE_FAILURE_CAPACITY,
    REVIEW_PRECOMPUTE_RUNNING_CAPACITY, REVIEW_PRECOMPUTE_TOTAL_CAPACITY, ReviewPrecomputeQueue,
    ReviewPrecomputeStatus, complete_pr_sync_with_precompute, enqueue_missing_review_precompute,
    precompute_manifest_current, reconcile_review_precomputes,
};

#[cfg(unix)]
#[tokio::test]
async fn peer_reads_running_precompute_progress_from_gui_source() {
    let directory = tempfile::tempdir().unwrap();
    let queue = Arc::new(ReviewPrecomputeQueue::default());
    let gate = Arc::new(Notify::new());
    let work_gate = Arc::clone(&gate);
    let expected = ReviewRepositoryProgress {
        phase: ReviewRepositoryPhase::Analyzing,
        stage: Some(shared_types::ReviewAnalysisStage::ProcessingFiles),
        files_done: Some(1),
        files_total: Some(2),
        stacks_done: None,
        stacks_total: None,
        stacks_persisted: Some(0),
    };
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |sink, _| async move {
                sink.update(expected)?;
                work_gate.notified().await;
                Ok(())
            },
        )
        .unwrap();
    let path = workspace_runtime::review_progress::socket_path(directory.path());
    let server_queue = Arc::clone(&queue);
    let server =
        tokio::spawn(
            async move { workspace_runtime::review_progress::serve(path, server_queue).await },
        );
    let actual = tokio::time::timeout(TEST_DEADLINE, async {
        loop {
            match workspace_runtime::review_progress::query(directory.path(), "review", "head")
                .await
            {
                Ok(Some(progress)) => break progress,
                Ok(None) => tokio::task::yield_now().await,
                Err(error) => panic!("progress source failed: {error}"),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(actual, expected);
    assert!(
        workspace_runtime::review_progress::query(directory.path(), "review", "other")
            .await
            .unwrap()
            .is_none()
    );
    server.abort();
    gate.notify_one();
    queue.shutdown_and_drain().await.unwrap();
}

const TEST_DEADLINE: Duration = Duration::from_secs(2);
const ORIGINAL_DIGEST: &str = "original-order-rules";
const REPLACEMENT_DIGEST: &str = "replacement-order-rules";
const REVIEW_TEST_ADMISSION_CAPACITY: usize = 1;
const REVIEW_TEST_RECORD_CAPACITY: usize = 4;
const REVIEW_TEST_RESULT_BYTES: usize = 1024;
const REVIEW_TEST_JOB_SEQUENCE: u32 = 1;

#[tokio::test]
async fn cooperative_review_reads_do_not_take_interactive_admission() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: REVIEW_TEST_ADMISSION_CAPACITY,
        records: REVIEW_TEST_RECORD_CAPACITY,
        result_bytes: REVIEW_TEST_RESULT_BYTES,
    })
    .unwrap();
    let queue = ReviewPrecomputeQueue::default();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = std_mpsc::channel();
    let background_scheduler = scheduler.clone();
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, _| async move {
                background_scheduler
                    .run(
                        GitOperationKind::Read,
                        None,
                        Some(
                            workspace_runtime::jobs::named_job("test-scheduler-job")
                                .expect("test job"),
                        ),
                        move |_| {
                            entered.send(()).unwrap();
                            waiting.recv().unwrap();
                            Ok(())
                        },
                    )
                    .await
            },
        )
        .unwrap();
    tokio::time::timeout(TEST_DEADLINE, started).await.unwrap().unwrap();
    tokio::time::timeout(
        TEST_DEADLINE,
        scheduler.run(
            GitOperationKind::Read,
            None,
            Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
            |_| Ok(()),
        ),
    )
    .await
    .expect("interactive read finishes during review precompute")
    .unwrap();
    release.send(()).unwrap();
    queue.shutdown_and_drain().await.unwrap();
    assert!(queue.failure("review", "head").unwrap().is_none());
}

#[tokio::test]
async fn mixed_review_jobs_share_background_bound_and_preserve_interactive_reads() {
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: REVIEW_TEST_ADMISSION_CAPACITY,
        records: REVIEW_TEST_RECORD_CAPACITY,
        result_bytes: REVIEW_TEST_RESULT_BYTES,
    })
    .unwrap();
    let queue = ReviewPrecomputeQueue::default();
    let (first_started, first_entered) = tokio::sync::oneshot::channel();
    let (first_release, first_wait) = tokio::sync::oneshot::channel();
    let first_scheduler = scheduler.clone();
    queue
        .enqueue("first-account".into(), "first-review".into(), "head".into(), async move {
            first_scheduler
                .run_read_async(
                    JobId { query_key: "first-review".into(), sequence: REVIEW_TEST_JOB_SEQUENCE },
                    move |_| async move {
                        first_started.send(()).expect("first start receiver");
                        first_wait.await.expect("first release");
                        Ok(())
                    },
                )
                .await
        })
        .expect("enqueue first");
    tokio::time::timeout(TEST_DEADLINE, first_entered).await.unwrap().unwrap();

    let (second_started, second_entered) = tokio::sync::oneshot::channel();
    let (second_release, second_wait) = tokio::sync::oneshot::channel();
    queue
        .enqueue_with_progress(
            "second-account".into(),
            "second-review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, _| async move {
                second_started.send(()).expect("second start receiver");
                second_wait.await.expect("second release");
                Ok(())
            },
        )
        .expect("enqueue second");
    tokio::time::timeout(TEST_DEADLINE, second_entered).await.unwrap().unwrap();

    let (third_started, mut third_entered) = tokio::sync::oneshot::channel();
    queue
        .enqueue("third-account".into(), "third-review".into(), "head".into(), async move {
            third_started.send(()).expect("third start receiver");
            Ok(())
        })
        .expect("enqueue third");
    tokio::task::yield_now().await;
    assert!(matches!(
        third_entered.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));

    tokio::time::timeout(
        TEST_DEADLINE,
        scheduler.run(
            GitOperationKind::Read,
            None,
            Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
            |_| Ok(()),
        ),
    )
    .await
    .expect("interactive read admitted while background jobs are held")
    .unwrap();

    second_release.send(()).expect("release second");
    tokio::time::timeout(TEST_DEADLINE, third_entered).await.unwrap().unwrap();
    first_release.send(()).expect("release first");
    queue.shutdown_and_drain().await.unwrap();
}

#[test]
fn synchronous_enqueue_without_runtime_returns_typed_error_without_mutating_queue() {
    let queue = ReviewPrecomputeQueue::default();
    let error = queue
        .enqueue("account".into(), "review".into(), "head".into(), async { Ok(()) })
        .expect_err("enqueue requires a runtime");
    assert!(matches!(error, shared_errors::Error::ReviewPrecomputeRuntimeUnavailable));
    assert!(queue.progress("review", "head").expect("queue lock remains usable").is_none());

    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    runtime.block_on(async {
        queue
            .enqueue("account".into(), "review".into(), "head".into(), async { Ok(()) })
            .expect("queue accepts work with a runtime");
        queue.shutdown_and_drain().await.expect("drain");
    });
}

#[tokio::test]
async fn sync_then_retry_subscribes_to_one_analysis_and_its_outcome() {
    let queue = ReviewPrecomputeQueue::default();
    let starts = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(Notify::new());
    let first_starts = Arc::clone(&starts);
    let first_gate = Arc::clone(&gate);
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, _| async move {
                first_starts.fetch_add(1, Ordering::SeqCst);
                first_gate.notified().await;
                Ok(())
            },
        )
        .expect("sync enqueues analysis");
    let retry_starts = Arc::clone(&starts);
    let mut subscription = queue
        .enqueue_with_subscription(
            "account".into(),
            "review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, _| async move {
                retry_starts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .expect("retry subscribes to sync job");
    tokio::time::timeout(TEST_DEADLINE, async {
        while starts.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("analysis starts");
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert!(matches!(&*subscription.borrow(), ReviewPrecomputeStatus::Progress(_)));
    gate.notify_one();
    tokio::time::timeout(TEST_DEADLINE, subscription.changed())
        .await
        .expect("job settles")
        .expect("status remains open");
    assert!(matches!(&*subscription.borrow(), ReviewPrecomputeStatus::Finished(Ok(()))));
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    queue.shutdown_and_drain().await.expect("drain");
}

#[test]
fn complete_manifest_with_changed_order_rules_requires_precompute() {
    let matching_digest = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let changed_digest = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let head = "cccccccccccccccccccccccccccccccccccccccc";
    let manifest = ReviewAnalysisManifest {
        schema_version: shared_types::REVIEW_ANALYSIS_SCHEMA_VERSION.to_owned(),
        generation: "generation".to_owned(),
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account".to_owned(),
            provider_repository_id: "repository".to_owned(),
            pull_request_id: "review".to_owned(),
            base_oid: "dddddddddddddddddddddddddddddddddddddddd".to_owned(),
            head_oid: head.to_owned(),
        },
        intent: "Review".to_owned(),
        summary: "Review files".to_owned(),
        confidence: None,
        order_rule_version: shared_types::REVIEW_ORDER_RULE_TABLE_VERSION,
        order_rule_digest: matching_digest.to_owned(),
        relations_truncated: false,
        stack_ids: vec!["stack-0001".to_owned()],
        stack_summaries: Vec::new(),
        file_ids: vec!["file".to_owned()],
        file_tree_stack_ids: vec!["stack-0001".to_owned()],
        pending_stack_ids: Vec::new(),
        complete: true,
    };
    assert!(precompute_manifest_current(&manifest, head, matching_digest));
    assert!(!precompute_manifest_current(&manifest, head, changed_digest));
    assert!(!precompute_manifest_current(
        &manifest,
        "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        matching_digest
    ));
    assert!(!precompute_manifest_current(
        &ReviewAnalysisManifest { complete: false, ..manifest },
        head,
        matching_digest,
    ));
}

#[tokio::test]
async fn opening_during_running_precompute_attaches_without_starting_another_job() {
    let queue = ReviewPrecomputeQueue::default();
    let (started, mut received) = mpsc::unbounded_channel();
    let release = Arc::new(Notify::new());
    let wait = Arc::clone(&release);
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, cancellation| async move {
                started.send(()).expect("running job starts");
                wait.notified().await;
                cancellation.checkpoint()
            },
        )
        .expect("admit precompute");
    tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("precompute starts");
    let second_starts = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&second_starts);
    enqueue_missing_review_precompute(
        &queue,
        "account".into(),
        "review".into(),
        "head".into(),
        ORIGINAL_DIGEST.into(),
        move |_, _| async move {
            observed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    )
    .expect("attach to active job");
    tokio::task::yield_now().await;
    assert_eq!(second_starts.load(Ordering::SeqCst), 0);
    assert!(queue.progress("review", "head").expect("active progress").is_some());
    queue.cancel("review").expect("cancel running job");
    release.notify_one();
    queue.shutdown_and_drain().await.expect("drain");
}

#[tokio::test]
async fn opening_after_cancellation_enqueues_exactly_one_replacement() {
    let queue = ReviewPrecomputeQueue::default();
    queue
        .enqueue("account".into(), "review".into(), "head".into(), std::future::pending())
        .expect("admit original job");
    assert!(queue.progress("review", "head").expect("opening observes running job").is_some());
    queue.cancel("review").expect("cancel original job");
    let starts = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(Notify::new());
    for _ in 0..2 {
        let observed = Arc::clone(&starts);
        let wait = Arc::clone(&release);
        enqueue_missing_review_precompute(
            &queue,
            "account".into(),
            "review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, _| async move {
                observed.fetch_add(1, Ordering::SeqCst);
                wait.notified().await;
                Ok(())
            },
        )
        .expect("enqueue missing manifest");
    }
    tokio::time::timeout(TEST_DEADLINE, async {
        while starts.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("replacement starts");
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    release.notify_one();
    queue.shutdown_and_drain().await.expect("drain");
}

#[tokio::test]
async fn precompute_scheduling_failure_reaches_the_sync_caller() {
    let summary = PrSyncSummary::Synced {
        pages_walked: 1,
        status: PrSyncStatus::Complete,
        provider_account_id: "account".into(),
        team_membership: PrTeamMembershipStatus::Refreshed { teams: 0 },
    };
    let failure = shared_errors::Error::SchedulerSaturated {
        queued: REVIEW_PRECOMPUTE_CAPACITY as u32,
        capacity: REVIEW_PRECOMPUTE_CAPACITY as u32,
    };
    let reported = complete_pr_sync_with_precompute(summary, async { Err(failure.clone()) })
        .await
        .expect_err("scheduling failure reaches sync caller");
    assert!(matches!(
        reported,
        shared_errors::Error::SchedulerSaturated { queued, capacity }
            if queued == REVIEW_PRECOMPUTE_CAPACITY as u32
                && capacity == REVIEW_PRECOMPUTE_CAPACITY as u32
    ));
}

#[test]
fn sync_reconciliation_prunes_scoped_failures_and_bounds_retention() {
    let queue = ReviewPrecomputeQueue::default();
    let failure = shared_errors::Error::SchedulerSaturated {
        queued: REVIEW_PRECOMPUTE_CAPACITY as u32,
        capacity: REVIEW_PRECOMPUTE_CAPACITY as u32,
    };
    queue
        .record_failure_for_sync_scope(
            "removed-pr",
            "old-head",
            "account",
            "repository",
            failure.clone(),
        )
        .expect("record stale failure");
    queue
        .record_failure_for_sync_scope(
            "current-pr",
            "current-head",
            "account",
            "repository",
            failure.clone(),
        )
        .expect("record current failure");
    queue
        .record_failure_for_sync_scope(
            "other-pr",
            "other-head",
            "other-account",
            "other-repository",
            failure,
        )
        .expect("record other repository failure");

    let current_rows = HashSet::from([("current-pr".to_owned(), "current-head".to_owned())]);
    assert!(!current_rows.is_empty());
    queue
        .prune_failures_for_sync_scope("account", "repository", &current_rows)
        .expect("prune stale failures");
    assert!(queue.failure("removed-pr", "old-head").expect("stale lookup").is_none());
    assert!(queue.failure("current-pr", "current-head").expect("current lookup").is_some());
    assert!(queue.failure("other-pr", "other-head").expect("other lookup").is_some());

    let bounded_queue = ReviewPrecomputeQueue::default();
    let inserted = (0..REVIEW_PRECOMPUTE_FAILURE_CAPACITY + 8)
        .map(|index| {
            let key = format!("failure-{index}");
            bounded_queue
                .record_failure(
                    &key,
                    "head",
                    shared_errors::Error::SchedulerSaturated {
                        queued: REVIEW_PRECOMPUTE_CAPACITY as u32,
                        capacity: REVIEW_PRECOMPUTE_CAPACITY as u32,
                    },
                )
                .expect("record bounded failure");
            key
        })
        .collect::<Vec<_>>();
    assert!(inserted.len() > REVIEW_PRECOMPUTE_FAILURE_CAPACITY);
    let retained = inserted
        .iter()
        .filter(|key| bounded_queue.failure(key, "head").expect("failure lookup").is_some())
        .count();
    assert_eq!(retained, REVIEW_PRECOMPUTE_FAILURE_CAPACITY);
    let oldest = inserted.first().expect("oldest inserted failure");
    let newest = inserted.last().expect("newest inserted failure");
    assert!(bounded_queue.progress(oldest, "head").expect("old failure lookup").is_none());
    assert_eq!(
        bounded_queue.progress(newest, "head").expect_err("new failure remains visible").code(),
        "review_precompute_failed"
    );
}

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
            0,
            ReviewRepositoryProgress {
                phase: ReviewRepositoryPhase::Analyzing,
                stage: None,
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

#[tokio::test]
async fn head_change_drops_blocked_capture_before_replacement_starts() {
    let queue = ReviewPrecomputeQueue::default();
    let (started, mut received) = mpsc::unbounded_channel();
    let (capture_release, capture_wait) = tokio::sync::oneshot::channel::<()>();
    let old_started = started.clone();
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "old-head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, cancellation| async move {
                cancellation
                    .race(async {
                        old_started.send("capture").expect("capture starts");
                        capture_wait.await.expect("capture released");
                    })
                    .await?;
                Ok(())
            },
        )
        .expect("enqueue old head");
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("capture starts"),
        Some("capture")
    );
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "new-head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, _| async move {
                started.send("new-head").expect("replacement starts");
                Ok(())
            },
        )
        .expect("enqueue new head");
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("new head starts"),
        Some("new-head")
    );
    assert!(capture_release.send(()).is_err(), "blocked capture future was dropped");
    queue.shutdown_and_drain().await.expect("drain");
}

#[tokio::test]
async fn synced_head_change_drops_stalled_capture_and_releases_account_slot() {
    let queue = ReviewPrecomputeQueue::default();
    let (capture_started, mut capture_received) = mpsc::unbounded_channel();
    let (capture_release, capture_wait) = tokio::sync::oneshot::channel::<()>();
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "old-head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, cancellation| async move {
                cancellation
                    .race(async {
                        capture_started.send(()).expect("capture starts");
                        capture_wait.await.expect("capture released");
                    })
                    .await?;
                Ok(())
            },
        )
        .expect("enqueue old head");
    tokio::time::timeout(TEST_DEADLINE, capture_received.recv()).await.expect("capture starts");
    queue.cancel_if_head_differs("review", "new-head").expect("sync cancels old head");
    let (next_started, mut next_received) = mpsc::unbounded_channel();
    queue
        .enqueue_with_progress(
            "account".into(),
            "next-review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, _| async move {
                next_started.send(()).expect("next job starts");
                Ok(())
            },
        )
        .expect("enqueue next review");
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, next_received.recv())
            .await
            .expect("account slot released"),
        Some(())
    );
    assert!(capture_release.send(()).is_err(), "stalled capture was dropped");
    queue.shutdown_and_drain().await.expect("drain");
}

#[tokio::test]
async fn cancelled_blocking_worker_exits_before_replacement_takes_account_slot() {
    let queue = ReviewPrecomputeQueue::default();
    let (started, mut received) = mpsc::unbounded_channel();
    let (worker_cancelled, mut worker_cancelled_received) = mpsc::unbounded_channel();
    let (release_worker, wait_for_release) = std_mpsc::channel();
    let stopped = Arc::new(AtomicUsize::new(0));
    let worker_stopped = Arc::clone(&stopped);
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "old-head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, cancellation| async move {
                tokio::task::spawn_blocking(move || {
                    started.send(()).expect("worker starts");
                    loop {
                        if let Err(error) = cancellation.checkpoint() {
                            worker_cancelled.send(()).expect("cancellation observed");
                            wait_for_release.recv().expect("worker release");
                            worker_stopped.store(1, Ordering::SeqCst);
                            return Err(error);
                        }
                        std::thread::yield_now();
                    }
                })
                .await
                .expect("worker joins")
            },
        )
        .expect("admit old work");
    tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("worker starts");
    let (replacement, mut replacement_started) = mpsc::unbounded_channel();
    let observed = Arc::clone(&stopped);
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "new-head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, _| async move {
                replacement.send(observed.load(Ordering::SeqCst)).expect("replacement starts");
                Ok(())
            },
        )
        .expect("replace old work");
    tokio::time::timeout(TEST_DEADLINE, worker_cancelled_received.recv())
        .await
        .expect("worker observes cancellation");
    let replacement_waited = replacement_started.try_recv().is_err();
    release_worker.send(()).expect("release blocking worker");
    assert!(replacement_waited, "replacement waits for blocking worker");
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, replacement_started.recv())
            .await
            .expect("replacement starts"),
        Some(1)
    );
    queue.shutdown_and_drain().await.expect("drain");
}

#[tokio::test]
async fn changed_order_rules_replace_running_same_head_job() {
    let queue = ReviewPrecomputeQueue::default();
    let (started, mut received) = mpsc::unbounded_channel();
    let old_started = started.clone();
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, cancellation| async move {
                old_started.send("original").expect("original starts");
                loop {
                    cancellation.checkpoint()?;
                    tokio::task::yield_now().await;
                }
            },
        )
        .expect("admit original");
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("original starts"),
        Some("original")
    );
    assert!(queue.has_job("review", "head", ORIGINAL_DIGEST).expect("original key"));
    assert!(!queue.has_job("review", "head", REPLACEMENT_DIGEST).expect("replacement key"));
    let duplicate = started.clone();
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "head".into(),
            ORIGINAL_DIGEST.into(),
            move |_, _| async move {
                duplicate.send("duplicate").expect("duplicate receiver");
                Ok(())
            },
        )
        .expect("identical key is a no-op");
    tokio::task::yield_now().await;
    assert!(received.try_recv().is_err());
    queue
        .enqueue_with_progress(
            "account".into(),
            "review".into(),
            "head".into(),
            REPLACEMENT_DIGEST.into(),
            move |_, _| async move {
                started.send("replacement").expect("replacement receiver");
                Ok(())
            },
        )
        .expect("replace digest");
    assert!(queue.has_job("review", "head", REPLACEMENT_DIGEST).expect("replacement key"));
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("replacement starts"),
        Some("replacement")
    );
    queue.shutdown_and_drain().await.expect("drain");
}

#[tokio::test]
async fn capacity_overflow_waits_for_admitted_work_and_drains_without_failure() {
    let queue = ReviewPrecomputeQueue::default();
    let overflow = 3;
    let count = REVIEW_PRECOMPUTE_CAPACITY + overflow;
    let gate = Arc::new(Semaphore::new(0));
    let (started, mut received) = mpsc::unbounded_channel();
    for number in 0..count {
        let permit = Arc::clone(&gate);
        let sender = started.clone();
        queue
            .enqueue("account".into(), format!("review-{number}"), "head".into(), async move {
                sender.send(number).expect("start receiver");
                permit.acquire().await.expect("release permit").forget();
                Ok(())
            })
            .expect("enqueue work and backlog");
    }
    for number in 0..count {
        assert!(
            queue.progress(&format!("review-{number}"), "head").expect("queued progress").is_some()
        );
        assert!(
            queue.failure(&format!("review-{number}"), "head").expect("failure lookup").is_none()
        );
    }
    for number in 0..count {
        assert_eq!(
            tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("job starts"),
            Some(number)
        );
        gate.add_permits(1);
    }
    queue.shutdown_and_drain().await.expect("drain");
    for number in 0..count {
        assert!(
            queue
                .failure(&format!("review-{number}"), "head")
                .expect("settled failure lookup")
                .is_none()
        );
    }
}

#[tokio::test]
async fn cancelling_an_admitted_job_promotes_the_oldest_backlog_job() {
    let queue = ReviewPrecomputeQueue::default();
    for number in 0..REVIEW_PRECOMPUTE_CAPACITY {
        queue
            .enqueue(
                "account".into(),
                format!("review-{number}"),
                "head".into(),
                std::future::pending(),
            )
            .expect("fill admitted capacity");
    }
    let (started, mut received) = mpsc::unbounded_channel();
    queue
        .enqueue("other".into(), "overflow".into(), "head".into(), async move {
            started.send(()).expect("overflow receiver");
            Ok(())
        })
        .expect("backlog overflow");
    assert!(received.try_recv().is_err());
    queue.cancel("review-1").expect("release admitted slot");
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("promoted start"),
        Some(())
    );
    assert!(queue.failure("overflow", "head").expect("overflow failure lookup").is_none());
    queue.cancel_account("account").expect("cancel remaining work");
    queue.shutdown_and_drain().await.expect("drain");
}

#[tokio::test]
async fn total_capacity_rejects_distinct_jobs_beyond_backlog_and_running_limit() {
    let queue = ReviewPrecomputeQueue::default();
    let gate = Arc::new(Semaphore::new(0));
    let (started, mut received) = mpsc::unbounded_channel();
    for number in 0..REVIEW_PRECOMPUTE_TOTAL_CAPACITY {
        let permit = Arc::clone(&gate);
        let sender = started.clone();
        queue
            .enqueue(
                format!("account-{number}"),
                format!("review-{number}"),
                "head".into(),
                async move {
                    sender.send(number).expect("start receiver");
                    permit.acquire().await.expect("semaphore remains open").forget();
                    Ok(())
                },
            )
            .expect("enqueue within total capacity");
    }
    let mut running = Vec::with_capacity(REVIEW_PRECOMPUTE_RUNNING_CAPACITY);
    for _ in 0..REVIEW_PRECOMPUTE_RUNNING_CAPACITY {
        running.push(
            tokio::time::timeout(TEST_DEADLINE, received.recv())
                .await
                .expect("bounded running start")
                .expect("running job sends its number"),
        );
    }
    running.sort_unstable();
    assert_eq!(running, (0..REVIEW_PRECOMPUTE_RUNNING_CAPACITY).collect::<Vec<_>>());
    assert!(received.try_recv().is_err());
    let admitted = (0..REVIEW_PRECOMPUTE_TOTAL_CAPACITY)
        .filter(|number| {
            queue
                .progress(&format!("review-{number}"), "head")
                .expect("admitted job progress")
                .is_some()
        })
        .count();
    assert_eq!(admitted, REVIEW_PRECOMPUTE_TOTAL_CAPACITY);
    let error = queue
        .enqueue("account".into(), "overflow".into(), "head".into(), std::future::pending())
        .expect_err("reject beyond total capacity");
    let shared_errors::Error::ReviewPrecomputeCapacityBusy { capacity } = error else {
        panic!("unexpected capacity error");
    };
    assert_eq!(capacity, REVIEW_PRECOMPUTE_TOTAL_CAPACITY as u32);
    assert!(queue.progress("overflow", "head").expect("rejected job has no progress").is_none());
    gate.add_permits(REVIEW_PRECOMPUTE_TOTAL_CAPACITY);
    tokio::time::timeout(TEST_DEADLINE, queue.shutdown_and_drain())
        .await
        .expect("bounded drain")
        .expect("drain");
}

#[tokio::test]
async fn failed_job_keeps_the_original_error_for_the_same_head() {
    let queue = ReviewPrecomputeQueue::default();
    let reason = "authoritative diff was unavailable";
    queue
        .enqueue("account".into(), "review".into(), "head".into(), async move {
            Err(shared_errors::Error::Validation { reason: reason.into() })
        })
        .expect("enqueue");
    let error = tokio::time::timeout(TEST_DEADLINE, async {
        loop {
            if let Some(error) = queue.failure("review", "head").expect("failure state") {
                break error;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("job should settle");
    assert!(matches!(&error, shared_errors::Error::ReviewPrecomputeFailed { .. }));
    assert!(error.to_string().contains(reason));
    assert!(queue.progress("review", "head").is_err());
    queue.cancel_if_head_differs("review", "next").expect("move head");
    assert!(queue.failure("review", "head").expect("old failure cleared").is_none());
}

#[tokio::test]
async fn failed_current_revision_rejects_poll_admission_until_explicit_retry() {
    const FAILURE: &str = "precompute failure";
    const EXPECTED_EXECUTIONS: usize = 1;
    let fixture = ReviewSyncFixture::new(PullRequestState::Open).await;
    let queue = ReviewPrecomputeQueue::default();
    let executions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let first = Arc::clone(&executions);
    queue
        .enqueue_current_with_progress(
            &fixture.store,
            fixture.scope.provider_account_id.clone(),
            fixture.key.clone(),
            fixture.scope.head_oid.clone(),
            fixture.digest.clone(),
            move |_, _| async move {
                first.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err(shared_errors::Error::Validation { reason: FAILURE.to_owned() })
            },
        )
        .await
        .expect("initial precompute admitted");
    tokio::time::timeout(TEST_DEADLINE, async {
        loop {
            if queue
                .failure(&fixture.key, &fixture.scope.head_oid)
                .expect("failure state")
                .is_some()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("failure settles");
    let second = Arc::clone(&executions);
    let error = queue
        .enqueue_current_if_not_failed_with_progress(
            &fixture.store,
            fixture.scope.provider_account_id.clone(),
            fixture.key.clone(),
            fixture.scope.head_oid.clone(),
            fixture.digest.clone(),
            move |_, _| async move {
                second.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .expect_err("poll cannot replace failed revision");
    assert!(matches!(error, shared_errors::Error::ReviewPrecomputeFailed { .. }));
    assert_eq!(executions.load(std::sync::atomic::Ordering::SeqCst), EXPECTED_EXECUTIONS);
    assert!(
        queue.failure(&fixture.key, &fixture.scope.head_oid).expect("failure retained").is_some()
    );
    queue
        .enqueue_current_with_subscription(
            &fixture.store,
            fixture.scope.provider_account_id.clone(),
            fixture.key.clone(),
            fixture.scope.head_oid.clone(),
            fixture.digest,
            |_, _| async { Ok(()) },
        )
        .await
        .expect("explicit retry admitted");
    assert!(
        queue.failure(&fixture.key, &fixture.scope.head_oid).expect("failure cleared").is_none()
    );
    queue.shutdown_and_drain().await.expect("retry drains");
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
async fn disconnect_cancels_queued_and_running_work_only_for_that_account() {
    let queue = ReviewPrecomputeQueue::default();
    let (started, mut received) = mpsc::unbounded_channel();
    let first = started.clone();
    queue
        .enqueue("one".into(), "running".into(), "head".into(), async move {
            first.send("running").expect("receiver");
            std::future::pending().await
        })
        .expect("running admission");
    assert_eq!(
        tokio::time::timeout(TEST_DEADLINE, received.recv()).await.expect("start"),
        Some("running")
    );
    queue
        .enqueue("one".into(), "queued".into(), "head".into(), async move {
            started.send("queued").expect("receiver");
            Ok(())
        })
        .expect("queued admission");
    queue
        .enqueue("two".into(), "other".into(), "head".into(), std::future::pending())
        .expect("other account admission");
    queue.cancel_account("one").expect("cancel account");
    assert!(queue.progress("running", "head").expect("running cancelled").is_none());
    assert!(queue.progress("queued", "head").expect("queued cancelled").is_none());
    assert!(queue.progress("other", "head").expect("other account remains").is_some());
    queue.cancel_account("two").expect("cancel other account");
    queue.shutdown_and_drain().await.expect("running worker drains");
    assert!(received.try_recv().is_err());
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

#[tokio::test]
async fn concurrent_shutdown_drains_all_wake_when_running_jobs_finish() {
    let queue = ReviewPrecomputeQueue::default();
    let (started, mut received) = mpsc::unbounded_channel();
    let (release, wait) = tokio::sync::oneshot::channel::<()>();
    queue
        .enqueue("one".into(), "review".into(), "head".into(), async move {
            started.send(()).expect("running review starts");
            wait.await.expect("release running review");
            Ok(())
        })
        .expect("admit running review");
    tokio::time::timeout(TEST_DEADLINE, received.recv())
        .await
        .expect("running review starts before drains");

    let first_drain = queue.shutdown_and_drain();
    let second_drain = queue.shutdown_and_drain();
    tokio::pin!(first_drain);
    tokio::pin!(second_drain);
    std::future::poll_fn(|context| {
        assert!(first_drain.as_mut().poll(context).is_pending());
        assert!(second_drain.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    release.send(()).expect("release running review");

    tokio::time::timeout(TEST_DEADLINE, async {
        let (first_result, second_result) = tokio::join!(first_drain, second_drain);
        first_result.expect("first drain completes");
        second_result.expect("second drain completes");
    })
    .await
    .expect("all concurrent drains complete");
}

const REVIEW_HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REVIEW_BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REVIEW_CAPTURE_DIGEST: &str =
    "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const STALE_REVIEW_HEAD_OID: &str = "cccccccccccccccccccccccccccccccccccccccc";
const REVIEW_REMOTE_ID: &str = "fixture-repository";
const REVIEW_PULL_REQUEST_NUMBER: i32 = 1;
const REVIEW_FETCHED_AT: i64 = 1;
const EXPECTED_REVIEW_ROWS: usize = 1;

struct ReviewSyncFixture {
    _directory: tempfile::TempDir,
    store: SqlStore,
    scope: PullRequestSyncScope,
    repository: ProviderRepository,
    key: String,
    digest: String,
}

impl ReviewSyncFixture {
    async fn new(state: PullRequestState) -> Self {
        let directory = tempfile::tempdir().expect("temporary review store");
        let store = store::open_app_sql_store(directory.path()).expect("open review store");
        let account_id = RecordId::generate().expect("account id");
        let repository_id = RecordId::generate().expect("repository id");
        let pull_request_id = RecordId::generate().expect("pull request id");
        store
            .upsert_provider_account(ProviderAccountRecord {
                id: account_id.clone(),
                provider_kind: StoredProviderKind::GitHub,
                deployment: StoredDeployment::Cloud,
                host: ProviderHost::parse("github.com").expect("provider host"),
                origin: "https://github.com:443".to_owned(),
                remote_account_id: "fixture-account".to_owned(),
                credential_reference: CredentialReference::parse("keychain:fixture")
                    .expect("credential reference"),
                login: Some("fixture".to_owned()),
            })
            .await
            .expect("store account");
        store
            .upsert_provider_repository(ProviderRepositoryRecord {
                id: repository_id.clone(),
                provider_account_id: account_id.clone(),
                remote_repository_id: REVIEW_REMOTE_ID.to_owned(),
                display_name: "fixture/repository".to_owned(),
                full_path: "fixture/repository".to_owned(),
            })
            .await
            .expect("store repository");
        store
            .upsert_pull_request(PullRequestRecord {
                id: pull_request_id.clone(),
                provider_repository_id: repository_id.clone(),
                remote_pull_request_id: "fixture-pr".to_owned(),
                number: REVIEW_PULL_REQUEST_NUMBER,
                title: "fixture review".to_owned(),
                state,
                head_oid: CommitOid::parse(REVIEW_HEAD_OID).expect("review head"),
                fetched_at: REVIEW_FETCHED_AT,
                base_oid: None,
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: None,
                facts: Default::default(),
                display: Default::default(),
            })
            .await
            .expect("store pull request");
        Self {
            _directory: directory,
            store,
            scope: PullRequestSyncScope {
                provider_account_id: account_id,
                provider_repository_id: repository_id,
            },
            repository: ProviderRepository {
                connection_id: "fixture-connection".to_owned(),
                remote_id: REVIEW_REMOTE_ID.to_owned(),
                full_path: "fixture/repository".to_owned(),
                web_url: "https://github.com/fixture/repository".to_owned(),
                can_write: true,
            },
            key: pull_request_id.as_str().to_owned(),
            digest: ReviewOrderRuleTable::default().digest(),
        }
    }

    async fn assert_one_row(&self, state: PullRequestState) {
        let rows = self
            .store
            .list_pull_requests(self.scope.provider_repository_id.clone())
            .await
            .expect("stored pull request rows");
        assert_eq!(rows.len(), EXPECTED_REVIEW_ROWS);
        assert_eq!(rows[0].state, state);
    }
}

#[tokio::test]
async fn interactive_analysis_finishes_for_closed_and_merged_pull_requests() {
    for state in [PullRequestState::Closed, PullRequestState::Merged] {
        let fixture = ReviewSyncFixture::new(state).await;
        fixture.assert_one_row(state).await;
        let queue = ReviewPrecomputeQueue::default();
        let (finished, received) = tokio::sync::oneshot::channel();
        let mut status = queue
            .enqueue_current_with_subscription(
                &fixture.store,
                fixture.scope.provider_account_id.as_str().to_owned(),
                fixture.key.clone(),
                REVIEW_HEAD_OID.to_owned(),
                fixture.digest.clone(),
                move |_, _| async move {
                    finished.send(()).expect("completion receiver");
                    Ok(())
                },
            )
            .await
            .expect("interactive analysis admitted");
        tokio::time::timeout(TEST_DEADLINE, received)
            .await
            .expect("interactive analysis runs")
            .expect("completion signal");
        tokio::time::timeout(TEST_DEADLINE, async {
            loop {
                if let ReviewPrecomputeStatus::Finished(result) = status.borrow_and_update().clone()
                {
                    break result;
                }
                status.changed().await.expect("status remains open");
            }
        })
        .await
        .expect("interactive analysis settles")
        .expect("interactive analysis succeeds");
        queue.shutdown_and_drain().await.expect("drain queue");
    }
}

#[tokio::test]
async fn interactive_closed_pull_request_analysis_publishes_and_reads_back() {
    let fixture = ReviewSyncFixture::new(PullRequestState::Closed).await;
    fixture.assert_one_row(PullRequestState::Closed).await;
    let scope = ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: fixture.scope.provider_account_id.as_str().to_owned(),
        provider_repository_id: fixture.scope.provider_repository_id.as_str().to_owned(),
        pull_request_id: fixture.key.clone(),
        base_oid: REVIEW_BASE_OID.to_owned(),
        head_oid: REVIEW_HEAD_OID.to_owned(),
    };
    let file = ReviewFile {
        id: "closed-file".to_owned(),
        path: "src/closed.rs".to_owned(),
        previous_path: None,
        review_priority: ReviewPriority::Skim,
        change_kind: ReviewChangeKind::Runtime,
        explanation: "Closed review file".to_owned(),
        ranking: ReviewNodeRanking::unmeasured(0, &ReviewOrderRuleTable::default()),
        line_coverage: ReviewFileLineCoverage::Unavailable {
            reason: ReviewLineUnavailableReason::ProviderTooLarge,
        },
        section_tree: None,
    };
    let analysis = ReviewAnalysis {
        schema_version: REVIEW_ANALYSIS_SCHEMA_VERSION.to_owned(),
        order_rule_version: REVIEW_ORDER_RULE_TABLE_VERSION,
        order_rule_digest: fixture.digest.clone(),
        scope: scope.clone(),
        intent: "Review closed pull request".to_owned(),
        summary: "Closed review is available".to_owned(),
        confidence: None,
        relations: Vec::new(),
        relations_truncated: false,
        stacks: vec![ReviewStack {
            id: "closed-stack".to_owned(),
            title: "Closed".to_owned(),
            explanation: "Closed review".to_owned(),
            cohesion: ReviewStackCohesion::PathAffinity { shared_prefix: "src".to_owned() },
            file_ids: vec![file.id.clone()],
        }],
        files: vec![file.clone()],
        file_tree: vec![ReviewStackTree {
            stack_id: "closed-stack".to_owned(),
            tree: ReviewTree { branches: Vec::new() },
        }],
    };
    let inventory = ReviewAnalysisInventory {
        scope: scope.clone(),
        completeness: ReviewInventoryCompleteness::Complete,
        files: vec![ReviewInventoryFile {
            id: file.id.clone(),
            path: file.path.clone(),
            previous_path: None,
            line_coverage: file.line_coverage,
        }],
    };
    let capture = ReviewComparisonCapture {
        target_provider_repository_id: scope.provider_repository_id.clone(),
        target_ref: "main".to_owned(),
        target_tip_oid: REVIEW_BASE_OID.to_owned(),
        head_oid: scope.head_oid.clone(),
        effective_base_oid: scope.base_oid.clone(),
        reconciliation_digest: REVIEW_CAPTURE_DIGEST.to_owned(),
        candidate_metadata: "{}".to_owned(),
        captured_at: REVIEW_FETCHED_AT,
    };
    let selector = ReviewPublicationSelector {
        provider_account_id: scope.provider_account_id.clone(),
        provider_repository_id: scope.provider_repository_id.clone(),
        pull_request_id: scope.pull_request_id.clone(),
    };
    let store = Arc::new(fixture.store);
    let work_store = Arc::clone(&store);
    let queue = ReviewPrecomputeQueue::default();
    let mut status = queue
        .enqueue_current_with_subscription(
            &store,
            scope.provider_account_id.clone(),
            fixture.key,
            scope.head_oid.clone(),
            fixture.digest,
            move |_, cancellation| async move {
                cancellation.checkpoint()?;
                let baseline = work_store.snapshot_review_publication(selector).await?;
                work_store
                    .publish_review_analysis(
                        baseline,
                        analysis,
                        inventory,
                        capture,
                        REVIEW_FETCHED_AT,
                    )
                    .await
            },
        )
        .await
        .expect("interactive closed analysis admitted");
    tokio::time::timeout(TEST_DEADLINE, async {
        loop {
            if let ReviewPrecomputeStatus::Finished(result) = status.borrow_and_update().clone() {
                break result;
            }
            status.changed().await.expect("status remains open");
        }
    })
    .await
    .expect("interactive analysis settles")
    .expect("interactive analysis publishes");
    let current = store
        .current_review_analysis_scope(ReviewPublicationSelector {
            provider_account_id: scope.provider_account_id.clone(),
            provider_repository_id: scope.provider_repository_id.clone(),
            pull_request_id: scope.pull_request_id.clone(),
        })
        .await
        .expect("closed scope lookup");
    assert_eq!(current, Some(scope.clone()));
    let manifest = store
        .get_review_analysis_manifest(scope.clone())
        .await
        .expect("closed manifest lookup")
        .expect("closed manifest exists");
    assert!(manifest.complete);
    assert_eq!(manifest.scope, scope);
    let page = store
        .get_review_analysis_page(manifest.scope, 0)
        .await
        .expect("closed page lookup")
        .expect("closed page exists");
    assert_eq!(page.files.len(), 1);
    assert_eq!(page.files[0].id, file.id);
    queue.shutdown_and_drain().await.expect("drain queue");
}

#[tokio::test]
async fn closed_pull_request_sync_keeps_interactive_analysis_running() {
    let fixture = ReviewSyncFixture::new(PullRequestState::Open).await;
    fixture.assert_one_row(PullRequestState::Open).await;
    let queue = ReviewPrecomputeQueue::default();
    let (started, received) = tokio::sync::oneshot::channel();
    let (release, wait) = tokio::sync::oneshot::channel::<()>();
    let mut status = queue
        .enqueue_current_with_subscription(
            &fixture.store,
            fixture.scope.provider_account_id.as_str().to_owned(),
            fixture.key.clone(),
            REVIEW_HEAD_OID.to_owned(),
            fixture.digest.clone(),
            move |_, cancellation| async move {
                started.send(()).expect("start receiver");
                cancellation.race(wait).await?.expect("release analysis");
                Ok(())
            },
        )
        .await
        .expect("interactive analysis admitted");
    tokio::time::timeout(TEST_DEADLINE, received)
        .await
        .expect("analysis starts")
        .expect("start signal");
    let scheduled = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&scheduled);
    reconcile_review_precomputes(
        &fixture.store,
        &queue,
        &fixture.scope,
        &fixture.repository,
        move |_, _, _| {
            observed.fetch_add(1, Ordering::SeqCst);
            async { Ok(()) }
        },
    )
    .await
    .expect("open sync pass joins interactive job");
    assert_eq!(scheduled.load(Ordering::SeqCst), 0);
    let mut row = fixture
        .store
        .find_pull_request(RecordId::parse(&fixture.key).expect("pull request id"))
        .await
        .expect("read pull request")
        .expect("stored pull request");
    row.state = PullRequestState::Closed;
    fixture.store.upsert_pull_request(row).await.expect("close pull request");
    fixture.assert_one_row(PullRequestState::Closed).await;
    let observed = Arc::clone(&scheduled);
    reconcile_review_precomputes(
        &fixture.store,
        &queue,
        &fixture.scope,
        &fixture.repository,
        move |_, _, _| {
            observed.fetch_add(1, Ordering::SeqCst);
            async { Ok(()) }
        },
    )
    .await
    .expect("closed sync pass");
    assert_eq!(scheduled.load(Ordering::SeqCst), 0);
    assert!(
        queue
            .has_job(&fixture.key, REVIEW_HEAD_OID, &fixture.digest)
            .expect("interactive job retained")
    );
    assert!(matches!(&*status.borrow(), ReviewPrecomputeStatus::Progress(_)));
    release.send(()).expect("release analysis");
    tokio::time::timeout(TEST_DEADLINE, async {
        loop {
            if let ReviewPrecomputeStatus::Finished(result) = status.borrow_and_update().clone() {
                break result;
            }
            status.changed().await.expect("status remains open");
        }
    })
    .await
    .expect("interactive analysis settles")
    .expect("interactive analysis succeeds");
    queue.shutdown_and_drain().await.expect("drain queue");
}

#[tokio::test]
async fn closed_pull_request_sync_skips_new_work_and_cancels_its_own_job() {
    let fixture = ReviewSyncFixture::new(PullRequestState::Closed).await;
    fixture.assert_one_row(PullRequestState::Closed).await;
    let queue = ReviewPrecomputeQueue::default();
    let (started, received) = tokio::sync::oneshot::channel();
    queue
        .enqueue_with_progress_for_sync_scope(
            fixture.scope.provider_account_id.as_str().to_owned(),
            fixture.key.clone(),
            REVIEW_HEAD_OID.to_owned(),
            fixture.digest.clone(),
            (
                fixture.scope.provider_account_id.as_str().to_owned(),
                fixture.scope.provider_repository_id.as_str().to_owned(),
            ),
            move |_, cancellation| async move {
                started.send(()).expect("start receiver");
                cancellation.race(std::future::pending::<()>()).await?;
                Ok(())
            },
        )
        .expect("sync job admitted");
    tokio::time::timeout(TEST_DEADLINE, received)
        .await
        .expect("sync job starts")
        .expect("start signal");
    assert!(
        queue.has_job(&fixture.key, REVIEW_HEAD_OID, &fixture.digest).expect("sync job present")
    );
    let scheduled = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&scheduled);
    reconcile_review_precomputes(
        &fixture.store,
        &queue,
        &fixture.scope,
        &fixture.repository,
        move |_, _, _| {
            observed.fetch_add(1, Ordering::SeqCst);
            async { Ok(()) }
        },
    )
    .await
    .expect("sync pass");
    assert_eq!(scheduled.load(Ordering::SeqCst), 0);
    assert!(
        !queue.has_job(&fixture.key, REVIEW_HEAD_OID, &fixture.digest).expect("sync job cancelled")
    );
    tokio::time::timeout(TEST_DEADLINE, queue.shutdown_and_drain())
        .await
        .expect("cancelled job drains")
        .expect("queue drains");
}

#[tokio::test]
async fn stale_interactive_head_returns_typed_error() {
    let fixture = ReviewSyncFixture::new(PullRequestState::Closed).await;
    fixture.assert_one_row(PullRequestState::Closed).await;
    let queue = ReviewPrecomputeQueue::default();
    let error = queue
        .enqueue_current_with_subscription(
            &fixture.store,
            fixture.scope.provider_account_id.as_str().to_owned(),
            fixture.key.clone(),
            STALE_REVIEW_HEAD_OID.to_owned(),
            fixture.digest.clone(),
            |_, _| async { Ok(()) },
        )
        .await
        .err()
        .expect("stale head rejected");
    assert!(matches!(
        error,
        shared_errors::Error::ReviewAnalysisStale {
            requested_head_oid,
            current_head_oid,
            ..
        } if requested_head_oid == STALE_REVIEW_HEAD_OID && current_head_oid == REVIEW_HEAD_OID
    ));
    assert!(
        !queue.has_job(&fixture.key, REVIEW_HEAD_OID, &fixture.digest).expect("no job admitted")
    );
}
