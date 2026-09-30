use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use redb::TableHandle;
use shared_errors::Error;
use shared_types::{
    RepositoryPaneLayout, RepositorySurfaceTab, WorktreeInspectionComparison, WorktreeViewPatch,
    WorktreeViewState,
};

use crate::error::store_err;
use crate::schema::{worktree_view_state_key, WORKTREE_VIEW_STATE_TABLE};
use crate::sql::durable_records;
use crate::sql::error::write_transaction;
use crate::sql::tables::DURABLE_WORKTREE_VIEW_STATE_TABLE;
use crate::SqlStore;

const VIEW_STATE_ENCODING_VERSION: u8 = 1;
const LAST_PERSISTED_NANOS_BYTES: usize = 8;
const VIEW_STATE_FRAMING_BYTES: usize = 1 + LAST_PERSISTED_NANOS_BYTES;

pub const WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES: usize = 64 * 1024;
pub const WORKTREE_VIEW_STATE_ROW_LIMIT: usize = 64;

const CLOCK_OPERATION: &str = "view_state_clock";
const ENCODE_OPERATION: &str = "view_state_encode";
const OVERSIZED_OPERATION: &str = "view_state_oversized";
const EVICTION_LEN_OPERATION: &str = "view_state_eviction_len";
const EMPTY_VALUE_DETAIL: &str = "empty worktree view state value";
const TRUNCATED_FRAMING_DETAIL: &str = "worktree view state value framing is truncated";
const PUT_OPERATION: &str = "put_worktree_view_state";
const PATCH_OPERATION: &str = "patch_worktree_view_state";
const EXPLORER_SECTION_KEY_MAX_BYTES: usize = 1024;
const DEFAULT_EXPLORER_WIDTH: u32 = 220;
const DEFAULT_INSPECTOR_WIDTH: u32 = 360;
const DEFAULT_DIFF_HEIGHT: u32 = 360;
const GET_OPERATION: &str = "get_worktree_view_state";
const LOAD_OPERATION: &str = "load_worktree_view_states";

#[derive(Debug)]
pub struct WorktreeViewStateRead {
    pub state: Option<WorktreeViewState>,
    pub recovery: Option<Error>,
}

#[derive(Debug)]
pub struct WorktreeViewStateLoad {
    pub states: Vec<WorktreeViewState>,
    pub recoveries: Vec<Error>,
}

enum DecodedViewState {
    Available(Box<WorktreeViewState>),
    Unavailable(Error),
}

pub fn put_worktree_view_state(store: &SqlStore, state: &WorktreeViewState) -> Result<(), Error> {
    let key = worktree_view_state_key(Path::new(&state.worktree_path))?;
    let mut canonical = state.clone();
    canonical.worktree_path = std::fs::canonicalize(&state.worktree_path)
        .map_err(store_err("canonicalize", WORKTREE_VIEW_STATE_TABLE.name()))?
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Validation {
            reason: "worktree path is not valid UTF-8".to_string(),
        })?;

    store.call_blocking(move |connection| {
        write_transaction(
            connection,
            PUT_OPERATION,
            DURABLE_WORKTREE_VIEW_STATE_TABLE,
            |connection| {
                let records = durable_records::list(connection, DURABLE_WORKTREE_VIEW_STATE_TABLE)?;
                let stamp =
                    next_persisted_nanos(records.iter().map(|record| record.payload.as_slice()))?;
                let encoded = encode_view_state(stamp, &key, &canonical)?;
                durable_records::put(
                    connection,
                    DURABLE_WORKTREE_VIEW_STATE_TABLE,
                    &key,
                    &encoded,
                )?;
                evict_beyond_row_limit(connection)
            },
        )
    })
}

pub fn patch_worktree_view_state(store: &SqlStore, patch: &WorktreeViewPatch) -> Result<(), Error> {
    let key = worktree_view_state_key(Path::new(&patch.worktree_path))?;
    let canonical_path = std::fs::canonicalize(&patch.worktree_path)
        .map_err(store_err("canonicalize", WORKTREE_VIEW_STATE_TABLE.name()))?
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Validation {
            reason: "worktree path is not valid UTF-8".to_string(),
        })?;
    let changes = patch.changes.clone();
    store.call_blocking(move |connection| {
        write_transaction(
            connection,
            PATCH_OPERATION,
            DURABLE_WORKTREE_VIEW_STATE_TABLE,
            |connection| {
                let records = durable_records::list(connection, DURABLE_WORKTREE_VIEW_STATE_TABLE)?;
                let stamp =
                    next_persisted_nanos(records.iter().map(|record| record.payload.as_slice()))?;
                let existing =
                    durable_records::get(connection, DURABLE_WORKTREE_VIEW_STATE_TABLE, &key)?;
                let state = match existing {
                    Some(bytes) => match decode_view_state(&key, &bytes)? {
                        DecodedViewState::Available(state) => *state,
                        DecodedViewState::Unavailable(error) => return Err(error),
                    },
                    None => empty_view_state(canonical_path.clone()),
                };
                if state.worktree_path != canonical_path {
                    return Err(Error::Validation {
                        reason: "saved view belongs to a different worktree path".to_string(),
                    });
                }
                let merged = merge_view_patch(state, &changes)?;
                let encoded = encode_view_state(stamp, &key, &merged)?;
                durable_records::put(
                    connection,
                    DURABLE_WORKTREE_VIEW_STATE_TABLE,
                    &key,
                    &encoded,
                )?;
                evict_beyond_row_limit(connection)
            },
        )
    })
}

fn empty_view_state(worktree_path: String) -> WorktreeViewState {
    WorktreeViewState {
        graph_seed_filter: None,
        working_comparison: WorktreeInspectionComparison::WorkdirToIndex,
        graph_scroll_top: 0,
        diff_scroll_top: 0,
        diff_scroll_left: 0,
        worktree_path,
        surface: RepositorySurfaceTab::History,
        search: String::new(),
        explorer_query: String::new(),
        graph_reveal: None,
        selected_sha: None,
        working_path: None,
        working_row_key: None,
        inspection: None,
        pinned_ref: None,
        explorer_sections: Default::default(),
        layout: RepositoryPaneLayout {
            explorer_width: DEFAULT_EXPLORER_WIDTH,
            inspector_width: DEFAULT_INSPECTOR_WIDTH,
            diff_height: DEFAULT_DIFF_HEIGHT,
            explorer_collapsed: false,
            inspector_collapsed: false,
            diff_closed: false,
        },
    }
}

fn merge_view_patch(
    state: WorktreeViewState,
    changes: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<WorktreeViewState, Error> {
    const FIELDS: &[&str] = &[
        "graphSeedFilter",
        "workingComparison",
        "graphScrollTop",
        "diffScrollTop",
        "diffScrollLeft",
        "surface",
        "search",
        "explorerQuery",
        "graphReveal",
        "selectedSha",
        "workingPath",
        "workingRowKey",
        "inspection",
        "pinnedRef",
    ];
    const LAYOUT_FIELDS: &[&str] = &[
        "explorerWidth",
        "inspectorWidth",
        "diffHeight",
        "explorerCollapsed",
        "inspectorCollapsed",
        "diffClosed",
    ];
    let mut value = serde_json::to_value(state)
        .map_err(store_err(PATCH_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?;
    let root = value
        .as_object_mut()
        .ok_or_else(|| Error::Validation { reason: "invalid worktree view state".to_string() })?;
    for (field, change) in changes {
        if FIELDS.contains(&field.as_str()) {
            root.insert(field.clone(), change.clone());
        } else if field == "layout" {
            let edits = change
                .as_object()
                .ok_or_else(|| Error::Validation { reason: "invalid layout patch".to_string() })?;
            let layout = root
                .get_mut("layout")
                .and_then(serde_json::Value::as_object_mut)
                .ok_or_else(|| Error::Validation { reason: "invalid saved layout".to_string() })?;
            for (key, edit) in edits {
                if !LAYOUT_FIELDS.contains(&key.as_str()) {
                    return Err(Error::Validation { reason: "unknown layout field".to_string() });
                }
                layout.insert(key.clone(), edit.clone());
            }
        } else if field == "explorerSections" {
            let edits = change.as_object().ok_or_else(|| Error::Validation {
                reason: "invalid explorer section patch".to_string(),
            })?;
            let sections = root
                .get_mut("explorerSections")
                .and_then(serde_json::Value::as_object_mut)
                .ok_or_else(|| Error::Validation {
                    reason: "invalid saved explorer sections".to_string(),
                })?;
            for (key, edit) in edits {
                if key.is_empty() || key.len() > EXPLORER_SECTION_KEY_MAX_BYTES {
                    return Err(Error::Validation {
                        reason: "invalid explorer section key length".to_string(),
                    });
                }
                if edit.is_null() {
                    sections.remove(key);
                } else if edit.is_boolean() {
                    sections.insert(key.clone(), edit.clone());
                } else {
                    return Err(Error::Validation {
                        reason: "invalid explorer section value".to_string(),
                    });
                }
            }
        } else {
            return Err(Error::Validation { reason: "unknown worktree view field".to_string() });
        }
    }
    serde_json::from_value(value).map_err(|error| Error::Validation {
        reason: format!("invalid worktree view patch: {error}"),
    })
}

pub fn get_worktree_view_state(
    store: &SqlStore,
    worktree_path: &Path,
) -> Result<WorktreeViewStateRead, Error> {
    let key = worktree_view_state_key(worktree_path)?;
    let requested_path = std::fs::canonicalize(worktree_path)
        .map_err(store_err("canonicalize", WORKTREE_VIEW_STATE_TABLE.name()))?;
    store.call_blocking(move |connection| {
        write_transaction(
            connection,
            GET_OPERATION,
            DURABLE_WORKTREE_VIEW_STATE_TABLE,
            |connection| {
                let decoded =
                    durable_records::get(connection, DURABLE_WORKTREE_VIEW_STATE_TABLE, &key)?.map(
                        |bytes| {
                            let state = decode_view_state(&key, &bytes).map_err(|error| {
                                Error::ViewStateRecovery {
                                    worktree_path: requested_path.clone(),
                                    detail: error.to_string(),
                                }
                            })?;
                            let DecodedViewState::Available(ref available) = state else {
                                return Ok(state);
                            };
                            if Path::new(&available.worktree_path) != requested_path {
                                return Err(Error::ViewStateRecovery {
                                    worktree_path: requested_path.clone(),
                                    detail: "saved view belongs to a different worktree path"
                                        .to_string(),
                                });
                            }
                            Ok(state)
                        },
                    );
                let read = match decoded {
                    None => WorktreeViewStateRead { state: None, recovery: None },
                    Some(Ok(DecodedViewState::Available(state))) => {
                        WorktreeViewStateRead { state: Some(*state), recovery: None }
                    }
                    Some(Ok(DecodedViewState::Unavailable(recovery))) => {
                        WorktreeViewStateRead { state: None, recovery: Some(recovery) }
                    }
                    Some(Err(recovery)) => {
                        durable_records::remove(
                            connection,
                            DURABLE_WORKTREE_VIEW_STATE_TABLE,
                            &key,
                        )?;
                        WorktreeViewStateRead { state: None, recovery: Some(recovery) }
                    }
                };
                Ok(read)
            },
        )
    })
}

pub fn load_worktree_view_states(store: &SqlStore) -> Result<WorktreeViewStateLoad, Error> {
    store.call_blocking(|connection| {
        write_transaction(
            connection,
            LOAD_OPERATION,
            DURABLE_WORKTREE_VIEW_STATE_TABLE,
            |connection| {
                let mut states = Vec::new();
                let mut recoveries = Vec::new();
                let mut unreadable = Vec::new();
                for record in durable_records::list(connection, DURABLE_WORKTREE_VIEW_STATE_TABLE)?
                {
                    let key = record.record_key;
                    match decode_view_state(&key, &record.payload) {
                        Ok(DecodedViewState::Available(state)) => states.push(*state),
                        Ok(DecodedViewState::Unavailable(recovery)) => recoveries.push(recovery),
                        Err(recovery) => {
                            recoveries.push(recovery);
                            unreadable.push(key);
                        }
                    }
                }
                for key in &unreadable {
                    durable_records::remove(connection, DURABLE_WORKTREE_VIEW_STATE_TABLE, key)?;
                }
                Ok(WorktreeViewStateLoad { states, recoveries })
            },
        )
    })
}

fn evict_beyond_row_limit(connection: &mut diesel::sqlite::SqliteConnection) -> Result<(), Error> {
    let records = durable_records::list(connection, DURABLE_WORKTREE_VIEW_STATE_TABLE)?;
    let population = records.len();
    let limit = WORKTREE_VIEW_STATE_ROW_LIMIT as u64;
    if population
        <= usize::try_from(limit)
            .map_err(store_err(EVICTION_LEN_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?
    {
        return Ok(());
    }

    let mut ordered = Vec::new();
    for record in records {
        ordered.push((last_persisted_nanos(&record.payload), record.record_key));
    }
    ordered.sort_unstable();

    let surplus = population
        - usize::try_from(limit)
            .map_err(store_err(EVICTION_LEN_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?;
    for (_, key) in ordered.into_iter().take(surplus) {
        durable_records::remove(connection, DURABLE_WORKTREE_VIEW_STATE_TABLE, &key)?;
    }
    Ok(())
}

fn encode_view_state(
    last_persisted_nanos: u64,
    key: &str,
    state: &WorktreeViewState,
) -> Result<Vec<u8>, Error> {
    let mut encoded = encode_view_state_bytes(last_persisted_nanos, key, state)?;
    if encoded.len() > WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES && !state.explorer_sections.is_empty()
    {
        let mut without_sections = state.clone();
        without_sections.explorer_sections.clear();
        encoded = encode_view_state_bytes(last_persisted_nanos, key, &without_sections)?;
    }
    if encoded.len() > WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES {
        return Err(Error::Store {
            operation: OVERSIZED_OPERATION,
            table: WORKTREE_VIEW_STATE_TABLE.name().to_string(),
            detail: format!(
                "{} bytes exceeds budget {WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES}",
                encoded.len()
            ),
        });
    }
    Ok(encoded)
}

fn encode_view_state_bytes(
    last_persisted_nanos: u64,
    key: &str,
    state: &WorktreeViewState,
) -> Result<Vec<u8>, Error> {
    let body = serde_json::to_vec(&(key, state))
        .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?;
    let mut encoded = Vec::with_capacity(VIEW_STATE_FRAMING_BYTES + body.len());
    encoded.push(VIEW_STATE_ENCODING_VERSION);
    encoded.extend_from_slice(&last_persisted_nanos.to_be_bytes());
    encoded.extend_from_slice(&body);
    Ok(encoded)
}

fn decode_view_state(worktree_path: &str, bytes: &[u8]) -> Result<DecodedViewState, Error> {
    let recovery = |detail: String| Error::ViewStateRecovery {
        worktree_path: PathBuf::from(worktree_path),
        detail,
    };

    let (version, framed) =
        bytes.split_first().ok_or_else(|| recovery(EMPTY_VALUE_DETAIL.to_string()))?;
    if *version != VIEW_STATE_ENCODING_VERSION {
        return Err(recovery(format!(
            "unsupported worktree view state encoding version {version}, expected {VIEW_STATE_ENCODING_VERSION}"
        )));
    }
    let body = framed
        .get(LAST_PERSISTED_NANOS_BYTES..)
        .ok_or_else(|| recovery(TRUNCATED_FRAMING_DETAIL.to_string()))?;

    if bytes.len() > WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES {
        return Err(recovery("worktree view state exceeds its storage budget".to_string()));
    }
    let (stored_key, state): (String, WorktreeViewState) =
        serde_json::from_slice(body).map_err(|error| recovery(error.to_string()))?;
    if stored_key != worktree_path || !Path::new(&state.worktree_path).is_absolute() {
        return Err(recovery("worktree view state identity does not match its row".to_string()));
    }
    let current_key = match worktree_view_state_key(Path::new(&state.worktree_path)) {
        Ok(key) => key,
        Err(error) => {
            return Ok(DecodedViewState::Unavailable(Error::ViewStateRecovery {
                worktree_path: PathBuf::from(&state.worktree_path),
                detail: format!(
                    "saved view retained because its worktree identity cannot be verified: {error}"
                ),
            }));
        }
    };
    if current_key != stored_key {
        return Ok(DecodedViewState::Unavailable(Error::ViewStateRecovery {
            worktree_path: PathBuf::from(&state.worktree_path),
            detail: "saved worktree identity is no longer present".to_string(),
        }));
    }
    Ok(DecodedViewState::Available(Box::new(state)))
}

pub(crate) fn validate_legacy_view_state(key: &str, bytes: &[u8]) -> Result<(), Error> {
    decode_view_state(key, bytes).map(drop)
}

fn last_persisted_nanos(bytes: &[u8]) -> Option<u64> {
    let (version, framed) = bytes.split_first()?;
    if *version != VIEW_STATE_ENCODING_VERSION {
        return None;
    }
    let stamp = framed.get(..LAST_PERSISTED_NANOS_BYTES)?;
    Some(stamp.iter().fold(0, |nanos, byte| (nanos << 8) | u64::from(*byte)))
}

fn next_persisted_nanos<'a>(values: impl Iterator<Item = &'a [u8]>) -> Result<u64, Error> {
    let mut stamp = now_nanos()?;
    for value in values {
        if let Some(previous) = last_persisted_nanos(value) {
            let next = previous.checked_add(1).ok_or_else(|| Error::Store {
                operation: CLOCK_OPERATION,
                table: WORKTREE_VIEW_STATE_TABLE.name().to_string(),
                detail: "worktree view state recency counter exhausted".to_string(),
            })?;
            stamp = stamp.max(next);
        }
    }
    Ok(stamp)
}

fn now_nanos() -> Result<u64, Error> {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(store_err(CLOCK_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?;
    u64::try_from(since_epoch.as_nanos())
        .map_err(store_err(CLOCK_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))
}
