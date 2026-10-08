#[cfg(unix)]
use diesel::connection::SimpleConnection;
use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::Error;
use store::{
    MIGRATIONS, open_app_sql_store, open_migrated, open_peer_sql_store, sidecar_path,
    sql_database_path,
};

const CHILD_ROOT: &str = "NGG621_PEER_CHILD_ROOT";
const CHILD_READY_FILE: &str = "child-ready";
const INTERRUPTED_STAGE_SUFFIX: &str = "-peer-migration-00000000000000000000000000000000";
const MIGRATION_LOCK_SUFFIX: &str = "-migration.lock";
const CHILD_WAIT: std::time::Duration = std::time::Duration::from_millis(250);
const CHILD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
const FUTURE_MIGRATION_VERSION: &str = "99999999999999";
#[cfg(unix)]
const WAL_READER_ROOT: &str = "NGG_SQL_WAL_READER_ROOT";
#[cfg(unix)]
const WAL_READER_ROWS: i64 = 1;
#[cfg(unix)]
const WAL_CHECKPOINT_BUSY: i32 = 1;
#[cfg(unix)]
const WAL_UPDATED_AT_DELTA: i64 = 1;

#[cfg(unix)]
#[derive(QueryableByName)]
struct WalCheckpointRow {
    #[diesel(sql_type = diesel::sql_types::Integer)]
    busy: i32,
}

#[cfg(unix)]
#[derive(QueryableByName)]
struct WalReaderRows {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

diesel::table! {
    #[sql_name = "__diesel_schema_migrations"]
    recorded_migrations (version) {
        version -> Text,
    }
}

#[test]
fn a_fresh_peer_creates_a_private_current_database() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = sql_database_path(directory.path());
    assert!(!path.exists());

    let peer = open_peer_sql_store(directory.path()).expect("fresh peer opened");
    assert!(path.is_file());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = std::fs::metadata(&path).expect("database metadata").permissions().mode();
        assert_eq!(mode & 0o777, store::PRIVATE_FILE_MODE);
    }

    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert!(!embedded.is_empty());
    let rendered = path.to_str().expect("database path is utf-8");
    let mut connection = SqliteConnection::establish(rendered).expect("database reopened");
    assert_eq!(connection.applied_migrations().expect("applied migrations").len(), embedded.len());
    drop(peer);
}

#[test]
fn a_second_peer_opens_the_database_created_by_the_first() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let first = open_peer_sql_store(directory.path()).expect("first peer opened");
    let second = open_peer_sql_store(directory.path()).expect("second peer opened");
    assert!(sql_database_path(directory.path()).is_file());
    drop(second);
    drop(first);
}

#[cfg(unix)]
#[tokio::test]
async fn opening_a_peer_keeps_an_existing_wal_reader_lock() {
    if let Some(root) = std::env::var_os(WAL_READER_ROOT) {
        let path = sql_database_path(std::path::Path::new(&root));
        let rendered = path.to_str().expect("database path is utf-8");
        let mut connection = SqliteConnection::establish(rendered).expect("checkpoint connection");
        let checkpoint: WalCheckpointRow = diesel::sql_query("PRAGMA wal_checkpoint(TRUNCATE)")
            .get_result(&mut connection)
            .expect("checkpoint status");
        assert_eq!(checkpoint.busy, WAL_CHECKPOINT_BUSY);
        return;
    }

    let directory = tempfile::tempdir().expect("temporary directory");
    let gui = open_app_sql_store(directory.path()).expect("GUI store");
    gui.upsert_repository(crate::sql_support::repository()).await.expect("repository written");
    let path = sql_database_path(directory.path());
    let rendered = path.to_str().expect("database path is utf-8");
    let mut reader = SqliteConnection::establish(rendered).expect("WAL reader");
    reader.batch_execute("BEGIN").expect("read transaction");
    let rows: WalReaderRows = diesel::sql_query("SELECT COUNT(*) AS count FROM repositories")
        .get_result(&mut reader)
        .expect("repository snapshot");
    assert_eq!(rows.count, WAL_READER_ROWS);
    let mut updated = crate::sql_support::repository();
    updated.last_opened_at += WAL_UPDATED_AT_DELTA;
    gui.upsert_repository(updated).await.expect("updated repository written");
    let peer = open_peer_sql_store(directory.path()).expect("peer store");
    drop(peer);
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .arg("sql_peer_migrations::opening_a_peer_keeps_an_existing_wal_reader_lock")
        .arg("--exact")
        .env(WAL_READER_ROOT, directory.path())
        .output()
        .expect("checkpoint child");
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    reader.batch_execute("ROLLBACK").expect("reader completed");
}

#[test]
fn an_interrupted_peer_stage_does_not_block_a_later_peer() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = sql_database_path(directory.path());
    let stage = sidecar_path(&path, INTERRUPTED_STAGE_SUFFIX);
    std::fs::write(&stage, b"interrupted migration").expect("leftover stage written");

    let peer = open_peer_sql_store(directory.path()).expect("later peer opened");
    assert!(stage.is_file());
    assert!(path.is_file());

    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert!(!embedded.is_empty());
    let rendered = path.to_str().expect("database path is utf-8");
    let mut connection = SqliteConnection::establish(rendered).expect("database reopened");
    assert_eq!(connection.applied_migrations().expect("applied migrations").len(), embedded.len());
    drop(peer);
}

#[cfg(unix)]
#[test]
fn a_peer_waits_for_the_other_process_migration_lock() {
    use std::process::Command;
    use std::time::Instant;

    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let root = std::path::Path::new(&root);
        std::fs::write(root.join(CHILD_READY_FILE), b"ready").expect("child ready marker");
        open_peer_sql_store(root).expect("child peer opened");
        return;
    }

    let directory = tempfile::tempdir().expect("temporary directory");
    let path = sql_database_path(directory.path());
    let lock_path = sidecar_path(&path, MIGRATION_LOCK_SUFFIX);
    let lock = open(
        &lock_path,
        OFlags::CREATE | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .expect("migration lock file");
    flock(&lock, FlockOperation::LockExclusive).expect("parent holds migration lock");

    let mut child = Command::new(std::env::current_exe().expect("test executable"))
        .arg("sql_peer_migrations::a_peer_waits_for_the_other_process_migration_lock")
        .arg("--exact")
        .env(CHILD_ROOT, directory.path())
        .spawn()
        .expect("child started");
    let ready = directory.path().join(CHILD_READY_FILE);
    let deadline = Instant::now() + CHILD_DEADLINE;
    while !ready.is_file() {
        if Instant::now() >= deadline {
            child.kill().expect("child killed");
            child.wait().expect("child reaped");
            panic!("child did not become ready");
        }
        std::thread::sleep(CHILD_WAIT);
    }
    std::thread::sleep(CHILD_WAIT);
    let child_running = child.try_wait().expect("child state").is_none();
    let blocked = child_running && !path.exists();
    if !blocked {
        if child_running {
            child.kill().expect("child killed");
        }
        child.wait().expect("child reaped");
    }
    assert!(blocked);

    drop(lock);
    let deadline = Instant::now() + CHILD_DEADLINE;
    loop {
        if let Some(status) = child.try_wait().expect("child state") {
            assert!(status.success());
            break;
        }
        if Instant::now() >= deadline {
            child.kill().expect("child killed");
            child.wait().expect("child reaped");
            panic!("child did not finish after lock release");
        }
        std::thread::sleep(CHILD_WAIT);
    }
    assert!(path.is_file());
    open_peer_sql_store(directory.path()).expect("parent peer opened");
}

#[test]
fn a_first_run_app_and_peer_open_concurrently() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let start = std::sync::Barrier::new(3);

    std::thread::scope(|scope| {
        let app = scope.spawn(|| {
            start.wait();
            open_app_sql_store(directory.path()).expect("app opened");
        });
        let peer = scope.spawn(|| {
            start.wait();
            open_peer_sql_store(directory.path()).expect("peer opened");
        });
        start.wait();
        app.join().expect("app thread completed");
        peer.join().expect("peer thread completed");
    });

    assert!(sql_database_path(directory.path()).is_file());
}

#[test]
fn a_peer_refuses_pending_migrations_without_applying_them() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated database");
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert!(!embedded.is_empty());
    let before = connection.applied_migrations().expect("applied migrations");
    assert_eq!(before.len(), embedded.len());

    connection.revert_last_migration(MIGRATIONS).expect("latest migration reverted");
    let reverted = connection.applied_migrations().expect("reverted migrations");
    assert!(!reverted.is_empty());
    assert_eq!(reverted.len() + 1, before.len());
    drop(connection);

    match open_peer_sql_store(directory.path()) {
        Ok(_) => panic!("peer applied a pending migration"),
        Err(Error::PeerDatabaseOlder { version_found, version_expected }) => {
            let detail = Error::PeerDatabaseOlder { version_found, version_expected }.to_string();
            assert!(detail.contains("older than this gv"));
            assert!(detail.contains("GitVane app will migrate it on its next start"));
            assert!(detail.contains("GITVANE_DATA_DIR"));
            assert_eq!(usize::try_from(version_found).expect("count fits usize"), reverted.len());
            assert_eq!(
                usize::try_from(version_expected).expect("count fits usize"),
                embedded.len()
            );
        }
        Err(other) => panic!("peer returned the wrong error: {other:?}"),
    }

    let rendered = path.to_str().expect("database path is utf-8");
    let mut unchanged = SqliteConnection::establish(rendered).expect("database reopened");
    assert_eq!(unchanged.applied_migrations().expect("applied migrations"), reverted);
}

#[test]
fn a_peer_reports_when_the_database_is_newer_than_the_build() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated database");
    diesel::insert_into(recorded_migrations::table)
        .values(recorded_migrations::version.eq(FUTURE_MIGRATION_VERSION))
        .execute(&mut connection)
        .expect("future migration version recorded");
    drop(connection);

    match open_peer_sql_store(directory.path()) {
        Ok(_) => panic!("peer accepted a database from a newer build"),
        Err(Error::PeerDatabaseNewer { version_found, version_expected }) => {
            assert!(version_found > version_expected);
            assert!(
                Error::PeerDatabaseNewer { version_found, version_expected }
                    .to_string()
                    .contains("gv is older than the database schema")
            );
        }
        Err(other) => panic!("peer returned the wrong error: {other:?}"),
    }
}

#[test]
fn a_peer_reports_unversioned_populated_database_as_schema_mismatch() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = sql_database_path(directory.path());
    let rendered = path.to_str().expect("database path is utf-8");
    let mut connection = SqliteConnection::establish(rendered).expect("database opened");
    diesel::sql_query("CREATE TABLE application_data (id INTEGER PRIMARY KEY)")
        .execute(&mut connection)
        .expect("application table created");
    drop(connection);

    match open_peer_sql_store(directory.path()) {
        Ok(_) => panic!("peer accepted an unversioned populated database"),
        Err(Error::Migration { version_found, version_expected }) => {
            assert_eq!(version_found, 0);
            assert!(version_expected > version_found);
            assert!(
                !Error::Migration { version_found, version_expected }
                    .to_string()
                    .contains("will migrate")
            );
        }
        Err(other) => panic!("peer returned the wrong error: {other:?}"),
    }
}
