use redb::ReadableDatabase;
use redb::{ReadableTableMetadata, TableHandle};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Error;
use shared_types::app_update::AppUpdatePreferences;
use shared_types::{AppSettings, StoreIdentity, WorkspaceSession};

use shared_types::settings_schema::SettingScope;

use crate::SqlStore;
use crate::StoreHandle;
use crate::durable_blob::{self, BlobKeyspace, OVERSIZED_OPERATION, plain_key};
use crate::engine::{APP_SETTINGS, RecordKey, WORKSPACE_SESSION, WORKTREE_VIEW_STATE, WriteSet};
use crate::error::{store_err, store_failure};
use crate::schema::{
    APP_SETTINGS_CURRENT_KEY, COMMIT_GRAPH_CACHE_TABLE, META_TABLE, SCHEMA_VERSION_KEY,
    WORKSPACE_SESSION_CURRENT_SLOT,
};
use crate::settings_file::{self, SavedSettings};
use crate::window_bounds::{SavedPaneWidths, SavedWindowBounds};

pub const DURABLE_RECORD_ENCODING_VERSION: u8 = 1;
pub const DURABLE_RECORD_BUDGET_BYTES: usize = 256 * 1024;

const ENCODE_OPERATION: &str = "durable_encode";
const DECODE_OPERATION: &str = "durable_decode";
const UNKNOWN_ENCODING_OPERATION: &str = "durable_unknown_encoding";
const EMPTY_VALUE_DETAIL: &str = "durable record value is empty";
const IDENTITY_OPERATION: &str = "durable_store_identity";
const SCHEDULED_ADVISORY_CORPUS_KEY: &str = "scheduled_advisory_corpus";
const PULL_REQUEST_PANES_KEY: &str = "pull_request_panes";
const REVIEW_PANES_KEY: &str = "review_panes";
const TERMINAL_PANEL_HEIGHT_KEY: &str = "terminal_panel_height";
const PASSWORD_VAULT_KEY_PREFIX: &str = "password_vault/";
const WINDOW_BOUNDS_KEY: &str = "window_bounds";
const APP_UPDATES_KEY: &str = "app_updates";
const OWN_REVIEW_COMMENT_KEY_PREFIX: &str = "own_review_comment/";
const WINDOW_BOUNDS_OPERATION: &str = "window_bounds_validate";
const WINDOW_BOUNDS_UNUSABLE: &str = "saved window size is not positive and finite";

pub fn get_window_bounds(store: &SqlStore) -> Result<Option<SavedWindowBounds>, Error> {
    let saved: Option<SavedWindowBounds> = read_record(store, &APP_SETTINGS, WINDOW_BOUNDS_KEY)?;
    if saved.as_ref().is_some_and(|saved| !saved.rect.is_usable()) {
        return Err(store_failure(
            WINDOW_BOUNDS_OPERATION,
            APP_SETTINGS.name(),
            WINDOW_BOUNDS_UNUSABLE,
        ));
    }
    Ok(saved)
}

pub fn put_window_bounds(store: &SqlStore, bounds: &SavedWindowBounds) -> Result<(), Error> {
    write_record(store, &APP_SETTINGS, WINDOW_BOUNDS_KEY, bounds)
}

pub fn get_app_update_preferences(store: &SqlStore) -> Result<Option<AppUpdatePreferences>, Error> {
    read_record(store, &APP_SETTINGS, APP_UPDATES_KEY)
}

pub fn put_app_update_preferences(
    store: &SqlStore,
    preferences: &AppUpdatePreferences,
) -> Result<(), Error> {
    write_record(store, &APP_SETTINGS, APP_UPDATES_KEY, preferences)
}

pub fn get_password_vault(store: &SqlStore, account: &str) -> Result<Option<String>, Error> {
    read_record(store, &APP_SETTINGS, &format!("{PASSWORD_VAULT_KEY_PREFIX}{account}"))
}

pub fn put_password_vault(store: &SqlStore, account: &str, vault: &str) -> Result<(), Error> {
    write_record(store, &APP_SETTINGS, &format!("{PASSWORD_VAULT_KEY_PREFIX}{account}"), &vault)
}

pub fn get_pull_request_panes(store: &SqlStore) -> Result<Option<SavedPaneWidths>, Error> {
    read_record(store, &APP_SETTINGS, PULL_REQUEST_PANES_KEY)
}

pub fn put_pull_request_panes(store: &SqlStore, panes: &SavedPaneWidths) -> Result<(), Error> {
    write_record(store, &APP_SETTINGS, PULL_REQUEST_PANES_KEY, panes)
}

pub fn get_review_panes(store: &SqlStore) -> Result<Option<SavedPaneWidths>, Error> {
    read_record(store, &APP_SETTINGS, REVIEW_PANES_KEY)
}

pub fn put_review_panes(store: &SqlStore, panes: &SavedPaneWidths) -> Result<(), Error> {
    write_record(store, &APP_SETTINGS, REVIEW_PANES_KEY, panes)
}

pub fn get_terminal_panel_height(store: &SqlStore) -> Result<Option<f32>, Error> {
    read_record(store, &APP_SETTINGS, TERMINAL_PANEL_HEIGHT_KEY)
}

pub fn put_terminal_panel_height(store: &SqlStore, height: f32) -> Result<(), Error> {
    write_record(store, &APP_SETTINGS, TERMINAL_PANEL_HEIGHT_KEY, &height)
}

pub fn get_scheduled_advisory_corpus_snapshot(
    store: &SqlStore,
) -> Result<Option<serde_json::Value>, Error> {
    read_record(store, &APP_SETTINGS, SCHEDULED_ADVISORY_CORPUS_KEY)
}

pub(crate) fn legacy_app_settings(store: &SqlStore) -> Result<Option<AppSettings>, Error> {
    read_record::<serde_json::Value>(store, &APP_SETTINGS, APP_SETTINGS_CURRENT_KEY)?
        .map(|record| {
            let upgraded = settings_file::upgrade_legacy_record(record)?;
            serde_json::from_value(upgraded)
                .map_err(store_err(DECODE_OPERATION, APP_SETTINGS.name()))
        })
        .transpose()
}

pub fn get_app_settings(store: &SqlStore) -> Result<Option<AppSettings>, Error> {
    let path = settings_file::global_path(store)?;
    let Some(settings) = settings_file::read::<AppSettings>(&path, SettingScope::Global)? else {
        return settings_file::require_available(store, &path).map(|()| None);
    };
    settings
        .validated()
        .map_err(|error| settings_file::rejection(&path, "", None, error.to_string()))?;
    Ok(Some(settings))
}

pub fn update_app_settings(
    store: &SqlStore,
    change: impl FnOnce(SavedSettings<AppSettings>) -> Result<AppSettings, Error>,
) -> Result<AppSettings, Error> {
    let path = settings_file::global_path(store)?;
    settings_file::require_available(store, &path)?;
    settings_file::update(&path, SettingScope::Global, change)
}

pub fn put_app_settings(store: &SqlStore, settings: &AppSettings) -> Result<(), Error> {
    settings_file::write(&settings_file::global_path(store)?, settings)
}

pub fn get_workspace_session(store: &SqlStore) -> Result<Option<WorkspaceSession>, Error> {
    let session: Option<WorkspaceSession> =
        read_record(store, &WORKSPACE_SESSION, WORKSPACE_SESSION_CURRENT_SLOT)?;
    if let Some(value) = &session {
        validate_workspace_session(value)?;
    }
    Ok(session)
}

pub fn put_workspace_session(store: &SqlStore, session: &WorkspaceSession) -> Result<(), Error> {
    validate_workspace_session(session)?;
    write_record(store, &WORKSPACE_SESSION, WORKSPACE_SESSION_CURRENT_SLOT, session)
}

pub fn store_identity(database: &StoreHandle, store: &SqlStore) -> Result<StoreIdentity, Error> {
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
        worktree_view_state_rows: count_records(store, &WORKTREE_VIEW_STATE)?,
        app_settings_rows: u64::from(get_app_settings(store)?.is_some()),
        workspace_session_rows: count_records(store, &WORKSPACE_SESSION)?,
    })
}

pub fn record_own_review_comment(store: &SqlStore, digest: &str) -> Result<(), Error> {
    write_record(store, &APP_SETTINGS, &format!("{OWN_REVIEW_COMMENT_KEY_PREFIX}{digest}"), &true)
}

pub fn is_own_review_comment(store: &SqlStore, digest: &str) -> Result<bool, Error> {
    let key = format!("{OWN_REVIEW_COMMENT_KEY_PREFIX}{digest}");
    Ok(read_record::<bool>(store, &APP_SETTINGS, &key)? == Some(true))
}

fn read_record<T: DeserializeOwned + Send + 'static>(
    store: &SqlStore,
    keyspace: &'static BlobKeyspace,
    key: &str,
) -> Result<Option<T>, Error> {
    let snapshot = store.durable_handle().snapshot()?;
    durable_blob::get(&snapshot, keyspace, &plain_key(key), DURABLE_RECORD_BUDGET_BYTES)?
        .map(|value| decode_record(keyspace, &value))
        .transpose()
}

fn write_record<T: Serialize>(
    store: &SqlStore,
    keyspace: &'static BlobKeyspace,
    key: &str,
    record: &T,
) -> Result<(), Error> {
    let encoded = encode_record(keyspace, record)?;
    store.durable_handle().commit_optimistic(|_| {
        let mut writes = WriteSet::new();
        durable_blob::put_plain(&mut writes, keyspace, key, &encoded)?;
        Ok((writes, ()))
    })
}

fn encode_record<T: Serialize>(keyspace: &BlobKeyspace, record: &T) -> Result<Vec<u8>, Error> {
    let table = keyspace.name();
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

fn decode_record<T: DeserializeOwned>(keyspace: &BlobKeyspace, bytes: &[u8]) -> Result<T, Error> {
    let table = keyspace.name();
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

fn count_records(store: &SqlStore, keyspace: &BlobKeyspace) -> Result<u64, Error> {
    durable_blob::count(&store.durable_handle().snapshot()?, keyspace, &RecordKey::new())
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
                table: WORKSPACE_SESSION.name().to_owned(),
                detail: "workspace tab must have a unique identity and exactly one valid repository or review context".to_owned() });
        }
    }
    Ok(())
}
