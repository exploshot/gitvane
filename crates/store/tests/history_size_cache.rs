use shared_types::repository_insights::{
    HistorySizeReport, LargeHistoryBlob, SIZE_INSIGHT_SCHEMA_VERSION,
};

fn report(snapshot: &str, schema_version: u32) -> HistorySizeReport {
    HistorySizeReport {
        schema_version,
        snapshot: snapshot.to_owned(),
        blobs: vec![LargeHistoryBlob {
            path: "large.bin".to_owned(),
            oid: "a".repeat(40),
            size_bytes: 8,
            first_commit: "b".repeat(40),
            last_commit: "c".repeat(40),
            at_head: false,
            retained_at_head: false,
        }],
        estimated_reclaimable_bytes: 8,
    }
}

#[test]
fn history_size_cache_returns_only_the_current_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let engine = store::open_cache_engine(directory.path()).unwrap();
    let expected = report("old", SIZE_INSIGHT_SCHEMA_VERSION);
    store::put_history_size_report(&engine, "repository", &expected).unwrap();
    let cached = store::get_history_size_report(&engine, "repository", "old").unwrap().unwrap();
    assert!(!cached.blobs.is_empty());
    assert_eq!(cached, expected);
    assert!(store::get_history_size_report(&engine, "repository", "new").unwrap().is_none());
}

#[test]
fn history_size_cache_ignores_a_previous_schema_version() {
    let directory = tempfile::tempdir().unwrap();
    let engine = store::open_cache_engine(directory.path()).unwrap();
    let previous = report("old", SIZE_INSIGHT_SCHEMA_VERSION - 1);
    store::put_history_size_report(&engine, "repository", &previous).unwrap();
    assert!(store::get_history_size_report(&engine, "repository", "old").unwrap().is_none());
    let current = report("old", SIZE_INSIGHT_SCHEMA_VERSION);
    store::put_history_size_report(&engine, "repository", &current).unwrap();
    assert_eq!(
        store::get_history_size_report(&engine, "repository", "old").unwrap(),
        Some(current)
    );
}
