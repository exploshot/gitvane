use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use shared_errors::Error;
use store::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, MigrationBackup, PULL_REQUEST_REFRESH_FACTS, PULL_REQUESTS,
};
use store::{DURABLE_ENGINE_FILE_NAME, SqlStore};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_REPOSITORY_ID_SEED, open_store, pull_request, scratch, seed_chain,
    seeded_id, seeded_oid,
};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const BEFORE_REFRESH_FACTS_FORMAT: u32 = 11;
const BEFORE_CONFLICT_ATTEMPTS_FORMAT: u32 = 15;
const ZERO_ATTEMPTS_BYTES: usize = 1;
const STORED_ATTEMPTS: u32 = 3;
const STORED_ATTEMPTS_BYTE: u8 = 3;
const FOREIGN_VALUE_FORMAT: u8 = 2;
const LEGACY_VALUE_FORMAT: u32 = 1;
const RECORD_VERSION_BYTES: usize = 8;
const EXTRA_RECORD_SEEDS: [(&str, i32); 2] = [("77", 23), ("78", 24)];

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

async fn attempted_store_path() -> (tempfile::TempDir, std::path::PathBuf) {
    let directory = scratch();
    {
        let store: SqlStore = open_store(directory.path());
        let head = seeded_oid("aa");
        seed_chain(&store, &head).await;
        for (seed, number) in EXTRA_RECORD_SEEDS {
            let mut record = pull_request(&head);
            record.id = seeded_id(seed);
            record.provider_repository_id = seeded_id(PROVIDER_REPOSITORY_ID_SEED);
            record.remote_pull_request_id = format!("pr-{number}");
            record.number = number;
            record.facts.conflict_attempts = STORED_ATTEMPTS;
            record.facts.conflict_attempt_head_oid = Some(head.clone());
            record.facts.conflict_retry_after = Some(BASE_TIMESTAMP);
            store.upsert_pull_request(record).await.expect("attempted pull request written");
        }
    }
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    (directory, path)
}

fn with_zeroed_attempts(records: &[RawRecord]) -> Vec<RawRecord> {
    records
        .iter()
        .map(|(key, value)| {
            let mut zeroed = value.clone();
            let last = zeroed.last_mut().expect("record has bytes");
            *last = 0;
            (key.clone(), zeroed)
        })
        .collect()
}

#[tokio::test]
async fn format_fifteen_multiple_records_with_stored_attempts_reset_to_zero() {
    let (current_directory, current_path) = attempted_store_path().await;
    let current = records_with_prefix(&current_path, PULL_REQUESTS.prefix().bytes);
    assert_eq!(current.len(), 1 + EXTRA_RECORD_SEEDS.len());
    let attempted =
        current.iter().filter(|(_, value)| value.last() == Some(&STORED_ATTEMPTS_BYTE)).count();
    assert_eq!(attempted, EXTRA_RECORD_SEEDS.len());
    let legacy = without_attempts(&current);
    let directory = scratch();
    let path = directory.path().join("engine.redb");
    legacy_engine(&path, BEFORE_CONFLICT_ATTEMPTS_FORMAT, &legacy);

    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

    assert_eq!(
        records_with_prefix(&path, PULL_REQUESTS.prefix().bytes),
        with_zeroed_attempts(&current)
    );
    drop(current_directory);
}

#[tokio::test]
async fn format_fifteen_record_with_foreign_value_format_is_refused() {
    let (current_directory, current_path) = current_store_path().await;
    let current = records_with_prefix(&current_path, PULL_REQUESTS.prefix().bytes);
    assert_eq!(current.len(), 1);
    let foreign: Vec<RawRecord> = without_attempts(&current)
        .into_iter()
        .map(|(key, mut value)| {
            value[RECORD_VERSION_BYTES] = FOREIGN_VALUE_FORMAT;
            (key, value)
        })
        .collect();
    assert_eq!(foreign.len(), current.len());
    let directory = scratch();
    let path = directory.path().join("engine.redb");
    legacy_engine(&path, BEFORE_CONFLICT_ATTEMPTS_FORMAT, &foreign);

    let refusal = Engine::open(&path, DEFAULT_COMMIT_LIMITS).err();

    assert!(matches!(
        refusal,
        Some(Error::Migration {
            version_found,
            version_expected,
        }) if version_found == u32::from(FOREIGN_VALUE_FORMAT) && version_expected == LEGACY_VALUE_FORMAT
    ));
    drop(current_directory);
}
