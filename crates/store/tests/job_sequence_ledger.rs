use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use store::{JobSequenceLedger, MAX_ADMITTED_QUERY_KEYS};

mod ledger_schema {
    diesel::table! {
        job_sequence_marks (query_key) {
            query_key -> Text,
            sequence -> BigInt,
        }
    }

    diesel::table! {
        job_sequence_high_water (singleton) {
            singleton -> BigInt,
            sequence -> BigInt,
            rejection_floor -> BigInt,
        }
    }

    diesel::table! {
        job_sequence_archived_marks (query_key) {
            query_key -> Text,
            sequence -> BigInt,
        }
    }
}

const LEDGER_DIRECTORY: &str = "job-sequences";
const CURRENT_FILE: &str = "sequences.sqlite";
const HISTORY_FILE: &str = "sequence_history.sqlite";
const LEGACY_MARK: u32 = 13;
const LEGACY_CURRENT_MARK: u32 = 8;
const REPLAY_FLOOR_MIGRATION: &str = "00000000000005";
const ARCHIVED_MARKS_MIGRATION: &str = "00000000000006";
const BOUNDED_ARCHIVE_MIGRATION: &str = "00000000000007";
const MIGRATION_COUNT: i64 = 7;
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
    for index in 0..=MAX_ADMITTED_QUERY_KEYS {
        assert!(ledger.accept(&format!("unissued:{index}"), u32::MAX).unwrap());
    }
    assert_eq!(ledger.max_sequence().unwrap(), KEY_COUNT + 2);
    assert_eq!(ledger.reserve_next(0).unwrap(), KEY_COUNT + 3);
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
    for _ in 0..10 {
        first.reserve_next(0).unwrap();
    }
    assert!(matches!(
        first.accept("repository:unissued", u32::MAX),
        Err(shared_errors::Error::Validation { .. })
    ));
    assert!(first.accept("repository:key", 9).unwrap());
    drop(first);

    let mut second = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(second.last_sequence("repository:key").unwrap(), Some(9));
    assert!(!second.accept("repository:key", 9).unwrap());
    assert!(!second.accept("repository:key", 8).unwrap());
    assert!(second.accept("repository:key", 10).unwrap());
    assert!(second.accept("repository:other", 1).unwrap());
}

#[test]
fn a_first_read_issued_before_pruning_is_admitted_and_pruned_keys_stay_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    for _ in 0..MAX_ADMITTED_QUERY_KEYS + 3 {
        ledger.reserve_next(0).unwrap();
    }
    assert!(matches!(
        ledger.accept("window:unissued", u32::MAX),
        Err(shared_errors::Error::Validation { .. })
    ));
    for sequence in 2..=MAX_ADMITTED_QUERY_KEYS + 2 {
        assert!(ledger.accept(&format!("window:{sequence}"), sequence as u32).unwrap());
    }
    let database = directory.path().join(LEDGER_DIRECTORY).join(CURRENT_FILE);
    let mut connection = SqliteConnection::establish(database.to_str().unwrap()).unwrap();
    let tracked: i64 =
        ledger_schema::job_sequence_marks::table.count().get_result(&mut connection).unwrap();
    assert_eq!(tracked, MAX_ADMITTED_QUERY_KEYS);
    assert!(ledger.accept("window:pending", 1).unwrap());
    assert_eq!(ledger.last_sequence("window:2").unwrap(), Some(2));
    assert!(!ledger.accept("window:2", 2).unwrap());
    drop(connection);
    drop(ledger);

    let mut reopened = JobSequenceLedger::open(directory.path()).unwrap();
    assert!(!reopened.accept("window:2", 2).unwrap());
    assert!(!reopened.accept("window:pending", 1).unwrap());
    assert!(reopened.accept("window:2", (MAX_ADMITTED_QUERY_KEYS + 3) as u32).unwrap());
    assert_eq!(
        reopened.last_sequence("window:2").unwrap(),
        Some((MAX_ADMITTED_QUERY_KEYS + 3) as u32)
    );
}

#[test]
fn archive_stays_bounded_and_expired_keys_remain_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    let total = MAX_ADMITTED_QUERY_KEYS * 2 + 1;
    assert_eq!(ledger.reserve_next((total - 1) as u32).unwrap(), total as u32);
    for sequence in 1..=total {
        assert!(ledger.accept(&format!("window:{sequence}"), sequence as u32).unwrap());
    }
    let database = directory.path().join(LEDGER_DIRECTORY).join(CURRENT_FILE);
    let mut connection = SqliteConnection::establish(database.to_str().unwrap()).unwrap();
    let active: i64 =
        ledger_schema::job_sequence_marks::table.count().get_result(&mut connection).unwrap();
    let archived: i64 = ledger_schema::job_sequence_archived_marks::table
        .count()
        .get_result(&mut connection)
        .unwrap();
    let floor: i64 = ledger_schema::job_sequence_high_water::table
        .select(ledger_schema::job_sequence_high_water::rejection_floor)
        .first(&mut connection)
        .unwrap();
    assert_eq!(active, MAX_ADMITTED_QUERY_KEYS);
    assert_eq!(archived, MAX_ADMITTED_QUERY_KEYS);
    assert_eq!(floor, 1);
    assert!(!ledger.accept("window:1", 1).unwrap());
    assert!(!ledger.accept("window:2", 2).unwrap());
    drop(connection);
    drop(ledger);

    let mut reopened = JobSequenceLedger::open(directory.path()).unwrap();
    assert!(!reopened.accept("window:1", 1).unwrap());
    assert!(!reopened.accept("window:2", 2).unwrap());
    let next = reopened.reserve_next(0).unwrap();
    assert_eq!(next, total as u32 + 1);
    assert!(reopened.accept("window:new", next).unwrap());
}

#[test]
fn migration_prunes_an_existing_archive_and_preserves_its_replay_floor() {
    let directory = tempfile::tempdir().unwrap();
    let ledger = JobSequenceLedger::open(directory.path()).unwrap();
    drop(ledger);
    let database = directory.path().join(LEDGER_DIRECTORY).join(CURRENT_FILE);
    let mut connection = SqliteConnection::establish(database.to_str().unwrap()).unwrap();
    connection.batch_execute("DROP INDEX job_sequence_archived_marks_sequence; BEGIN").unwrap();
    for sequence in 1..=MAX_ADMITTED_QUERY_KEYS + 1 {
        diesel::insert_into(ledger_schema::job_sequence_archived_marks::table)
            .values((
                ledger_schema::job_sequence_archived_marks::query_key
                    .eq(format!("window:{sequence}")),
                ledger_schema::job_sequence_archived_marks::sequence.eq(sequence),
            ))
            .execute(&mut connection)
            .unwrap();
    }
    diesel::update(ledger_schema::job_sequence_high_water::table)
        .set(ledger_schema::job_sequence_high_water::sequence.eq(MAX_ADMITTED_QUERY_KEYS + 1))
        .execute(&mut connection)
        .unwrap();
    connection.batch_execute(&format!(
        "DELETE FROM __diesel_schema_migrations WHERE version = '{BOUNDED_ARCHIVE_MIGRATION}'; COMMIT"
    )).unwrap();
    drop(connection);

    let mut migrated = JobSequenceLedger::open(directory.path()).unwrap();
    let mut connection = SqliteConnection::establish(database.to_str().unwrap()).unwrap();
    let archived: i64 = ledger_schema::job_sequence_archived_marks::table
        .count()
        .get_result(&mut connection)
        .unwrap();
    let floor: i64 = ledger_schema::job_sequence_high_water::table
        .select(ledger_schema::job_sequence_high_water::rejection_floor)
        .first(&mut connection)
        .unwrap();
    assert_eq!(migration_count(&database), MIGRATION_COUNT);
    assert_eq!(archived, MAX_ADMITTED_QUERY_KEYS);
    assert_eq!(floor, 1);
    assert!(!migrated.accept("window:1", 1).unwrap());
    assert!(!migrated.accept("window:2", 2).unwrap());
}

#[test]
fn eviction_preserves_a_migrated_rejection_floor() {
    let directory = tempfile::tempdir().unwrap();
    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    for _ in 0..MAX_ADMITTED_QUERY_KEYS + 1 {
        ledger.reserve_next(0).unwrap();
    }
    for sequence in 1..=MAX_ADMITTED_QUERY_KEYS {
        assert!(ledger.accept(&format!("retained:{sequence}"), sequence as u32).unwrap());
    }
    let database = directory.path().join(LEDGER_DIRECTORY).join(CURRENT_FILE);
    let mut connection = SqliteConnection::establish(database.to_str().unwrap()).unwrap();
    connection
        .batch_execute("UPDATE job_sequence_high_water SET rejection_floor = sequence")
        .unwrap();
    assert_eq!(ledger.reserve_next(0).unwrap(), (MAX_ADMITTED_QUERY_KEYS + 2) as u32);
    assert!(ledger.accept("overflow", (MAX_ADMITTED_QUERY_KEYS + 2) as u32).unwrap());
    let floor: i64 = ledger_schema::job_sequence_high_water::table
        .select(ledger_schema::job_sequence_high_water::rejection_floor)
        .first(&mut connection)
        .unwrap();
    assert_eq!(floor, MAX_ADMITTED_QUERY_KEYS + 1);
    assert!(!ledger.accept("unseen", (MAX_ADMITTED_QUERY_KEYS + 1) as u32).unwrap());
}

#[test]
fn concurrent_database_writer_waits_for_the_existing_transaction() {
    let directory = tempfile::tempdir().unwrap();
    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    let database = directory.path().join(LEDGER_DIRECTORY).join(CURRENT_FILE);
    let mut blocker = SqliteConnection::establish(database.to_str().unwrap()).unwrap();
    blocker.batch_execute("BEGIN IMMEDIATE").unwrap();
    let (started_sender, started_receiver) = std::sync::mpsc::channel();
    let (result_sender, result_receiver) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        started_sender.send(()).unwrap();
        result_sender.send(ledger.reserve_next(0)).unwrap();
    });
    started_receiver.recv_timeout(std::time::Duration::from_secs(1)).unwrap();
    assert!(matches!(
        result_receiver.recv_timeout(std::time::Duration::from_millis(100)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    blocker.batch_execute("COMMIT").unwrap();
    assert_eq!(
        result_receiver.recv_timeout(std::time::Duration::from_secs(2)).unwrap().unwrap(),
        1
    );
    writer.join().unwrap();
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
    assert!(!ledger.accept("current", LEGACY_CURRENT_MARK).unwrap());
    assert!(!ledger.accept("old", LEGACY_MARK).unwrap());
    assert!(!ledger.accept("new", LEGACY_CURRENT_MARK).unwrap());
    assert_eq!(ledger.reserve_next(0).unwrap(), LEGACY_MARK + 1);
    drop(ledger);
    assert_eq!(migration_count(&current_path), MIGRATION_COUNT);
    assert!(!history_path.exists());
    let mut reopened = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(reopened.max_sequence().unwrap(), LEGACY_MARK + 1);
    assert!(!reopened.accept("current", LEGACY_CURRENT_MARK).unwrap());
    assert!(!reopened.accept("old", LEGACY_MARK).unwrap());

    let current_only_directory = tempfile::tempdir().unwrap();
    let current_only_ledger_directory = current_only_directory.path().join(LEDGER_DIRECTORY);
    std::fs::create_dir(&current_only_ledger_directory).unwrap();
    let current_only_path = current_only_ledger_directory.join(CURRENT_FILE);
    let mut current_only =
        SqliteConnection::establish(current_only_path.to_str().unwrap()).unwrap();
    current_only.batch_execute(&format!(
        "CREATE TABLE job_sequences (query_key TEXT NOT NULL UNIQUE, sequence INTEGER NOT NULL); INSERT INTO job_sequences VALUES ('current', {LEGACY_CURRENT_MARK})"
    )).unwrap();
    drop(current_only);

    let mut migrated = JobSequenceLedger::open(current_only_directory.path()).unwrap();
    assert_eq!(migrated.max_sequence().unwrap(), LEGACY_CURRENT_MARK);
    assert!(!migrated.accept("current", LEGACY_CURRENT_MARK).unwrap());
    assert!(!migrated.accept("new", LEGACY_CURRENT_MARK).unwrap());
    assert_eq!(migrated.reserve_next(0).unwrap(), LEGACY_CURRENT_MARK + 1);
    drop(migrated);

    let mut prior_version =
        SqliteConnection::establish(current_only_path.to_str().unwrap()).unwrap();
    prior_version.batch_execute(&format!(
        "DROP TABLE job_sequence_archived_marks; UPDATE job_sequence_high_water SET rejection_floor = 0; DELETE FROM __diesel_schema_migrations WHERE version IN ('{REPLAY_FLOOR_MIGRATION}', '{ARCHIVED_MARKS_MIGRATION}', '{BOUNDED_ARCHIVE_MIGRATION}')"
    )).unwrap();
    drop(prior_version);

    let mut upgraded = JobSequenceLedger::open(current_only_directory.path()).unwrap();
    assert_eq!(upgraded.max_sequence().unwrap(), LEGACY_CURRENT_MARK + 1);
    assert!(!upgraded.accept("current", LEGACY_CURRENT_MARK).unwrap());
    assert!(!upgraded.accept("new", LEGACY_CURRENT_MARK + 1).unwrap());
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

#[cfg(feature = "test-support")]
#[test]
fn failed_admission_keeps_the_incumbent_mark() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    assert!(ledger.accept("repository:key", 7).unwrap());
    ledger.fail_next_accept_write();
    assert!(matches!(ledger.accept("repository:key", 8), Err(shared_errors::Error::Store { .. })));
    assert_eq!(ledger.last_sequence("repository:key").unwrap(), Some(7));
    assert!(!ledger.accept("repository:key", 7).unwrap());
    assert!(ledger.accept("repository:key", 8).unwrap());
}
