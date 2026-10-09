use redb::{Database, ReadableTable, ReadableTableMetadata};
use shared_types::repository_insights::{HistorySizeReport, LargeHistoryBlob};

fn report(snapshot: &str) -> HistorySizeReport {
    HistorySizeReport {
        schema_version: 1,
        snapshot: snapshot.to_owned(),
        blobs: vec![LargeHistoryBlob {
            path: "large.bin".to_owned(),
            oid: "a".repeat(40),
            size_bytes: 8,
            first_commit: "b".repeat(40),
            last_commit: "c".repeat(40),
            at_head: false,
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
fn schema_fourteen_migrates_to_the_rebuildable_size_cache() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.redb");
    let database = Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    write.open_table(store::META_TABLE).unwrap().insert(store::SCHEMA_VERSION_KEY, 14).unwrap();
    write
        .open_table(store::APP_SETTINGS_TABLE)
        .unwrap()
        .insert("sentinel", b"retained".as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let migrated = store::open_or_create(&path).unwrap();
    let read = migrated.begin_read().unwrap();
    let meta = read.open_table(store::META_TABLE).unwrap();
    assert_eq!(
        meta.get(store::SCHEMA_VERSION_KEY).unwrap().unwrap().value(),
        store::SCHEMA_VERSION
    );
    let durable = read.open_table(store::APP_SETTINGS_TABLE).unwrap();
    assert_eq!(durable.get("sentinel").unwrap().unwrap().value(), b"retained");
    let cache = read.open_table(store::HISTORY_SIZE_CACHE_TABLE).unwrap();
    assert_eq!(cache.len().unwrap(), 0);
}
