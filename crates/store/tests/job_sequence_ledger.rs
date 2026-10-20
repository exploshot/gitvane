use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use shared_errors::Error;
use store::JobSequenceLedger;

const PREVIOUS_MARK_CAPACITY: usize = 65_536;
const PRODUCTION_MARK_CAPACITY: usize = 131_072;
const FIRST_KEY: &str = "first";
const DISTINCT_KEY_PREFIX: &str = "key-";
const TEST_MARK_CAPACITY: usize = 2;
const STRESS_KEY_COUNT: usize = 1_024;
const STRESS_KEY_BYTES: usize = 256;
const STRESS_DATABASE_BYTES: u64 = 64 * 1_024;
const HISTORY_PAGE_LIMIT: i64 = 32_768;
const MAX_JOB_QUERY_KEY_BYTES: usize = 256;
const REPOSITORY_DIGEST_BYTES: usize = 64;
const REPOSITORY_SCOPE_PREFIX: &str = "repository:";
const LEDGER_DIRECTORY: &str = "job-sequences";
const CURRENT_FILE: &str = "sequences.sqlite";
const HISTORY_FILE: &str = "sequence_history.sqlite";

#[derive(QueryableByName)]
struct MigrationCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

fn migration_count(path: &std::path::Path) -> i64 {
    let mut connection = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    diesel::sql_query("SELECT COUNT(*) AS count FROM __diesel_schema_migrations")
        .get_result::<MigrationCount>(&mut connection)
        .unwrap()
        .count
}

#[test]
fn fresh_keys_remain_available_after_previous_mark_capacity() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    ledger.put(FIRST_KEY, 1).unwrap();
    for index in 0..PREVIOUS_MARK_CAPACITY {
        ledger.put(&format!("{DISTINCT_KEY_PREFIX}{index}"), 1).unwrap();
    }

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(1));
    assert_eq!(
        ledger.get(&format!("{DISTINCT_KEY_PREFIX}{}", PREVIOUS_MARK_CAPACITY - 1)).unwrap(),
        Some(1)
    );
    ledger.put(FIRST_KEY, 2).unwrap();
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(2));
}

#[test]
fn full_ledger_accepts_fresh_keys_and_archives_evicted_sequence_marks() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    ledger.put("oldest", 1).unwrap();
    ledger.put("retained", 2).unwrap();

    ledger.put("fresh", 1).unwrap();
    assert_eq!(ledger.get("oldest").unwrap(), Some(1));
    assert_eq!(ledger.get("retained").unwrap(), Some(2));
    assert_eq!(ledger.get("fresh").unwrap(), Some(1));

    ledger.put("retained", 3).unwrap();
    assert_eq!(ledger.get("retained").unwrap(), Some(3));
    ledger.put("newest", 1).unwrap();
    assert_eq!(ledger.get("oldest").unwrap(), Some(1));
    assert_eq!(ledger.get("retained").unwrap(), Some(3));
    assert_eq!(ledger.get("fresh").unwrap(), Some(1));
    assert_eq!(ledger.get("newest").unwrap(), Some(1));

    ledger.put("oldest", 0).unwrap();
    assert_eq!(ledger.get("oldest").unwrap(), Some(1));
    ledger.put("oldest", 4).unwrap();
    assert_eq!(ledger.get("oldest").unwrap(), Some(4));
}

#[test]
fn production_capacity_preserves_the_first_sequence_mark() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    for index in 0..PRODUCTION_MARK_CAPACITY {
        ledger.put(&format!("{DISTINCT_KEY_PREFIX}{index}"), 1).unwrap();
    }
    let last_retained = format!("{DISTINCT_KEY_PREFIX}{}", PRODUCTION_MARK_CAPACITY - 1);
    ledger.put(FIRST_KEY, 1).unwrap();
    assert_eq!(ledger.get(&format!("{DISTINCT_KEY_PREFIX}0")).unwrap(), Some(1));
    assert_eq!(ledger.get(&last_retained).unwrap(), Some(1));
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(1));
    ledger.put(&last_retained, 2).unwrap();
    assert_eq!(ledger.get(&last_retained).unwrap(), Some(2));
}

#[test]
fn retained_sequence_allows_higher_sequence_at_capacity() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    ledger.put(FIRST_KEY, 3).unwrap();
    ledger.put("second", 1).unwrap();

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(3));
    ledger.put(FIRST_KEY, 4).unwrap();
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(4));
}

#[test]
fn full_ledger_archives_the_existing_sequence_when_accepting_a_fresh_key() {
    let mut ledger = JobSequenceLedger::with_capacity(1).unwrap();
    ledger.put("retained", 1).unwrap();

    assert_eq!(ledger.get("fresh-unsubmitted").unwrap(), None);
    ledger.put("fresh-unsubmitted", 1).unwrap();
    assert_eq!(ledger.get("fresh-unsubmitted").unwrap(), Some(1));
    assert_eq!(ledger.get("retained").unwrap(), Some(1));
}

#[test]
fn repeated_sequence_updates_keep_temporary_database_bounded() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    let first = format!("{FIRST_KEY:0>width$}", width = STRESS_KEY_BYTES);
    let second = format!("{DISTINCT_KEY_PREFIX:0>width$}", width = STRESS_KEY_BYTES);
    for index in 0..STRESS_KEY_COUNT {
        let sequence = u32::try_from(index + 1).unwrap();
        ledger.put(&first, sequence).unwrap();
        ledger.put(&second, sequence).unwrap();
    }

    assert!(ledger.allocated_bytes().unwrap() <= STRESS_DATABASE_BYTES);
    assert_eq!(ledger.get(&first).unwrap(), Some(u32::try_from(STRESS_KEY_COUNT).unwrap()));
    assert_eq!(ledger.get(&second).unwrap(), Some(u32::try_from(STRESS_KEY_COUNT).unwrap()));
    ledger.put("third", 1).unwrap();
    assert_eq!(ledger.get("third").unwrap(), Some(1));
}

#[test]
fn distinct_key_churn_keeps_temporary_database_bounded() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    for index in 0..TEST_MARK_CAPACITY {
        let key = format!("{index:0>width$}", width = STRESS_KEY_BYTES);
        ledger.put(&key, 1).unwrap();
    }

    for index in TEST_MARK_CAPACITY..STRESS_KEY_COUNT {
        let key = format!("{index:0>width$}", width = STRESS_KEY_BYTES);
        ledger.put(&key, 1).unwrap();
    }
    assert!(ledger.allocated_bytes().unwrap() <= STRESS_DATABASE_BYTES);
    let latest = format!("{:0>width$}", TEST_MARK_CAPACITY - 1, width = STRESS_KEY_BYTES);
    assert_eq!(ledger.get(&latest).unwrap(), Some(1));
    let newest = format!("{:0>width$}", STRESS_KEY_COUNT - 1, width = STRESS_KEY_BYTES);
    assert_eq!(ledger.get(&newest).unwrap(), Some(1));
}

#[test]
fn evicted_history_retains_mark_after_many_distinct_keys() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    let key_count = STRESS_KEY_COUNT;
    assert!(key_count > TEST_MARK_CAPACITY * 2);

    ledger.put(FIRST_KEY, 3).unwrap();
    for index in 0..key_count {
        ledger.put(&format!("{DISTINCT_KEY_PREFIX}{index}"), 1).unwrap();
    }

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(3));
    assert_eq!(ledger.get(&format!("{DISTINCT_KEY_PREFIX}0")).unwrap(), Some(1));
    assert_eq!(ledger.get(&format!("{DISTINCT_KEY_PREFIX}1")).unwrap(), Some(1));
    assert_eq!(
        ledger
            .get(&format!("{DISTINCT_KEY_PREFIX}{}", key_count - TEST_MARK_CAPACITY - 1))
            .unwrap(),
        Some(1)
    );
    assert_eq!(ledger.get("fresh-unsubmitted").unwrap(), None);
    ledger.put(FIRST_KEY, 4).unwrap();
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(4));
}

#[test]
fn repeated_eviction_keeps_the_greatest_historical_sequence() {
    let mut ledger = JobSequenceLedger::with_capacity(1).unwrap();
    ledger.put(FIRST_KEY, 5).unwrap();
    ledger.put("second", 1).unwrap();
    ledger.put(FIRST_KEY, 2).unwrap();
    ledger.put("third", 1).unwrap();

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(5));
    assert_eq!(ledger.get("second").unwrap(), Some(1));
    assert_eq!(ledger.get("third").unwrap(), Some(1));
}

#[test]
fn overlong_query_key_is_refused_before_mutating_the_ledger() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    assert_eq!(ledger.history_page_limit().unwrap(), HISTORY_PAGE_LIMIT);
    ledger.put(FIRST_KEY, 1).unwrap();
    let maximum_key = format!(
        "{REPOSITORY_SCOPE_PREFIX}{}:{}",
        "0".repeat(REPOSITORY_DIGEST_BYTES),
        "k".repeat(MAX_JOB_QUERY_KEY_BYTES)
    );
    ledger.put(&maximum_key, 2).unwrap();
    let large_key = format!("{maximum_key}k");
    match ledger.put(&large_key, 3) {
        Err(Error::Validation { .. }) => {}
        other => panic!("expected a typed key length error, got {other:?}"),
    }
    assert_eq!(ledger.history_mark_count().unwrap(), 0);
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(1));
    assert_eq!(ledger.get(&maximum_key).unwrap(), Some(2));
    assert_eq!(ledger.get(&large_key).unwrap(), None);
    assert_eq!(ledger.max_sequence().unwrap(), 2);
}

#[test]
fn empty_database_files_left_by_interrupted_initialization_are_migrated() {
    let directory = tempfile::tempdir().unwrap();
    let ledger_directory = directory.path().join(LEDGER_DIRECTORY);
    std::fs::create_dir(&ledger_directory).unwrap();
    let current_path = ledger_directory.join(CURRENT_FILE);
    let history_path = ledger_directory.join(HISTORY_FILE);
    std::fs::write(&current_path, b"").unwrap();
    std::fs::write(&history_path, b"").unwrap();

    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), None);
    ledger.put(FIRST_KEY, 5).unwrap();
    assert_eq!(ledger.max_sequence().unwrap(), 5);
    drop(ledger);

    assert_eq!(migration_count(&current_path), 1);
    assert_eq!(migration_count(&history_path), 2);
    let reopened = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(reopened.get(FIRST_KEY).unwrap(), Some(5));
}

#[test]
fn unversioned_ledger_rows_are_migrated_and_keep_the_maximum_sequence() {
    let directory = tempfile::tempdir().unwrap();
    let ledger_directory = directory.path().join(LEDGER_DIRECTORY);
    std::fs::create_dir(&ledger_directory).unwrap();
    let current_path = ledger_directory.join(CURRENT_FILE);
    let history_path = ledger_directory.join(HISTORY_FILE);
    let mut current = SqliteConnection::establish(current_path.to_str().unwrap()).unwrap();
    current
        .batch_execute(
            "CREATE TABLE job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL); INSERT INTO job_sequences VALUES ('current', 8)",
        )
        .unwrap();
    let mut history = SqliteConnection::establish(history_path.to_str().unwrap()).unwrap();
    history
        .batch_execute(
            "CREATE TABLE job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL); INSERT INTO job_sequences VALUES ('old', 13)",
        )
        .unwrap();
    drop(current);
    drop(history);

    let ledger = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(ledger.get("current").unwrap(), Some(8));
    assert_eq!(ledger.get("old").unwrap(), Some(13));
    assert_eq!(ledger.max_sequence().unwrap(), 13);
    drop(ledger);
    assert_eq!(migration_count(&current_path), 1);
    assert_eq!(migration_count(&history_path), 2);
}

#[test]
fn full_history_refuses_new_keys_without_losing_sequence_marks() {
    let directory = tempfile::tempdir().unwrap();
    let mut ledger = JobSequenceLedger::open_with_history_capacity(directory.path(), 1, 2).unwrap();
    ledger.put(FIRST_KEY, 7).unwrap();
    ledger.put("second", 1).unwrap();
    ledger.put("third", 1).unwrap();
    assert_eq!(ledger.history_mark_count().unwrap(), 2);
    assert!(matches!(ledger.put("fourth", 1), Err(Error::Validation { .. })));
    assert_eq!(ledger.history_mark_count().unwrap(), 2);
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(7));
    assert_eq!(ledger.get("second").unwrap(), Some(1));
    assert_eq!(ledger.get("third").unwrap(), Some(1));
    assert_eq!(ledger.get("fourth").unwrap(), None);
    assert_eq!(ledger.max_sequence().unwrap(), 7);
    drop(ledger);

    let mut reopened =
        JobSequenceLedger::open_with_history_capacity(directory.path(), 1, 2).unwrap();
    assert_eq!(reopened.history_mark_count().unwrap(), 2);
    assert_eq!(reopened.get(FIRST_KEY).unwrap(), Some(7));
    assert_eq!(reopened.get("fourth").unwrap(), None);
    assert_eq!(reopened.max_sequence().unwrap(), 7);
    reopened.put("third", 8).unwrap();
    assert_eq!(reopened.history_mark_count().unwrap(), 2);
    assert_eq!(reopened.max_sequence().unwrap(), 8);
}

#[test]
fn reopening_with_a_smaller_history_capacity_keeps_existing_marks() {
    let directory = tempfile::tempdir().unwrap();
    let mut ledger = JobSequenceLedger::open_with_history_capacity(directory.path(), 1, 2).unwrap();
    ledger.put(FIRST_KEY, 7).unwrap();
    ledger.put("second", 1).unwrap();
    ledger.put("third", 1).unwrap();
    assert_eq!(ledger.history_mark_count().unwrap(), 2);
    drop(ledger);

    assert!(matches!(
        JobSequenceLedger::open_with_history_capacity(directory.path(), 1, 1),
        Err(Error::Validation { .. })
    ));
    let reopened = JobSequenceLedger::open_with_history_capacity(directory.path(), 1, 2).unwrap();
    assert_eq!(reopened.history_mark_count().unwrap(), 2);
    assert_eq!(reopened.get(FIRST_KEY).unwrap(), Some(7));
    assert_eq!(reopened.get("second").unwrap(), Some(1));
    assert_eq!(reopened.get("third").unwrap(), Some(1));
}
