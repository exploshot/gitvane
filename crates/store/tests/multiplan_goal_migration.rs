use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use shared_errors::Error;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, MULTIPLANS, MigrationBackup};
use store::{DURABLE_ENGINE_FILE_NAME, open_app_sql_store, save_multiplan_at_revision};

use crate::multiplan::fixture;
use crate::sql_support::scratch;

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const LEGACY_ENGINE_FORMAT: u32 = 12;
const VERSION_BYTES: usize = 8;
const ABSENT_GOAL_BYTES: usize = 1;
const FOREIGN_VALUE_FORMAT: u8 = 2;
const MALFORMED_PAYLOAD: [u8; 1] = [0xff];

fn current_record() -> (Vec<u8>, Vec<u8>) {
    let directory = scratch();
    {
        let store = open_app_sql_store(directory.path()).expect("store");
        save_multiplan_at_revision(&store, fixture(), None).expect("save");
    }
    let database =
        Database::create(directory.path().join(DURABLE_ENGINE_FILE_NAME)).expect("raw open");
    let transaction = database.begin_read().expect("raw read");
    let table = transaction.open_table(RAW_RECORDS).expect("raw table");
    let prefix = MULTIPLANS.prefix().bytes;
    let (key, value) = table
        .iter()
        .expect("iterate")
        .map(|entry| entry.expect("entry"))
        .map(|(key, value)| (key.value().to_vec(), value.value().to_vec()))
        .find(|(key, _)| key.starts_with(prefix))
        .expect("multiplan record");
    (key, value)
}

fn legacy_engine(path: &std::path::Path, key: &[u8], stored: &[u8]) {
    Engine::open_at(
        path,
        DEFAULT_COMMIT_LIMITS,
        LEGACY_ENGINE_FORMAT,
        &[],
        MigrationBackup::Retain,
    )
    .expect("create legacy engine")
    .close()
    .expect("close");
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_write().expect("raw write");
    {
        let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
        table.insert(key, stored).expect("raw insert");
    }
    transaction.commit().expect("raw commit");
}

fn migrated_record(path: &std::path::Path, key: &[u8]) -> Vec<u8> {
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_read().expect("raw read");
    let table = transaction.open_table(RAW_RECORDS).expect("raw table");
    let value = table.get(key).expect("get").expect("record kept").value().to_vec();
    value
}

#[test]
fn format_twelve_multiplan_records_gain_an_absent_goal() {
    let (key, current) = current_record();
    let legacy = &current[..current.len() - ABSENT_GOAL_BYTES];
    let directory = scratch();
    let path = directory.path().join("engine.redb");
    legacy_engine(&path, &key, legacy);

    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

    assert_eq!(migrated_record(&path, &key), current);
}

#[test]
fn a_multiplan_record_with_a_foreign_value_format_aborts_the_migration() {
    let (key, current) = current_record();
    let mut foreign = current[..current.len() - ABSENT_GOAL_BYTES].to_vec();
    foreign[VERSION_BYTES] = FOREIGN_VALUE_FORMAT;
    let directory = scratch();
    let path = directory.path().join("engine.redb");
    legacy_engine(&path, &key, &foreign);

    let refused = Engine::open(&path, DEFAULT_COMMIT_LIMITS);

    assert!(matches!(refused, Err(Error::Migration { .. })), "{:?}", refused.err());
}

#[test]
fn a_malformed_multiplan_record_aborts_the_migration() {
    let (key, current) = current_record();
    let malformed = [&current[..VERSION_BYTES + 1], MALFORMED_PAYLOAD.as_slice()].concat();
    let directory = scratch();
    let path = directory.path().join("engine.redb");
    legacy_engine(&path, &key, &malformed);

    let refused = Engine::open(&path, DEFAULT_COMMIT_LIMITS);

    assert!(matches!(refused, Err(Error::Store { .. })), "{:?}", refused.err());
}
