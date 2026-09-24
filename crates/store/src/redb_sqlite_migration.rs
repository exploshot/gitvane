use crate::error::store_err;
use crate::error::store_failure;
use std::collections::BTreeMap;
use std::path::Path;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use redb::{Database, ReadableTable, TableDefinition, TableHandle, WriteTransaction};
use shared_errors::Result;
use shared_types::repository_configuration::SCOPE_KEY_SEPARATOR;

use crate::account_registry;
use crate::authorized_repository;
use crate::durable;
use crate::issue_tracker;
use crate::remote_consent;
use crate::repository_configuration;
use crate::schema::{
    ACCOUNT_REGISTRY_TABLE, APP_SETTINGS_TABLE, AUTHORIZED_REPOSITORY_TABLE, META_TABLE,
    PROVIDER_PROFILES_TABLE, REMOTE_DEPLOYMENT_CONSENT_TABLE, REPOSITORY_CONFIGURATION_TABLE,
    SCHEMA_VERSION_KEY, TRACKER_BINDINGS_TABLE, TRACKER_CONNECTIONS_TABLE, WORKSPACE_SESSION_TABLE,
    WORKTREE_VIEW_STATE_TABLE,
};
use crate::sql::durable_records;
use crate::sql::error::{sql_err, write_transaction};
use crate::sql::tables::{
    DURABLE_ACCOUNT_REGISTRY_TABLE, DURABLE_APP_SETTINGS_TABLE,
    DURABLE_AUTHORIZED_REPOSITORIES_TABLE, DURABLE_IMPORT_COMPLETION_TABLE,
    DURABLE_PROVIDER_PROFILES_TABLE, DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
    DURABLE_REPOSITORY_CONFIGURATION_TABLE, DURABLE_TRACKER_BINDINGS_TABLE,
    DURABLE_TRACKER_CONNECTIONS_TABLE, DURABLE_WORKSPACE_SESSION_TABLE,
    DURABLE_WORKTREE_VIEW_STATE_TABLE,
};
use crate::view_state;
use crate::SqlStore;

pub const LEGACY_DURABLE_MIGRATION_ID: &str = "redb-durable-v12";
pub const FRESH_DURABLE_MIGRATION_ID: &str = "fresh-durable-v12";
pub const LEGACY_DURABLE_TABLE_COUNT: usize = 10;
const LEGACY_SCHEMA_VERSION: u32 = 11;
const FINALIZED_CACHE_SCHEMA_VERSION: u32 = 12;
const GUI_GRANTEE: &str = "gui";
const MIGRATION_OPERATION: &str = "migrate_legacy_durable_state";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyDurableMigration {
    Migrated { counts: BTreeMap<String, u64> },
    FinalizedRecovery,
    AlreadyFinalized,
}

enum LegacySqlImport {
    Imported { counts: BTreeMap<String, u64> },
    AlreadyImported,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompletionKind {
    Legacy,
    Fresh,
}

#[derive(Debug, QueryableByName)]
struct CompletionRow {
    #[diesel(sql_type = Text)]
    migration_id: String,
    #[diesel(sql_type = Text)]
    source_path: String,
    #[diesel(sql_type = BigInt)]
    source_version: i64,
    #[diesel(sql_type = Text)]
    imported_counts: String,
}

pub fn migrate_legacy_durable_state(
    database: &Database,
    store: &SqlStore,
    source_path: &Path,
) -> Result<LegacyDurableMigration> {
    let source_path = source_path
        .to_str()
        .ok_or_else(|| {
            store_failure(
                MIGRATION_OPERATION,
                DURABLE_IMPORT_COMPLETION_TABLE,
                "source path is not UTF-8",
            )
        })?
        .to_owned();
    let legacy_write =
        database.begin_write().map_err(store_err("begin_write", META_TABLE.name()))?;
    let source_version = legacy_schema_version(&legacy_write)?;
    let marker = completion_kind(store, &source_path)?;
    if source_version == FINALIZED_CACHE_SCHEMA_VERSION
        || source_version == crate::schema::SCHEMA_VERSION
    {
        if marker.is_none() {
            return Err(store_failure(
                MIGRATION_OPERATION,
                DURABLE_IMPORT_COMPLETION_TABLE,
                "schema 12 requires a completion marker",
            ));
        }
        validate_finalized_store(&legacy_write)?;
        legacy_write.commit().map_err(store_err("commit", META_TABLE.name()))?;
        return Ok(LegacyDurableMigration::AlreadyFinalized);
    }
    crate::db::prepare_legacy_durable_schema(&legacy_write, source_version)?;
    let source_version = legacy_schema_version(&legacy_write)?;
    if source_version != LEGACY_SCHEMA_VERSION {
        return Err(store_failure(
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            "legacy durable preparation did not reach schema version 11",
        ));
    }
    validate_legacy_tables(&legacy_write)?;
    if marker == Some(CompletionKind::Fresh) {
        return Err(store_failure(
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            "fresh completion marker cannot finalize schema 11",
        ));
    }
    if marker == Some(CompletionKind::Legacy) {
        finalize_legacy_store(&legacy_write)?;
        legacy_write.commit().map_err(store_err("commit", META_TABLE.name()))?;
        return Ok(LegacyDurableMigration::FinalizedRecovery);
    }

    let app_settings = read_rows(&legacy_write, APP_SETTINGS_TABLE, |_, value| {
        durable::validate_legacy_app_settings(value)
    })?;
    let workspace_sessions = read_rows(&legacy_write, WORKSPACE_SESSION_TABLE, |_, value| {
        durable::validate_legacy_workspace_session(value)
    })?;
    let view_states = read_rows(&legacy_write, WORKTREE_VIEW_STATE_TABLE, |key, value| {
        view_state::validate_legacy_view_state(key, value)
    })?;
    let provider_profiles = read_rows(&legacy_write, PROVIDER_PROFILES_TABLE, |key, value| {
        crate::provider_profiles::decode_profile(key, value).map(drop)
    })?;
    let authorized_repositories =
        read_rows(&legacy_write, AUTHORIZED_REPOSITORY_TABLE, |key, value| {
            authorized_repository::decode_grant(key, value).map(drop)
        })?;
    let remote_consents =
        read_rows(&legacy_write, REMOTE_DEPLOYMENT_CONSENT_TABLE, |key, value| {
            remote_consent::decode_grant(key, value).map(drop)
        })?;
    let configurations = read_rows(&legacy_write, REPOSITORY_CONFIGURATION_TABLE, |key, value| {
        let identity =
            key.split_once(SCOPE_KEY_SEPARATOR).map(|(identity, _)| identity).ok_or_else(|| {
                store_failure(
                    MIGRATION_OPERATION,
                    DURABLE_IMPORT_COMPLETION_TABLE,
                    "repository configuration key is invalid",
                )
            })?;
        repository_configuration::decode(identity, key, value).map(drop)
    })?;
    let account_registries = read_rows(&legacy_write, ACCOUNT_REGISTRY_TABLE, |_, value| {
        account_registry::decode(value).map(drop)
    })?;
    let tracker_connections = read_rows(&legacy_write, TRACKER_CONNECTIONS_TABLE, |key, value| {
        issue_tracker::validate_legacy_tracker_connection(key, value)
    })?;
    let tracker_bindings = read_rows(&legacy_write, TRACKER_BINDINGS_TABLE, |key, value| {
        issue_tracker::validate_legacy_tracker_binding(key, value)
    })?;

    let groups = [
        (DURABLE_APP_SETTINGS_TABLE, app_settings),
        (DURABLE_WORKSPACE_SESSION_TABLE, workspace_sessions),
        (DURABLE_WORKTREE_VIEW_STATE_TABLE, view_states),
        (DURABLE_PROVIDER_PROFILES_TABLE, provider_profiles),
        (DURABLE_REPOSITORY_CONFIGURATION_TABLE, configurations),
        (DURABLE_ACCOUNT_REGISTRY_TABLE, account_registries),
        (DURABLE_TRACKER_CONNECTIONS_TABLE, tracker_connections),
        (DURABLE_TRACKER_BINDINGS_TABLE, tracker_bindings),
    ];
    let mut counts = BTreeMap::new();
    for (table, rows) in &groups {
        counts.insert((*table).to_owned(), rows.len() as u64);
    }
    counts.insert(
        DURABLE_AUTHORIZED_REPOSITORIES_TABLE.to_owned(),
        authorized_repositories.len() as u64,
    );
    counts.insert(DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE.to_owned(), remote_consents.len() as u64);
    if counts.len() != LEGACY_DURABLE_TABLE_COUNT {
        return Err(store_failure(
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            "legacy durable table registry is incomplete",
        ));
    }
    let counts_json = serde_json::to_string(&counts).map_err(|error| {
        store_failure(MIGRATION_OPERATION, DURABLE_IMPORT_COMPLETION_TABLE, &error.to_string())
    })?;

    let outcome = store.call_blocking(move |connection| {
        write_transaction(
            connection,
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            |connection| {
                if completion_kind_connection(connection, &source_path)?.is_some() {
                    return Ok(LegacySqlImport::AlreadyImported);
                }
                for (table, rows) in &groups {
                    for (key, payload) in rows {
                        durable_records::put_if_absent_or_same(connection, table, key, payload)?;
                    }
                }
                for (key, payload) in &authorized_repositories {
                    durable_records::security_put_if_absent_or_same(
                        connection,
                        DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                        GUI_GRANTEE,
                        key,
                        payload,
                    )?;
                }
                for (key, payload) in &remote_consents {
                    durable_records::security_put_if_absent_or_same(
                        connection,
                        DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
                        GUI_GRANTEE,
                        key,
                        payload,
                    )?;
                }
                diesel::sql_query(format!(
                    "INSERT INTO {DURABLE_IMPORT_COMPLETION_TABLE} \
                 (singleton, migration_id, source_path, source_version, imported_counts) \
                 VALUES (1, ?1, ?2, ?3, ?4)"
                ))
                .bind::<Text, _>(LEGACY_DURABLE_MIGRATION_ID)
                .bind::<Text, _>(&source_path)
                .bind::<BigInt, _>(i64::from(LEGACY_SCHEMA_VERSION))
                .bind::<Text, _>(&counts_json)
                .execute(connection)
                .map(drop)
                .map_err(sql_err(MIGRATION_OPERATION, DURABLE_IMPORT_COMPLETION_TABLE))?;
                Ok(LegacySqlImport::Imported { counts })
            },
        )
    })?;
    finalize_legacy_store(&legacy_write)?;
    legacy_write.commit().map_err(store_err("commit", META_TABLE.name()))?;
    Ok(match outcome {
        LegacySqlImport::Imported { counts } => LegacyDurableMigration::Migrated { counts },
        LegacySqlImport::AlreadyImported => LegacyDurableMigration::FinalizedRecovery,
    })
}

pub fn initialize_fresh_durable_state(store: &SqlStore, source_path: &Path) -> Result<()> {
    let source_path = source_path
        .to_str()
        .ok_or_else(|| {
            store_failure(
                MIGRATION_OPERATION,
                DURABLE_IMPORT_COMPLETION_TABLE,
                "source path is not UTF-8",
            )
        })?
        .to_owned();
    let counts: BTreeMap<String, u64> =
        durable_table_names().into_iter().map(|table| (table.to_owned(), 0)).collect();
    let counts_json = serde_json::to_string(&counts).map_err(|error| {
        store_failure(MIGRATION_OPERATION, DURABLE_IMPORT_COMPLETION_TABLE, &error.to_string())
    })?;
    store.call_blocking(move |connection| {
        write_transaction(
            connection,
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            |connection| {
                if completion_kind_connection(connection, &source_path)?.is_some() {
                    return Ok(());
                }
                diesel::sql_query(format!(
                    "INSERT INTO {DURABLE_IMPORT_COMPLETION_TABLE} \
                 (singleton, migration_id, source_path, source_version, imported_counts) \
                 VALUES (1, ?1, ?2, 0, ?3)"
                ))
                .bind::<Text, _>(FRESH_DURABLE_MIGRATION_ID)
                .bind::<Text, _>(&source_path)
                .bind::<Text, _>(&counts_json)
                .execute(connection)
                .map(drop)
                .map_err(sql_err(MIGRATION_OPERATION, DURABLE_IMPORT_COMPLETION_TABLE))
            },
        )
    })
}

pub fn has_valid_legacy_durable_completion(store: &SqlStore, source_path: &Path) -> Result<bool> {
    let source_path = source_path
        .to_str()
        .ok_or_else(|| {
            store_failure(
                MIGRATION_OPERATION,
                DURABLE_IMPORT_COMPLETION_TABLE,
                "source path is not UTF-8",
            )
        })?
        .to_owned();
    completion_kind(store, &source_path).map(|completion| completion.is_some())
}

fn completion_kind(store: &SqlStore, source_path: &str) -> Result<Option<CompletionKind>> {
    let source_path = source_path.to_owned();
    store.call_blocking(move |connection| completion_kind_connection(connection, &source_path))
}

fn completion_kind_connection(
    connection: &mut SqliteConnection,
    source_path: &str,
) -> Result<Option<CompletionKind>> {
    let marker = diesel::sql_query(format!(
        "SELECT migration_id, source_path, source_version, imported_counts \
         FROM {DURABLE_IMPORT_COMPLETION_TABLE} WHERE singleton = 1"
    ))
    .get_result::<CompletionRow>(connection)
    .optional()
    .map_err(sql_err(MIGRATION_OPERATION, DURABLE_IMPORT_COMPLETION_TABLE))?;
    match marker {
        Some(marker) => validate_completion_marker(marker, source_path).map(Some),
        None => Ok(None),
    }
}

fn validate_completion_marker(marker: CompletionRow, source_path: &str) -> Result<CompletionKind> {
    let (kind, expected_version) = match marker.migration_id.as_str() {
        LEGACY_DURABLE_MIGRATION_ID => (CompletionKind::Legacy, i64::from(LEGACY_SCHEMA_VERSION)),
        FRESH_DURABLE_MIGRATION_ID => (CompletionKind::Fresh, 0),
        _ => {
            return Err(store_failure(
                MIGRATION_OPERATION,
                DURABLE_IMPORT_COMPLETION_TABLE,
                "completion marker has an unsupported migration identifier",
            ))
        }
    };
    if marker.source_version != expected_version {
        return Err(store_failure(
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            "completion marker has an unsupported source version",
        ));
    }
    let counts: BTreeMap<String, u64> =
        serde_json::from_str(&marker.imported_counts).map_err(|_| {
            store_failure(
                MIGRATION_OPERATION,
                DURABLE_IMPORT_COMPLETION_TABLE,
                "completion marker counts are malformed",
            )
        })?;
    let expected = durable_table_names();
    if counts.len() != expected.len()
        || counts.keys().any(|table| !expected.contains(&table.as_str()))
    {
        return Err(store_failure(
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            "completion marker counts are incomplete",
        ));
    }
    if marker.migration_id == FRESH_DURABLE_MIGRATION_ID && counts.values().any(|count| *count != 0)
    {
        return Err(store_failure(
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            "fresh completion marker records imported data",
        ));
    }
    if marker.source_path != source_path {
        return Err(store_failure(
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            "completion marker belongs to another legacy source",
        ));
    }
    Ok(kind)
}

fn durable_table_names() -> [&'static str; LEGACY_DURABLE_TABLE_COUNT] {
    [
        DURABLE_APP_SETTINGS_TABLE,
        DURABLE_WORKSPACE_SESSION_TABLE,
        DURABLE_WORKTREE_VIEW_STATE_TABLE,
        DURABLE_PROVIDER_PROFILES_TABLE,
        DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
        DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
        DURABLE_REPOSITORY_CONFIGURATION_TABLE,
        DURABLE_ACCOUNT_REGISTRY_TABLE,
        DURABLE_TRACKER_CONNECTIONS_TABLE,
        DURABLE_TRACKER_BINDINGS_TABLE,
    ]
}

fn legacy_schema_version(transaction: &WriteTransaction) -> Result<u32> {
    let meta =
        transaction.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
    let version = {
        let value = meta.get(SCHEMA_VERSION_KEY).map_err(store_err("get", META_TABLE.name()))?;
        value.map(|value| value.value())
    };
    version.ok_or_else(|| {
        store_failure(
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            "legacy store has no schema version",
        )
    })
}

fn finalize_legacy_store(transaction: &WriteTransaction) -> Result<()> {
    for table in legacy_durable_tables() {
        if !transaction.delete_table(table).map_err(store_err("delete_table", table.name()))? {
            return Err(store_failure(
                MIGRATION_OPERATION,
                DURABLE_IMPORT_COMPLETION_TABLE,
                "legacy durable table disappeared during finalization",
            ));
        }
    }
    let mut meta =
        transaction.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
    meta.insert(SCHEMA_VERSION_KEY, FINALIZED_CACHE_SCHEMA_VERSION)
        .map_err(store_err("insert", META_TABLE.name()))?;
    Ok(())
}

fn legacy_durable_tables(
) -> [TableDefinition<'static, &'static str, &'static [u8]>; LEGACY_DURABLE_TABLE_COUNT] {
    [
        APP_SETTINGS_TABLE,
        WORKSPACE_SESSION_TABLE,
        WORKTREE_VIEW_STATE_TABLE,
        PROVIDER_PROFILES_TABLE,
        AUTHORIZED_REPOSITORY_TABLE,
        REMOTE_DEPLOYMENT_CONSENT_TABLE,
        REPOSITORY_CONFIGURATION_TABLE,
        ACCOUNT_REGISTRY_TABLE,
        TRACKER_CONNECTIONS_TABLE,
        TRACKER_BINDINGS_TABLE,
    ]
}

fn validate_legacy_tables(transaction: &WriteTransaction) -> Result<()> {
    let tables: std::collections::BTreeSet<String> = transaction
        .list_tables()
        .map_err(store_err("list_tables", META_TABLE.name()))?
        .map(|table| table.name().to_owned())
        .collect();
    for table in legacy_table_names() {
        if !tables.contains(table) {
            return Err(store_failure(
                MIGRATION_OPERATION,
                DURABLE_IMPORT_COMPLETION_TABLE,
                "legacy durable table is missing",
            ));
        }
    }
    Ok(())
}

fn validate_finalized_store(transaction: &WriteTransaction) -> Result<()> {
    let tables: std::collections::BTreeSet<String> = transaction
        .list_tables()
        .map_err(store_err("list_tables", META_TABLE.name()))?
        .map(|table| table.name().to_owned())
        .collect();
    if legacy_durable_tables().iter().any(|table| tables.contains(table.name())) {
        return Err(store_failure(
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            "schema 12 retains a legacy durable table",
        ));
    }
    Ok(())
}

fn legacy_table_names() -> [&'static str; LEGACY_DURABLE_TABLE_COUNT + 1] {
    [
        META_TABLE.name(),
        APP_SETTINGS_TABLE.name(),
        WORKSPACE_SESSION_TABLE.name(),
        WORKTREE_VIEW_STATE_TABLE.name(),
        PROVIDER_PROFILES_TABLE.name(),
        AUTHORIZED_REPOSITORY_TABLE.name(),
        REMOTE_DEPLOYMENT_CONSENT_TABLE.name(),
        REPOSITORY_CONFIGURATION_TABLE.name(),
        ACCOUNT_REGISTRY_TABLE.name(),
        TRACKER_CONNECTIONS_TABLE.name(),
        TRACKER_BINDINGS_TABLE.name(),
    ]
}

fn read_rows<F>(
    transaction: &WriteTransaction,
    table: TableDefinition<'static, &'static str, &'static [u8]>,
    validate: F,
) -> Result<Vec<(String, Vec<u8>)>>
where
    F: Fn(&str, &[u8]) -> Result<()>,
{
    let table_reader =
        transaction.open_table(table).map_err(store_err("open_table", table.name()))?;
    let mut rows = Vec::new();
    for row in table_reader.iter().map_err(store_err("iter", table.name()))? {
        let (key, value) = row.map_err(store_err("read", table.name()))?;
        validate(key.value(), value.value())?;
        rows.push((key.value().to_owned(), value.value().to_vec()));
    }
    Ok(rows)
}
