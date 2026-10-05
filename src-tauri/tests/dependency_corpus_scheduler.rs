use ngg::dependency_insights_commands::implementation::advisory_corpus_sync_due;
use shared_types::{AdvisoryFreshness, AdvisoryProvenance, AdvisorySourceKind};

const NOW_MILLIS: i64 = 86_400_000;
const MILLIS_PER_HOUR: i64 = 3_600_000;
const CADENCE_HOURS: u32 = 24;
const CASE_COUNT: usize = 3;

fn provenance(freshness: AdvisoryFreshness, fetched_at_millis: Option<i64>) -> AdvisoryProvenance {
    AdvisoryProvenance {
        source: AdvisorySourceKind::OsvBulkExport,
        bundle_revision_sha256: None,
        fetched_at_millis,
        freshness,
    }
}

#[test]
fn advisory_corpus_scheduler_syncs_absent_or_stale_and_skips_fresh() {
    let cases = [
        (provenance(AdvisoryFreshness::Absent, None), true),
        (provenance(AdvisoryFreshness::Stale, Some(0)), true),
        (provenance(AdvisoryFreshness::Fresh, Some(NOW_MILLIS - MILLIS_PER_HOUR)), false),
    ];
    assert!(cases.len() >= CASE_COUNT);
    for (state, expected) in cases {
        assert_eq!(advisory_corpus_sync_due(&[state], NOW_MILLIS, CADENCE_HOURS), expected);
    }
}
