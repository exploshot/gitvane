use std::fmt::Display;

use redb::{Database, ReadableTableMetadata, TableDefinition, TableHandle};
use serde::de::DeserializeOwned;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{AppSettings, StoreIdentity, WorkspaceSession};

use crate::schema::{
    APP_SETTINGS_CURRENT_KEY, APP_SETTINGS_TABLE, COMMIT_GRAPH_CACHE_TABLE, META_TABLE,
    SCHEMA_VERSION_KEY, STORE_FILE_NAME, WORKSPACE_SESSION_CURRENT_SLOT, WORKSPACE_SESSION_TABLE,
    WORKTREE_VIEW_STATE_TABLE,
};

pub const DURABLE_RECORD_ENCODING_VERSION: u8 = 1;
pub const DURABLE_RECORD_BUDGET_BYTES: usize = 256 * 1024;

const ENCODE_OPERATION: &str = "durable_encode";
const DECODE_OPERATION: &str = "durable_decode";
const OVERSIZED_OPERATION: &str = "durable_oversized";
const UNKNOWN_ENCODING_OPERATION: &str = "durable_unknown_encoding";
const EMPTY_VALUE_DETAIL: &str = "durable record value is empty";
const IDENTITY_OPERATION: &str = "durable_store_identity";

pub fn get_app_settings(database: &Database) -> Result<Option<AppSettings>, Error> {
    read_record(database, APP_SETTINGS_TABLE, APP_SETTINGS_CURRENT_KEY)
}

pub fn put_app_settings(database: &Database, settings: &AppSettings) -> Result<(), Error> {
    write_record(database, APP_SETTINGS_TABLE, APP_SETTINGS_CURRENT_KEY, settings)
}

pub fn get_workspace_session(database: &Database) -> Result<Option<WorkspaceSession>, Error> {
    let session: Option<WorkspaceSession> =
        read_record(database, WORKSPACE_SESSION_TABLE, WORKSPACE_SESSION_CURRENT_SLOT)?;
    if let Some(value) = &session {
        validate_workspace_session(value)?;
    }
    Ok(session)
}

pub fn put_workspace_session(database: &Database, session: &WorkspaceSession) -> Result<(), Error> {
    validate_workspace_session(session)?;
    write_record(database, WORKSPACE_SESSION_TABLE, WORKSPACE_SESSION_CURRENT_SLOT, session)
}

pub fn store_identity(database: &Database) -> Result<StoreIdentity, Error> {
    let read_txn = database.begin_read().map_err(durable_err("begin_read", META_TABLE.name()))?;
    let meta =
        read_txn.open_table(META_TABLE).map_err(durable_err("open_table", META_TABLE.name()))?;
    let schema_version = meta
        .get(SCHEMA_VERSION_KEY)
        .map_err(durable_err("get", META_TABLE.name()))?
        .map(|guard| guard.value())
        .ok_or_else(|| Error::Store {
            operation: IDENTITY_OPERATION,
            table: META_TABLE.name().to_string(),
            detail: "store has no schema version".to_string(),
        })?;

    let count =
        |table: TableDefinition<'static, &'static str, &'static [u8]>| -> Result<u64, Error> {
            read_txn
                .open_table(table)
                .map_err(durable_err("open_table", table.name()))?
                .len()
                .map_err(durable_err("len", table.name()))
        };

    let commit_graph_cache_rows = read_txn
        .open_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(durable_err("open_table", COMMIT_GRAPH_CACHE_TABLE.name()))?
        .len()
        .map_err(durable_err("len", COMMIT_GRAPH_CACHE_TABLE.name()))?;

    Ok(StoreIdentity {
        file_name: STORE_FILE_NAME.to_string(),
        schema_version,
        commit_graph_cache_rows,
        worktree_view_state_rows: count(WORKTREE_VIEW_STATE_TABLE)?,
        app_settings_rows: count(APP_SETTINGS_TABLE)?,
        workspace_session_rows: count(WORKSPACE_SESSION_TABLE)?,
    })
}

fn read_record<T: DeserializeOwned>(
    database: &Database,
    table: TableDefinition<'static, &'static str, &'static [u8]>,
    key: &str,
) -> Result<Option<T>, Error> {
    let read_txn = database.begin_read().map_err(durable_err("begin_read", table.name()))?;
    let opened = read_txn.open_table(table).map_err(durable_err("open_table", table.name()))?;
    let Some(guard) = opened.get(key).map_err(durable_err("get", table.name()))? else {
        return Ok(None);
    };
    decode_record(table, guard.value()).map(Some)
}

fn write_record<T: Serialize>(
    database: &Database,
    table: TableDefinition<'static, &'static str, &'static [u8]>,
    key: &str,
    record: &T,
) -> Result<(), Error> {
    let encoded = encode_record(table, record)?;
    let write_txn = database.begin_write().map_err(durable_err("begin_write", table.name()))?;
    {
        let mut opened =
            write_txn.open_table(table).map_err(durable_err("open_table", table.name()))?;
        opened.insert(key, encoded.as_slice()).map_err(durable_err("insert", table.name()))?;
    }
    write_txn.commit().map_err(durable_err("commit", table.name()))?;
    Ok(())
}

fn encode_record<T: Serialize>(
    table: TableDefinition<'static, &'static str, &'static [u8]>,
    record: &T,
) -> Result<Vec<u8>, Error> {
    let body = serde_json::to_vec(record).map_err(durable_err(ENCODE_OPERATION, table.name()))?;
    let mut encoded = Vec::with_capacity(1 + body.len());
    encoded.push(DURABLE_RECORD_ENCODING_VERSION);
    encoded.extend_from_slice(&body);
    if encoded.len() > DURABLE_RECORD_BUDGET_BYTES {
        return Err(Error::Store {
            operation: OVERSIZED_OPERATION,
            table: table.name().to_string(),
            detail: format!("{} bytes exceeds budget {DURABLE_RECORD_BUDGET_BYTES}", encoded.len()),
        });
    }
    Ok(encoded)
}

fn decode_record<T: DeserializeOwned>(
    table: TableDefinition<'static, &'static str, &'static [u8]>,
    bytes: &[u8],
) -> Result<T, Error> {
    let (version, body) = bytes.split_first().ok_or_else(|| Error::Store {
        operation: DECODE_OPERATION,
        table: table.name().to_string(),
        detail: EMPTY_VALUE_DETAIL.to_string(),
    })?;
    if *version != DURABLE_RECORD_ENCODING_VERSION {
        return Err(Error::Store {
            operation: UNKNOWN_ENCODING_OPERATION,
            table: table.name().to_string(),
            detail: format!(
                "unsupported durable record encoding version {version}, expected {DURABLE_RECORD_ENCODING_VERSION}"
            ),
        });
    }
    serde_json::from_slice(body).map_err(durable_err(DECODE_OPERATION, table.name()))
}

fn durable_err<E: Display>(operation: &'static str, table: &str) -> impl FnOnce(E) -> Error {
    let table = table.to_string();
    move |error| Error::Store { operation, table, detail: error.to_string() }
}

fn validate_workspace_session(session: &WorkspaceSession) -> Result<(), Error> {
    let mut ids = std::collections::HashSet::new();
    for tab in &session.tabs {
        let context_valid = match (&tab.repository_path, &tab.review) {
            (Some(path), None) => !path.trim().is_empty(),
            (None, Some(review)) => {
                !review.connection_id.trim().is_empty()
                    && !review.remote_id.trim().is_empty()
                    && !review.full_path.trim().is_empty()
                    && review.number > 0
                    && review.number <= 9_007_199_254_740_991
            }
            _ => false,
        };
        if !context_valid || tab.id.is_empty() || !ids.insert(&tab.id) {
            return Err(Error::Store { operation: "workspace_session_validate",
                table: WORKSPACE_SESSION_TABLE.name().to_owned(),
                detail: "workspace tab must have a unique identity and exactly one valid repository or review context".to_owned() });
        }
    }
    Ok(())
}
