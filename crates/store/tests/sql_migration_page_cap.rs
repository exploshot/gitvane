// see NGG-319
mod sql_support;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::{sql_database_path, MIGRATIONS};

use crate::sql_support::{
    insert_provider_account_before_login, insert_provider_repository_before_full_path,
    provider_account, provider_repository, repository, revert_through, scratch, seeded_id,
    worktree, BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
};

const SECOND_REPOSITORY_SEED: &str = "ee";
const SECOND_REMOTE_REPO_ID: &str = "99002";
const SECOND_REPO_DISPLAY_NAME: &str = "exploshot/second-repo";
const EXPECTED_COLUMN_COUNT: usize = 9;
const EXPECTED_INITIAL_POPULATION: usize = 2;
const EXPECTED_REWRITE_POPULATION: usize = 1;
const MIGRATION_PAGE_CAP_VERSION: &str = "00000000000006";

const MIGRATION_2_UP: &str =
    include_str!("../migrations/00000000000002_pull_request_sync_state/up.sql");

const PRAGMA_FOREIGN_KEYS_ON: &str = "PRAGMA foreign_keys = ON;";
const PRAGMA_TABLE_INFO_QUERY: &str = "PRAGMA table_info(pull_request_sync_state)";
const SQLITE_MASTER_QUERY: &str =
    "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'pull_request_sync_state'";
const SELECT_SYNC_STATE_ORDERED: &str =
    "SELECT provider_repository_id, generation, revision, status, next_cursor, last_attempt_at, last_page_at, last_complete_at, failure FROM pull_request_sync_state ORDER BY provider_repository_id";
const INSERT_SYNC_STATE: &str =
    "INSERT INTO pull_request_sync_state (provider_repository_id, generation, revision, status, next_cursor, last_attempt_at, last_page_at, last_complete_at, failure) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)";

const STATUS_PARTIAL: &str = "partial";
const STATUS_COMPLETE: &str = "complete";
const STATUS_FAILED: &str = "failed";
const FAILURE_OFFLINE: &str = "offline";
const FAILURE_PAGE_CAP: &str = "page_cap";
const FAILURE_INVALID_PAGE: &str = "invalid_page";
const FAILURE_UNKNOWN: &str = "unknown_failure";
const CURSOR_ALPHA: &str = "cursor-alpha";
const CHECKPOINT_PAGE_CAP: &str = "checkpoint_page_cap";
const CHECKPOINT_OFFLINE: &str = "checkpoint_offline";
const NON_EXISTENT_REPO_ID: &str = "non_existent_provider_repository_id";
const STRICT_TABLE_MODIFIER: &str = ") STRICT";
const NON_UTF8_PATH_MESSAGE: &str = "valid database path required";
const EXPECTED_MIGRATION_2_FK: &str = "REFERENCES provider_repository(id) ON DELETE RESTRICT";
const EXPECTED_MIGRATION_2_CHECK_GENERATION: &str = "CHECK (generation > 0)";
const EXPECTED_MIGRATION_2_CHECK_REVISION: &str = "CHECK (revision >= 0)";
const EXPECTED_MIGRATION_2_CHECK_STATUS: &str =
    "CHECK (status IN ('partial', 'complete', 'failed'))";
const EXPECTED_MIGRATION_2_CHECK_LAST_ATTEMPT: &str = "CHECK (last_attempt_at >= 0)";
const EXPECTED_MIGRATION_2_CHECK_LAST_PAGE: &str =
    "CHECK (last_page_at IS NULL OR last_page_at >= 0)";
const EXPECTED_MIGRATION_2_CHECK_LAST_COMPLETE: &str =
    "CHECK (last_complete_at IS NULL OR last_complete_at >= 0)";
const EXPECTED_MIGRATION_2_CHECK_FAILURE: &str =
    "CHECK (failure IS NULL OR failure IN ('offline', 'authentication', 'rate_limited', 'provider', 'invalid_page', 'interrupted'))";
const EXPECTED_UPGRADED_CHECK_FAILURE: &str =
    "CHECK (failure IS NULL OR failure IN ('offline', 'authentication', 'rate_limited', 'provider', 'invalid_page', 'page_cap'))";
const STATUS_INVALID: &str = "invalid_status";
const FAILURE_INTERRUPTED: &str = "interrupted";

#[derive(QueryableByName, PartialEq, Eq, Debug, Clone)]
struct SyncStateRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    provider_repository_id: String,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    generation: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    revision: i64,
    #[diesel(sql_type = diesel::sql_types::Text)]
    status: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    next_cursor: Option<String>,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    last_attempt_at: i64,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
    last_page_at: Option<i64>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
    last_complete_at: Option<i64>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    failure: Option<String>,
}

#[derive(QueryableByName, Debug)]
struct SqliteMasterRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    sql: String,
}

#[derive(QueryableByName, Debug)]
struct ColumnInfo {
    #[diesel(sql_type = diesel::sql_types::Integer)]
    cid: i32,
    #[diesel(sql_type = diesel::sql_types::Text)]
    name: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    #[diesel(column_name = "type")]
    type_name: String,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    notnull: i32,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    dflt_value: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pk: i32,
}

fn open_test_connection(directory_path: &std::path::Path) -> SqliteConnection {
    let path = sql_database_path(directory_path);
    let mut connection = SqliteConnection::establish(path.to_str().expect(NON_UTF8_PATH_MESSAGE))
        .expect("connection established");
    connection.batch_execute(PRAGMA_FOREIGN_KEYS_ON).expect("foreign keys enabled");
    connection
}

fn seed_entities_without_provider_repository(connection: &mut SqliteConnection) {
    store::upsert_repository(connection, &repository()).expect("repository");
    store::upsert_worktree(connection, &worktree()).expect("worktree");
    store::upsert_provider_account(connection, &provider_account()).expect("provider account");
}

fn seed_base_entities(connection: &mut SqliteConnection) {
    seed_entities_without_provider_repository(connection);
    store::upsert_provider_repository(connection, &provider_repository())
        .expect("provider repository");
}

fn seed_entities_without_provider_repository_before_login(connection: &mut SqliteConnection) {
    store::upsert_repository(connection, &repository()).expect("repository");
    store::upsert_worktree(connection, &worktree()).expect("worktree");
    insert_provider_account_before_login(connection, &provider_account())
        .expect("provider account");
}

fn seed_base_entities_before_full_path_and_login(connection: &mut SqliteConnection) {
    seed_entities_without_provider_repository_before_login(connection);
    insert_provider_repository_before_full_path(connection, &provider_repository())
        .expect("provider repository");
}

fn second_provider_repository() -> store::ProviderRepositoryRecord {
    store::ProviderRepositoryRecord {
        id: seeded_id(SECOND_REPOSITORY_SEED),
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        remote_repository_id: SECOND_REMOTE_REPO_ID.to_string(),
        display_name: SECOND_REPO_DISPLAY_NAME.to_string(),
        full_path: SECOND_REPO_DISPLAY_NAME.to_string(),
    }
}

fn seed_second_provider_repository(connection: &mut SqliteConnection) {
    store::upsert_provider_repository(connection, &second_provider_repository())
        .expect("second repo written");
}

fn seed_second_provider_repository_before_full_path(connection: &mut SqliteConnection) {
    insert_provider_repository_before_full_path(connection, &second_provider_repository())
        .expect("second repo written");
}

fn revert_to_migration_two_schema(connection: &mut SqliteConnection) {
    revert_through(connection, MIGRATION_PAGE_CAP_VERSION);
}

fn normalize_sql(sql: &str) -> String {
    sql.replace('"', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .trim_end_matches(';')
        .to_string()
}

#[test]
fn the_page_cap_failure_label_is_accepted_by_the_upgraded_check_constraint() {
    let directory = scratch();
    let mut connection = open_test_connection(directory.path());

    connection.run_pending_migrations(MIGRATIONS).expect("harness run pending migrations");
    seed_base_entities(&mut connection);

    let repo_id = seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str().to_owned();
    let insert_page_cap = diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&repo_id)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(CHECKPOINT_PAGE_CAP))
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_PAGE_CAP))
        .execute(&mut connection);

    assert!(insert_page_cap.is_ok());

    let rows = diesel::sql_query(SELECT_SYNC_STATE_ORDERED)
        .load::<SyncStateRow>(&mut connection)
        .expect("query sync state");

    let expected_count = 1;
    assert_eq!(rows.len(), expected_count);
    assert_eq!(rows[0].provider_repository_id, repo_id);
    assert_eq!(rows[0].generation, 1);
    assert_eq!(rows[0].revision, 0);
    assert_eq!(rows[0].status, STATUS_FAILED);
    assert_eq!(rows[0].next_cursor.as_deref(), Some(CHECKPOINT_PAGE_CAP));
    assert_eq!(rows[0].last_attempt_at, BASE_TIMESTAMP);
    assert_eq!(rows[0].last_page_at, None);
    assert_eq!(rows[0].last_complete_at, None);
    assert_eq!(rows[0].failure.as_deref(), Some(FAILURE_PAGE_CAP));

    seed_second_provider_repository(&mut connection);
    let second_id = seeded_id(SECOND_REPOSITORY_SEED).as_str().to_owned();
    let invalid_failure_insert = diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&second_id)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_UNKNOWN))
        .execute(&mut connection);

    assert!(invalid_failure_insert.is_err());

    let invalid_foreign_key_insert = diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(NON_EXISTENT_REPO_ID)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_PAGE_CAP))
        .execute(&mut connection);

    assert!(invalid_foreign_key_insert.is_err());

    let invalid_interrupted_insert = diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&second_id)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_INTERRUPTED))
        .execute(&mut connection);

    assert!(invalid_interrupted_insert.is_err());

    let ddl_row = diesel::sql_query(SQLITE_MASTER_QUERY)
        .get_result::<SqliteMasterRow>(&mut connection)
        .expect("sqlite_master ddl");
    assert!(ddl_row.sql.contains(EXPECTED_UPGRADED_CHECK_FAILURE));
    assert!(!ddl_row.sql.contains(FAILURE_INTERRUPTED));
}

#[test]
fn the_upgraded_table_preserves_every_pre_existing_sync_state_row() {
    let directory = scratch();
    let mut connection = open_test_connection(directory.path());

    connection.run_pending_migrations(MIGRATIONS).expect("harness run pending migrations");
    revert_to_migration_two_schema(&mut connection);

    seed_base_entities_before_full_path_and_login(&mut connection);
    seed_second_provider_repository_before_full_path(&mut connection);

    let first_id = seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str().to_owned();
    let second_id = seeded_id(SECOND_REPOSITORY_SEED).as_str().to_owned();

    diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&first_id)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(2i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_PARTIAL)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(CURSOR_ALPHA))
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(Some(
            BASE_TIMESTAMP + 10,
        ))
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_OFFLINE))
        .execute(&mut connection)
        .expect("insert row 1");

    diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&second_id)
        .bind::<diesel::sql_types::BigInt, _>(5i64)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_COMPLETE)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP + 20)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(Some(
            BASE_TIMESTAMP + 30,
        ))
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(Some(
            BASE_TIMESTAMP + 40,
        ))
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
        .execute(&mut connection)
        .expect("insert row 2");

    let pre_rows = diesel::sql_query(SELECT_SYNC_STATE_ORDERED)
        .load::<SyncStateRow>(&mut connection)
        .expect("query pre-upgrade rows");

    assert_eq!(pre_rows.len(), EXPECTED_INITIAL_POPULATION);

    connection.run_pending_migrations(MIGRATIONS).expect("harness upgrade migration 6");

    let post_rows = diesel::sql_query(SELECT_SYNC_STATE_ORDERED)
        .load::<SyncStateRow>(&mut connection)
        .expect("query post-upgrade rows");

    assert_eq!(post_rows.len(), EXPECTED_INITIAL_POPULATION);

    for (post, pre) in post_rows.iter().zip(pre_rows.iter()) {
        assert_eq!(post.provider_repository_id, pre.provider_repository_id);
        assert_eq!(post.generation, pre.generation);
        assert_eq!(post.revision, pre.revision);
        assert_eq!(post.status, pre.status);
        assert_eq!(post.next_cursor, pre.next_cursor);
        assert_eq!(post.last_attempt_at, pre.last_attempt_at);
        assert_eq!(post.last_page_at, pre.last_page_at);
        assert_eq!(post.last_complete_at, pre.last_complete_at);
        assert_eq!(post.failure, pre.failure);
    }
}

#[test]
fn the_upgrade_rewrites_the_retired_interrupted_label() {
    let directory = scratch();
    let mut connection = open_test_connection(directory.path());

    connection.run_pending_migrations(MIGRATIONS).expect("harness run pending migrations");
    revert_to_migration_two_schema(&mut connection);

    seed_base_entities_before_full_path_and_login(&mut connection);

    let repo_id = seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str().to_owned();

    diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&repo_id)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(3i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(CHECKPOINT_OFFLINE))
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_INTERRUPTED))
        .execute(&mut connection)
        .expect("insert interrupted row");

    let pre_rows = diesel::sql_query(SELECT_SYNC_STATE_ORDERED)
        .load::<SyncStateRow>(&mut connection)
        .expect("query pre-upgrade rows");
    assert_eq!(pre_rows.len(), EXPECTED_REWRITE_POPULATION);
    assert_eq!(pre_rows[0].failure.as_deref(), Some(FAILURE_INTERRUPTED));

    connection.run_pending_migrations(MIGRATIONS).expect("harness upgrade migration 6");

    let post_rows = diesel::sql_query(SELECT_SYNC_STATE_ORDERED)
        .load::<SyncStateRow>(&mut connection)
        .expect("query post-upgrade rows");
    assert_eq!(post_rows.len(), EXPECTED_REWRITE_POPULATION);
    assert_eq!(post_rows[0].failure.as_deref(), Some(FAILURE_OFFLINE));
    assert_eq!(post_rows[0].next_cursor.as_deref(), Some(CHECKPOINT_OFFLINE));
}

#[test]
fn the_downgrade_rewrites_the_page_cap_label_to_the_previous_variant() {
    let directory = scratch();
    let mut connection = open_test_connection(directory.path());

    connection.run_pending_migrations(MIGRATIONS).expect("harness run pending migrations");
    seed_base_entities(&mut connection);
    seed_second_provider_repository(&mut connection);

    let first_id = seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str().to_owned();
    let second_id = seeded_id(SECOND_REPOSITORY_SEED).as_str().to_owned();

    diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&first_id)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(10i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(CHECKPOINT_PAGE_CAP))
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(Some(
            BASE_TIMESTAMP + 10,
        ))
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_PAGE_CAP))
        .execute(&mut connection)
        .expect("insert page_cap row");

    diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&second_id)
        .bind::<diesel::sql_types::BigInt, _>(2i64)
        .bind::<diesel::sql_types::BigInt, _>(5i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(CHECKPOINT_OFFLINE))
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP + 20)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(Some(
            BASE_TIMESTAMP + 30,
        ))
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_OFFLINE))
        .execute(&mut connection)
        .expect("insert offline row");

    revert_to_migration_two_schema(&mut connection);

    let post_down_rows = diesel::sql_query(SELECT_SYNC_STATE_ORDERED)
        .load::<SyncStateRow>(&mut connection)
        .expect("query rows post-downgrade");

    assert_eq!(post_down_rows.len(), EXPECTED_INITIAL_POPULATION);

    let row_page_cap =
        post_down_rows.iter().find(|r| r.provider_repository_id == first_id).expect("row 1 found");
    assert_eq!(row_page_cap.provider_repository_id, first_id);
    assert_eq!(row_page_cap.generation, 1);
    assert_eq!(row_page_cap.revision, 10);
    assert_eq!(row_page_cap.status, STATUS_FAILED);
    assert_eq!(row_page_cap.next_cursor.as_deref(), Some(CHECKPOINT_PAGE_CAP));
    assert_eq!(row_page_cap.last_attempt_at, BASE_TIMESTAMP);
    assert_eq!(row_page_cap.last_page_at, Some(BASE_TIMESTAMP + 10));
    assert_eq!(row_page_cap.last_complete_at, None);
    assert_eq!(row_page_cap.failure.as_deref(), Some(FAILURE_INVALID_PAGE));

    let row_offline =
        post_down_rows.iter().find(|r| r.provider_repository_id == second_id).expect("row 2 found");
    assert_eq!(row_offline.provider_repository_id, second_id);
    assert_eq!(row_offline.generation, 2);
    assert_eq!(row_offline.revision, 5);
    assert_eq!(row_offline.status, STATUS_FAILED);
    assert_eq!(row_offline.next_cursor.as_deref(), Some(CHECKPOINT_OFFLINE));
    assert_eq!(row_offline.last_attempt_at, BASE_TIMESTAMP + 20);
    assert_eq!(row_offline.last_page_at, Some(BASE_TIMESTAMP + 30));
    assert_eq!(row_offline.last_complete_at, None);
    assert_eq!(row_offline.failure.as_deref(), Some(FAILURE_OFFLINE));
}

#[test]
fn the_downgraded_table_matches_the_migration_two_schema() {
    let directory = scratch();
    let mut connection = open_test_connection(directory.path());

    connection.run_pending_migrations(MIGRATIONS).expect("harness run pending migrations");
    revert_to_migration_two_schema(&mut connection);

    let columns = diesel::sql_query(PRAGMA_TABLE_INFO_QUERY)
        .load::<ColumnInfo>(&mut connection)
        .expect("table info");

    let expected_columns = [
        (0, "provider_repository_id", "TEXT", 1, None, 1),
        (1, "generation", "INTEGER", 1, None, 0),
        (2, "revision", "INTEGER", 1, None, 0),
        (3, "status", "TEXT", 1, None, 0),
        (4, "next_cursor", "TEXT", 0, None, 0),
        (5, "last_attempt_at", "INTEGER", 1, None, 0),
        (6, "last_page_at", "INTEGER", 0, None, 0),
        (7, "last_complete_at", "INTEGER", 0, None, 0),
        (8, "failure", "TEXT", 0, None, 0),
    ];
    assert_eq!(columns.len(), EXPECTED_COLUMN_COUNT);
    assert_eq!(columns.len(), expected_columns.len());
    for (
        col,
        &(
            expected_cid,
            expected_name,
            expected_type,
            expected_notnull,
            ref expected_dflt,
            expected_pk,
        ),
    ) in columns.iter().zip(expected_columns.iter())
    {
        assert_eq!(col.cid, expected_cid);
        assert_eq!(col.name, expected_name);
        assert_eq!(col.type_name, expected_type);
        assert_eq!(col.notnull, expected_notnull);
        assert_eq!(col.dflt_value.as_deref(), *expected_dflt);
        assert_eq!(col.pk, expected_pk);
    }

    let ddl_row = diesel::sql_query(SQLITE_MASTER_QUERY)
        .get_result::<SqliteMasterRow>(&mut connection)
        .expect("sqlite_master ddl");

    assert_eq!(normalize_sql(&ddl_row.sql), normalize_sql(MIGRATION_2_UP));
    assert!(ddl_row.sql.contains(STRICT_TABLE_MODIFIER));
    assert!(!ddl_row.sql.contains(FAILURE_PAGE_CAP));

    assert!(ddl_row.sql.contains(EXPECTED_MIGRATION_2_FK));
    assert!(ddl_row.sql.contains(EXPECTED_MIGRATION_2_CHECK_GENERATION));
    assert!(ddl_row.sql.contains(EXPECTED_MIGRATION_2_CHECK_REVISION));
    assert!(ddl_row.sql.contains(EXPECTED_MIGRATION_2_CHECK_STATUS));
    assert!(ddl_row.sql.contains(EXPECTED_MIGRATION_2_CHECK_LAST_ATTEMPT));
    assert!(ddl_row.sql.contains(EXPECTED_MIGRATION_2_CHECK_LAST_PAGE));
    assert!(ddl_row.sql.contains(EXPECTED_MIGRATION_2_CHECK_LAST_COMPLETE));
    assert!(ddl_row.sql.contains(EXPECTED_MIGRATION_2_CHECK_FAILURE));

    seed_base_entities_before_full_path_and_login(&mut connection);

    let repo_id = seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str().to_owned();

    let invalid_failure_insert = diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&repo_id)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_PAGE_CAP))
        .execute(&mut connection);
    assert!(invalid_failure_insert.is_err());

    let invalid_status_insert = diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&repo_id)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_INVALID)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_OFFLINE))
        .execute(&mut connection);
    assert!(invalid_status_insert.is_err());

    let invalid_generation_insert = diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(&repo_id)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_OFFLINE))
        .execute(&mut connection);
    assert!(invalid_generation_insert.is_err());

    let invalid_fk_insert = diesel::sql_query(INSERT_SYNC_STATE)
        .bind::<diesel::sql_types::Text, _>(NON_EXISTENT_REPO_ID)
        .bind::<diesel::sql_types::BigInt, _>(1i64)
        .bind::<diesel::sql_types::BigInt, _>(0i64)
        .bind::<diesel::sql_types::Text, _>(STATUS_FAILED)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
        .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(None::<i64>)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(Some(FAILURE_OFFLINE))
        .execute(&mut connection);
    assert!(invalid_fk_insert.is_err());
}
