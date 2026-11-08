use shared_types::repository_insights::{
    HistorySizeReport, LargeHistoryBlob, SIZE_INSIGHT_SCHEMA_VERSION,
};

fn report(snapshot: &str) -> HistorySizeReport {
    HistorySizeReport {
        schema_version: SIZE_INSIGHT_SCHEMA_VERSION,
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
    let database = store::open_in_memory().unwrap();
    let expected = report("old");
    store::put_history_size_report(&database, "repository", &expected).unwrap();
    let cached = store::get_history_size_report(&database, "repository", "old").unwrap().unwrap();
    assert!(!cached.blobs.is_empty());
    assert_eq!(cached, expected);
    assert!(store::get_history_size_report(&database, "repository", "new").unwrap().is_none());
}

#[test]
fn previous_history_size_cache_encoding_is_rebuilt() {
    const PREVIOUS_ENCODING_VERSION: u8 = 1;
    const PREVIOUS_SCHEMA_VERSION: u32 = 1;
    let database = store::open_in_memory().unwrap();
    let mut legacy = serde_json::to_value(report("old")).unwrap();
    legacy["schemaVersion"] = serde_json::json!(PREVIOUS_SCHEMA_VERSION);
    assert!(legacy["blobs"][0].as_object_mut().unwrap().remove("retainedAtHead").is_some());
    let mut bytes = vec![PREVIOUS_ENCODING_VERSION];
    bytes.extend(serde_json::to_vec(&legacy).unwrap());
    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(store::HISTORY_SIZE_CACHE_TABLE).unwrap();
        table.insert("repository", bytes.as_slice()).unwrap();
    }
    write.commit().unwrap();

    assert!(store::get_history_size_report(&database, "repository", "old").unwrap().is_none());
    let rebuilt = report("old");
    store::put_history_size_report(&database, "repository", &rebuilt).unwrap();
    assert_eq!(
        store::get_history_size_report(&database, "repository", "old").unwrap(),
        Some(rebuilt)
    );
}
