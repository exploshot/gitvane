use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use store::engine::{
    DEFAULT_COMMIT_LIMITS, DEPENDENCY_INVENTORY, Engine, MigrationBackup, REPOSITORY_SETTINGS,
};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 2;
const STALE_VALUE_FORMAT: u8 = 1;
const STALE_KEY_SUFFIX: [u8; 3] = [1, 2, 3];
const UNRELATED_KEY_SUFFIX: [u8; 3] = [4, 5, 6];
const RECORD_VERSION: u64 = 7;

fn stored(format: u8) -> Vec<u8> {
    [RECORD_VERSION.to_be_bytes().as_slice(), &[format, 0, 0]].concat()
}

#[test]
fn stale_dependency_inventory_records_are_dropped_on_open_and_others_kept() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("engine.redb");
    Engine::open_at(
        &path,
        DEFAULT_COMMIT_LIMITS,
        PREVIOUS_ENGINE_FORMAT,
        &[],
        MigrationBackup::Skip,
    )
    .expect("create previous engine")
    .close()
    .expect("close");
    let stale = [DEPENDENCY_INVENTORY.prefix().bytes, STALE_KEY_SUFFIX.as_slice()].concat();
    let unrelated = [REPOSITORY_SETTINGS.prefix().bytes, UNRELATED_KEY_SUFFIX.as_slice()].concat();
    {
        let database = Database::create(&path).expect("raw open");
        let transaction = database.begin_write().expect("raw write");
        {
            let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
            table.insert(stale.as_slice(), stored(STALE_VALUE_FORMAT).as_slice()).expect("stale");
            table
                .insert(unrelated.as_slice(), stored(STALE_VALUE_FORMAT).as_slice())
                .expect("unrelated");
        }
        transaction.commit().expect("raw commit");
    }

    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

    let database = Database::open(&path).expect("reopen raw");
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    assert!(table.get(stale.as_slice()).expect("get stale").is_none());
    assert!(table.get(unrelated.as_slice()).expect("get unrelated").is_some());
    assert!(table.iter().expect("iter").count() > 1);
}
