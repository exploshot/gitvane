use providers::issue_tracker::{
    PREVIEW_CACHE_TTL, PreviewBatchFetch, PreviewCache, PreviewClock, PreviewFetch, PreviewFetcher,
    ValidatedTrackerConnection,
};
use shared_errors::Error;
use shared_types::{
    IssueDetails, TrackerConnection, TrackerIssueOutcome, TrackerIssuePreview, TrackerProject,
    TrackerSource, TrackerUnavailableReason,
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::sync::Semaphore;

const FETCH_START_TIMEOUT: Duration = Duration::from_secs(3);
const WARM_AND_DETAIL_FETCH_COUNT: usize = 2;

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
    missing: bool,
    sign_in_required: bool,
}

impl Fetcher {
    fn new(id: &str, blocked: bool) -> Result<Arc<Self>, Error> {
        Ok(Arc::new(Self {
            connection: ValidatedTrackerConnection::new(&TrackerConnection {
                connection_id: id.into(),
                base_url: "https://tracker.example/".into(),
                label: "Test".into(),
                source: TrackerSource::YouTrack,
            })?,
            calls: AtomicUsize::new(0),
            started: Semaphore::new(0),
            release: blocked.then(|| Semaphore::new(0)),
            missing: false,
            sign_in_required: false,
        }))
    }
    async fn wait_started(
        &self,
        count: u32,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        let permit =
            tokio::time::timeout(FETCH_START_TIMEOUT, self.started.acquire_many(count)).await??;
        permit.forget();
        Ok(())
    }
}

#[tokio::test]
async fn expired_preview_renders_while_refresh_is_in_flight()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let fetcher = Fetcher::new("stale", true)?;
    let generation = cache.snapshot("stale")?;
    let initial = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        async move { cache.lookup(fetcher, "PROJ-1", generation).await }
    });
    fetcher.wait_started(1).await?;
    fetcher.release.as_ref().ok_or("missing release gate")?.add_permits(1);
    assert_eq!(initial.await??, found("stale", "PROJ-1"));
    assert!(fetcher.calls.load(Ordering::SeqCst) > 0);
    clock.0.store(300, Ordering::SeqCst);
    let stale = tokio::time::timeout(
        Duration::from_millis(100),
        cache.lookup(fetcher.clone(), "PROJ-1", generation),
    )
    .await??;
    assert_eq!(stale, found("stale", "PROJ-1"));
    fetcher.wait_started(1).await?;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 2);
    fetcher.release.as_ref().ok_or("missing release gate")?.add_permits(1);
    Ok(())
}

#[tokio::test]
async fn sign_in_refresh_evicts_expired_found_preview()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let initial = Fetcher::new("sign-in-stale", false)?;
    let generation = cache.snapshot("sign-in-stale")?;
    assert_eq!(
        cache.lookup(initial.clone(), "PROJ-1", generation.clone()).await?,
        found("sign-in-stale", "PROJ-1")
    );
    assert_eq!(initial.calls.load(Ordering::SeqCst), 1);
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    let mut unauthorized = Fetcher::new("sign-in-stale", false)?;
    Arc::get_mut(&mut unauthorized).ok_or("fetcher is shared")?.sign_in_required = true;
    let sign_in = TrackerIssueOutcome::SignInRequired {
        connection_id: "sign-in-stale".into(),
        issue_id: "PROJ-1".into(),
    };
    assert_eq!(
        cache
            .lookup_revalidated_with_request(
                unauthorized.clone(),
                "PROJ-1",
                generation.clone(),
                None,
            )
            .await?,
        sign_in
    );
    assert_eq!(unauthorized.calls.load(Ordering::SeqCst), 1);
    assert_eq!(cache.lookup(unauthorized.clone(), "PROJ-1", generation).await?, sign_in);
    assert_eq!(unauthorized.calls.load(Ordering::SeqCst), 2);
    Ok(())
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
                release
                    .acquire()
                    .await
                    .map_err(|_| Error::Validation { reason: "release gate closed".into() })?
                    .forget();
            }
            if self.missing {
                return Ok(TrackerIssueOutcome::NotFound {
                    connection_id: self.connection.connection().connection_id.clone(),
                    issue_id: issue_id.to_owned(),
                });
            }
            if self.sign_in_required {
                return Ok(TrackerIssueOutcome::SignInRequired {
                    connection_id: self.connection.connection().connection_id.clone(),
                    issue_id: issue_id.to_owned(),
                });
            }
            Ok(found(&self.connection.connection().connection_id, issue_id))
        })
    }
    fn fetch_batch<'a>(&'a self, issue_ids: &'a [String]) -> PreviewBatchFetch<'a> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.add_permits(1);
            if let Some(release) = &self.release {
                release
                    .acquire()
                    .await
                    .map_err(|_| Error::Validation { reason: "batch release closed".into() })?
                    .forget();
            }
            issue_ids
                .iter()
                .map(|issue_id| {
                    match bulk_found(&self.connection.connection().connection_id, issue_id) {
                        TrackerIssueOutcome::Found { issue } => Ok(*issue),
                        _ => Err(Error::Validation { reason: "batch fixture failed".into() }),
                    }
                })
                .collect()
        })
    }
}

async fn assert_pending<F: std::future::Future>(mut future: std::pin::Pin<&mut F>) {
    std::future::poll_fn(|context| {
        assert!(future.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
}

#[tokio::test]
async fn detail_waits_for_inflight_warm_then_coalesces_full_fetch()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("warm-detail", true)?;
    let generation = cache.snapshot("warm-detail")?;
    let requested = vec!["PROJ-1".to_owned(), "PROJ-2".to_owned()];
    let warm = cache.warm_outcomes(fetcher.clone(), &requested, generation.clone());
    tokio::pin!(warm);
    assert_pending(warm.as_mut()).await;
    fetcher.wait_started(1).await?;
    let first_detail = cache.lookup_detail(fetcher.clone(), "PROJ-1", generation.clone());
    tokio::pin!(first_detail);
    assert_pending(first_detail.as_mut()).await;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    fetcher.release.as_ref().ok_or("missing batch release")?.add_permits(1);
    let warmed = warm.await?;
    assert!(warmed.len() > 1);
    assert_eq!(warmed.len(), requested.len());
    assert_pending(first_detail.as_mut()).await;
    fetcher.wait_started(1).await?;
    let second_detail = cache.lookup_detail(fetcher.clone(), "PROJ-1", generation.clone());
    tokio::pin!(second_detail);
    assert_pending(second_detail.as_mut()).await;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), WARM_AND_DETAIL_FETCH_COUNT);
    assert_eq!(cache.lookup(fetcher.clone(), "PROJ-1", generation.clone()).await?, warmed[0]);
    assert_eq!(cache.lookup_detail_fresh(&fetcher.connection, "PROJ-1", &generation)?, None);
    fetcher.release.as_ref().ok_or("missing detail release")?.add_permits(1);
    assert_eq!(first_detail.await?, found("warm-detail", "PROJ-1"));
    assert_eq!(second_detail.await?, found("warm-detail", "PROJ-1"));
    assert_eq!(
        cache.lookup_detail_fresh(&fetcher.connection, "PROJ-1", &generation)?,
        Some(found("warm-detail", "PROJ-1"))
    );
    assert_eq!(
        cache.lookup(fetcher.clone(), "PROJ-1", generation).await?,
        found("warm-detail", "PROJ-1")
    );
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), WARM_AND_DETAIL_FETCH_COUNT);
    Ok(())
}

fn found(connection_id: &str, issue_id: &str) -> TrackerIssueOutcome {
    TrackerIssueOutcome::Found {
        issue: Box::new(TrackerIssuePreview {
            connection_id: connection_id.into(),
            issue_id: issue_id.into(),
            summary: "Fixture".into(),
            project: TrackerProject { key: "PROJ".into(), name: "Project".into(), icon: None },
            issue_type: None,
            state: None,
            state_category: shared_types::TrackerStateCategory::Open,
            priority: None,
            assignees: vec![],
            labels: vec![],
            more_assignees: false,
            more_labels: false,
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

fn bulk_found(connection_id: &str, issue_id: &str) -> TrackerIssueOutcome {
    match found(connection_id, issue_id) {
        TrackerIssueOutcome::Found { issue } => {
            let mut issue = issue;
            issue.summary = "Bulk fixture".into();
            issue.description_excerpt = Some("Rich preview".into());
            issue.details = Some(IssueDetails {
                jira: None,
                description: Some("Rich preview".into()),
                comments: Some(vec![]),
                linked_issues: Some(vec![]),
                linked_pull_requests: None,
                partial: false,
            });
            TrackerIssueOutcome::Found { issue }
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn invalidation_fences_waiters_and_late_cache_writes()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let old = Fetcher::new("one", true)?;
    let generation = cache.snapshot("one")?;
    let waiter = tokio::spawn({
        let cache = cache.clone();
        let old = old.clone();
        let generation = generation.clone();
        async move { cache.lookup(old, "PROJ-1", generation).await }
    });
    old.wait_started(1).await?;
    cache.invalidate_connection("one")?;
    assert!(matches!(
        waiter.await??,
        TrackerIssueOutcome::Unavailable {
            reason: TrackerUnavailableReason::ConnectionUnavailable,
            ..
        }
    ));
    let fresh = Fetcher::new("one", false)?;
    let next = cache.snapshot("one")?;
    assert_eq!(cache.lookup(fresh.clone(), "PROJ-1", next.clone()).await?, found("one", "PROJ-1"));
    old.release.as_ref().ok_or("missing release gate")?.add_permits(1);
    assert!(matches!(
        cache.lookup(old.clone(), "PROJ-2", generation).await?,
        TrackerIssueOutcome::Unavailable { .. }
    ));
    assert_eq!(old.calls.load(Ordering::SeqCst), 1);
    cache.lookup(fresh.clone(), "PROJ-1", next).await?;
    assert_eq!(fresh.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn cache_keys_include_canonical_origin_and_do_not_cache_not_found()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let first = Fetcher::new("one", false)?;
    let mut other_origin = Fetcher::new("one", false)?;
    Arc::get_mut(&mut other_origin).ok_or("fetcher is shared")?.connection =
        ValidatedTrackerConnection::new(&TrackerConnection {
            connection_id: "one".into(),
            base_url: "https://other.example/context/".into(),
            label: "Other".into(),
            source: Default::default(),
        })?;
    let generation = cache.snapshot("one")?;
    cache.lookup(first.clone(), "PROJ-1", generation.clone()).await?;
    cache.lookup(other_origin.clone(), "PROJ-1", generation.clone()).await?;
    assert_eq!(first.calls.load(Ordering::SeqCst), 1);
    assert_eq!(other_origin.calls.load(Ordering::SeqCst), 1);
    let mut missing = Fetcher::new("one", false)?;
    Arc::get_mut(&mut missing).ok_or("fetcher is shared")?.missing = true;
    for _ in 0..2 {
        assert!(matches!(
            cache.lookup(missing.clone(), "PROJ-404", generation.clone()).await?,
            TrackerIssueOutcome::NotFound { .. }
        ));
    }
    assert_eq!(missing.calls.load(Ordering::SeqCst), 2);
    Ok(())
}
