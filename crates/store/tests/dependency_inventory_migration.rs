use redb::{Database, ReadableDatabase, TableDefinition};
use store::engine::{
    DEFAULT_COMMIT_LIMITS, DEPENDENCY_INVENTORY, ENGINE_FORMAT, Engine, MigrationBackup,
    REPOSITORY_SETTINGS,
};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const OLDEST_ENGINE_FORMAT: u32 = 2;
const PREVIOUS_ENGINE_FORMAT: u32 = ENGINE_FORMAT - 1;
const STALE_VALUE_FORMAT: u8 = 4;
const STALE_KEY_SUFFIX: [u8; 3] = [1, 2, 3];
const UNRELATED_KEY_SUFFIX: [u8; 3] = [4, 5, 6];
const RECORD_VERSION: u64 = 7;

fn stored(format: u8) -> Vec<u8> {
    [RECORD_VERSION.to_be_bytes().as_slice(), &[format, 0, 0]].concat()
}

fn prefix_population(path: &std::path::Path, prefix: &[u8]) -> usize {
    let database = Database::open(path).expect("raw open");
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    table
        .range(prefix..)
        .expect("range")
        .map(|entry| entry.expect("entry").0.value().to_vec())
        .take_while(|key| key.starts_with(prefix))
        .count()
}

fn raw_value(path: &std::path::Path, key: &[u8]) -> Option<Vec<u8>> {
    let database = Database::open(path).expect("raw open");
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    table.get(key).expect("get").map(|value| value.value().to_vec())
}

#[test]
fn stale_dependency_inventory_records_are_dropped_on_open_from_the_oldest_format() {
    assert_stale_records_dropped(OLDEST_ENGINE_FORMAT);
}

#[test]
fn stale_dependency_inventory_records_are_dropped_on_open_from_the_previous_format() {
    assert_stale_records_dropped(PREVIOUS_ENGINE_FORMAT);
}

fn assert_stale_records_dropped(format: u32) {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("engine.redb");
    Engine::open_at(&path, DEFAULT_COMMIT_LIMITS, format, &[], MigrationBackup::Skip)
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

    assert_eq!(prefix_population(&path, DEPENDENCY_INVENTORY.prefix().bytes), 1);
    let unrelated_before = raw_value(&path, &unrelated);

    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

    assert_eq!(raw_value(&path, &stale), None);
    assert_eq!(prefix_population(&path, DEPENDENCY_INVENTORY.prefix().bytes), 0);
    assert_eq!(raw_value(&path, &unrelated), unrelated_before);
}
