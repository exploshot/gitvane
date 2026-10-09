use redb::{Database, ReadableTable, TableHandle};

const PREVIOUS_SCHEMA: u32 = 14;

#[test]
fn branch_health_cache_rebuilds_on_tip_change_and_keeps_repositories_isolated() {
    let db = store::open_in_memory().expect("cache");
    assert!(store::get_branch_health_cache(&db, "/one", "base-a").expect("miss").is_none());
    store::put_branch_health_cache(&db, "/one", "base-a", &[(2, 3)]).expect("put");
    assert_eq!(
        store::get_branch_health_cache(&db, "/one", "base-a").expect("hit"),
        Some(vec![(2, 3)])
    );
    assert!(store::get_branch_health_cache(&db, "/one", "base-b").expect("changed tip").is_none());
    assert!(store::get_branch_health_cache(&db, "/two", "base-a").expect("other repo").is_none());
    store::put_branch_health_cache(&db, "/one", "base-b", &[(0, 1)]).expect("rebuild");
    assert_eq!(
        store::get_branch_health_cache(&db, "/one", "base-b").expect("new hit"),
        Some(vec![(0, 1)])
    );
    assert!(store::put_branch_health_cache(&db, "/one", "too-many", &vec![(0, 0); 5_001]).is_err());
}

#[test]
fn v14_cache_migrates_to_branch_health_table() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("database");
    let transaction = db.begin_write().expect("write");
    transaction
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, PREVIOUS_SCHEMA)
        .expect("version");
    transaction.commit().expect("commit");
    drop(db);
    let db = store::open_or_create(&path).expect("migrated cache");
    let transaction = db.begin_read().expect("read");
    let table = transaction.open_table(store::META_TABLE).expect("meta");
    assert_eq!(
        table.get(store::SCHEMA_VERSION_KEY).expect("version").expect("value").value(),
        store::SCHEMA_VERSION
    );
    drop(table);
    drop(transaction);
    store::put_branch_health_cache(&db, "/repo", "tip", &[(1, 2)]).expect("new table");
    assert_eq!(
        store::get_branch_health_cache(&db, "/repo", "tip").expect("load"),
        Some(vec![(1, 2)])
    );
}
