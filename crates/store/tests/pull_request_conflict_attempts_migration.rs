use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use store::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, MigrationBackup, PULL_REQUEST_REFRESH_FACTS, PULL_REQUESTS,
};
use store::{DURABLE_ENGINE_FILE_NAME, SqlStore};

use crate::sql_support::{open_store, scratch, seed_chain, seeded_oid};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const BEFORE_REFRESH_FACTS_FORMAT: u32 = 11;
const BEFORE_CONFLICT_ATTEMPTS_FORMAT: u32 = 15;
const ZERO_ATTEMPTS_BYTES: usize = 1;

type RawRecord = (Vec<u8>, Vec<u8>);

fn records_with_prefix(path: &std::path::Path, prefix: &[u8]) -> Vec<RawRecord> {
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_read().expect("raw read");
    let table = transaction.open_table(RAW_RECORDS).expect("raw table");
    table
        .iter()
        .expect("iterate")
        .map(|entry| entry.expect("entry"))
        .map(|(key, value)| (key.value().to_vec(), value.value().to_vec()))
        .filter(|(key, _)| key.starts_with(prefix))
        .collect()
}

async fn current_store_path() -> (tempfile::TempDir, std::path::PathBuf) {
    let directory = scratch();
    {
        let store: SqlStore = open_store(directory.path());
        seed_chain(&store, &seeded_oid("aa")).await;
    }
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    (directory, path)
}

fn legacy_engine(path: &std::path::Path, format: u32, records: &[RawRecord]) {
    Engine::open_at(path, DEFAULT_COMMIT_LIMITS, format, &[], MigrationBackup::Retain)
        .expect("create legacy engine")
        .close()
        .expect("close");
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_write().expect("raw write");
    {
        let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
        for (key, value) in records {
            table.insert(key.as_slice(), value.as_slice()).expect("raw insert");
        }
    }
    transaction.commit().expect("raw commit");
}

fn without_attempts(records: &[RawRecord]) -> Vec<RawRecord> {
    records
        .iter()
        .map(|(key, value)| (key.clone(), value[..value.len() - ZERO_ATTEMPTS_BYTES].to_vec()))
        .collect()
}

#[tokio::test]
async fn format_fifteen_pull_requests_gain_zero_conflict_attempts() {
    let (current_directory, current_path) = current_store_path().await;
    let current = records_with_prefix(&current_path, PULL_REQUESTS.prefix().bytes);
    assert_eq!(current.len(), 1);
    let directory = scratch();
    let path = directory.path().join("engine.redb");
    legacy_engine(&path, BEFORE_CONFLICT_ATTEMPTS_FORMAT, &without_attempts(&current));

    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

    assert_eq!(records_with_prefix(&path, PULL_REQUESTS.prefix().bytes), current);
    drop(current_directory);
}

#[tokio::test]
async fn format_eleven_pull_requests_backfill_facts_then_gain_attempts() {
    let (current_directory, current_path) = current_store_path().await;
    let current = records_with_prefix(&current_path, PULL_REQUESTS.prefix().bytes);
    let current_facts =
        records_with_prefix(&current_path, PULL_REQUEST_REFRESH_FACTS.prefix().bytes);
    assert_eq!(current.len(), 1);
    assert_eq!(current_facts.len(), 1);
    let directory = scratch();
    let path = directory.path().join("engine.redb");
    legacy_engine(&path, BEFORE_REFRESH_FACTS_FORMAT, &without_attempts(&current));

    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

    assert_eq!(records_with_prefix(&path, PULL_REQUESTS.prefix().bytes), current);
    assert_eq!(
        records_with_prefix(&path, PULL_REQUEST_REFRESH_FACTS.prefix().bytes),
        current_facts
    );
    drop(current_directory);
}
