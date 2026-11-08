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
