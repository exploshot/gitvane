use std::sync::Arc;
use std::time::Duration;

use ngg::dependency_insights_commands::implementation::{
    AdvisorySchedulerStatus, advisory_corpus_sync_due, run_advisory_corpus_scheduler_with,
};
use shared_types::{AdvisoryFreshness, AdvisoryProvenance, AdvisorySourceKind};

const NOW_MILLIS: i64 = 86_400_000;
const AFTER_CADENCE_MILLIS: i64 = NOW_MILLIS + 1;
const MILLIS_PER_HOUR: i64 = 3_600_000;
const CADENCE_HOURS: u32 = 24;
const STARTUP_SYNC_TIMEOUT: Duration = Duration::from_secs(10);
const CANCELLATION_TIMEOUT: Duration = Duration::from_secs(1);

fn provenance(freshness: AdvisoryFreshness, fetched_at_millis: Option<i64>) -> AdvisoryProvenance {
    AdvisoryProvenance {
        source: AdvisorySourceKind::OsvBulkExport,
        bundle_revision_sha256: None,
        fetched_at_millis,
        freshness,
    }
}

#[test]
fn advisory_corpus_scheduler_syncs_absent_stale_invalid_and_aged_fresh_but_skips_recent_fresh() {
    assert!(advisory_corpus_sync_due(
        &[provenance(AdvisoryFreshness::Absent, None)],
        NOW_MILLIS,
        CADENCE_HOURS
    ));
    assert!(advisory_corpus_sync_due(
        &[provenance(AdvisoryFreshness::Stale, Some(0))],
        NOW_MILLIS,
        CADENCE_HOURS
    ));
    assert!(advisory_corpus_sync_due(
        &[provenance(AdvisoryFreshness::Invalid, Some(0))],
        NOW_MILLIS,
        CADENCE_HOURS
    ));
    assert!(advisory_corpus_sync_due(
        &[provenance(AdvisoryFreshness::Fresh, Some(0))],
        AFTER_CADENCE_MILLIS,
        CADENCE_HOURS
    ));
    assert!(!advisory_corpus_sync_due(
        &[provenance(AdvisoryFreshness::Fresh, Some(0))],
        NOW_MILLIS,
        CADENCE_HOURS
    ));
    assert!(!advisory_corpus_sync_due(
        &[provenance(AdvisoryFreshness::Fresh, Some(NOW_MILLIS - MILLIS_PER_HOUR))],
        NOW_MILLIS,
        CADENCE_HOURS
    ));
}

#[test]
fn advisory_scheduler_records_the_latest_failure_with_a_generation() {
    let status = AdvisorySchedulerStatus::default();
    let failure = ngg::error::IpcError::not_found("scheduled sync failed");
    let recorded = status.record(&Err(failure)).expect("record scheduler failure");
    let latest = status.latest().expect("read scheduler status").expect("status recorded");
    assert_eq!(recorded.generation, 1);
    assert_eq!(latest.generation, recorded.generation);
    assert_eq!(latest.outcome, None);
    assert_eq!(latest.error.expect("failure recorded").message, "scheduled sync failed");
}

#[tokio::test]
async fn advisory_corpus_scheduler_attempts_a_sync_on_start() {
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let mut attempts = 0;
    tokio::time::timeout(
        STARTUP_SYNC_TIMEOUT,
        run_advisory_corpus_scheduler_with(
            stopped,
            Arc::new(AdvisorySchedulerStatus::default()),
            || {
                attempts += 1;
                let signal = stop.clone();
                async move {
                    signal.send(true).expect("stop scheduler");
                    Ok(None)
                }
            },
        ),
    )
    .await
    .expect("startup sync attempted");
    assert_eq!(attempts, 1);
}

#[tokio::test]
async fn advisory_scheduler_shutdown_cancels_a_pending_download() {
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let (started, pending) = tokio::sync::oneshot::channel();
    let mut started = Some(started);
    let scheduler = tokio::spawn(run_advisory_corpus_scheduler_with(
        stopped,
        Arc::new(AdvisorySchedulerStatus::default()),
        move || {
            let started = started.take();
            async move {
                if let Some(started) = started {
                    let _ = started.send(());
                }
                std::future::pending::<
                    Result<Option<shared_types::AdvisoryCorpusSyncOutcome>, ngg::error::IpcError>,
                >()
                .await
            }
        },
    ));
    tokio::time::timeout(CANCELLATION_TIMEOUT, pending)
        .await
        .expect("download started")
        .expect("start signal");
    stop.send(true).expect("send shutdown signal");
    tokio::time::timeout(CANCELLATION_TIMEOUT, scheduler)
        .await
        .expect("scheduler stopped promptly")
        .expect("scheduler joined");
}
