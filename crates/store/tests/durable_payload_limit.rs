use diesel_migrations::MigrationHarness;
use rusqlite::params;
use shared_types::{WorkspaceSession, WorkspaceTab};
use store::{
    DURABLE_RECORD_BUDGET_BYTES, DURABLE_RECORD_ENCODING_VERSION, DurableGrantee, MIGRATIONS,
    WORKSPACE_SESSION_CURRENT_SLOT, get_workspace_session, list_provider_profiles,
    load_authorized_repositories, open_app_sql_store, open_migrated, sql_database_path,
};

use crate::sql_support::revert_after;

const DURABLE_PAYLOAD_LIMIT_VERSION: &str = "00000000000041";
const OVERSIZED_KEY_BYTES: usize = DURABLE_RECORD_BUDGET_BYTES + 1;

const DURABLE_TABLES: [(&str, bool); 10] = [
    ("durable_app_settings", false),
    ("durable_workspace_session", false),
    ("durable_worktree_view_state", false),
    ("durable_provider_profiles", false),
    ("durable_authorized_repositories", true),
    ("durable_remote_deployment_consent", true),
    ("durable_repository_configuration", false),
    ("durable_account_registry", false),
    ("durable_tracker_connections", false),
    ("durable_tracker_bindings", false),
];
const MULTIBYTE_TEXT: &str = "🦀";

#[test]
fn profile_list_refuses_oversized_persisted_keys() {
    let root = tempfile::tempdir().unwrap();
    let path = sql_database_path(root.path());
    drop(open_migrated(&path).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    let oversized_key = "x".repeat(OVERSIZED_KEY_BYTES);
    let payload = vec![DURABLE_RECORD_ENCODING_VERSION];
    connection
        .execute(
            "INSERT INTO durable_provider_profiles (record_key, payload) VALUES (?1, ?2)",
            params![oversized_key, payload],
        )
        .unwrap();
    drop(connection);

    let store = open_app_sql_store(root.path()).unwrap();
    assert!(matches!(
        list_provider_profiles(&store),
        Err(shared_errors::Error::Store {
            operation: "durable_oversized",
            table,
            ..
        }) if table == "durable_provider_profiles"
    ));
}

#[test]
fn restored_oversized_records_are_refused_on_single_and_list_reads() {
    let root = tempfile::tempdir().unwrap();
    let path = sql_database_path(root.path());
    let mut connection = open_migrated(&path).unwrap();
    revert_after(&mut connection, DURABLE_PAYLOAD_LIMIT_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).unwrap();
    assert_eq!(reverted.to_string(), DURABLE_PAYLOAD_LIMIT_VERSION);
    drop(connection);

    let session = WorkspaceSession {
        tabs: vec![WorkspaceTab {
            id: "repo".into(),
            title: "x".repeat(DURABLE_RECORD_BUDGET_BYTES),
            repository_path: Some("/repo".into()),
            review: None,
            surface: "history".into(),
        }],
        active_tab_id: Some("repo".into()),
    };
    let mut payload = vec![DURABLE_RECORD_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(&session).unwrap());
    assert!(payload.len() > DURABLE_RECORD_BUDGET_BYTES);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "INSERT INTO durable_workspace_session (record_key, payload) VALUES (?1, ?2)",
            params![WORKSPACE_SESSION_CURRENT_SLOT, &payload],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO durable_provider_profiles (record_key, payload) VALUES (?1, ?2)",
            params!["profile", &payload],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO durable_authorized_repositories (grantee, record_key, payload) VALUES ('gui', ?1, ?2)",
            params!["repository", &payload],
        )
        .unwrap();
    drop(connection);

    let store = open_app_sql_store(root.path()).unwrap();
    assert!(matches!(
        get_workspace_session(&store),
        Err(shared_errors::Error::Store {
            operation: "durable_oversized",
            table,
            ..
        }) if table == "durable_workspace_session"
    ));
    assert!(matches!(
        list_provider_profiles(&store),
        Err(shared_errors::Error::Store {
            operation: "durable_oversized",
            table,
            ..
        }) if table == "durable_provider_profiles"
    ));
    assert!(matches!(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        Err(shared_errors::Error::Store {
            operation: "durable_oversized",
            table,
            ..
        }) if table == "durable_authorized_repositories"
    ));
    let connection = rusqlite::Connection::open(path).unwrap();
    let preserved: Vec<u8> = connection
        .query_row(
            "SELECT payload FROM durable_workspace_session WHERE record_key = ?1",
            [WORKSPACE_SESSION_CURRENT_SLOT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(preserved, payload);
}

#[test]
fn restored_multibyte_text_reads_are_limited_by_bytes() {
    const DURABLE_READ_COUNT: usize = 5;
    const SECURITY_READ_COUNT: usize = 1;
    let read_source = include_str!("../src/sql/durable_records.rs");
    assert_eq!(
        read_source.matches("substr(CAST(payload AS BLOB), 1, {OVER_BUDGET_READ_BYTES})").count()
            + read_source.matches("substr(CAST(payload AS BLOB), 1, {read_bytes})").count(),
        DURABLE_READ_COUNT
    );
    assert_eq!(
        read_source.matches("substr(CAST(payload AS BLOB), 1, {read_bytes})").count(),
        SECURITY_READ_COUNT
    );

    let root = tempfile::tempdir().unwrap();
    let path = sql_database_path(root.path());
    let mut connection = open_migrated(&path).unwrap();
    revert_after(&mut connection, DURABLE_PAYLOAD_LIMIT_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).unwrap();
    assert_eq!(reverted.to_string(), DURABLE_PAYLOAD_LIMIT_VERSION);
    drop(connection);

    let payload = MULTIBYTE_TEXT.repeat(DURABLE_RECORD_BUDGET_BYTES + 1);
    assert_eq!(payload.chars().count(), DURABLE_RECORD_BUDGET_BYTES + 1);
    assert!(payload.len() > DURABLE_RECORD_BUDGET_BYTES + 1);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "INSERT INTO durable_workspace_session (record_key, payload) VALUES (?1, ?2)",
            params![WORKSPACE_SESSION_CURRENT_SLOT, &payload],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO durable_provider_profiles (record_key, payload) VALUES (?1, ?2)",
            params!["profile", &payload],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO durable_authorized_repositories (grantee, record_key, payload) VALUES ('gui', ?1, ?2)",
            params!["repository", &payload],
        )
        .unwrap();
    let (storage_type, character_slice_bytes, byte_slice_bytes): (String, i64, i64) = connection
        .query_row(
            "SELECT typeof(payload), length(CAST(substr(payload, 1, ?1) AS BLOB)), \
             length(substr(CAST(payload AS BLOB), 1, ?1)) \
             FROM durable_workspace_session WHERE record_key = ?2",
            params![DURABLE_RECORD_BUDGET_BYTES + 1, WORKSPACE_SESSION_CURRENT_SLOT],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(storage_type, "text");
    assert_eq!(character_slice_bytes as usize, payload.len());
    assert_eq!(byte_slice_bytes as usize, DURABLE_RECORD_BUDGET_BYTES + 1);
    drop(connection);

    let store = open_app_sql_store(root.path()).unwrap();
    assert!(matches!(
        get_workspace_session(&store),
        Err(shared_errors::Error::Store {
            operation: "durable_oversized",
            table,
            ..
        }) if table == "durable_workspace_session"
    ));
    assert!(matches!(
        list_provider_profiles(&store),
        Err(shared_errors::Error::Store {
            operation: "durable_oversized",
            table,
            ..
        }) if table == "durable_provider_profiles"
    ));
    assert!(matches!(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        Err(shared_errors::Error::Store {
            operation: "durable_oversized",
            table,
            ..
        }) if table == "durable_authorized_repositories"
    ));
}

#[test]
fn every_durable_table_rejects_oversized_inserts_and_updates() {
    let root = tempfile::tempdir().unwrap();
    let path = sql_database_path(root.path());
    let connection = open_migrated(&path).unwrap();
    drop(connection);
    let connection = rusqlite::Connection::open(path).unwrap();
    let within_budget = vec![0_u8; DURABLE_RECORD_BUDGET_BYTES];
    let oversized = vec![0_u8; DURABLE_RECORD_BUDGET_BYTES + 1];
    for (table, secured) in DURABLE_TABLES {
        if secured {
            let insert = format!(
                "INSERT INTO {table} (grantee, record_key, payload) VALUES ('gui', ?1, ?2)"
            );
            assert!(connection.execute(&insert, params!["too-large", &oversized]).is_err());
            connection.execute(&insert, params!["key", &within_budget]).unwrap();
        } else {
            let insert = format!("INSERT INTO {table} (record_key, payload) VALUES (?1, ?2)");
            assert!(connection.execute(&insert, params!["too-large", &oversized]).is_err());
            connection.execute(&insert, params!["key", &within_budget]).unwrap();
        }
        let update = format!("UPDATE {table} SET payload = ?1 WHERE record_key = 'key'");
        assert!(connection.execute(&update, params![&oversized]).is_err());
        let preserved: Vec<u8> = connection
            .query_row(
                &format!("SELECT payload FROM {table} WHERE record_key = 'key'"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(preserved, within_budget, "{table}");
    }
}

#[test]
fn every_durable_table_rejects_oversized_text_inserts_and_updates() {
    let root = tempfile::tempdir().unwrap();
    let path = sql_database_path(root.path());
    let connection = open_migrated(&path).unwrap();
    drop(connection);
    let connection = rusqlite::Connection::open(path).unwrap();
    let within_budget = MULTIBYTE_TEXT.repeat(DURABLE_RECORD_BUDGET_BYTES / MULTIBYTE_TEXT.len());
    let oversized = format!("{within_budget}{MULTIBYTE_TEXT}");
    assert_eq!(within_budget.len(), DURABLE_RECORD_BUDGET_BYTES);
    assert!(oversized.len() > DURABLE_RECORD_BUDGET_BYTES);
    assert!(oversized.chars().count() < DURABLE_RECORD_BUDGET_BYTES);

    for (table, secured) in DURABLE_TABLES {
        let insert = if secured {
            format!("INSERT INTO {table} (grantee, record_key, payload) VALUES ('gui', ?1, ?2)")
        } else {
            format!("INSERT INTO {table} (record_key, payload) VALUES (?1, ?2)")
        };
        assert!(connection.execute(&insert, params!["too-large", &oversized]).is_err(), "{table}");
        connection.execute(&insert, params!["key", &within_budget]).unwrap();

        let storage_type: String = connection
            .query_row(
                &format!("SELECT typeof(payload) FROM {table} WHERE record_key = 'key'"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(storage_type, "text", "{table}");

        let update = format!("UPDATE {table} SET payload = ?1 WHERE record_key = 'key'");
        assert!(connection.execute(&update, params![&oversized]).is_err(), "{table}");
        let preserved: String = connection
            .query_row(
                &format!("SELECT payload FROM {table} WHERE record_key = 'key'"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(preserved, within_budget, "{table}");
    }
}
