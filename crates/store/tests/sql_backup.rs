use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::Error;
use store::{LocalDirectoryPath, RepositoryRecord, SqlStore};

use crate::sql_support::{BASE_TIMESTAMP, repository, scratch, seeded_id};

const APP_DATA_CHILD: &str = "gitvane";
const BACKUP_CHILD: &str = "backups";
const BACKUP_FILE_NAME: &str = "state.sqlite3.bak";
const SECOND_REPOSITORY_SEED: &str = "5c";
const SECOND_REPOSITORY_GIT_DIR: &str = "/workspace/ngg-review/.git";
const SECOND_REPOSITORY_NAME: &str = "ngg-review";
const SECOND_PINNED_RANK: i32 = 2;
const ROWS_BEFORE_BACKUP: usize = 1;
const ROWS_AFTER_MUTATION: usize = 2;
const ABSENT_SOURCE_FILE: &str = "absent.sqlite3";
const TRUNCATED_SOURCE_FILE: &str = "truncated.sqlite3";
const FOREIGN_SOURCE_FILE: &str = "foreign.sqlite3";
const MALFORMED_SOURCE_FILE: &str = "malformed.sqlite3";
const MALFORMED_SOURCE_BYTES: &[u8] = b"not a SQLite database, despite being long enough";
const ALIEN_TABLE_STATEMENT: &str =
    "CREATE TABLE alien_ledger (id TEXT PRIMARY KEY NOT NULL) STRICT;";
const FOREIGN_MIGRATION_VERSION: &str = "99999999999999";
const CHANGED_MIGRATION_ROWS: usize = 1;
const RESTORE_SOURCE_OPERATION: &str = "sql_schema_restore_source";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const LIVE_SOURCE_LOCK_PROBE: &str = "NGG1631_LIVE_SOURCE_LOCK_PROBE";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const LIVE_WAL_READER_PROBE: &str = "NGG1631_LIVE_WAL_READER_PROBE";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const SQLITE_SHARED_LOCK_START: libc::off_t = 0x4000_0002;
#[cfg(any(target_os = "macos", target_os = "linux"))]
const SQLITE_SHARED_LOCK_LENGTH: libc::off_t = 510;
#[cfg(any(target_os = "macos", target_os = "linux"))]
const DELETE_JOURNAL_MODE: &str = "delete";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const SQLITE_READ_TRANSACTION: &str = "BEGIN";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const SQLITE_END_TRANSACTION: &str = "ROLLBACK";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const SQLITE_REPOSITORY_COUNT: &str = "SELECT COUNT(*) FROM repositories";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const WAL_CHECKPOINT: &str = "PRAGMA wal_checkpoint(TRUNCATE)";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const BUSY_CHECKPOINT: i32 = 1;

diesel::table! {
    #[sql_name = "__diesel_schema_migrations"]
    recorded_migrations (version) {
        version -> Text,
    }
}

fn second_repository() -> RepositoryRecord {
    RepositoryRecord {
        id: seeded_id(SECOND_REPOSITORY_SEED),
        canonical_git_dir: LocalDirectoryPath::parse(SECOND_REPOSITORY_GIT_DIR)
            .expect("second canonical git dir"),
        display_name: SECOND_REPOSITORY_NAME.to_string(),
        last_opened_at: BASE_TIMESTAMP,
        pinned_rank: Some(SECOND_PINNED_RANK),
    }
}

async fn row_count(sql_store: &SqlStore) -> usize {
    sql_store.list_repositories().await.expect("repository listing").len()
}

#[tokio::test]
async fn a_backup_restores_the_row_set_it_captured() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let sql_store = store::open_app_sql_store(&app_data_dir).expect("sql store opened");

    sql_store.upsert_repository(repository()).await.expect("first repository written");
    assert_eq!(row_count(&sql_store).await, ROWS_BEFORE_BACKUP);

    sql_store.backup_to(backup_path.clone()).await.expect("backup taken");
    assert!(backup_path.exists());

    sql_store.upsert_repository(second_repository()).await.expect("second repository written");
    assert_eq!(row_count(&sql_store).await, ROWS_AFTER_MUTATION);

    sql_store.restore_from(backup_path).await.expect("backup restored");
    assert_eq!(row_count(&sql_store).await, ROWS_BEFORE_BACKUP);

    let survivors = sql_store.list_repositories().await.expect("repository listing");
    assert_eq!(survivors.first(), Some(&repository()));
    assert_eq!(
        sql_store
            .find_repository(seeded_id(SECOND_REPOSITORY_SEED))
            .await
            .expect("second repository lookup"),
        None
    );
}

#[tokio::test]
async fn a_restored_store_keeps_serving_writes() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let sql_store = store::open_app_sql_store(&app_data_dir).expect("sql store opened");

    sql_store.upsert_repository(repository()).await.expect("first repository written");
    sql_store.backup_to(backup_path.clone()).await.expect("backup taken");
    sql_store.restore_from(backup_path).await.expect("backup restored");

    sql_store.upsert_repository(second_repository()).await.expect("second repository written");
    assert_eq!(row_count(&sql_store).await, ROWS_AFTER_MUTATION);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn assert_external_source_read_lock(path: &std::path::Path) {
    use std::os::fd::AsRawFd;

    let file = std::fs::File::open(path).expect("source lock probe file");
    let mut lock = libc::flock {
        l_start: SQLITE_SHARED_LOCK_START,
        l_len: SQLITE_SHARED_LOCK_LENGTH,
        l_pid: 0,
        l_type: libc::F_WRLCK as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
    };
    let status = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) };
    assert_eq!(status, 0, "source lock probe failed");
    assert_eq!(lock.l_type, libc::F_RDLCK as libc::c_short);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn probe_source_read_lock(path: &std::path::Path) {
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .arg("sql_backup::a_live_backup_source_keeps_its_sqlite_read_lock_during_restore")
        .arg("--exact")
        .env(LIVE_SOURCE_LOCK_PROBE, path)
        .output()
        .expect("source lock probe child");
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn a_live_backup_source_keeps_its_sqlite_read_lock_during_restore() {
    if let Some(path) = std::env::var_os(LIVE_SOURCE_LOCK_PROBE) {
        assert_external_source_read_lock(std::path::Path::new(path.as_os_str()));
        return;
    }

    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let sql_store = store_with_one_repository(&app_data_dir).await;
    sql_store.backup_to(backup_path.clone()).await.expect("backup taken");
    let source = rusqlite::Connection::open(&backup_path).expect("backup source opened");
    let journal_mode: String = source
        .query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))
        .expect("backup source journal mode");
    assert_eq!(journal_mode, DELETE_JOURNAL_MODE);
    source.execute_batch(SQLITE_READ_TRANSACTION).expect("source read transaction");
    let count: i64 = source
        .query_row(SQLITE_REPOSITORY_COUNT, [], |row| row.get(0))
        .expect("source read snapshot");
    assert_eq!(count, ROWS_BEFORE_BACKUP as i64);
    probe_source_read_lock(&backup_path);

    sql_store.restore_from(backup_path.clone()).await.expect("backup restored");

    probe_source_read_lock(&backup_path);
    source.execute_batch(SQLITE_END_TRANSACTION).expect("source read finished");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn a_backup_keeps_a_live_wal_reader_lock() {
    if let Some(path) = std::env::var_os(LIVE_WAL_READER_PROBE) {
        let connection =
            rusqlite::Connection::open(std::path::Path::new(path.as_os_str())).expect("probe open");
        let busy: i32 =
            connection.query_row(WAL_CHECKPOINT, [], |row| row.get(0)).expect("checkpoint probe");
        assert_eq!(busy, BUSY_CHECKPOINT);
        return;
    }

    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let sql_store = store_with_one_repository(&app_data_dir).await;
    let database_path = store::sql_database_path(&app_data_dir);
    let reader = rusqlite::Connection::open(&database_path).expect("live reader opened");
    reader.execute_batch(SQLITE_READ_TRANSACTION).expect("reader transaction");
    let count: i64 =
        reader.query_row(SQLITE_REPOSITORY_COUNT, [], |row| row.get(0)).expect("reader snapshot");
    assert_eq!(count, ROWS_BEFORE_BACKUP as i64);
    sql_store.upsert_repository(second_repository()).await.expect("new WAL frame written");
    probe_wal_reader_lock(&database_path);

    sql_store.backup_to(backup_path).await.expect("backup taken");

    probe_wal_reader_lock(&database_path);
    reader.execute_batch(SQLITE_END_TRANSACTION).expect("reader finished");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn probe_wal_reader_lock(path: &std::path::Path) {
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .arg("sql_backup::a_backup_keeps_a_live_wal_reader_lock")
        .arg("--exact")
        .env(LIVE_WAL_READER_PROBE, path)
        .output()
        .expect("WAL reader probe child");
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn gui_owner_refuses_second_open_and_keeps_restore_snapshot_intact() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let first = store::open_app_sql_store(&app_data_dir).expect("first store opened");
    first.upsert_repository(repository()).await.expect("first repository written");
    first.backup_to(backup_path.clone()).await.expect("backup taken");
    first.upsert_repository(second_repository()).await.expect("second repository written");
    let second = store::open_app_sql_store(&app_data_dir);
    assert!(matches!(
        second,
        Err(shared_errors::Error::AgentBus {
            reason: shared_errors::AgentBusRejection::GuiOwnerBusy
        })
    ));
    first.restore_from(backup_path).await.expect("restore completed");
    assert_eq!(row_count(&first).await, ROWS_BEFORE_BACKUP);
}

async fn store_with_one_repository(app_data_dir: &std::path::Path) -> SqlStore {
    let sql_store = store::open_app_sql_store(app_data_dir).expect("sql store opened");
    sql_store.upsert_repository(repository()).await.expect("first repository written");
    assert_eq!(row_count(&sql_store).await, ROWS_BEFORE_BACKUP);
    sql_store
}

async fn assert_restore_refused(sql_store: &SqlStore, source: std::path::PathBuf) {
    match sql_store.restore_from(source).await {
        Ok(()) => panic!("an unusable restore source was adopted instead of refused"),
        Err(Error::Store { .. }) => (),
        Err(other) => panic!("an unusable restore source produced the wrong variant: {other:?}"),
    }
}

async fn assert_staged_restore_refused(sql_store: &SqlStore, source: std::path::PathBuf) {
    match sql_store.restore_from(source).await {
        Err(Error::Store { operation, .. }) => assert_eq!(operation, RESTORE_SOURCE_OPERATION),
        other => panic!("migration history was not rejected during staging: {other:?}"),
    }
}

async fn assert_live_store_intact(sql_store: &SqlStore) {
    let survivors = sql_store.list_repositories().await.expect("repository listing");
    assert!(!survivors.is_empty(), "the refused restore emptied the live database");
    assert_eq!(survivors.len(), ROWS_BEFORE_BACKUP);
    assert_eq!(survivors.first(), Some(&repository()));

    sql_store.upsert_repository(second_repository()).await.expect("write after a refused restore");
    assert_eq!(row_count(sql_store).await, ROWS_AFTER_MUTATION);
}

fn write_foreign_database(path: &std::path::Path) {
    let rendered = path.to_str().expect("foreign database path is utf-8").to_string();
    let mut alien = SqliteConnection::establish(&rendered).expect("foreign database");
    alien.batch_execute(ALIEN_TABLE_STATEMENT).expect("foreign table created");
    drop(alien);
    assert!(path.is_file(), "the foreign database was not written");
}

#[tokio::test]
async fn a_restore_from_a_missing_source_is_refused_and_creates_nothing() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let source = directory.path().join(ABSENT_SOURCE_FILE);
    assert!(!source.exists());

    let sql_store = store_with_one_repository(&app_data_dir).await;
    assert_restore_refused(&sql_store, source.clone()).await;

    assert!(!source.exists(), "the missing restore source was created by the refusal");
    assert_live_store_intact(&sql_store).await;
}

#[tokio::test]
async fn a_restore_from_a_zero_length_source_is_refused() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let source = directory.path().join(TRUNCATED_SOURCE_FILE);
    std::fs::File::create(&source).expect("zero length source created");
    assert_eq!(std::fs::metadata(&source).expect("source metadata").len(), 0);

    let sql_store = store_with_one_repository(&app_data_dir).await;
    assert_restore_refused(&sql_store, source).await;

    assert_live_store_intact(&sql_store).await;
}

#[tokio::test]
async fn a_restore_from_a_foreign_database_is_refused() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let source = directory.path().join(FOREIGN_SOURCE_FILE);
    write_foreign_database(&source);

    let sql_store = store_with_one_repository(&app_data_dir).await;
    assert_restore_refused(&sql_store, source).await;

    assert_live_store_intact(&sql_store).await;
}

#[tokio::test]
async fn a_restore_from_a_malformed_header_is_refused() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let source = directory.path().join(MALFORMED_SOURCE_FILE);
    std::fs::write(&source, MALFORMED_SOURCE_BYTES).expect("malformed source written");

    let sql_store = store_with_one_repository(&app_data_dir).await;
    assert_restore_refused(&sql_store, source).await;

    assert_live_store_intact(&sql_store).await;
}

#[tokio::test]
async fn a_restore_with_a_foreign_migration_version_keeps_the_live_store_open() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let sql_store = store_with_one_repository(&app_data_dir).await;
    sql_store.backup_to(backup_path.clone()).await.expect("backup taken");

    let rendered = backup_path.to_str().expect("backup path is utf-8");
    let mut backup = SqliteConnection::establish(rendered).expect("backup opened");
    let applied = backup.applied_migrations().expect("backup migrations");
    assert!(!applied.is_empty(), "backup has no migration history");
    let replaced = applied.first().expect("backup has an applied migration").to_string();
    let changed = diesel::update(
        recorded_migrations::table.filter(recorded_migrations::version.eq(replaced)),
    )
    .set(recorded_migrations::version.eq(FOREIGN_MIGRATION_VERSION))
    .execute(&mut backup)
    .expect("foreign migration recorded");
    assert_eq!(changed, CHANGED_MIGRATION_ROWS);
    assert_eq!(
        backup.applied_migrations().expect("altered backup migrations").len(),
        applied.len()
    );
    drop(backup);

    assert_staged_restore_refused(&sql_store, backup_path).await;
    assert_live_store_intact(&sql_store).await;
}

#[tokio::test]
async fn a_restore_with_a_gap_in_migration_history_keeps_the_live_store_open() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let sql_store = store_with_one_repository(&app_data_dir).await;
    sql_store.backup_to(backup_path.clone()).await.expect("backup taken");

    let rendered = backup_path.to_str().expect("backup path is utf-8");
    let mut backup = SqliteConnection::establish(rendered).expect("backup opened");
    let applied = backup.applied_migrations().expect("backup migrations");
    assert!(applied.len() > CHANGED_MIGRATION_ROWS, "backup needs multiple migrations");
    let oldest = applied.iter().min().expect("backup has migrations").to_string();
    let deleted =
        diesel::delete(recorded_migrations::table.filter(recorded_migrations::version.eq(oldest)))
            .execute(&mut backup)
            .expect("old migration removed");
    assert_eq!(deleted, CHANGED_MIGRATION_ROWS);
    assert_eq!(
        backup.applied_migrations().expect("altered backup migrations").len(),
        applied.len() - CHANGED_MIGRATION_ROWS
    );
    drop(backup);

    assert_staged_restore_refused(&sql_store, backup_path).await;
    assert_live_store_intact(&sql_store).await;
}

#[tokio::test]
async fn a_restore_after_close_is_refused_and_leaves_the_database_file_intact() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let sql_store = store::open_app_sql_store(&app_data_dir).expect("sql store opened");

    sql_store.upsert_repository(repository()).await.expect("first repository written");
    sql_store.backup_to(backup_path.clone()).await.expect("backup taken");
    sql_store.upsert_repository(second_repository()).await.expect("second repository written");
    assert_eq!(row_count(&sql_store).await, ROWS_AFTER_MUTATION);

    sql_store.close().await.expect("store closed");

    let database_path = store::sql_database_path(&app_data_dir);
    let before = std::fs::read(&database_path).expect("database file before the refused restore");
    assert!(!before.is_empty(), "the live database file was empty before the refusal");

    match sql_store.restore_from(backup_path).await {
        Ok(()) => panic!("a restore overwrote a closed store"),
        Err(Error::Store { detail, .. }) => assert_eq!(detail, store::CONNECTION_CLOSED),
        Err(other) => panic!("a closed restore produced the wrong variant: {other:?}"),
    }

    let after = std::fs::read(&database_path).expect("database file after the refused restore");
    assert_eq!(before, after, "the refused restore replaced the database file");
}
