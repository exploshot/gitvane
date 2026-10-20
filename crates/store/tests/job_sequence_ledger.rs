use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use store::JobSequenceLedger;

const LEDGER_DIRECTORY: &str = "job-sequences";
const CURRENT_FILE: &str = "sequences.sqlite";
const HISTORY_FILE: &str = "sequence_history.sqlite";
const LEGACY_MARK: u32 = 13;
const LEGACY_CURRENT_MARK: u32 = 8;
const MIGRATION_COUNT: i64 = 3;
const KEY_COUNT: u32 = 1_024;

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
fn reserves_a_global_sequence_without_a_key_capacity() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    for sequence in 1..=KEY_COUNT {
        assert_eq!(ledger.reserve_next(0).unwrap(), sequence);
    }
    assert_eq!(ledger.max_sequence().unwrap(), KEY_COUNT);
    assert_eq!(ledger.reserve_next(KEY_COUNT + 1).unwrap(), KEY_COUNT + 2);
}

#[test]
fn reopening_skips_every_sequence_issued_before_shutdown() {
    let directory = tempfile::tempdir().unwrap();
    let mut first = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(first.reserve_next(0).unwrap(), 1);
    assert_eq!(first.reserve_next(0).unwrap(), 2);
    drop(first);

    let mut second = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(second.max_sequence().unwrap(), 2);
    assert_eq!(second.reserve_next(0).unwrap(), 3);
}

#[test]
fn admitted_sequences_remain_rejected_after_reopening() {
    let directory = tempfile::tempdir().unwrap();
    let mut first = JobSequenceLedger::open(directory.path()).unwrap();
    assert!(first.accept("repository:key", 9).unwrap());
    drop(first);

    let mut second = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(second.last_sequence("repository:key").unwrap(), Some(9));
    assert!(!second.accept("repository:key", 9).unwrap());
    assert!(!second.accept("repository:key", 8).unwrap());
    assert!(second.accept("repository:key", 10).unwrap());
    assert!(second.accept("repository:other", 1).unwrap());
}

#[cfg(unix)]
#[test]
fn first_open_creates_private_directory_and_database() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let ledger = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(ledger.max_sequence().unwrap(), 0);
    let ledger_directory = directory.path().join(LEDGER_DIRECTORY);
    let database = ledger_directory.join(CURRENT_FILE);
    assert_eq!(std::fs::metadata(ledger_directory).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(database).unwrap().permissions().mode() & 0o777, 0o600);
}

#[cfg(unix)]
#[test]
fn substituted_sqlite_paths_are_rejected_without_touching_the_target() {
    use std::os::unix::fs::symlink;

    for file in [CURRENT_FILE, HISTORY_FILE] {
        let directory = tempfile::tempdir().unwrap();
        let ledger_directory = directory.path().join(LEDGER_DIRECTORY);
        std::fs::create_dir(&ledger_directory).unwrap();
        let target = directory.path().join("outside");
        let mut outside = SqliteConnection::establish(target.to_str().unwrap()).unwrap();
        outside
            .batch_execute(
                "CREATE TABLE job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL); INSERT INTO job_sequences VALUES ('outside', 7)",
            )
            .unwrap();
        drop(outside);
        let original = std::fs::read(&target).unwrap();
        symlink(&target, ledger_directory.join(file)).unwrap();
        assert!(matches!(
            JobSequenceLedger::open(directory.path()),
            Err(shared_errors::Error::Store { .. })
        ));
        assert_eq!(std::fs::read(target).unwrap(), original);
    }
}

#[cfg(unix)]
#[test]
fn existing_sqlite_files_are_restricted_before_opening() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let ledger_directory = directory.path().join(LEDGER_DIRECTORY);
    std::fs::create_dir(&ledger_directory).unwrap();
    let current = ledger_directory.join(CURRENT_FILE);
    let history = ledger_directory.join(HISTORY_FILE);
    std::fs::write(&current, b"").unwrap();
    std::fs::write(&history, b"").unwrap();
    std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o666)).unwrap();
    std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o666)).unwrap();

    let ledger = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(ledger.max_sequence().unwrap(), 0);
    assert_eq!(std::fs::metadata(current).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!history.exists());
    assert_eq!(std::fs::metadata(ledger_directory).unwrap().permissions().mode() & 0o777, 0o700);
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
    assert_eq!(ledger.reserve_next(0).unwrap(), 1);
    drop(ledger);
    assert_eq!(migration_count(&current_path), MIGRATION_COUNT);
    assert!(!history_path.exists());
    assert_eq!(JobSequenceLedger::open(directory.path()).unwrap().max_sequence().unwrap(), 1);
}

#[test]
fn unversioned_ledger_rows_migrate_to_one_global_high_water_mark() {
    let directory = tempfile::tempdir().unwrap();
    let ledger_directory = directory.path().join(LEDGER_DIRECTORY);
    std::fs::create_dir(&ledger_directory).unwrap();
    let current_path = ledger_directory.join(CURRENT_FILE);
    let history_path = ledger_directory.join(HISTORY_FILE);
    let mut current = SqliteConnection::establish(current_path.to_str().unwrap()).unwrap();
    current.batch_execute(&format!(
        "CREATE TABLE job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL); INSERT INTO job_sequences VALUES ('current', {LEGACY_CURRENT_MARK})"
    )).unwrap();
    let mut history = SqliteConnection::establish(history_path.to_str().unwrap()).unwrap();
    history.batch_execute(&format!(
        "CREATE TABLE job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL); INSERT INTO job_sequences VALUES ('old', {LEGACY_MARK})"
    )).unwrap();
    drop(current);
    drop(history);

    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(ledger.max_sequence().unwrap(), LEGACY_MARK);
    assert_eq!(ledger.reserve_next(0).unwrap(), LEGACY_MARK + 1);
    drop(ledger);
    assert_eq!(migration_count(&current_path), MIGRATION_COUNT);
    assert!(!history_path.exists());
    assert_eq!(
        JobSequenceLedger::open(directory.path()).unwrap().max_sequence().unwrap(),
        LEGACY_MARK + 1
    );
}

#[cfg(feature = "test-support")]
#[test]
fn failed_reservation_does_not_advance_the_high_water_mark() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    ledger.fail_next_write();
    assert!(matches!(ledger.reserve_next(0), Err(shared_errors::Error::Store { .. })));
    assert_eq!(ledger.max_sequence().unwrap(), 0);
    assert_eq!(ledger.reserve_next(0).unwrap(), 1);
}
