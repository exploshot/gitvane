use providers::issue_tracker::{
    PREVIEW_CACHE_CAPACITY, PREVIEW_CONNECTION_CAPACITY, PREVIEW_PENDING_CAPACITY, PreviewCache,
    PreviewClock, PreviewFetch, PreviewFetcher, ValidatedTrackerConnection,
};
use shared_errors::Error;
use shared_types::{
    TrackerConnection, TrackerIssueOutcome, TrackerIssuePreview, TrackerProject,
    TrackerUnavailableReason,
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::sync::Semaphore;

#[derive(Default)]
struct Clock(AtomicU64);
impl PreviewClock for Clock {
    fn now(&self) -> Duration {
        Duration::from_secs(self.0.load(Ordering::SeqCst))
    }
}
struct Fetcher {
    connection: ValidatedTrackerConnection,
    calls: AtomicUsize,
    started: Semaphore,
    release: Option<Semaphore>,
    failure: bool,
    panic: bool,
    missing: bool,
}
impl Fetcher {
    fn new(id: &str, blocked: bool) -> Arc<Self> {
        Arc::new(Self {
            connection: ValidatedTrackerConnection::new(&TrackerConnection {
                connection_id: id.into(),
                base_url: "https://tracker.example/".into(),
                label: "Test".into(),
                source: Default::default(),
            })
            .unwrap(),
            calls: AtomicUsize::new(0),
            started: Semaphore::new(0),
            release: blocked.then(|| Semaphore::new(0)),
            failure: false,
            panic: false,
            missing: false,
        })
    }
    async fn wait_started(&self, count: u32) {
        tokio::time::timeout(Duration::from_secs(3), self.started.acquire_many(count))
            .await
            .unwrap()
            .unwrap()
            .forget();
    }
}
impl PreviewFetcher for Fetcher {
    fn connection(&self) -> &ValidatedTrackerConnection {
        &self.connection
    }
    fn fetch<'a>(&'a self, issue_id: &'a str) -> PreviewFetch<'a> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.add_permits(1);
            if let Some(release) = &self.release {
                release.acquire().await.unwrap().forget();
            }
            assert!(!self.panic, "deliberate fetch panic");
            if self.failure {
                return Err(Error::Validation { reason: "fixture validation failure".into() });
            }
            if self.missing {
                return Ok(TrackerIssueOutcome::NotFound {
                    connection_id: self.connection.connection().connection_id.clone(),
                    issue_id: issue_id.to_owned(),
                });
            }
            Ok(found(&self.connection.connection().connection_id, issue_id))
        })
    }
}
fn found(connection_id: &str, issue_id: &str) -> TrackerIssueOutcome {
    TrackerIssueOutcome::Found {
        issue: Box::new(TrackerIssuePreview {
            connection_id: connection_id.into(),
            issue_id: issue_id.into(),
            summary: "Fixture".into(),
            project: TrackerProject { key: "NGG".into(), name: "Project".into(), icon: None },
            issue_type: None,
            state: None,
            state_category: shared_types::TrackerStateCategory::Open,
            priority: None,
            assignees: vec![],
            labels: vec![],
            due_date_millis: None,
            resolved_at_millis: None,
            description_excerpt: None,
            reporter: None,
            created_at_millis: None,
            updated_at_millis: None,
            linked_issues: vec![],
            subtask_progress: None,
            estimate_minutes: None,
            spent_minutes: None,
            comment_count: None,
            latest_comment: None,
            details: None,
        }),
    }
}

#[tokio::test]
async fn concurrent_lookup_deduplicates_and_survives_first_caller_cancellation() {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("one", true);
    let generation = cache.snapshot("one").unwrap();
    let first = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        async move { cache.lookup(fetcher, "NGG-1", generation).await }
    });
    fetcher.wait_started(1).await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    let second = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        async move { cache.lookup(fetcher, "NGG-1", generation).await }
    });
    fetcher.release.as_ref().unwrap().add_permits(1);
    assert_eq!(second.await.unwrap().unwrap(), found("one", "NGG-1"));
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        cache.lookup(fetcher.clone(), "NGG-1", cache.snapshot("one").unwrap()).await.unwrap(),
        found("one", "NGG-1")
    );
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn success_cache_expires_at_five_minutes_and_evicts_least_recent_entry() {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let fetcher = Fetcher::new("one", false);
    let generation = cache.snapshot("one").unwrap();
    cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await.unwrap();
    clock.0.store(299, Ordering::SeqCst);
    cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await.unwrap();
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    clock.0.store(300, Ordering::SeqCst);
    cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await.unwrap();
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 2);
    for index in 2..=PREVIEW_CACHE_CAPACITY {
        cache.lookup(fetcher.clone(), &format!("NGG-{index}"), generation.clone()).await.unwrap();
    }
    cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await.unwrap();
    cache.lookup(fetcher.clone(), "NGG-501", generation.clone()).await.unwrap();
    let before = fetcher.calls.load(Ordering::SeqCst);
    cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await.unwrap();
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), before);
    cache.lookup(fetcher.clone(), "NGG-2", generation).await.unwrap();
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), before + 1);
}

#[tokio::test]
async fn invalidation_fences_waiters_and_late_cache_writes() {
    let cache = PreviewCache::default();
    let old = Fetcher::new("one", true);
    let generation = cache.snapshot("one").unwrap();
    let waiter = tokio::spawn({
        let cache = cache.clone();
        let old = old.clone();
        let generation = generation.clone();
        async move { cache.lookup(old, "NGG-1", generation).await }
    });
    old.wait_started(1).await;
    cache.invalidate_connection("one").unwrap();
    assert!(matches!(
        waiter.await.unwrap().unwrap(),
        TrackerIssueOutcome::Unavailable {
            reason: TrackerUnavailableReason::ConnectionUnavailable,
            ..
        }
    ));
    let fresh = Fetcher::new("one", false);
    let next = cache.snapshot("one").unwrap();
    assert_eq!(
        cache.lookup(fresh.clone(), "NGG-1", next.clone()).await.unwrap(),
        found("one", "NGG-1")
    );
    old.release.as_ref().unwrap().add_permits(1);
    assert!(matches!(
        cache.lookup(old.clone(), "NGG-2", generation).await.unwrap(),
        TrackerIssueOutcome::Unavailable { .. }
    ));
    assert_eq!(old.calls.load(Ordering::SeqCst), 1);
    cache.lookup(fresh.clone(), "NGG-1", next).await.unwrap();
    assert_eq!(fresh.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn distinct_pending_work_is_bounded_and_old_generations_still_count() {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("one", true);
    let generation = cache.snapshot("one").unwrap();
    let mut pending = Vec::new();
    for index in 1..=PREVIEW_PENDING_CAPACITY {
        pending.push(tokio::spawn({
            let cache = cache.clone();
            let fetcher = fetcher.clone();
            let generation = generation.clone();
            async move { cache.lookup(fetcher, &format!("NGG-{index}"), generation).await }
        }));
    }
    fetcher.wait_started(PREVIEW_PENDING_CAPACITY as u32).await;
    assert!(matches!(
        cache.lookup(fetcher.clone(), "NGG-99", generation).await.unwrap(),
        TrackerIssueOutcome::Unavailable {
            reason: TrackerUnavailableReason::RateLimited { .. },
            ..
        }
    ));
    cache.invalidate_connection("one").unwrap();
    let next = cache.snapshot("one").unwrap();
    assert!(matches!(
        cache.lookup(fetcher.clone(), "NGG-99", next).await.unwrap(),
        TrackerIssueOutcome::Unavailable {
            reason: TrackerUnavailableReason::RateLimited { .. },
            ..
        }
    ));
    fetcher.release.as_ref().unwrap().add_permits(PREVIEW_PENDING_CAPACITY);
    for waiter in pending {
        waiter.await.unwrap().unwrap();
    }
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), PREVIEW_PENDING_CAPACITY);
}

#[tokio::test]
async fn typed_errors_and_panics_complete_waiters_without_poisoning_pending_keys() {
    let cache = PreviewCache::default();
    let mut fetcher = Fetcher::new("one", false);
    Arc::get_mut(&mut fetcher).unwrap().failure = true;
    let generation = cache.snapshot("one").unwrap();
    let error = cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await.unwrap_err();
    assert!(
        matches!(error.as_ref(), Error::Validation { reason } if reason == "fixture validation failure")
    );
    let mut crashing = Fetcher::new("one", false);
    Arc::get_mut(&mut crashing).unwrap().panic = true;
    assert!(matches!(
        cache.lookup(crashing, "NGG-1", generation.clone()).await.unwrap_err().as_ref(),
        Error::Ipc { detail } if detail == "issue preview worker panicked"
    ));
    let fresh = Fetcher::new("one", false);
    assert_eq!(cache.lookup(fresh, "NGG-1", generation).await.unwrap(), found("one", "NGG-1"));
}

#[tokio::test]
async fn connection_churn_never_revalidates_evicted_tokens() {
    let cache = PreviewCache::default();
    let old = cache.snapshot("one").unwrap();
    for index in 0..PREVIEW_CONNECTION_CAPACITY {
        cache.snapshot(&format!("connection-{index}")).unwrap();
    }
    let fresh = cache.snapshot("one").unwrap();
    let fetcher = Fetcher::new("one", false);
    assert!(matches!(
        cache.lookup(fetcher.clone(), "NGG-1", old).await.unwrap(),
        TrackerIssueOutcome::Unavailable { .. }
    ));
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 0);
    cache.lookup(fetcher.clone(), "NGG-1", fresh).await.unwrap();
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn generation_cannot_be_used_for_another_connection_and_clock_regression_is_visible() {
    let clock = Arc::new(Clock::default());
    clock.0.store(10, Ordering::SeqCst);
    let cache = PreviewCache::with_clock(clock.clone());
    let first = cache.snapshot("one").unwrap();
    assert!(cache.lookup(Fetcher::new("two", false), "NGG-1", first.clone()).await.is_err());
    cache.lookup(Fetcher::new("one", false), "NGG-1", first.clone()).await.unwrap();
    clock.0.store(9, Ordering::SeqCst);
    assert!(cache.lookup(Fetcher::new("one", false), "NGG-1", first).await.is_err());
}

#[tokio::test]
async fn cache_keys_include_canonical_origin_and_do_not_cache_not_found() {
    let cache = PreviewCache::default();
    let first = Fetcher::new("one", false);
    let mut other_origin = Fetcher::new("one", false);
    Arc::get_mut(&mut other_origin).unwrap().connection =
        ValidatedTrackerConnection::new(&TrackerConnection {
            connection_id: "one".into(),
            base_url: "https://other.example/context/".into(),
            label: "Other".into(),
            source: Default::default(),
        })
        .unwrap();
    let generation = cache.snapshot("one").unwrap();
    cache.lookup(first.clone(), "NGG-1", generation.clone()).await.unwrap();
    cache.lookup(other_origin.clone(), "NGG-1", generation.clone()).await.unwrap();
    assert_eq!(first.calls.load(Ordering::SeqCst), 1);
    assert_eq!(other_origin.calls.load(Ordering::SeqCst), 1);
    let mut missing = Fetcher::new("one", false);
    Arc::get_mut(&mut missing).unwrap().missing = true;
    for _ in 0..2 {
        assert!(matches!(
            cache.lookup(missing.clone(), "NGG-404", generation.clone()).await.unwrap(),
            TrackerIssueOutcome::NotFound { .. }
        ));
    }
    assert_eq!(missing.calls.load(Ordering::SeqCst), 2);
}
