use redb::{Database, TableHandle};
use shared_types::FileHistoryEntry;

const V14: u32 = 14;
const EXPECTED_ENTRIES: usize = 1;

#[test]
fn file_inspection_cache_separates_revisions_and_round_trips_history() {
    let db = store::open_in_memory().unwrap();
    let older = store::file_inspection_cache_key("repository", "old", "file.txt", "history");
    let newer = store::file_inspection_cache_key("repository", "new", "file.txt", "history");
    let entry = FileHistoryEntry {
        sha: "old".to_owned(),
        path: "file.txt".to_owned(),
        previous_path: None,
        parent_sha: None,
        summary: "created".to_owned(),
        timestamp: 42,
    };
    store::put_file_inspection_cache(&db, &older, &vec![entry]).unwrap();
    let found: Option<Vec<FileHistoryEntry>> =
        store::get_file_inspection_cache(&db, &older).unwrap();
    assert_eq!(found.as_ref().map(Vec::len), Some(EXPECTED_ENTRIES));
    assert_eq!(found.unwrap()[0].summary, "created");
    let missing: Option<Vec<FileHistoryEntry>> =
        store::get_file_inspection_cache(&db, &newer).unwrap();
    assert!(missing.is_none());
}

#[test]
fn v14_cache_migrates_to_rebuildable_file_inspection_table() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).unwrap();
    let write = db.begin_write().unwrap();
    write.open_table(store::META_TABLE).unwrap().insert(store::SCHEMA_VERSION_KEY, V14).unwrap();
    write.commit().unwrap();
    drop(db);
    let migrated = store::open_or_create(&path).unwrap();
    let read = migrated.begin_read().unwrap();
    let version = read
        .open_table(store::META_TABLE)
        .unwrap()
        .get(store::SCHEMA_VERSION_KEY)
        .unwrap()
        .unwrap()
        .value();
    assert_eq!(version, store::SCHEMA_VERSION);
    read.open_table(store::FILE_INSPECTION_CACHE_TABLE).unwrap();
}
