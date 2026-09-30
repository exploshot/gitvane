use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use diesel::deserialize::QueryableByName;
use diesel::prelude::*;
use diesel::sql_types::{Binary, Text};
use redb::TableHandle;
use shared_errors::Error;
use shared_types::{WorktreeInspectionComparison, WorktreeViewState};

use crate::error::store_err;
use crate::schema::{worktree_view_state_key, WORKTREE_VIEW_STATE_TABLE};
use crate::sql::durable_records;
use crate::sql::error::{sql_err, write_transaction};
use crate::sql::limits::DURABLE_RECORD_LIST_LIMIT;
use crate::sql::tables::DURABLE_WORKTREE_VIEW_STATE_TABLE;
use crate::SqlStore;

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
const GET_OPERATION: &str = "get_worktree_view_state";
const LOAD_OPERATION: &str = "load_worktree_view_states";
const READ_ROW_OPERATION: &str = "read_worktree_view_state_row";
const READ_ROWS_OPERATION: &str = "read_worktree_view_state_rows";

#[derive(QueryableByName)]
struct ViewStateRecord {
    #[diesel(sql_type = Text)]
    record_key: String,
    #[diesel(sql_type = Binary)]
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
    HiddenRef(usize),
    SoloRef,
    GraphFilter,
    GraphReveal,
    InspectionPath,
    InspectionComparison,
    PinnedRef,
    WorkingComparison,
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
    store.call_blocking(|connection| {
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
    diesel::sql_query(format!(
        "SELECT payload FROM {DURABLE_WORKTREE_VIEW_STATE_TABLE} WHERE record_key = ?1"
    ))
    .bind::<Text, _>(key)
    .get_result::<ViewStatePayload>(connection)
    .optional()
    .map(|row| row.map(|value| value.payload))
    .map_err(sql_err(READ_ROW_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))
}

#[derive(QueryableByName)]
struct ViewStatePayload {
    #[diesel(sql_type = Binary)]
    payload: Vec<u8>,
}

fn read_view_state_rows(
    connection: &mut diesel::sqlite::SqliteConnection,
) -> Result<Vec<ViewStateRecord>, Error> {
    diesel::sql_query(format!(
        "SELECT record_key, payload FROM {DURABLE_WORKTREE_VIEW_STATE_TABLE} ORDER BY record_key LIMIT {DURABLE_RECORD_LIST_LIMIT}"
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
    let body = serde_json::to_vec(&(key, state))
        .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?;
    let mut encoded = Vec::with_capacity(VIEW_STATE_FRAMING_BYTES + body.len());
    encoded.push(VIEW_STATE_ENCODING_VERSION);
    encoded.extend_from_slice(&last_persisted_nanos.to_be_bytes());
    encoded.extend_from_slice(&body);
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
        let mut shed_fields = Vec::new();
        loop {
            match encode_view_state(0, &stored_key, &state) {
                Ok(_) => break,
                Err(Error::Store { operation, .. }) if operation == OVERSIZED_OPERATION => {
                    let field = largest_recoverable_field(&state)?.ok_or_else(|| {
                        recovery(
                            "worktree identity, layout, selection, and scroll alone exceed the budget"
                                .into(),
                        )
                    })?;
                    match field {
                        RecoverableField::Search => {
                            state.search.clear();
                            shed_fields.push("search");
                        }
                        RecoverableField::ExplorerQuery => {
                            state.explorer_query.clear();
                            shed_fields.push("explorer_query");
                        }
                        RecoverableField::HiddenRef(index) => {
                            let filter = state.graph_seed_filter.as_mut().ok_or_else(|| {
                                recovery("graph filter disappeared during recovery".into())
                            })?;
                            filter.hidden_refs.remove(index);
                            if filter.hidden_refs.is_empty() && filter.solo_ref.is_none() {
                                state.graph_seed_filter = None;
                            }
                            if !shed_fields.contains(&"graph_seed_filter.hidden_refs") {
                                shed_fields.push("graph_seed_filter.hidden_refs");
                            }
                        }
                        RecoverableField::SoloRef => {
                            let filter = state.graph_seed_filter.as_mut().ok_or_else(|| {
                                recovery("graph filter disappeared during recovery".into())
                            })?;
                            filter.solo_ref = None;
                            if filter.hidden_refs.is_empty() {
                                state.graph_seed_filter = None;
                            }
                            shed_fields.push("graph_seed_filter.solo_ref");
                        }
                        RecoverableField::GraphFilter => {
                            state.graph_seed_filter = None;
                            shed_fields.push("graph_seed_filter");
                        }
                        RecoverableField::GraphReveal => {
                            state.graph_reveal = None;
                            shed_fields.push("graph_reveal");
                        }
                        RecoverableField::InspectionPath => {
                            let inspection = state.inspection.as_mut().ok_or_else(|| {
                                recovery("inspection disappeared during recovery".into())
                            })?;
                            inspection.path.clear();
                            shed_fields.push("inspection.path");
                        }
                        RecoverableField::InspectionComparison => {
                            let inspection = state.inspection.as_mut().ok_or_else(|| {
                                recovery("inspection disappeared during recovery".into())
                            })?;
                            inspection.comparison = WorktreeInspectionComparison::IndexToHead;
                            shed_fields.push("inspection.comparison");
                        }
                        RecoverableField::PinnedRef => {
                            state.pinned_ref = None;
                            shed_fields.push("pinned_ref");
                        }
                        RecoverableField::WorkingComparison => {
                            state.working_comparison = WorktreeInspectionComparison::IndexToHead;
                            shed_fields.push("working_comparison");
                        }
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Some(recovery(format!("oversized persisted view state reset: {}", shed_fields.join(", "))))
    } else {
        None
    };
    let stamp = last_persisted_nanos(bytes)
        .ok_or_else(|| recovery(TRUNCATED_FRAMING_DETAIL.to_string()))?;
    Ok(DecodedViewState::Available(Box::new(state), recovered, stamp))
}

fn largest_recoverable_field(state: &WorktreeViewState) -> Result<Option<RecoverableField>, Error> {
    let WorktreeViewState {
        graph_seed_filter,
        working_comparison,
        graph_scroll_top: _,
        diff_scroll_top: _,
        diff_scroll_left: _,
        worktree_path: _,
        surface: _,
        search,
        explorer_query,
        graph_reveal,
        selected_sha: _,
        working_path: _,
        working_row_key: _,
        inspection,
        pinned_ref,
        layout: _,
    } = state;
    let mut largest = None;
    consider_recoverable_field(
        &mut largest,
        search,
        JSON_STRING_EMPTY_BYTES,
        RecoverableField::Search,
    )?;
    consider_recoverable_field(
        &mut largest,
        explorer_query,
        JSON_STRING_EMPTY_BYTES,
        RecoverableField::ExplorerQuery,
    )?;
    if let Some(filter) = graph_seed_filter {
        for (index, hidden_ref) in filter.hidden_refs.iter().enumerate() {
            consider_recoverable_field(
                &mut largest,
                hidden_ref,
                0,
                RecoverableField::HiddenRef(index),
            )?;
        }
        let solo_ref_cannot_shrink = match &filter.solo_ref {
            Some(solo_ref) => {
                serde_json::to_vec(solo_ref)
                    .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?
                    .len()
                    <= JSON_NULL_BYTES
            }
            None => true,
        };
        if filter.hidden_refs.is_empty() && solo_ref_cannot_shrink {
            let encoded_len = serde_json::to_vec(filter)
                .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?
                .len();
            consider_recoverable_size(
                &mut largest,
                encoded_len,
                JSON_NULL_BYTES,
                RecoverableField::GraphFilter,
            );
        }
        if let Some(solo_ref) = &filter.solo_ref {
            consider_recoverable_field(
                &mut largest,
                solo_ref,
                JSON_NULL_BYTES,
                RecoverableField::SoloRef,
            )?;
        }
    }
    if let Some(reveal) = graph_reveal {
        let encoded_len = serde_json::to_vec(reveal)
            .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?
            .len();
        consider_recoverable_size(
            &mut largest,
            encoded_len,
            JSON_NULL_BYTES,
            RecoverableField::GraphReveal,
        );
    }
    if let Some(inspection) = inspection {
        consider_recoverable_field(
            &mut largest,
            &inspection.path,
            JSON_STRING_EMPTY_BYTES,
            RecoverableField::InspectionPath,
        )?;
        if matches!(inspection.comparison, WorktreeInspectionComparison::WorkdirToIndex) {
            let encoded_len = serde_json::to_vec(&inspection.comparison)
                .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?
                .len();
            let replacement_len = serde_json::to_vec(&WorktreeInspectionComparison::IndexToHead)
                .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?
                .len();
            consider_recoverable_size(
                &mut largest,
                encoded_len,
                replacement_len,
                RecoverableField::InspectionComparison,
            );
        }
    }
    if let Some(reference) = pinned_ref {
        consider_recoverable_field(
            &mut largest,
            reference,
            JSON_NULL_BYTES,
            RecoverableField::PinnedRef,
        )?;
    }
    if matches!(working_comparison, WorktreeInspectionComparison::WorkdirToIndex) {
        let encoded_len = serde_json::to_vec(working_comparison)
            .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?
            .len();
        let replacement_len = serde_json::to_vec(&WorktreeInspectionComparison::IndexToHead)
            .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?
            .len();
        consider_recoverable_size(
            &mut largest,
            encoded_len,
            replacement_len,
            RecoverableField::WorkingComparison,
        );
    }
    Ok(largest.map(|(_, field)| field))
}

fn consider_recoverable_field(
    largest: &mut Option<(usize, RecoverableField)>,
    value: &str,
    replacement_len: usize,
    field: RecoverableField,
) -> Result<(), Error> {
    let encoded_len = serde_json::to_vec(value)
        .map_err(store_err(ENCODE_OPERATION, WORKTREE_VIEW_STATE_TABLE.name()))?
        .len();
    consider_recoverable_size(largest, encoded_len, replacement_len, field);
    Ok(())
}

fn consider_recoverable_size(
    largest: &mut Option<(usize, RecoverableField)>,
    encoded_len: usize,
    replacement_len: usize,
    field: RecoverableField,
) {
    if encoded_len <= replacement_len {
        return;
    }
    let replace = match largest {
        Some((current_len, _)) => encoded_len > *current_len,
        None => true,
    };
    if replace {
        *largest = Some((encoded_len, field));
    }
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
