use redb::ReadableDatabase;
use redb::{Database, ReadableTableMetadata, TableHandle};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Error;
use shared_types::{AppSettings, StoreIdentity, WorkspaceSession};

use crate::SqlStore;
use crate::error::{store_err, store_failure};
use crate::schema::{
    APP_SETTINGS_CURRENT_KEY, COMMIT_GRAPH_CACHE_TABLE, META_TABLE, SCHEMA_VERSION_KEY,
    WORKSPACE_SESSION_CURRENT_SLOT,
};
use crate::sql::PayloadBytes;
use crate::sql::durable_records;
use crate::sql::tables::{DURABLE_APP_SETTINGS_TABLE, DURABLE_WORKSPACE_SESSION_TABLE};
use crate::window_bounds::SavedWindowBounds;

pub const DURABLE_RECORD_ENCODING_VERSION: u8 = 1;
pub const DURABLE_RECORD_BUDGET_BYTES: usize = 256 * 1024;

const ENCODE_OPERATION: &str = "durable_encode";
const DECODE_OPERATION: &str = "durable_decode";
const OVERSIZED_OPERATION: &str = "durable_oversized";
const UNKNOWN_ENCODING_OPERATION: &str = "durable_unknown_encoding";
const EMPTY_VALUE_DETAIL: &str = "durable record value is empty";
const IDENTITY_OPERATION: &str = "durable_store_identity";
const SCHEDULED_ADVISORY_CORPUS_KEY: &str = "scheduled_advisory_corpus";
const WINDOW_BOUNDS_KEY: &str = "window_bounds";
const WINDOW_BOUNDS_OPERATION: &str = "window_bounds_validate";
const WINDOW_BOUNDS_UNUSABLE: &str = "saved window size is not positive and finite";

pub fn get_window_bounds(store: &SqlStore) -> Result<Option<SavedWindowBounds>, Error> {
    let table = DURABLE_APP_SETTINGS_TABLE;
    let saved: Option<SavedWindowBounds> = read_record(store, table, WINDOW_BOUNDS_KEY)?;
    if saved.as_ref().is_some_and(|saved| !saved.rect.is_usable()) {
        return Err(store_failure(WINDOW_BOUNDS_OPERATION, table, WINDOW_BOUNDS_UNUSABLE));
    }
    Ok(saved)
}

pub fn put_window_bounds(store: &SqlStore, bounds: &SavedWindowBounds) -> Result<(), Error> {
    write_record(store, DURABLE_APP_SETTINGS_TABLE, WINDOW_BOUNDS_KEY, bounds)
}

pub fn get_scheduled_advisory_corpus_snapshot(
    store: &SqlStore,
) -> Result<Option<serde_json::Value>, Error> {
    read_record(store, DURABLE_APP_SETTINGS_TABLE, SCHEDULED_ADVISORY_CORPUS_KEY)
}

pub fn put_scheduled_advisory_corpus_snapshot(
    store: &SqlStore,
    snapshot: &serde_json::Value,
) -> Result<(), Error> {
    write_record(store, DURABLE_APP_SETTINGS_TABLE, SCHEDULED_ADVISORY_CORPUS_KEY, snapshot)
}

pub fn get_app_settings(store: &SqlStore) -> Result<Option<AppSettings>, Error> {
    read_record(store, DURABLE_APP_SETTINGS_TABLE, APP_SETTINGS_CURRENT_KEY)
}

pub fn put_app_settings(store: &SqlStore, settings: &AppSettings) -> Result<(), Error> {
    write_record(store, DURABLE_APP_SETTINGS_TABLE, APP_SETTINGS_CURRENT_KEY, settings)
}

pub fn get_workspace_session(store: &SqlStore) -> Result<Option<WorkspaceSession>, Error> {
    let session: Option<WorkspaceSession> =
        read_record(store, DURABLE_WORKSPACE_SESSION_TABLE, WORKSPACE_SESSION_CURRENT_SLOT)?;
    if let Some(value) = &session {
        validate_workspace_session(value)?;
    }
    Ok(session)
}

pub fn put_workspace_session(store: &SqlStore, session: &WorkspaceSession) -> Result<(), Error> {
    validate_workspace_session(session)?;
    write_record(store, DURABLE_WORKSPACE_SESSION_TABLE, WORKSPACE_SESSION_CURRENT_SLOT, session)
}

pub fn store_identity(database: &Database, store: &SqlStore) -> Result<StoreIdentity, Error> {
    let read_txn = database.begin_read().map_err(store_err("begin_read", META_TABLE.name()))?;
    let meta =
        read_txn.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
    let schema_version = meta
        .get(SCHEMA_VERSION_KEY)
        .map_err(store_err("get", META_TABLE.name()))?
        .map(|guard| guard.value())
        .ok_or_else(|| Error::Store {
            operation: IDENTITY_OPERATION,
            table: META_TABLE.name().to_string(),
            detail: "store has no schema version".to_string(),
        })?;

    let commit_graph_cache_rows = read_txn
        .open_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_GRAPH_CACHE_TABLE.name()))?
        .len()
        .map_err(store_err("len", COMMIT_GRAPH_CACHE_TABLE.name()))?;

    Ok(StoreIdentity {
        file_name: crate::cache_roles::cache_file_name(database)?,
        schema_version,
        commit_graph_cache_rows,
        worktree_view_state_rows: count_records(
            store,
            crate::sql::tables::DURABLE_WORKTREE_VIEW_STATE_TABLE,
        )?,
        app_settings_rows: u64::from(get_app_settings(store)?.is_some()),
        workspace_session_rows: count_records(store, DURABLE_WORKSPACE_SESSION_TABLE)?,
    })
}

fn read_record<T: DeserializeOwned + Send + 'static>(
    store: &SqlStore,
    table: &'static str,
    key: &str,
) -> Result<Option<T>, Error> {
    let key = key.to_owned();
    store.read_blocking(move |connection| {
        durable_records::get(connection, table, &key)?
            .map(|value| decode_record(table, &value))
            .transpose()
    })
}

fn write_record<T: Serialize>(
    store: &SqlStore,
    table: &'static str,
    key: &str,
    record: &T,
) -> Result<(), Error> {
    let encoded = encode_record(table, record)?;
    let key = key.to_owned();
    store.write_blocking(PayloadBytes::measured(encoded.len()), move |connection| {
        durable_records::put(connection, table, &key, &encoded)
    })
}

fn encode_record<T: Serialize>(table: &'static str, record: &T) -> Result<Vec<u8>, Error> {
    let body = serde_json::to_vec(record).map_err(store_err(ENCODE_OPERATION, table))?;
    let mut encoded = Vec::with_capacity(1 + body.len());
    encoded.push(DURABLE_RECORD_ENCODING_VERSION);
    encoded.extend_from_slice(&body);
    if encoded.len() > DURABLE_RECORD_BUDGET_BYTES {
        return Err(Error::Store {
            operation: OVERSIZED_OPERATION,
            table: table.to_string(),
            detail: format!("{} bytes exceeds budget {DURABLE_RECORD_BUDGET_BYTES}", encoded.len()),
        });
    }
    Ok(encoded)
}

fn decode_record<T: DeserializeOwned>(table: &'static str, bytes: &[u8]) -> Result<T, Error> {
    if bytes.len() > DURABLE_RECORD_BUDGET_BYTES {
        return Err(Error::Store {
            operation: OVERSIZED_OPERATION,
            table: table.to_string(),
            detail: format!("{} bytes exceeds budget {DURABLE_RECORD_BUDGET_BYTES}", bytes.len()),
        });
    }
    let (version, body) = bytes.split_first().ok_or_else(|| Error::Store {
        operation: DECODE_OPERATION,
        table: table.to_string(),
        detail: EMPTY_VALUE_DETAIL.to_string(),
    })?;
    if *version != DURABLE_RECORD_ENCODING_VERSION {
        return Err(Error::Store {
            operation: UNKNOWN_ENCODING_OPERATION,
            table: table.to_string(),
            detail: format!(
                "unsupported durable record encoding version {version}, expected {DURABLE_RECORD_ENCODING_VERSION}"
            ),
        });
    }
    serde_json::from_slice(body).map_err(store_err(DECODE_OPERATION, table))
}

fn count_records(store: &SqlStore, table: &'static str) -> Result<u64, Error> {
    store.read_blocking(move |connection| durable_records::count(connection, table))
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
                table: DURABLE_WORKSPACE_SESSION_TABLE.to_owned(),
                detail: "workspace tab must have a unique identity and exactly one valid repository or review context".to_owned() });
        }
    }
    Ok(())
}
