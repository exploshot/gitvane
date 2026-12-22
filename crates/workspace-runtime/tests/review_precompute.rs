use shared_types::{
    REVIEW_ANALYSIS_SCHEMA_VERSION, REVIEW_ORDER_RULE_TABLE_VERSION, ReviewAnalysis,
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewChangeKind, ReviewFile,
    ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewLineUnavailableReason, ReviewNodeRanking, ReviewOrderRuleTable, ReviewPriority,
    ReviewRepositoryPhase, ReviewRepositoryProgress, ReviewStack, ReviewStackCohesion,
    ReviewStackTree, ReviewTree, provider::ProviderKind,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc as std_mpsc;
use std::task::Poll;
use std::time::Duration;
use store::{
    CommitOid, CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestState, PullRequestSyncScope, RecordId, ReviewComparisonCapture,
    ReviewPublicationSelector, SqlStore, StoredDeployment, StoredProviderKind,
};
use tokio::sync::{Notify, mpsc};
use workspace_runtime::review_precompute::{ReviewPrecomputeQueue, ReviewPrecomputeStatus};

const TEST_DEADLINE: Duration = Duration::from_secs(2);
const ORIGINAL_DIGEST: &str = "original-order-rules";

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
}
