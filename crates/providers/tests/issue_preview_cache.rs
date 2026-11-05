use providers::issue_tracker::{
    PREVIEW_CACHE_CAPACITY, PREVIEW_CACHE_TTL, PREVIEW_CONNECTION_CAPACITY,
    PREVIEW_PENDING_CAPACITY, PreviewBatchFetch, PreviewCache, PreviewClock, PreviewFetch,
    PreviewFetcher, ValidatedTrackerConnection,
};
use shared_errors::Error;
use shared_types::{
    IssueDetails, TrackerConnection, TrackerIssueOutcome, TrackerIssuePreview, TrackerProject,
    TrackerSource, TrackerUnavailableReason,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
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
    failure: bool,
    panic: bool,
    missing: bool,
    sign_in_required: bool,
    batch_missing_id: Option<String>,
    missing_after_first: AtomicBool,
}
impl Fetcher {
    fn new(id: &str, blocked: bool) -> Result<Arc<Self>, Error> {
        Self::new_source(id, blocked, TrackerSource::YouTrack)
    }
    fn new_source(id: &str, blocked: bool, source: TrackerSource) -> Result<Arc<Self>, Error> {
        Ok(Arc::new(Self {
            connection: ValidatedTrackerConnection::new(&TrackerConnection {
                connection_id: id.into(),
                base_url: match source {
                    TrackerSource::YouTrack => "https://tracker.example/".into(),
                    TrackerSource::Jira => "https://fixture.atlassian.net/".into(),
                },
                label: "Test".into(),
                source,
            })?,
            calls: AtomicUsize::new(0),
            started: Semaphore::new(0),
            release: blocked.then(|| Semaphore::new(0)),
            failure: false,
            panic: false,
            missing: false,
            sign_in_required: false,
            batch_missing_id: None,
            missing_after_first: AtomicBool::new(false),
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
        async move { cache.lookup(fetcher, "NGG-1", generation).await }
    });
    fetcher.wait_started(1).await?;
    fetcher.release.as_ref().ok_or("missing release gate")?.add_permits(1);
    assert_eq!(initial.await??, found("stale", "NGG-1"));
    assert!(fetcher.calls.load(Ordering::SeqCst) > 0);
    clock.0.store(300, Ordering::SeqCst);
    let stale = tokio::time::timeout(
        Duration::from_millis(100),
        cache.lookup(fetcher.clone(), "NGG-1", generation),
    )
    .await??;
    assert_eq!(stale, found("stale", "NGG-1"));
    fetcher.wait_started(1).await?;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 2);
    fetcher.release.as_ref().ok_or("missing release gate")?.add_permits(1);
    Ok(())
}

#[tokio::test]
async fn failed_stale_refresh_keeps_preview_and_allows_retry()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    const REFRESH_POLL_INTERVAL: Duration = Duration::from_millis(10);
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let initial = Fetcher::new("stale-retry", false)?;
    let generation = cache.snapshot("stale-retry")?;
    assert_eq!(
        cache.lookup(initial, "NGG-1", generation.clone()).await?,
        found("stale-retry", "NGG-1")
    );
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    let mut failing = Fetcher::new("stale-retry", false)?;
    Arc::get_mut(&mut failing).ok_or("fetcher is shared")?.failure = true;
    assert_eq!(
        cache.lookup(failing.clone(), "NGG-1", generation.clone()).await?,
        found("stale-retry", "NGG-1")
    );
    failing.wait_started(1).await?;
    let healthy = Fetcher::new("stale-retry", false)?;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            assert_eq!(
                cache.lookup(healthy.clone(), "NGG-1", generation.clone()).await?,
                found("stale-retry", "NGG-1")
            );
            if healthy.calls.load(Ordering::SeqCst) > 0 {
                break Ok::<(), Arc<Error>>(());
            }
            tokio::time::sleep(REFRESH_POLL_INTERVAL).await;
        }
    })
    .await??;
    assert_eq!(failing.calls.load(Ordering::SeqCst), 1);
    assert_eq!(healthy.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn awaited_refresh_reports_failure_while_stale_lookup_remains_available()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let initial = Fetcher::new("refresh-error", false)?;
    let generation = cache.snapshot("refresh-error")?;
    assert_eq!(
        cache.lookup(initial, "NGG-1", generation.clone()).await?,
        found("refresh-error", "NGG-1")
    );
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    let mut failing = Fetcher::new("refresh-error", true)?;
    Arc::get_mut(&mut failing).ok_or("fetcher is shared")?.failure = true;
    let refresh = tokio::spawn({
        let cache = cache.clone();
        let failing = failing.clone();
        let generation = generation.clone();
        async move {
            cache
                .lookup_revalidated_with_request(failing, "NGG-1", generation, Some("refresh"))
                .await
        }
    });
    failing.wait_started(1).await?;
    assert_eq!(
        cache.lookup(failing.clone(), "NGG-1", generation.clone()).await?,
        found("refresh-error", "NGG-1")
    );
    failing.release.as_ref().ok_or("missing refresh release")?.add_permits(1);
    let error = refresh.await?.err().ok_or("expected refresh error")?;
    assert!(matches!(
        error.as_ref(),
        Error::Validation { reason } if reason == "fixture validation failure"
    ));
    let healthy = Fetcher::new("refresh-error", false)?;
    assert_eq!(
        cache.lookup_revalidated_with_request(healthy.clone(), "NGG-1", generation, None).await?,
        found("refresh-error", "NGG-1")
    );
    assert_eq!(healthy.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn cancelled_awaited_refresh_reports_cancellation_and_allows_retry()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let generation = cache.snapshot("refresh-cancel")?;
    assert_eq!(
        cache.lookup(Fetcher::new("refresh-cancel", false)?, "NGG-1", generation.clone()).await?,
        found("refresh-cancel", "NGG-1")
    );
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    let blocked = Fetcher::new("refresh-cancel", true)?;
    let refresh = tokio::spawn({
        let cache = cache.clone();
        let blocked = blocked.clone();
        let generation = generation.clone();
        async move {
            cache
                .lookup_revalidated_with_request(blocked, "NGG-1", generation, Some("cancel-me"))
                .await
        }
    });
    blocked.wait_started(1).await?;
    cache.cancel_refresh_request("cancel-me")?;
    let error = refresh.await?.err().ok_or("expected cancellation error")?;
    assert!(matches!(
        error.as_ref(),
        Error::Ipc { detail } if detail == "issue preview refresh was cancelled"
    ));
    assert_eq!(
        cache
            .lookup_with_request(blocked.clone(), "NGG-1", generation.clone(), Some("stale-check"))
            .await?,
        found("refresh-cancel", "NGG-1")
    );
    cache.cancel_refresh_request("stale-check")?;
    let healthy = Fetcher::new("refresh-cancel", false)?;
    assert_eq!(
        cache.lookup_revalidated_with_request(healthy.clone(), "NGG-1", generation, None).await?,
        found("refresh-cancel", "NGG-1")
    );
    assert_eq!(healthy.calls.load(Ordering::SeqCst), 1);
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
        cache.lookup(initial.clone(), "NGG-1", generation.clone()).await?,
        found("sign-in-stale", "NGG-1")
    );
    assert_eq!(initial.calls.load(Ordering::SeqCst), 1);
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    let mut unauthorized = Fetcher::new("sign-in-stale", false)?;
    Arc::get_mut(&mut unauthorized).ok_or("fetcher is shared")?.sign_in_required = true;
    let sign_in = TrackerIssueOutcome::SignInRequired {
        connection_id: "sign-in-stale".into(),
        issue_id: "NGG-1".into(),
    };
    assert_eq!(
        cache
            .lookup_revalidated_with_request(
                unauthorized.clone(),
                "NGG-1",
                generation.clone(),
                None,
            )
            .await?,
        sign_in
    );
    assert_eq!(unauthorized.calls.load(Ordering::SeqCst), 1);
    assert_eq!(cache.lookup(unauthorized.clone(), "NGG-1", generation).await?, sign_in);
    assert_eq!(unauthorized.calls.load(Ordering::SeqCst), 2);
    Ok(())
}

#[tokio::test]
async fn missing_refresh_evicts_expired_found_preview()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    const REFRESH_POLL_INTERVAL: Duration = Duration::from_millis(10);
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let fetcher = Fetcher::new("removed", false)?;
    let generation = cache.snapshot("removed")?;
    assert_eq!(
        cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?,
        found("removed", "NGG-1")
    );
    fetcher.missing_after_first.store(true, Ordering::SeqCst);
    clock.0.store(300, Ordering::SeqCst);
    assert_eq!(
        cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?,
        found("removed", "NGG-1")
    );
    let refreshed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let TrackerIssueOutcome::NotFound { connection_id, issue_id } =
                cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?
            {
                break Ok::<(String, String), Arc<Error>>((connection_id, issue_id));
            }
            tokio::time::sleep(REFRESH_POLL_INTERVAL).await;
        }
    })
    .await??;
    assert_eq!(refreshed, ("removed".to_owned(), "NGG-1".to_owned()));
    assert!(fetcher.calls.load(Ordering::SeqCst) > 1);
    Ok(())
}

#[tokio::test]
async fn batch_warm_populates_all_requested_previews_with_one_fetch()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new_source("jira", false, TrackerSource::Jira)?;
    let generation = cache.snapshot("jira")?;
    let requested: Vec<String> = (1..=4).map(|number| format!("PC-{number}")).collect();
    let warmed = cache.warm(fetcher.clone(), &requested, generation.clone()).await?;
    assert!(warmed > 1);
    assert_eq!(warmed, requested.len());
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    for issue_id in &requested {
        assert_eq!(
            cache.lookup(fetcher.clone(), issue_id, generation.clone()).await?,
            bulk_found("jira", issue_id)
        );
    }
    assert_eq!(cache.warm(fetcher.clone(), &requested, generation).await?, 0);
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn fresh_read_serves_bulk_preview_without_constructing_a_fetch_request()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let fetcher = Fetcher::new_source("jira-fresh", false, TrackerSource::Jira)?;
    let generation = cache.snapshot("jira-fresh")?;
    let issue_ids: Vec<String> = (1..=3).map(|number| format!("PC-{number}")).collect();
    assert!(issue_ids.len() > 1);
    assert_eq!(cache.warm(fetcher.clone(), &issue_ids, generation.clone()).await?, issue_ids.len());
    for issue_id in &issue_ids {
        assert_eq!(
            cache.lookup_fresh(&fetcher.connection, issue_id, &generation)?,
            Some(bulk_found("jira-fresh", issue_id))
        );
    }
    let other_origin = ValidatedTrackerConnection::new(&TrackerConnection {
        connection_id: "jira-fresh".into(),
        base_url: "https://other.atlassian.net/".into(),
        label: "Other".into(),
        source: TrackerSource::Jira,
    })?;
    assert_eq!(cache.lookup_fresh(&other_origin, &issue_ids[0], &generation)?, None);
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    for issue_id in &issue_ids {
        assert_eq!(cache.lookup_fresh(&fetcher.connection, issue_id, &generation)?, None);
    }
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    cache.invalidate_connection("jira-fresh")?;
    assert_eq!(cache.lookup_fresh(&fetcher.connection, &issue_ids[0], &generation)?, None);
    Ok(())
}

#[tokio::test]
async fn batch_outcomes_keep_request_order_and_report_missing_ids()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let mut fetcher = Fetcher::new_source("batch-results", false, TrackerSource::YouTrack)?;
    Arc::get_mut(&mut fetcher).ok_or("fetcher is shared")?.batch_missing_id = Some("PC-404".into());
    let generation = cache.snapshot("batch-results")?;
    let requested = vec!["PC-2".into(), "PC-404".into(), "PC-1".into()];
    let outcomes = cache.warm_outcomes(fetcher.clone(), &requested, generation.clone()).await?;
    assert!(outcomes.len() > 1);
    assert_eq!(outcomes.len(), requested.len());
    assert_eq!(outcomes[0], bulk_found("batch-results", "PC-2"));
    assert_eq!(
        outcomes[1],
        TrackerIssueOutcome::NotFound {
            connection_id: "batch-results".into(),
            issue_id: "PC-404".into(),
        }
    );
    assert_eq!(outcomes[2], bulk_found("batch-results", "PC-1"));
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        cache.warm_outcomes(fetcher.clone(), &["PC-2".into(), "PC-1".into()], generation).await?,
        vec![bulk_found("batch-results", "PC-2"), bulk_found("batch-results", "PC-1")]
    );
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    Ok(())
}
impl PreviewFetcher for Fetcher {
    fn connection(&self) -> &ValidatedTrackerConnection {
        &self.connection
    }
    fn fetch<'a>(&'a self, issue_id: &'a str) -> PreviewFetch<'a> {
        Box::pin(async move {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.add_permits(1);
            if let Some(release) = &self.release {
                release
                    .acquire()
                    .await
                    .map_err(|_| Error::Validation { reason: "release gate closed".into() })?
                    .forget();
            }
            assert!(!self.panic, "deliberate fetch panic");
            if self.failure {
                return Err(Error::Validation { reason: "fixture validation failure".into() });
            }
            if self.missing || (self.missing_after_first.load(Ordering::SeqCst) && call > 0) {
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
                .filter(|issue_id| self.batch_missing_id.as_ref() != Some(*issue_id))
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
    let requested = vec!["NGG-1".to_owned(), "NGG-2".to_owned()];
    let warm = cache.warm_outcomes(fetcher.clone(), &requested, generation.clone());
    tokio::pin!(warm);
    assert_pending(warm.as_mut()).await;
    fetcher.wait_started(1).await?;
    let first_detail = cache.lookup_detail(fetcher.clone(), "NGG-1", generation.clone());
    tokio::pin!(first_detail);
    assert_pending(first_detail.as_mut()).await;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    fetcher.release.as_ref().ok_or("missing batch release")?.add_permits(1);
    let warmed = warm.await?;
    assert!(warmed.len() > 1);
    assert_eq!(warmed.len(), requested.len());
    assert_pending(first_detail.as_mut()).await;
    fetcher.wait_started(1).await?;
    let second_detail = cache.lookup_detail(fetcher.clone(), "NGG-1", generation.clone());
    tokio::pin!(second_detail);
    assert_pending(second_detail.as_mut()).await;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), WARM_AND_DETAIL_FETCH_COUNT);
    assert_eq!(cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?, warmed[0]);
    assert_eq!(cache.lookup_detail_fresh(&fetcher.connection, "NGG-1", &generation)?, None);
    fetcher.release.as_ref().ok_or("missing detail release")?.add_permits(1);
    assert_eq!(first_detail.await?, found("warm-detail", "NGG-1"));
    assert_eq!(second_detail.await?, found("warm-detail", "NGG-1"));
    assert_eq!(
        cache.lookup_detail_fresh(&fetcher.connection, "NGG-1", &generation)?,
        Some(found("warm-detail", "NGG-1"))
    );
    assert_eq!(
        cache.lookup(fetcher.clone(), "NGG-1", generation).await?,
        found("warm-detail", "NGG-1")
    );
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), WARM_AND_DETAIL_FETCH_COUNT);
    Ok(())
}

#[tokio::test]
async fn failed_detail_after_warm_preserves_preview_without_marking_it_complete()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let mut fetcher = Fetcher::new("failed-detail", false)?;
    Arc::get_mut(&mut fetcher).ok_or("shared fetcher")?.failure = true;
    let generation = cache.snapshot("failed-detail")?;
    let warmed =
        cache.warm_outcomes(fetcher.clone(), &["NGG-1".into()], generation.clone()).await?;
    assert!(!warmed.is_empty());
    assert_eq!(warmed.len(), 1);
    let error = cache
        .lookup_detail(fetcher.clone(), "NGG-1", generation.clone())
        .await
        .err()
        .ok_or("detail accepted incomplete warm result")?;
    assert!(matches!(error.as_ref(), Error::Validation { .. }));
    assert_eq!(cache.lookup_detail_fresh(&fetcher.connection, "NGG-1", &generation)?, None);
    assert_eq!(cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?, warmed[0]);
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), WARM_AND_DETAIL_FETCH_COUNT);
    let healthy = Fetcher::new("failed-detail", false)?;
    assert_eq!(
        cache.lookup_detail(healthy.clone(), "NGG-1", generation).await?,
        found("failed-detail", "NGG-1")
    );
    assert_eq!(healthy.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn concurrent_warms_reserve_each_missing_key_once()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("warm", true)?;
    let generation = cache.snapshot("warm")?;
    let requested = vec!["NGG-1".to_owned(), "NGG-2".to_owned()];
    let first = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        let requested = requested.clone();
        async move { cache.warm(fetcher, &requested, generation).await }
    });
    fetcher.wait_started(1).await?;
    assert_eq!(cache.warm(fetcher.clone(), &requested, generation.clone()).await?, 0);
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    let batch_waiter = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        let requested = requested.clone();
        async move { cache.warm_outcomes(fetcher, &requested, generation).await }
    });
    let lookup = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        async move { cache.lookup(fetcher, "NGG-1", generation).await }
    });
    fetcher.release.as_ref().ok_or("missing batch release")?.add_permits(1);
    let warmed = first.await??;
    assert_eq!(
        batch_waiter.await??,
        vec![bulk_found("warm", "NGG-1"), bulk_found("warm", "NGG-2")]
    );
    assert_eq!(lookup.await??, bulk_found("warm", "NGG-1"));
    assert!(warmed > 1);
    assert_eq!(warmed, requested.len());
    for issue_id in &requested {
        assert_eq!(
            cache
                .lookup(fetcher.clone(), issue_id, generation.clone())
                .await
                .map_err(|error| format!("{error:?}"))?,
            bulk_found("warm", issue_id)
        );
    }
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn batch_waiter_keeps_joined_foreground_fetch_alive_after_hover_cancellation()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("joined", true)?;
    let generation = cache.snapshot("joined")?;
    let foreground = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        async move { cache.lookup(fetcher, "NGG-1", generation).await }
    });
    fetcher.wait_started(1).await?;
    let requested = vec!["NGG-1".into(), "NGG-2".into()];
    let batch = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        let requested = requested.clone();
        async move { cache.warm_outcomes(fetcher, &requested, generation).await }
    });
    fetcher.wait_started(1).await?;
    foreground.abort();
    assert!(foreground.await.err().ok_or("hover was not cancelled")?.is_cancelled());
    fetcher.release.as_ref().ok_or("missing release gate")?.add_permits(requested.len());
    assert_eq!(batch.await??, vec![found("joined", "NGG-1"), bulk_found("joined", "NGG-2")]);
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), requested.len());
    Ok(())
}

#[tokio::test]
async fn cancelled_warm_releases_reserved_keys()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("cancelled", true)?;
    let generation = cache.snapshot("cancelled")?;
    let requested = vec!["NGG-1".to_owned(), "NGG-2".to_owned()];
    let first = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        let requested = requested.clone();
        async move { cache.warm(fetcher, &requested, generation).await }
    });
    fetcher.wait_started(1).await?;
    first.abort();
    assert!(first.await.err().ok_or("warm task was not cancelled")?.is_cancelled());
    let second = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        let requested = requested.clone();
        async move { cache.warm(fetcher, &requested, generation).await }
    });
    fetcher.wait_started(1).await?;
    fetcher.release.as_ref().ok_or("missing batch release")?.add_permits(1);
    let warmed = second.await??;
    assert!(warmed > 1);
    assert_eq!(warmed, requested.len());
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 2);
    Ok(())
}

#[tokio::test]
async fn invalidation_fences_bulk_results_and_frees_reservations()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let old = Fetcher::new("warm-fence", true)?;
    let generation = cache.snapshot("warm-fence")?;
    let requested = vec!["NGG-1".into(), "NGG-2".into()];
    let warm = tokio::spawn({
        let cache = cache.clone();
        let old = old.clone();
        let generation = generation.clone();
        let requested = requested.clone();
        async move { cache.warm_outcomes(old, &requested, generation).await }
    });
    old.wait_started(1).await?;
    cache.invalidate_connection("warm-fence")?;
    let next = cache.snapshot("warm-fence")?;
    let fresh = Fetcher::new("warm-fence", false)?;
    assert_eq!(cache.warm(fresh.clone(), &requested, next.clone()).await?, requested.len());
    old.release.as_ref().ok_or("missing batch release")?.add_permits(1);
    let outcomes = warm.await??;
    assert!(outcomes.len() > 1);
    assert_eq!(outcomes.len(), requested.len());
    for (issue_id, outcome) in requested.iter().zip(outcomes) {
        assert_eq!(
            outcome,
            TrackerIssueOutcome::Unavailable {
                connection_id: "warm-fence".into(),
                issue_id: issue_id.clone(),
                reason: TrackerUnavailableReason::ConnectionUnavailable,
            }
        );
    }
    assert_eq!(old.calls.load(Ordering::SeqCst), 1);
    assert_eq!(fresh.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn cancelled_lookup_releases_its_pending_slot()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("cancelled-lookup", true)?;
    let generation = cache.snapshot("cancelled-lookup")?;
    let first = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        async move { cache.lookup(fetcher, "NGG-1", generation).await }
    });
    fetcher.wait_started(1).await?;
    first.abort();
    assert!(first.await.err().ok_or("lookup task was not cancelled")?.is_cancelled());
    let second = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        async move { cache.lookup(fetcher, "NGG-1", generation).await }
    });
    fetcher.wait_started(1).await?;
    fetcher.release.as_ref().ok_or("missing lookup release")?.add_permits(1);
    assert_eq!(second.await??, found("cancelled-lookup", "NGG-1"));
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 2);
    Ok(())
}

#[tokio::test]
async fn cancelled_lookup_capacity_allows_a_new_lookup()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("cancelled-capacity", true)?;
    let generation = cache.snapshot("cancelled-capacity")?;
    let mut lookups = Vec::new();
    for number in 0..PREVIEW_PENDING_CAPACITY {
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        lookups.push(tokio::spawn(async move {
            cache.lookup(fetcher, &format!("NGG-{}", number + 1), generation).await
        }));
    }
    fetcher.wait_started(u32::try_from(lookups.len())?).await?;
    assert!(fetcher.calls.load(Ordering::SeqCst) > 1);
    for lookup in &lookups {
        lookup.abort();
    }
    for lookup in lookups {
        assert!(lookup.await.err().ok_or("lookup task was not cancelled")?.is_cancelled());
    }
    let next_issue_id = format!("NGG-{}", PREVIEW_PENDING_CAPACITY + 1);
    let next = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let issue_id = next_issue_id.clone();
        async move { cache.lookup(fetcher, &issue_id, generation).await }
    });
    fetcher.wait_started(1).await?;
    fetcher.release.as_ref().ok_or("missing lookup release")?.add_permits(1);
    assert_eq!(next.await??, found("cancelled-capacity", &next_issue_id));
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), PREVIEW_PENDING_CAPACITY + 1);
    Ok(())
}

#[tokio::test]
async fn cancelled_stale_refresh_releases_its_pending_slot()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let initial = Fetcher::new("stale-cancel", false)?;
    let blocked = Fetcher::new("stale-cancel", true)?;
    let generation = cache.snapshot("stale-cancel")?;
    assert_eq!(
        cache.lookup(initial, "NGG-1", generation.clone()).await?,
        found("stale-cancel", "NGG-1")
    );
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    assert_eq!(
        cache
            .lookup_with_request(blocked.clone(), "NGG-1", generation.clone(), Some("stale-first"))
            .await?,
        found("stale-cancel", "NGG-1")
    );
    blocked.wait_started(1).await?;
    cache.cancel_refresh_request("stale-first")?;
    assert_eq!(
        cache
            .lookup_with_request(blocked.clone(), "NGG-1", generation, Some("stale-second"))
            .await?,
        found("stale-cancel", "NGG-1")
    );
    blocked.wait_started(1).await?;
    assert_eq!(blocked.calls.load(Ordering::SeqCst), 2);
    cache.cancel_refresh_request("stale-second")?;
    Ok(())
}

#[tokio::test]
async fn context_cancellation_of_full_stale_capacity_admits_new_lookup()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let initial = Fetcher::new("stale-capacity", false)?;
    let blocked = Fetcher::new("stale-capacity", true)?;
    let generation = cache.snapshot("stale-capacity")?;
    let issue_ids: Vec<String> =
        (1..=PREVIEW_PENDING_CAPACITY).map(|number| format!("NGG-{number}")).collect();
    assert!(issue_ids.len() > 1);
    assert_eq!(issue_ids.len(), PREVIEW_PENDING_CAPACITY);
    for issue_id in &issue_ids {
        assert_eq!(
            cache.lookup(initial.clone(), issue_id, generation.clone()).await?,
            found("stale-capacity", issue_id)
        );
    }
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    let request_ids: Vec<String> =
        issue_ids.iter().map(|issue_id| format!("stale-{issue_id}")).collect();
    assert!(request_ids.len() > 1);
    assert_eq!(request_ids.len(), issue_ids.len());
    for (issue_id, request_id) in issue_ids.iter().zip(&request_ids) {
        assert_eq!(
            cache
                .lookup_with_request(
                    blocked.clone(),
                    issue_id,
                    generation.clone(),
                    Some(request_id)
                )
                .await?,
            found("stale-capacity", issue_id)
        );
    }
    blocked.wait_started(u32::try_from(request_ids.len())?).await?;
    for request_id in &request_ids {
        cache.cancel_refresh_request(request_id)?;
    }
    let next_issue_id = format!("NGG-{}", issue_ids.len() + 1);
    let next = tokio::spawn({
        let cache = cache.clone();
        let blocked = blocked.clone();
        async move { cache.lookup(blocked, &next_issue_id, generation).await }
    });
    blocked.wait_started(1).await?;
    blocked.release.as_ref().ok_or("missing lookup release")?.add_permits(1);
    let result = tokio::time::timeout(Duration::from_secs(3), next).await???;
    assert_eq!(result, found("stale-capacity", &format!("NGG-{}", issue_ids.len() + 1)));
    assert_eq!(blocked.calls.load(Ordering::SeqCst), request_ids.len() + 1);
    Ok(())
}

#[tokio::test]
async fn awaited_refresh_reports_rate_limit_when_background_capacity_is_full()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let initial = Fetcher::new("saturated-refresh", false)?;
    let blocked = Fetcher::new("saturated-refresh", true)?;
    let generation = cache.snapshot("saturated-refresh")?;
    let issue_ids: Vec<String> =
        (1..=PREVIEW_PENDING_CAPACITY + 1).map(|number| format!("NGG-{number}")).collect();
    assert!(issue_ids.len() > 1);
    for issue_id in &issue_ids {
        assert_eq!(
            cache.lookup(initial.clone(), issue_id, generation.clone()).await?,
            found("saturated-refresh", issue_id)
        );
    }
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    let mut request_ids = Vec::new();
    for issue_id in issue_ids.iter().take(PREVIEW_PENDING_CAPACITY) {
        let request_id = format!("refresh-{issue_id}");
        assert_eq!(
            cache
                .lookup_with_request(
                    blocked.clone(),
                    issue_id,
                    generation.clone(),
                    Some(&request_id)
                )
                .await?,
            found("saturated-refresh", issue_id)
        );
        blocked.wait_started(1).await?;
        request_ids.push(request_id);
    }
    let overflow = issue_ids.last().ok_or("missing overflow issue")?;
    assert!(matches!(
        cache
            .lookup_revalidated_with_request(
                blocked.clone(),
                overflow,
                generation.clone(),
                Some("overflow")
            )
            .await?,
        TrackerIssueOutcome::Unavailable {
            reason: TrackerUnavailableReason::RateLimited { .. },
            ..
        }
    ));
    assert_eq!(
        cache.lookup(blocked.clone(), overflow, generation).await?,
        found("saturated-refresh", overflow)
    );
    assert_eq!(blocked.calls.load(Ordering::SeqCst), PREVIEW_PENDING_CAPACITY);
    for request_id in request_ids {
        cache.cancel_refresh_request(&request_id)?;
    }
    Ok(())
}

#[tokio::test]
async fn untracked_stale_refreshes_do_not_limit_new_lookup()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let initial = Fetcher::new("untracked-stale", false)?;
    let blocked = Fetcher::new("untracked-stale", true)?;
    let generation = cache.snapshot("untracked-stale")?;
    let issue_ids: Vec<String> =
        (1..=PREVIEW_PENDING_CAPACITY).map(|number| format!("NGG-{number}")).collect();
    assert!(issue_ids.len() > 1);
    assert_eq!(issue_ids.len(), PREVIEW_PENDING_CAPACITY);
    for issue_id in &issue_ids {
        assert_eq!(
            cache.lookup(initial.clone(), issue_id, generation.clone()).await?,
            found("untracked-stale", issue_id)
        );
    }
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    for issue_id in &issue_ids {
        assert_eq!(
            cache.lookup(blocked.clone(), issue_id, generation.clone()).await?,
            found("untracked-stale", issue_id)
        );
        blocked.wait_started(1).await?;
    }
    assert_eq!(blocked.calls.load(Ordering::SeqCst), issue_ids.len());
    let next_issue_id = format!("NGG-{}", issue_ids.len() + 1);
    let foreground = Fetcher::new("untracked-stale", true)?;
    let next = tokio::spawn({
        let cache = cache.clone();
        let foreground = foreground.clone();
        let issue_id = next_issue_id.clone();
        async move { cache.lookup(foreground, &issue_id, generation).await }
    });
    foreground.wait_started(1).await?;
    foreground.release.as_ref().ok_or("missing lookup release")?.add_permits(1);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), next).await???,
        found("untracked-stale", &next_issue_id)
    );
    assert_eq!(blocked.calls.load(Ordering::SeqCst), issue_ids.len());
    assert_eq!(foreground.calls.load(Ordering::SeqCst), 1);
    Ok(())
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

fn bulk_found(connection_id: &str, issue_id: &str) -> TrackerIssueOutcome {
    match found(connection_id, issue_id) {
        TrackerIssueOutcome::Found { issue } => {
            let mut issue = issue;
            issue.summary = "Bulk fixture".into();
            issue.description_excerpt = Some("Rich preview".into());
            issue.details = Some(IssueDetails {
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
async fn cancelled_lookup_starts_a_new_fetch_and_caches_its_result()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("one", true)?;
    let generation = cache.snapshot("one")?;
    let first = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        let generation = generation.clone();
        async move { cache.lookup(fetcher, "NGG-1", generation).await }
    });
    fetcher.wait_started(1).await?;
    first.abort();
    assert!(first.await.err().ok_or("expected task cancellation")?.is_cancelled());
    let second = tokio::spawn({
        let cache = cache.clone();
        let fetcher = fetcher.clone();
        async move { cache.lookup(fetcher, "NGG-1", generation).await }
    });
    fetcher.wait_started(1).await?;
    fetcher.release.as_ref().ok_or("missing release gate")?.add_permits(1);
    assert_eq!(second.await??, found("one", "NGG-1"));
    // see NGG-1931
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        cache.lookup(fetcher.clone(), "NGG-1", cache.snapshot("one")?).await?,
        found("one", "NGG-1")
    );
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 2);
    Ok(())
}

#[tokio::test]
async fn expired_preview_survives_another_issue_cache_insert()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let initial = Fetcher::new("stale-peer", false)?;
    let generation = cache.snapshot("stale-peer")?;
    assert_eq!(
        cache.lookup(initial.clone(), "NGG-1", generation.clone()).await?,
        found("stale-peer", "NGG-1")
    );
    assert_eq!(initial.calls.load(Ordering::SeqCst), 1);
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    assert_eq!(
        cache.lookup(initial.clone(), "NGG-2", generation.clone()).await?,
        found("stale-peer", "NGG-2")
    );
    assert_eq!(initial.calls.load(Ordering::SeqCst), 2);
    let refreshing = Fetcher::new("stale-peer", true)?;
    let stale = tokio::time::timeout(
        Duration::from_millis(100),
        cache.lookup(refreshing.clone(), "NGG-1", generation),
    )
    .await??;
    assert_eq!(stale, found("stale-peer", "NGG-1"));
    refreshing.wait_started(1).await?;
    assert_eq!(refreshing.calls.load(Ordering::SeqCst), 1);
    refreshing.release.as_ref().ok_or("missing release gate")?.add_permits(1);
    Ok(())
}

#[tokio::test]
async fn refreshing_existing_entry_at_capacity_does_not_evict_another_issue()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let fetcher = Fetcher::new("refresh-capacity", false)?;
    let generation = cache.snapshot("refresh-capacity")?;
    assert_eq!(
        cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?,
        found("refresh-capacity", "NGG-1")
    );
    clock.0.store(1, Ordering::SeqCst);
    for index in 2..=PREVIEW_CACHE_CAPACITY {
        cache.lookup(fetcher.clone(), &format!("NGG-{index}"), generation.clone()).await?;
    }
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), PREVIEW_CACHE_CAPACITY);
    clock.0.store(PREVIEW_CACHE_TTL.as_secs() - 1, Ordering::SeqCst);
    assert_eq!(
        cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?,
        found("refresh-capacity", "NGG-1")
    );
    clock.0.store(PREVIEW_CACHE_TTL.as_secs(), Ordering::SeqCst);
    assert_eq!(
        cache
            .lookup_revalidated_with_request(fetcher.clone(), "NGG-1", generation.clone(), None)
            .await?,
        found("refresh-capacity", "NGG-1")
    );
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), PREVIEW_CACHE_CAPACITY + 1);
    assert_eq!(
        cache.lookup(fetcher.clone(), "NGG-2", generation).await?,
        found("refresh-capacity", "NGG-2")
    );
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), PREVIEW_CACHE_CAPACITY + 1);
    Ok(())
}

#[tokio::test]
async fn success_cache_expires_at_five_minutes_and_evicts_least_recent_entry()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    let cache = PreviewCache::with_clock(clock.clone());
    let fetcher = Fetcher::new("one", false)?;
    let generation = cache.snapshot("one")?;
    cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?;
    clock.0.store(299, Ordering::SeqCst);
    cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    clock.0.store(300, Ordering::SeqCst);
    assert_eq!(
        cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?,
        found("one", "NGG-1")
    );
    fetcher.wait_started(2).await?;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 2);
    for index in 2..=PREVIEW_CACHE_CAPACITY {
        cache.lookup(fetcher.clone(), &format!("NGG-{index}"), generation.clone()).await?;
    }
    cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?;
    cache.lookup(fetcher.clone(), "NGG-501", generation.clone()).await?;
    let before = fetcher.calls.load(Ordering::SeqCst);
    cache.lookup(fetcher.clone(), "NGG-1", generation.clone()).await?;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), before);
    cache.lookup(fetcher.clone(), "NGG-2", generation).await?;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), before + 1);
    Ok(())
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
        async move { cache.lookup(old, "NGG-1", generation).await }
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
    assert_eq!(cache.lookup(fresh.clone(), "NGG-1", next.clone()).await?, found("one", "NGG-1"));
    old.release.as_ref().ok_or("missing release gate")?.add_permits(1);
    assert!(matches!(
        cache.lookup(old.clone(), "NGG-2", generation).await?,
        TrackerIssueOutcome::Unavailable { .. }
    ));
    assert_eq!(old.calls.load(Ordering::SeqCst), 1);
    cache.lookup(fresh.clone(), "NGG-1", next).await?;
    assert_eq!(fresh.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn distinct_pending_work_is_bounded_and_invalidation_frees_capacity()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let fetcher = Fetcher::new("one", true)?;
    let generation = cache.snapshot("one")?;
    let mut pending = Vec::new();
    for index in 1..=PREVIEW_PENDING_CAPACITY {
        pending.push(tokio::spawn({
            let cache = cache.clone();
            let fetcher = fetcher.clone();
            let generation = generation.clone();
            async move { cache.lookup(fetcher, &format!("NGG-{index}"), generation).await }
        }));
    }
    fetcher.wait_started(PREVIEW_PENDING_CAPACITY as u32).await?;
    assert!(matches!(
        cache.lookup(fetcher.clone(), "NGG-99", generation).await?,
        TrackerIssueOutcome::Unavailable {
            reason: TrackerUnavailableReason::RateLimited { .. },
            ..
        }
    ));
    cache.invalidate_connection("one")?;
    let next = cache.snapshot("one")?;
    let fresh = Fetcher::new("one", false)?;
    assert_eq!(cache.lookup(fresh.clone(), "NGG-99", next).await?, found("one", "NGG-99"));
    for waiter in pending {
        assert!(matches!(
            waiter.await??,
            TrackerIssueOutcome::Unavailable {
                reason: TrackerUnavailableReason::ConnectionUnavailable,
                ..
            }
        ));
    }
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), PREVIEW_PENDING_CAPACITY);
    assert_eq!(fresh.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn typed_errors_and_panics_complete_waiters_without_poisoning_pending_keys()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let mut fetcher = Fetcher::new("one", false)?;
    Arc::get_mut(&mut fetcher).ok_or("fetcher is shared")?.failure = true;
    let generation = cache.snapshot("one")?;
    let error = cache
        .lookup(fetcher.clone(), "NGG-1", generation.clone())
        .await
        .err()
        .ok_or("expected preview error")?;
    assert!(
        matches!(error.as_ref(), Error::Validation { reason } if reason == "fixture validation failure")
    );
    let mut crashing = Fetcher::new("one", false)?;
    Arc::get_mut(&mut crashing).ok_or("fetcher is shared")?.panic = true;
    assert!(matches!(
        cache.lookup(crashing, "NGG-1", generation.clone()).await.err().ok_or("expected preview error")?.as_ref(),
        Error::Ipc { detail } if detail == "issue preview worker panicked"
    ));
    let fresh = Fetcher::new("one", false)?;
    assert_eq!(cache.lookup(fresh, "NGG-1", generation).await?, found("one", "NGG-1"));
    Ok(())
}

#[tokio::test]
async fn connection_churn_never_revalidates_evicted_tokens()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let cache = PreviewCache::default();
    let old = cache.snapshot("one")?;
    for index in 0..PREVIEW_CONNECTION_CAPACITY {
        cache.snapshot(&format!("connection-{index}"))?;
    }
    let fresh = cache.snapshot("one")?;
    let fetcher = Fetcher::new("one", false)?;
    assert!(matches!(
        cache.lookup(fetcher.clone(), "NGG-1", old).await?,
        TrackerIssueOutcome::Unavailable { .. }
    ));
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 0);
    cache.lookup(fetcher.clone(), "NGG-1", fresh).await?;
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn generation_cannot_be_used_for_another_connection_and_clock_regression_is_visible()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(Clock::default());
    clock.0.store(10, Ordering::SeqCst);
    let cache = PreviewCache::with_clock(clock.clone());
    let first = cache.snapshot("one")?;
    assert!(cache.lookup(Fetcher::new("two", false)?, "NGG-1", first.clone()).await.is_err());
    cache.lookup(Fetcher::new("one", false)?, "NGG-1", first.clone()).await?;
    clock.0.store(9, Ordering::SeqCst);
    assert!(cache.lookup(Fetcher::new("one", false)?, "NGG-1", first).await.is_err());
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
    cache.lookup(first.clone(), "NGG-1", generation.clone()).await?;
    cache.lookup(other_origin.clone(), "NGG-1", generation.clone()).await?;
    assert_eq!(first.calls.load(Ordering::SeqCst), 1);
    assert_eq!(other_origin.calls.load(Ordering::SeqCst), 1);
    let mut missing = Fetcher::new("one", false)?;
    Arc::get_mut(&mut missing).ok_or("fetcher is shared")?.missing = true;
    for _ in 0..2 {
        assert!(matches!(
            cache.lookup(missing.clone(), "NGG-404", generation.clone()).await?,
            TrackerIssueOutcome::NotFound { .. }
        ));
    }
    assert_eq!(missing.calls.load(Ordering::SeqCst), 2);
    Ok(())
}
