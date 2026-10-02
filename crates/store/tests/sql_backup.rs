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
const ALIEN_TABLE_STATEMENT: &str =
    "CREATE TABLE alien_ledger (id TEXT PRIMARY KEY NOT NULL) STRICT;";
const FOREIGN_MIGRATION_VERSION: &str = "99999999999999";
const CHANGED_MIGRATION_ROWS: usize = 1;
const RESTORE_SOURCE_OPERATION: &str = "sql_schema_restore_source";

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

#[tokio::test]
async fn concurrent_restores_of_one_database_keep_the_snapshot_intact() {
    let directory = scratch();
    let app_data_dir = directory.path().join(APP_DATA_CHILD);
    let backup_path = directory.path().join(BACKUP_CHILD).join(BACKUP_FILE_NAME);
    let first = store::open_app_sql_store(&app_data_dir).expect("first store opened");
    first.upsert_repository(repository()).await.expect("first repository written");
    first.backup_to(backup_path.clone()).await.expect("backup taken");
    first.upsert_repository(second_repository()).await.expect("second repository written");
    let second = store::open_app_sql_store(&app_data_dir).expect("second store opened");

    let (first_restore, second_restore) =
        tokio::join!(first.restore_from(backup_path.clone()), second.restore_from(backup_path),);
    first_restore.expect("first restore completed");
    second_restore.expect("second restore completed");
    assert_eq!(row_count(&first).await, ROWS_BEFORE_BACKUP);
    assert_eq!(row_count(&second).await, ROWS_BEFORE_BACKUP);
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
