use ngg::dependency_insights_commands::implementation::advisory_corpus_sync_due;
use shared_types::{AdvisoryFreshness, AdvisoryProvenance, AdvisorySourceKind};

const NOW_MILLIS: i64 = 86_400_000;
const MILLIS_PER_HOUR: i64 = 3_600_000;
const CADENCE_HOURS: u32 = 24;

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
        NOW_MILLIS,
        CADENCE_HOURS
    ));
    assert!(!advisory_corpus_sync_due(
        &[provenance(AdvisoryFreshness::Fresh, Some(NOW_MILLIS - MILLIS_PER_HOUR))],
        NOW_MILLIS,
        CADENCE_HOURS
    ));
}
