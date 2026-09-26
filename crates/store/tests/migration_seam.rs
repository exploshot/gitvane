use redb::Database;
use std::path::PathBuf;

fn scratch_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-store-test-{name}-{}.redb", std::process::id()));
    path
}

#[test]
fn open_or_create_initializes_and_reopens_schema_version() {
    let path = scratch_path("init");
    let _ = std::fs::remove_file(&path);

    drop(store::open_or_create(&path).unwrap());
    drop(store::open_or_create(&path).unwrap());

    let _ = std::fs::remove_file(&path);
}

#[test]
fn open_or_create_rejects_newer_schema_version() {
    let path = scratch_path("newer");
    let _ = std::fs::remove_file(&path);

    let database = Database::create(&path).unwrap();
    let write_txn = database.begin_write().unwrap();
    {
        let mut table = write_txn.open_table(store::META_TABLE).unwrap();
        table.insert(store::SCHEMA_VERSION_KEY, store::SCHEMA_VERSION + 1).unwrap();
    }
    write_txn.commit().unwrap();
    drop(database);

    let result = store::open_or_create(&path);

    match result {
        Err(shared_errors::Error::Migration { version_found, version_expected }) => {
            assert_eq!(version_found, store::SCHEMA_VERSION + 1);
            assert_eq!(version_expected, store::SCHEMA_VERSION);
        }
        other => panic!("expected Error::Migration, got {other:?}"),
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn open_or_create_migrates_v1_commit_graph_cache() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("migrate-v1.redb");

    let database = Database::create(&path).unwrap();
    let write_txn = database.begin_write().unwrap();
    {
        let mut meta = write_txn.open_table(store::META_TABLE).unwrap();
        meta.insert(store::SCHEMA_VERSION_KEY, 1).unwrap();
    }
    {
        let mut cache = write_txn.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
        cache.insert(b"legacy-key".as_slice(), b"legacy-value".as_slice()).unwrap();
    }
    write_txn.commit().unwrap();
    drop(database);

    let durable = store::open_for_durable_migration(&path).unwrap();
    let sql = store::open_app_sql_store(path.parent().unwrap()).unwrap();
    store::migrate_legacy_durable_state(&durable, &sql, &path).unwrap();
    drop(sql);
    drop(durable);

    let migrated = store::open_or_create(&path).unwrap();
    let read_txn = migrated.begin_read().unwrap();
    let meta = read_txn.open_table(store::META_TABLE).unwrap();
    let schema_version = meta.get(store::SCHEMA_VERSION_KEY).unwrap().unwrap().value();
    assert_eq!(schema_version, store::SCHEMA_VERSION);
    let cache = read_txn.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
    let legacy_value = cache.get(b"legacy-key".as_slice()).unwrap();
    assert!(legacy_value.is_none());

    drop(legacy_value);
    drop(cache);
    drop(meta);
    drop(read_txn);
    drop(migrated);
    let _ = std::fs::remove_file(&path);
}
