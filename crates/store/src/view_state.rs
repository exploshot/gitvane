use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use redb::{Database, ReadableTable, ReadableTableMetadata, Table, TableHandle};
use shared_errors::Error;
use shared_types::WorktreeViewState;

use crate::schema::{worktree_view_state_key, WORKTREE_VIEW_STATE_TABLE};

const VIEW_STATE_ENCODING_VERSION: u8 = 1;
const LAST_PERSISTED_NANOS_BYTES: usize = 8;
const VIEW_STATE_FRAMING_BYTES: usize = 1 + LAST_PERSISTED_NANOS_BYTES;

pub const WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES: usize = 64 * 1024;
pub const WORKTREE_VIEW_STATE_ROW_LIMIT: usize = 64;

const CLOCK_OPERATION: &str = "view_state_clock";
const ENCODE_OPERATION: &str = "view_state_encode";
const OVERSIZED_OPERATION: &str = "view_state_oversized";
const LOAD_ITER_OPERATION: &str = "view_state_load_iter";
const LOAD_ENTRY_OPERATION: &str = "view_state_load_entry";
const RECOVERY_REMOVE_OPERATION: &str = "view_state_recovery_remove";
const EVICTION_LEN_OPERATION: &str = "view_state_eviction_len";
const EVICTION_ITER_OPERATION: &str = "view_state_eviction_iter";
const EVICTION_ENTRY_OPERATION: &str = "view_state_eviction_entry";
const EVICTION_REMOVE_OPERATION: &str = "view_state_eviction_remove";
const EMPTY_VALUE_DETAIL: &str = "empty worktree view state value";
const TRUNCATED_FRAMING_DETAIL: &str = "worktree view state value framing is truncated";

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

pub fn put_worktree_view_state(
    database: &Database,
    state: &WorktreeViewState,
) -> Result<(), Error> {
    let key = worktree_view_state_key(Path::new(&state.worktree_path))?;
    let mut canonical = state.clone();
    canonical.worktree_path = std::fs::canonicalize(&state.worktree_path)
        .map_err(view_state_err("canonicalize"))?
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Validation {
            reason: "worktree path is not valid UTF-8".to_string(),
        })?;

    let write_txn = database.begin_write().map_err(view_state_err("begin_write"))?;
    {
        let mut table = write_txn
            .open_table(WORKTREE_VIEW_STATE_TABLE)
            .map_err(view_state_err("open_table"))?;
        let stamp = next_persisted_nanos(&table)?;
        let encoded = encode_view_state(stamp, &key, &canonical)?;
        table.insert(key.as_str(), encoded.as_slice()).map_err(view_state_err("insert"))?;
        evict_beyond_row_limit(&mut table)?;
    }
    write_txn.commit().map_err(view_state_err("commit"))?;
    Ok(())
}

pub fn get_worktree_view_state(
    database: &Database,
    worktree_path: &Path,
) -> Result<WorktreeViewStateRead, Error> {
    let key = worktree_view_state_key(worktree_path)?;
    let requested_path =
        std::fs::canonicalize(worktree_path).map_err(view_state_err("canonicalize"))?;
    let write_txn = database.begin_write().map_err(view_state_err("begin_write"))?;
    let read = {
        let mut table = write_txn
            .open_table(WORKTREE_VIEW_STATE_TABLE)
            .map_err(view_state_err("open_table"))?;
        let decoded = table.get(key.as_str()).map_err(view_state_err("get"))?.map(|guard| {
            let state = decode_view_state(&key, guard.value()).map_err(|error| {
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
                    detail: "saved view belongs to a different worktree path".to_string(),
                });
            }
            Ok(state)
        });
        match decoded {
            None => WorktreeViewStateRead { state: None, recovery: None },
            Some(Ok(DecodedViewState::Available(state))) => {
                WorktreeViewStateRead { state: Some(*state), recovery: None }
            }
            Some(Ok(DecodedViewState::Unavailable(recovery))) => {
                WorktreeViewStateRead { state: None, recovery: Some(recovery) }
            }
            Some(Err(recovery)) => {
                table.remove(key.as_str()).map_err(view_state_err(RECOVERY_REMOVE_OPERATION))?;
                WorktreeViewStateRead { state: None, recovery: Some(recovery) }
            }
        }
    };
    write_txn.commit().map_err(view_state_err("commit"))?;
    Ok(read)
}

pub fn load_worktree_view_states(database: &Database) -> Result<WorktreeViewStateLoad, Error> {
    let write_txn = database.begin_write().map_err(view_state_err("begin_write"))?;
    let mut states = Vec::new();
    let mut recoveries = Vec::new();
    {
        let mut table = write_txn
            .open_table(WORKTREE_VIEW_STATE_TABLE)
            .map_err(view_state_err("open_table"))?;
        let mut unreadable = Vec::new();
        for entry in table.iter().map_err(view_state_err(LOAD_ITER_OPERATION))? {
            let (key, value) = entry.map_err(view_state_err(LOAD_ENTRY_OPERATION))?;
            let key = key.value().to_string();
            match decode_view_state(&key, value.value()) {
                Ok(DecodedViewState::Available(state)) => states.push(*state),
                Ok(DecodedViewState::Unavailable(recovery)) => recoveries.push(recovery),
                Err(recovery) => {
                    recoveries.push(recovery);
                    unreadable.push(key);
                }
            }
        }
        for key in &unreadable {
            table.remove(key.as_str()).map_err(view_state_err(RECOVERY_REMOVE_OPERATION))?;
        }
    }
    write_txn.commit().map_err(view_state_err("commit"))?;
    Ok(WorktreeViewStateLoad { states, recoveries })
}

fn evict_beyond_row_limit(table: &mut Table<'_, &'static str, &'static [u8]>) -> Result<(), Error> {
    let population = table.len().map_err(view_state_err(EVICTION_LEN_OPERATION))?;
    let limit = WORKTREE_VIEW_STATE_ROW_LIMIT as u64;
    if population <= limit {
        return Ok(());
    }

    let mut ordered = Vec::new();
    for entry in table.iter().map_err(view_state_err(EVICTION_ITER_OPERATION))? {
        let (key, value) = entry.map_err(view_state_err(EVICTION_ENTRY_OPERATION))?;
        ordered.push((last_persisted_nanos(value.value()), key.value().to_string()));
    }
    ordered.sort_unstable();

    let surplus =
        usize::try_from(population - limit).map_err(view_state_err(EVICTION_LEN_OPERATION))?;
    for (_, key) in ordered.into_iter().take(surplus) {
        table.remove(key.as_str()).map_err(view_state_err(EVICTION_REMOVE_OPERATION))?;
    }
    Ok(())
}

fn encode_view_state(
    last_persisted_nanos: u64,
    key: &str,
    state: &WorktreeViewState,
) -> Result<Vec<u8>, Error> {
    let body = serde_json::to_vec(&(key, state)).map_err(view_state_err(ENCODE_OPERATION))?;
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
        return Err(recovery("saved worktree identity is no longer present".to_string()));
    }
    Ok(DecodedViewState::Available(Box::new(state)))
}

fn last_persisted_nanos(bytes: &[u8]) -> Option<u64> {
    let (version, framed) = bytes.split_first()?;
    if *version != VIEW_STATE_ENCODING_VERSION {
        return None;
    }
    let stamp = framed.get(..LAST_PERSISTED_NANOS_BYTES)?;
    Some(stamp.iter().fold(0, |nanos, byte| (nanos << 8) | u64::from(*byte)))
}

fn next_persisted_nanos(table: &Table<'_, &'static str, &'static [u8]>) -> Result<u64, Error> {
    let mut stamp = now_nanos()?;
    for entry in table.iter().map_err(view_state_err(EVICTION_ITER_OPERATION))? {
        let (_, value) = entry.map_err(view_state_err(EVICTION_ENTRY_OPERATION))?;
        if let Some(previous) = last_persisted_nanos(value.value()) {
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
    let since_epoch =
        SystemTime::now().duration_since(UNIX_EPOCH).map_err(view_state_err(CLOCK_OPERATION))?;
    u64::try_from(since_epoch.as_nanos()).map_err(view_state_err(CLOCK_OPERATION))
}

fn view_state_err<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: WORKTREE_VIEW_STATE_TABLE.name().to_string(),
        detail: error.to_string(),
    }
}
