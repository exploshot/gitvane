use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom};
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use diesel::prelude::*;
use redb::{Database, ReadableTable, TableDefinition, TableHandle, WriteTransaction};
use serde::{Deserialize, Serialize};
use shared_errors::Result;
use shared_types::repository_configuration::SCOPE_KEY_SEPARATOR;

use crate::SqlStore;
use crate::account_registry;
use crate::authorized_repository;
use crate::durable;
use crate::error::{store_err, store_failure};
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
use crate::sql::error::{sql_err, sql_failure, write_transaction};
use crate::sql::schema::durable_import_completion;
use crate::sql::tables::{
    DURABLE_ACCOUNT_REGISTRY_TABLE, DURABLE_APP_SETTINGS_TABLE,
    DURABLE_AUTHORIZED_REPOSITORIES_TABLE, DURABLE_IMPORT_COMPLETION_TABLE,
    DURABLE_PROVIDER_PROFILES_TABLE, DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
    DURABLE_REPOSITORY_CONFIGURATION_TABLE, DURABLE_TRACKER_BINDINGS_TABLE,
    DURABLE_TRACKER_CONNECTIONS_TABLE, DURABLE_WORKSPACE_SESSION_TABLE,
    DURABLE_WORKTREE_VIEW_STATE_TABLE,
};
use crate::view_state;

pub const LEGACY_DURABLE_MIGRATION_ID: &str = "redb-durable-v12";
pub const FRESH_DURABLE_MIGRATION_ID: &str = "fresh-durable-v12";
pub const LEGACY_DURABLE_TABLE_COUNT: usize = 10;
const LEGACY_SCHEMA_VERSION: u32 = 11;
const FINALIZED_CACHE_SCHEMA_VERSION: u32 = 12;
const GUI_GRANTEE: &str = "gui";
const MIGRATION_OPERATION: &str = "migrate_legacy_durable_state";
const IMPORT_RECORD_OPERATION: &str = "durable_put_if_absent_or_same";
const IMPORT_SECURITY_RECORD_OPERATION: &str = "durable_security_put_if_absent_or_same";
const IMPORT_CONFLICT: &str = "existing durable record conflicts with legacy migration";
const IMPORT_SECURITY_CONFLICT: &str =
    "existing durable security record conflicts with legacy migration";
const COMPLETION_SINGLETON: i32 = 1;
pub(crate) const LEGACY_ROW_CHANNEL_CAPACITY: usize = 0;
pub(crate) const LEGACY_IMPORT_BATCH_ROWS: u64 = 32;
pub(crate) const LEGACY_IMPORT_WRITER_BUDGET: Duration = Duration::from_secs(3);

pub(crate) struct LegacyRow {
    pub(crate) table: &'static str,
    pub(crate) security: bool,
    pub(crate) key: String,
    pub(crate) payload: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct SpoolRow {
    table_index: usize,
    security: bool,
    key: String,
    payload: Vec<u8>,
}

pub(crate) enum LegacyRowMessage {
    Row(LegacyRow),
    Failed(shared_errors::Error),
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyDurableMigration {
    Migrated { counts: BTreeMap<String, u64> },
    FinalizedRecovery,
    AlreadyFinalized,
}

pub(crate) enum LegacySqlImport {
    Imported { counts: BTreeMap<String, u64> },
    AlreadyImported,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompletionKind {
    Legacy,
    Fresh,
}

#[derive(Debug, Queryable, Selectable)]
#[diesel(table_name = durable_import_completion)]
struct CompletionRow {
    singleton: i32,
    migration_id: String,
    source_path: String,
    source_version: i32,
    imported_counts: String,
}

#[derive(Insertable)]
#[diesel(table_name = durable_import_completion)]
struct NewCompletionRow<'a> {
    singleton: i32,
    migration_id: &'a str,
    source_path: &'a str,
    source_version: i32,
    imported_counts: &'a str,
}

pub fn migrate_legacy_durable_state(
    database: &Database,
    store: &SqlStore,
    source_path: &Path,
) -> Result<LegacyDurableMigration> {
    let source_path =
        source_path.to_str().ok_or_else(|| migration_error("source path is not UTF-8"))?.to_owned();
    let legacy_write =
        database.begin_write().map_err(store_err("begin_write", META_TABLE.name()))?;
    let source_version = legacy_schema_version(&legacy_write)?;
    let marker = completion_kind(store, &source_path)?;
    if (FINALIZED_CACHE_SCHEMA_VERSION..=crate::schema::SCHEMA_VERSION).contains(&source_version) {
        if marker.is_none() {
            return Err(migration_error("schema 12 requires a completion marker"));
        }
        validate_finalized_store(&legacy_write)?;
        legacy_write.commit().map_err(store_err("commit", META_TABLE.name()))?;
        return Ok(LegacyDurableMigration::AlreadyFinalized);
    }
    crate::db::prepare_legacy_durable_schema(&legacy_write, source_version)?;
    let source_version = legacy_schema_version(&legacy_write)?;
    if source_version != LEGACY_SCHEMA_VERSION {
        return Err(migration_error("legacy durable preparation did not reach schema version 11"));
    }
    validate_legacy_tables(&legacy_write)?;
    if marker == Some(CompletionKind::Fresh) {
        return Err(migration_error("fresh completion marker cannot finalize schema 11"));
    }
    if marker == Some(CompletionKind::Legacy) {
        finalize_legacy_store(&legacy_write)?;
        legacy_write.commit().map_err(store_err("commit", META_TABLE.name()))?;
        return Ok(LegacyDurableMigration::FinalizedRecovery);
    }

    let (sender, receiver) = sync_channel(LEGACY_ROW_CHANNEL_CAPACITY);
    let outcome = std::thread::scope(|scope| {
        let legacy_source = &legacy_write;
        let producer = scope.spawn(move || {
            if let Err(error) = stream_legacy_rows(legacy_source, &sender) {
                sender.send(LegacyRowMessage::Failed(error)).map_err(|_| {
                    migration_error("SQL import stopped before source streaming completed")
                })?;
            } else {
                sender.send(LegacyRowMessage::Complete).map_err(|_| {
                    migration_error("SQL import stopped before source streaming completed")
                })?;
            }
            Ok::<(), shared_errors::Error>(())
        });
        let imported = store.call_blocking(move |connection| {
            import_legacy_rows(connection, &source_path, receiver)
        });
        let produced = producer
            .join()
            .map_err(|_| migration_error("legacy row reader stopped unexpectedly"))?;
        match imported {
            Ok(LegacySqlImport::AlreadyImported) => Ok(LegacySqlImport::AlreadyImported),
            Ok(outcome) => {
                produced?;
                Ok(outcome)
            }
            Err(error) => Err(error),
        }
    })?;
    finalize_legacy_store(&legacy_write)?;
    legacy_write.commit().map_err(store_err("commit", META_TABLE.name()))?;
    Ok(match outcome {
        LegacySqlImport::Imported { counts } => LegacyDurableMigration::Migrated { counts },
        LegacySqlImport::AlreadyImported => LegacyDurableMigration::FinalizedRecovery,
    })
}

pub(crate) fn import_legacy_rows(
    connection: &mut SqliteConnection,
    source_path: &str,
    receiver: Receiver<LegacyRowMessage>,
) -> Result<LegacySqlImport> {
    if completion_kind_connection(connection, source_path)?.is_some() {
        return Ok(LegacySqlImport::AlreadyImported);
    }
    let mut counts: BTreeMap<String, u64> =
        durable_table_names().into_iter().map(|table| (table.to_owned(), 0)).collect();
    if counts.len() != LEGACY_DURABLE_TABLE_COUNT {
        return Err(migration_error("legacy durable table registry is incomplete"));
    }
    let mut spool = tempfile::tempfile().map_err(|error| migration_error(&error.to_string()))?;
    let mut row_count = 0_u64;
    loop {
        let row = match receiver.recv() {
            Ok(LegacyRowMessage::Row(row)) => row,
            Ok(LegacyRowMessage::Failed(error)) => return Err(error),
            Ok(LegacyRowMessage::Complete) => break,
            Err(_) => return Err(migration_error("legacy row reader stopped unexpectedly")),
        };
        let payload = if row.table == DURABLE_REPOSITORY_CONFIGURATION_TABLE {
            repository_configuration::upgrade_payload(&row.key, &row.payload)?
        } else {
            row.payload
        };
        let existing = if row.security {
            durable_records::security_get(connection, row.table, GUI_GRANTEE, &row.key)?
        } else {
            durable_records::get(connection, row.table, &row.key)?
        };
        if existing.as_ref().is_some_and(|existing| existing != &payload) {
            let (operation, detail) = if row.security {
                (IMPORT_SECURITY_RECORD_OPERATION, IMPORT_SECURITY_CONFLICT)
            } else {
                (IMPORT_RECORD_OPERATION, IMPORT_CONFLICT)
            };
            return Err(sql_failure(operation, row.table, detail.to_owned()));
        }
        let count = counts
            .get_mut(row.table)
            .ok_or_else(|| migration_error("legacy durable table registry is incomplete"))?;
        *count =
            count.checked_add(1).ok_or_else(|| migration_error("legacy row count overflow"))?;
        let table_index = durable_table_names()
            .iter()
            .position(|table| *table == row.table)
            .ok_or_else(|| migration_error("legacy durable table registry is incomplete"))?;
        bincode::serialize_into(
            &mut spool,
            &SpoolRow { table_index, security: row.security, key: row.key, payload },
        )
        .map_err(|error| migration_error(&error.to_string()))?;
        row_count =
            row_count.checked_add(1).ok_or_else(|| migration_error("legacy row count overflow"))?;
    }
    spool.seek(SeekFrom::Start(0)).map_err(|error| migration_error(&error.to_string()))?;
    let counts_json =
        serde_json::to_string(&counts).map_err(|error| migration_error(&error.to_string()))?;
    let source_version = i32::try_from(LEGACY_SCHEMA_VERSION)
        .map_err(|error| migration_error(&error.to_string()))?;
    let mut remaining = row_count;
    while remaining > 0 {
        let (written, completed) = write_transaction(
            connection,
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            |connection| {
                let started = Instant::now();
                let mut written = 0;
                while written < remaining && written < LEGACY_IMPORT_BATCH_ROWS {
                    if written > 0 && !legacy_import_writer_budget_remaining(started) {
                        break;
                    }
                    let row: SpoolRow = bincode::deserialize_from(&mut spool)
                        .map_err(|error| migration_error(&error.to_string()))?;
                    let table =
                        durable_table_names().get(row.table_index).copied().ok_or_else(|| {
                            migration_error("legacy durable table registry is incomplete")
                        })?;
                    if row.security {
                        durable_records::security_put_if_absent_or_same(
                            connection,
                            table,
                            GUI_GRANTEE,
                            &row.key,
                            &row.payload,
                        )?;
                    } else {
                        durable_records::put_if_absent_or_same(
                            connection,
                            table,
                            &row.key,
                            &row.payload,
                        )?;
                    }
                    written += 1;
                }
                let completed =
                    written == remaining && legacy_import_writer_budget_remaining(started);
                if completed {
                    write_legacy_completion(connection, source_path, source_version, &counts_json)?;
                }
                Ok((written, completed))
            },
        )?;
        remaining -= written;
        if completed {
            return Ok(LegacySqlImport::Imported { counts });
        }
    }
    write_transaction(
        connection,
        MIGRATION_OPERATION,
        DURABLE_IMPORT_COMPLETION_TABLE,
        |connection| write_legacy_completion(connection, source_path, source_version, &counts_json),
    )?;
    Ok(LegacySqlImport::Imported { counts })
}

fn write_legacy_completion(
    connection: &mut SqliteConnection,
    source_path: &str,
    source_version: i32,
    counts_json: &str,
) -> Result<()> {
    diesel::insert_into(durable_import_completion::table)
        .values(NewCompletionRow {
            singleton: COMPLETION_SINGLETON,
            migration_id: LEGACY_DURABLE_MIGRATION_ID,
            source_path,
            source_version,
            imported_counts: counts_json,
        })
        .execute(connection)
        .map(drop)
        .map_err(sql_err(MIGRATION_OPERATION, DURABLE_IMPORT_COMPLETION_TABLE))
}

pub(crate) fn legacy_import_writer_budget_remaining(started: Instant) -> bool {
    started.elapsed() < LEGACY_IMPORT_WRITER_BUDGET
}

fn stream_legacy_rows(
    transaction: &WriteTransaction,
    sender: &SyncSender<LegacyRowMessage>,
) -> Result<()> {
    read_rows(
        transaction,
        APP_SETTINGS_TABLE,
        DURABLE_APP_SETTINGS_TABLE,
        false,
        |_, value| durable::validate_legacy_app_settings(value),
        sender,
    )?;
    read_rows(
        transaction,
        WORKSPACE_SESSION_TABLE,
        DURABLE_WORKSPACE_SESSION_TABLE,
        false,
        |_, value| durable::validate_legacy_workspace_session(value),
        sender,
    )?;
    read_rows(
        transaction,
        WORKTREE_VIEW_STATE_TABLE,
        DURABLE_WORKTREE_VIEW_STATE_TABLE,
        false,
        view_state::validate_legacy_view_state,
        sender,
    )?;
    read_rows(
        transaction,
        PROVIDER_PROFILES_TABLE,
        DURABLE_PROVIDER_PROFILES_TABLE,
        false,
        |key, value| crate::provider_profiles::decode_profile(key, value).map(drop),
        sender,
    )?;
    read_rows(
        transaction,
        AUTHORIZED_REPOSITORY_TABLE,
        DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
        true,
        |key, value| authorized_repository::decode_grant(key, value).map(drop),
        sender,
    )?;
    read_rows(
        transaction,
        REMOTE_DEPLOYMENT_CONSENT_TABLE,
        DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
        true,
        |key, value| remote_consent::decode_grant(key, value).map(drop),
        sender,
    )?;
    read_rows(
        transaction,
        REPOSITORY_CONFIGURATION_TABLE,
        DURABLE_REPOSITORY_CONFIGURATION_TABLE,
        false,
        |key, value| {
            let identity = key
                .split_once(SCOPE_KEY_SEPARATOR)
                .map(|(identity, _)| identity)
                .ok_or_else(|| migration_error("repository configuration key is invalid"))?;
            repository_configuration::decode(identity, key, value).map(drop)
        },
        sender,
    )?;
    read_rows(
        transaction,
        ACCOUNT_REGISTRY_TABLE,
        DURABLE_ACCOUNT_REGISTRY_TABLE,
        false,
        |_, value| account_registry::decode(value).map(drop),
        sender,
    )?;
    read_rows(
        transaction,
        TRACKER_CONNECTIONS_TABLE,
        DURABLE_TRACKER_CONNECTIONS_TABLE,
        false,
        issue_tracker::validate_legacy_tracker_connection,
        sender,
    )?;
    read_rows(
        transaction,
        TRACKER_BINDINGS_TABLE,
        DURABLE_TRACKER_BINDINGS_TABLE,
        false,
        issue_tracker::validate_legacy_tracker_binding,
        sender,
    )
}

pub fn initialize_fresh_durable_state(store: &SqlStore, source_path: &Path) -> Result<()> {
    let source_path =
        source_path.to_str().ok_or_else(|| migration_error("source path is not UTF-8"))?.to_owned();
    let counts: BTreeMap<String, u64> =
        durable_table_names().into_iter().map(|table| (table.to_owned(), 0)).collect();
    let counts_json =
        serde_json::to_string(&counts).map_err(|error| migration_error(&error.to_string()))?;
    store.call_blocking(move |connection| {
        write_transaction(
            connection,
            MIGRATION_OPERATION,
            DURABLE_IMPORT_COMPLETION_TABLE,
            |connection| {
                if completion_kind_connection(connection, &source_path)?.is_some() {
                    return Ok(());
                }
                diesel::insert_into(durable_import_completion::table)
                    .values(NewCompletionRow {
                        singleton: COMPLETION_SINGLETON,
                        migration_id: FRESH_DURABLE_MIGRATION_ID,
                        source_path: &source_path,
                        source_version: 0,
                        imported_counts: &counts_json,
                    })
                    .execute(connection)
                    .map(drop)
                    .map_err(sql_err(MIGRATION_OPERATION, DURABLE_IMPORT_COMPLETION_TABLE))
            },
        )
    })
}

pub fn has_valid_legacy_durable_completion(store: &SqlStore, source_path: &Path) -> Result<bool> {
    let source_path =
        source_path.to_str().ok_or_else(|| migration_error("source path is not UTF-8"))?.to_owned();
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
    let marker = durable_import_completion::table
        .find(COMPLETION_SINGLETON)
        .select(CompletionRow::as_select())
        .first::<CompletionRow>(connection)
        .optional()
        .map_err(sql_err(MIGRATION_OPERATION, DURABLE_IMPORT_COMPLETION_TABLE))?;
    match marker {
        Some(marker) => validate_completion_marker(marker, source_path).map(Some),
        None => Ok(None),
    }
}

fn validate_completion_marker(marker: CompletionRow, source_path: &str) -> Result<CompletionKind> {
    let _ = marker.singleton;
    let (kind, expected_version) = match marker.migration_id.as_str() {
        LEGACY_DURABLE_MIGRATION_ID => (CompletionKind::Legacy, i64::from(LEGACY_SCHEMA_VERSION)),
        FRESH_DURABLE_MIGRATION_ID => (CompletionKind::Fresh, 0),
        _ => {
            return Err(migration_error(
                "completion marker has an unsupported migration identifier",
            ));
        }
    };
    if i64::from(marker.source_version) != expected_version {
        return Err(migration_error("completion marker has an unsupported source version"));
    }
    let counts: BTreeMap<String, u64> = serde_json::from_str(&marker.imported_counts)
        .map_err(|_| migration_error("completion marker counts are malformed"))?;
    let expected = durable_table_names();
    if counts.len() != expected.len()
        || counts.keys().any(|table| !expected.contains(&table.as_str()))
    {
        return Err(migration_error("completion marker counts are incomplete"));
    }
    if marker.migration_id == FRESH_DURABLE_MIGRATION_ID && counts.values().any(|count| *count != 0)
    {
        return Err(migration_error("fresh completion marker records imported data"));
    }
    if marker.source_path != source_path {
        return Err(migration_error("completion marker belongs to another legacy source"));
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
    version.ok_or_else(|| migration_error("legacy store has no schema version"))
}

fn finalize_legacy_store(transaction: &WriteTransaction) -> Result<()> {
    for table in legacy_durable_tables() {
        if !transaction.delete_table(table).map_err(store_err("delete_table", table.name()))? {
            return Err(migration_error("legacy durable table disappeared during finalization"));
        }
    }
    let mut meta =
        transaction.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
    meta.insert(SCHEMA_VERSION_KEY, FINALIZED_CACHE_SCHEMA_VERSION)
        .map_err(store_err("insert", META_TABLE.name()))?;
    Ok(())
}

fn legacy_durable_tables()
-> [TableDefinition<'static, &'static str, &'static [u8]>; LEGACY_DURABLE_TABLE_COUNT] {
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
            return Err(migration_error("legacy durable table is missing"));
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
        return Err(migration_error("schema 12 retains a legacy durable table"));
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

pub(crate) fn read_rows<F>(
    transaction: &WriteTransaction,
    table: TableDefinition<'static, &'static str, &'static [u8]>,
    destination: &'static str,
    security: bool,
    validate: F,
    sender: &SyncSender<LegacyRowMessage>,
) -> Result<()>
where
    F: Fn(&str, &[u8]) -> Result<()>,
{
    let table_reader =
        transaction.open_table(table).map_err(store_err("open_table", table.name()))?;
    for row in table_reader.iter().map_err(store_err("iter", table.name()))? {
        let (key, value) = row.map_err(store_err("read", table.name()))?;
        if key.value().len() > durable::DURABLE_RECORD_BUDGET_BYTES
            || value.value().len() > durable::DURABLE_RECORD_BUDGET_BYTES
        {
            return Err(migration_error("legacy row exceeds durable record budget"));
        }
        validate(key.value(), value.value())?;
        sender
            .send(LegacyRowMessage::Row(LegacyRow {
                table: destination,
                security,
                key: key.value().to_owned(),
                payload: value.value().to_vec(),
            }))
            .map_err(|_| migration_error("SQL import stopped before source streaming completed"))?;
    }
    Ok(())
}

fn migration_error(detail: &str) -> shared_errors::Error {
    store_failure(MIGRATION_OPERATION, DURABLE_IMPORT_COMPLETION_TABLE, detail)
}
