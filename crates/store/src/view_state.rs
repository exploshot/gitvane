use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Integer};
use redb::TableHandle;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    GraphSeedFilter, RepositoryPaneLayout, RepositorySurfaceTab, WorktreeInspectionComparison,
    WorktreeViewPatch, WorktreeViewState,
};

use crate::SqlStore;
use crate::error::store_err;
use crate::schema::{WORKTREE_VIEW_STATE_TABLE, worktree_view_state_key};
use crate::sql::DURABLE_RECORD_LIST_LIMIT;
use crate::sql::durable_records;
use crate::sql::error::{sql_err, write_transaction};
use crate::sql::payload_bytes_of;
use crate::sql::schema::durable_worktree_view_state;
use crate::sql::tables::DURABLE_WORKTREE_VIEW_STATE_TABLE;

diesel::define_sql_function! {
    fn substr(value: Binary, start: Integer, length: BigInt) -> Binary;
}

diesel::define_sql_function! {
    #[sql_name = "hex"]
    fn hex_binary(value: Binary) -> diesel::sql_types::Text;
}

diesel::define_sql_function! {
    #[sql_name = "substr"]
    fn substr_text(
        value: diesel::sql_types::Text,
        start: Integer,
        length: BigInt,
    ) -> diesel::sql_types::Text;
}

diesel::define_sql_function! {
    fn unhex(value: diesel::sql_types::Text) -> Binary;
}

const SUBSTR_START: i32 = 1;
const HEX_DIGITS_PER_BYTE: i64 = 2;

const VIEW_STATE_ENCODING_VERSION: u8 = 1;
const LAST_PERSISTED_NANOS_BYTES: usize = 8;
const VIEW_STATE_FRAMING_BYTES: usize = 1 + LAST_PERSISTED_NANOS_BYTES;
const JSON_NULL_BYTES: usize = "null".len();
const JSON_STRING_EMPTY_BYTES: usize = "\"\"".len();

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
const READ_ROW_OPERATION: &str = "read_worktree_view_state_row";
const READ_ROWS_OPERATION: &str = "read_worktree_view_state_rows";

#[derive(Queryable)]
struct ViewStateRecord {
    record_key: String,
    payload: Vec<u8>,
}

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
    Available(Box<WorktreeViewState>, Option<Error>, u64),
    Unavailable(Error),
}

#[derive(Clone, Copy)]
enum RecoverableField {
    Search,
    ExplorerQuery,
    ExplorerSections,
    HiddenRef(usize),
    SoloRef,
    GraphFilter,
    GraphReveal,
    InspectionPath,
    InspectionComparison,
    PinnedRef,
    WorkingComparison,
    WorkingPath,
    WorkingRowKey,
    SelectedSha,
    InspectionSelectedPath,
}

struct RecoverableCandidate {
    field: RecoverableField,
    savings: usize,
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

    store.write_blocking(payload_bytes_of(&(&canonical, &key))?, move |connection| {
        write_transaction(
            connection,
            PUT_OPERATION,
            DURABLE_WORKTREE_VIEW_STATE_TABLE,
            |connection| {
                let records = read_view_state_rows(connection)?;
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
    store.write_blocking(payload_bytes_of(&(&canonical_path, &changes, &key))?, move |connection| {
        write_transaction(
            connection,
            PATCH_OPERATION,
            DURABLE_WORKTREE_VIEW_STATE_TABLE,
            |connection| {
                let records = read_view_state_rows(connection)?;
                let stamp =
                    next_persisted_nanos(records.iter().map(|record| record.payload.as_slice()))?;
                let existing = read_view_state_row(connection, &key)?;
                let state = match existing {
                    Some(bytes) => match decode_view_state(&key, &bytes)? {
                        DecodedViewState::Available(state, _, _) => *state,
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
        graph_scroll_anchor: None,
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
        "graphScrollAnchor",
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
    store.write_blocking(payload_bytes_of(&(&key, &requested_path))?, move |connection| {
        write_transaction(
            connection,
            GET_OPERATION,
            DURABLE_WORKTREE_VIEW_STATE_TABLE,
            |connection| {
                let decoded = read_view_state_row(connection, &key)?.map(|bytes| {
                    let state = decode_view_state(&key, &bytes).map_err(|error| {
                        Error::ViewStateRecovery {
                            worktree_path: requested_path.clone(),
                            detail: error.to_string(),
                        }
                    })?;
                    let DecodedViewState::Available(ref available, _, _) = state else {
                        return Ok(state);
                    };
                    if Path::new(&available.worktree_path) != requested_path {
                        return Err(Error::ViewStateRecovery {
                            worktree_path: requested_path.clone(),
                            detail: "saved view belongs to a different worktree path".to_string(),
                        });
                    }
                    Ok(state)
                });
                let read = match decoded {
                    None => WorktreeViewStateRead { state: None, recovery: None },
                    Some(Ok(DecodedViewState::Available(state, recovery, stamp))) => {
                        if recovery.is_some() {
                            let encoded = encode_view_state(stamp, &key, &state)?;
                            durable_records::put(
                                connection,
                                DURABLE_WORKTREE_VIEW_STATE_TABLE,
                                &key,
                                &encoded,
                            )?;
                            if let Some(reason) = &recovery {
                                eprintln!("worktree view state recovered: {reason}");
                            }
                        }
                        WorktreeViewStateRead { state: Some(*state), recovery }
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
                        eprintln!("worktree view state removed: {recovery}");
                        WorktreeViewStateRead { state: None, recovery: Some(recovery) }
                    }
                };
                Ok(read)
            },
        )
    })
}

pub fn load_worktree_view_states(store: &SqlStore) -> Result<WorktreeViewStateLoad, Error> {
    store.write_blocking(payload_bytes_of(&())?, |connection| {
        write_transaction(
            connection,
            LOAD_OPERATION,
            DURABLE_WORKTREE_VIEW_STATE_TABLE,
            |connection| {
                let mut states = Vec::new();
                let mut recoveries = Vec::new();
                let mut unreadable = Vec::new();
                for record in read_view_state_rows(connection)? {
                    let key = record.record_key;
                    match decode_view_state(&key, &record.payload) {
                        Ok(DecodedViewState::Available(state, recovery, stamp)) => {
                            if let Some(reason) = recovery {
                                let encoded = encode_view_state(stamp, &key, &state)?;
                                durable_records::put(
                                    connection,
                                    DURABLE_WORKTREE_VIEW_STATE_TABLE,
                                    &key,
                                    &encoded,
                                )?;
                                eprintln!("worktree view state recovered: {reason}");
                                recoveries.push(reason);
                            }
                            states.push(*state)
                        }
                        Ok(DecodedViewState::Unavailable(recovery)) => recoveries.push(recovery),
                        Err(recovery) => {
                            let detail = recovery.to_string();
                            recoveries.push(recovery);
                            unreadable.push((key, detail));
                        }
                    }
                }
                for (key, detail) in &unreadable {
                    durable_records::remove(connection, DURABLE_WORKTREE_VIEW_STATE_TABLE, key)?;
                    eprintln!("worktree view state removed: {detail}");
                }
                Ok(WorktreeViewStateLoad { states, recoveries })
            },
        )
    })
}

fn read_view_state_row(
    connection: &mut diesel::sqlite::SqliteConnection,
    key: &str,
) -> Result<Option<Vec<u8>>, Error> {
    let read_bytes = i64::try_from(durable_records::OVER_BUDGET_READ_BYTES)
        .map_err(sql_err(READ_ROW_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?;
    let read_hex_digits = read_bytes * HEX_DIGITS_PER_BYTE;
    durable_worktree_view_state::table
        .filter(durable_worktree_view_state::record_key.eq(key))
        // see NGG-1951
        .select(unhex(substr_text(
            hex_binary(substr(durable_worktree_view_state::payload, SUBSTR_START, read_bytes)),
            SUBSTR_START,
            read_hex_digits,
        )))
        .first::<Vec<u8>>(connection)
        .optional()
        .map_err(sql_err(READ_ROW_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))
}

fn read_view_state_rows(
    connection: &mut diesel::sqlite::SqliteConnection,
) -> Result<Vec<ViewStateRecord>, Error> {
    let read_bytes = i64::try_from(durable_records::OVER_BUDGET_READ_BYTES)
        .map_err(sql_err(READ_ROWS_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?;
    let read_hex_digits = read_bytes * HEX_DIGITS_PER_BYTE;
    durable_worktree_view_state::table
        .order(durable_worktree_view_state::record_key.asc())
        .limit(DURABLE_RECORD_LIST_LIMIT)
        .select((
            durable_worktree_view_state::record_key,
            // see NGG-1951
            unhex(substr_text(
                hex_binary(substr(durable_worktree_view_state::payload, SUBSTR_START, read_bytes)),
                SUBSTR_START,
                read_hex_digits,
            )),
        ))
        .load(connection)
        .map_err(sql_err(READ_ROWS_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))
}

fn evict_beyond_row_limit(connection: &mut diesel::sqlite::SqliteConnection) -> Result<(), Error> {
    let records = read_view_state_rows(connection)?;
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
    let encoded = encode_view_state_bytes(last_persisted_nanos, key, state)?;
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

    let (stored_key, mut state): (String, WorktreeViewState) =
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
    let recovered = if bytes.len() > WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES {
        let shed_fields = recover_oversized_view_state(&stored_key, &mut state)?;
        Some(recovery(format!("oversized persisted view state reset: {}", shed_fields.join(", "))))
    } else {
        None
    };
    let stamp = last_persisted_nanos(bytes)
        .ok_or_else(|| recovery(TRUNCATED_FRAMING_DETAIL.to_string()))?;
    Ok(DecodedViewState::Available(Box::new(state), recovered, stamp))
}

fn encoded_len<T: Serialize>(value: &T) -> Result<usize, Error> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))
}

fn add_candidate(
    candidates: &mut Vec<RecoverableCandidate>,
    field: RecoverableField,
    encoded: usize,
    replacement: usize,
) {
    if encoded > replacement {
        candidates.push(RecoverableCandidate { field, savings: encoded - replacement });
    }
}

fn clear_selection_field(
    state: &mut WorktreeViewState,
    field: RecoverableField,
    key: &str,
) -> Result<&'static str, Error> {
    let recovery = |detail: &str| Error::ViewStateRecovery {
        worktree_path: PathBuf::from(key),
        detail: detail.to_string(),
    };
    match field {
        RecoverableField::WorkingPath => {
            state.working_path = None;
            Ok("working_path")
        }
        RecoverableField::WorkingRowKey => {
            state.working_row_key = None;
            Ok("working_row_key")
        }
        RecoverableField::SelectedSha => {
            state.selected_sha = None;
            Ok("selected_sha")
        }
        RecoverableField::InspectionSelectedPath => {
            state
                .inspection
                .as_mut()
                .ok_or_else(|| recovery("inspection disappeared during recovery"))?
                .selected_path = None;
            Ok("inspection.selected_path")
        }
        _ => Err(recovery("regular candidate in selection recovery")),
    }
}

fn recover_oversized_view_state(
    key: &str,
    state: &mut WorktreeViewState,
) -> Result<Vec<&'static str>, Error> {
    let recovery = |detail: &str| Error::ViewStateRecovery {
        worktree_path: PathBuf::from(key),
        detail: detail.to_string(),
    };
    let mut remaining = VIEW_STATE_FRAMING_BYTES + encoded_len(&(key, &*state))?;
    let mut regular = Vec::new();
    let mut selection = Vec::new();
    add_candidate(
        &mut regular,
        RecoverableField::Search,
        encoded_len(&state.search)?,
        JSON_STRING_EMPTY_BYTES,
    );
    add_candidate(
        &mut regular,
        RecoverableField::ExplorerQuery,
        encoded_len(&state.explorer_query)?,
        JSON_STRING_EMPTY_BYTES,
    );
    add_candidate(
        &mut regular,
        RecoverableField::ExplorerSections,
        encoded_len(&state.explorer_sections)?,
        encoded_len(&std::collections::BTreeMap::<String, bool>::new())?,
    );
    let mut hidden_count = 0;
    let mut hidden_removed = Vec::new();
    let empty_filter_len =
        encoded_len(&GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: None })?;
    let mut empty_filter_candidate = None;
    let mut solo_candidate_includes_filter = false;
    if let Some(filter) = &state.graph_seed_filter {
        hidden_count = filter.hidden_refs.len();
        hidden_removed.resize(hidden_count, false);
        for (index, reference) in filter.hidden_refs.iter().enumerate() {
            add_candidate(
                &mut regular,
                RecoverableField::HiddenRef(index),
                encoded_len(reference)?,
                0,
            );
        }
        if let Some(reference) = &filter.solo_ref {
            let reference_len = encoded_len(reference)?;
            if hidden_count == 0 {
                let filter_len = encoded_len(filter)?;
                if reference_len > JSON_NULL_BYTES {
                    add_candidate(
                        &mut regular,
                        RecoverableField::SoloRef,
                        filter_len,
                        JSON_NULL_BYTES,
                    );
                    solo_candidate_includes_filter = true;
                } else {
                    add_candidate(
                        &mut regular,
                        RecoverableField::GraphFilter,
                        filter_len,
                        JSON_NULL_BYTES,
                    );
                }
            } else if reference_len > JSON_NULL_BYTES {
                add_candidate(
                    &mut regular,
                    RecoverableField::SoloRef,
                    reference_len,
                    JSON_NULL_BYTES,
                );
            } else {
                empty_filter_candidate =
                    Some(empty_filter_len + reference_len - JSON_NULL_BYTES - JSON_NULL_BYTES);
            }
        } else if hidden_count == 0 {
            add_candidate(
                &mut regular,
                RecoverableField::GraphFilter,
                empty_filter_len,
                JSON_NULL_BYTES,
            );
        }
    }
    if let Some(reveal) = &state.graph_reveal {
        add_candidate(
            &mut regular,
            RecoverableField::GraphReveal,
            encoded_len(reveal)?,
            JSON_NULL_BYTES,
        );
    }
    if let Some(inspection) = &state.inspection {
        add_candidate(
            &mut regular,
            RecoverableField::InspectionPath,
            encoded_len(&inspection.path)?,
            JSON_STRING_EMPTY_BYTES,
        );
        if matches!(inspection.comparison, WorktreeInspectionComparison::WorkdirToIndex) {
            add_candidate(
                &mut regular,
                RecoverableField::InspectionComparison,
                encoded_len(&inspection.comparison)?,
                encoded_len(&WorktreeInspectionComparison::IndexToHead)?,
            );
        }
        if let Some(path) = &inspection.selected_path {
            add_candidate(
                &mut selection,
                RecoverableField::InspectionSelectedPath,
                encoded_len(path)?,
                JSON_NULL_BYTES,
            );
        }
    }
    if let Some(reference) = &state.pinned_ref {
        add_candidate(
            &mut regular,
            RecoverableField::PinnedRef,
            encoded_len(reference)?,
            JSON_NULL_BYTES,
        );
    }
    if matches!(state.working_comparison, WorktreeInspectionComparison::WorkdirToIndex) {
        add_candidate(
            &mut regular,
            RecoverableField::WorkingComparison,
            encoded_len(&state.working_comparison)?,
            encoded_len(&WorktreeInspectionComparison::IndexToHead)?,
        );
    }
    for (field, value) in [
        (RecoverableField::WorkingPath, &state.working_path),
        (RecoverableField::WorkingRowKey, &state.working_row_key),
        (RecoverableField::SelectedSha, &state.selected_sha),
    ] {
        if let Some(value) = value {
            add_candidate(&mut selection, field, encoded_len(value)?, JSON_NULL_BYTES);
        }
    }
    let mut shed = Vec::new();
    regular.sort_unstable_by_key(|candidate| std::cmp::Reverse(candidate.savings));
    selection.sort_unstable_by_key(|candidate| std::cmp::Reverse(candidate.savings));
    let mut floor = state.clone();
    floor.search.clear();
    floor.explorer_query.clear();
    floor.explorer_sections.clear();
    floor.graph_seed_filter = None;
    floor.graph_reveal = None;
    if let Some(inspection) = floor.inspection.as_mut() {
        inspection.path.clear();
        inspection.comparison = WorktreeInspectionComparison::IndexToHead;
    }
    floor.pinned_ref = None;
    floor.working_comparison = WorktreeInspectionComparison::IndexToHead;
    while VIEW_STATE_FRAMING_BYTES + encoded_len(&(key, &floor))?
        > WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES
    {
        if selection.is_empty() {
            return Err(recovery("worktree identity, layout, and scroll alone exceed the budget"));
        }
        let candidate = selection.remove(0);
        let name = clear_selection_field(state, candidate.field, key)?;
        clear_selection_field(&mut floor, candidate.field, key)?;
        remaining -= candidate.savings;
        shed.push(name);
    }
    for candidate in regular {
        if remaining <= WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES {
            break;
        }
        let mut savings = candidate.savings;
        let name = match candidate.field {
            RecoverableField::Search => {
                state.search.clear();
                "search"
            }
            RecoverableField::ExplorerQuery => {
                state.explorer_query.clear();
                "explorer_query"
            }
            RecoverableField::ExplorerSections => {
                state.explorer_sections.clear();
                "explorer_sections"
            }
            RecoverableField::HiddenRef(index) => {
                hidden_removed[index] = true;
                savings += usize::from(hidden_count > 1);
                hidden_count -= 1;
                if hidden_count == 0
                    && state
                        .graph_seed_filter
                        .as_ref()
                        .is_some_and(|filter| filter.solo_ref.is_none())
                {
                    savings += empty_filter_len - JSON_NULL_BYTES;
                }
                "graph_seed_filter.hidden_refs"
            }
            RecoverableField::SoloRef => {
                let filter = state
                    .graph_seed_filter
                    .as_mut()
                    .ok_or_else(|| recovery("graph filter disappeared during recovery"))?;
                filter.solo_ref = None;
                if hidden_count == 0 {
                    if !solo_candidate_includes_filter {
                        savings += empty_filter_len - JSON_NULL_BYTES;
                    }
                    state.graph_seed_filter = None;
                }
                "graph_seed_filter.solo_ref"
            }
            RecoverableField::GraphFilter => {
                state.graph_seed_filter = None;
                "graph_seed_filter"
            }
            RecoverableField::GraphReveal => {
                state.graph_reveal = None;
                "graph_reveal"
            }
            RecoverableField::InspectionPath => {
                state
                    .inspection
                    .as_mut()
                    .ok_or_else(|| recovery("inspection disappeared during recovery"))?
                    .path
                    .clear();
                "inspection.path"
            }
            RecoverableField::InspectionComparison => {
                state
                    .inspection
                    .as_mut()
                    .ok_or_else(|| recovery("inspection disappeared during recovery"))?
                    .comparison = WorktreeInspectionComparison::IndexToHead;
                "inspection.comparison"
            }
            RecoverableField::PinnedRef => {
                state.pinned_ref = None;
                "pinned_ref"
            }
            RecoverableField::WorkingComparison => {
                state.working_comparison = WorktreeInspectionComparison::IndexToHead;
                "working_comparison"
            }
            RecoverableField::WorkingPath
            | RecoverableField::WorkingRowKey
            | RecoverableField::SelectedSha
            | RecoverableField::InspectionSelectedPath => {
                return Err(recovery("selection candidate in regular recovery"));
            }
        };
        remaining -= savings;
        if !shed.contains(&name) {
            shed.push(name);
        }
    }
    if hidden_removed.iter().any(|removed| *removed) {
        let filter = state
            .graph_seed_filter
            .as_mut()
            .ok_or_else(|| recovery("graph filter disappeared during recovery"))?;
        filter.hidden_refs = std::mem::take(&mut filter.hidden_refs)
            .into_iter()
            .enumerate()
            .filter_map(|(index, reference)| (!hidden_removed[index]).then_some(reference))
            .collect();
        if filter.hidden_refs.is_empty() && filter.solo_ref.is_none() {
            state.graph_seed_filter = None;
        }
    }
    if remaining > WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES
        && hidden_count == 0
        && state.graph_seed_filter.is_some()
        && let Some(savings) = empty_filter_candidate
    {
        state.graph_seed_filter = None;
        remaining -= savings;
        shed.push("graph_seed_filter");
    }
    for candidate in selection {
        if remaining <= WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES {
            break;
        }
        let name = clear_selection_field(state, candidate.field, key)?;
        remaining -= candidate.savings;
        shed.push(name);
    }
    if remaining > WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES {
        return Err(recovery("worktree identity, layout, and scroll alone exceed the budget"));
    }
    encode_view_state(0, key, state)?;
    Ok(shed)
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
