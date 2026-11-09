use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{AgentRunError, AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{ModelProvenance, ToolCallRecord};

use crate::agent_records::{StoredAgentRunProvenance, StoredAgentToolCall};
use crate::engine::{AGENT_RUN_PROVENANCE, AGENT_RUNS, AGENT_TOOL_CALLS, RecordKey, Snapshot};
use crate::error::store_failure;
use crate::sql::agent_runs::run_key;
use crate::sql::error::list_limit_exceeded;
use crate::sql::subjects::{AGENT_RUN_PROVENANCE_TABLE, AGENT_TOOL_CALLS_TABLE};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const APPEND_OPERATION: &str = "agent_tool_call_append";
const LIST_OPERATION: &str = "agent_tool_call_list";
const PROVENANCE_OPERATION: &str = "agent_run_provenance_put";
const INVALID_RECORD: &str = "agent tooling record is invalid";
const CORRUPT_RECORD: &str = "agent tooling record is corrupt";
pub const MAX_TOOL_CALLS_PER_RUN: i64 = 10_000;

fn invalid(operation: &'static str, table: &'static str) -> Error {
    store_failure(operation, table, INVALID_RECORD)
}

fn corrupt(table: &'static str) -> Error {
    store_failure(LIST_OPERATION, table, CORRUPT_RECORD)
}

fn stale() -> Error {
    Error::AgentTooling { reason: AgentToolingRejection::StaleGrant }
}

fn encode<T: Serialize + DeserializeOwned>(
    value: &T,
    operation: &'static str,
    table: &'static str,
) -> Result<String> {
    let encoded = serde_json::to_string(value).map_err(|_| invalid(operation, table))?;
    serde_json::from_str::<T>(&encoded).map_err(|_| invalid(operation, table))?;
    Ok(encoded)
}

fn require_run(snapshot: &Snapshot, run_hex: &str) -> Result<()> {
    if snapshot.get(&AGENT_RUNS, &run_key(run_hex))?.is_none() {
        return Err(Error::AgentRun {
            reason: AgentRunError::NotFound { run_id: run_hex.to_owned() },
        });
    }
    Ok(())
}

fn call_key(run_hex: &str, sequence: u64) -> RecordKey {
    run_key(run_hex).u64(sequence)
}

impl SqlStore {
    pub async fn append_tool_call(&self, record: &ToolCallRecord) -> Result<()> {
        let payload = payload_bytes_of(record)?;
        let row = StoredAgentToolCall {
            run_id: record.run_id().to_hex(),
            sequence: i64::try_from(record.sequence())
                .map_err(|_| invalid(APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE))?,
            fence: i64::try_from(record.fence())
                .map_err(|_| invalid(APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE))?,
            record_json: encode(record, APPEND_OPERATION, AGENT_TOOL_CALLS_TABLE)?,
        };
        let sequence = record.sequence();
        self.commit_runs(payload, move |snapshot, writes| {
            require_run(snapshot, &row.run_id)?;
            let key = call_key(&row.run_id, sequence);
            if let Some(stored) = snapshot.get(&AGENT_TOOL_CALLS, &key)? {
                if stored.value == row {
                    return Ok(());
                }
                return Err(stale());
            }
            let count = snapshot.scan_prefix(&AGENT_TOOL_CALLS, &run_key(&row.run_id))?.len();
            if i64::try_from(count).map_err(|_| corrupt(AGENT_TOOL_CALLS_TABLE))?
                >= MAX_TOOL_CALLS_PER_RUN
            {
                return Err(Error::AgentTooling { reason: AgentToolingRejection::LimitExceeded });
            }
            writes.put(&AGENT_TOOL_CALLS, &key, &row)
        })
        .await
    }

    pub async fn put_model_provenance(&self, provenance: &ModelProvenance) -> Result<()> {
        let payload = payload_bytes_of(provenance)?;
        let row = StoredAgentRunProvenance {
            run_id: provenance.run_id().to_hex(),
            fence: i64::try_from(provenance.fence())
                .map_err(|_| invalid(PROVENANCE_OPERATION, AGENT_RUN_PROVENANCE_TABLE))?,
            record_json: encode(provenance, PROVENANCE_OPERATION, AGENT_RUN_PROVENANCE_TABLE)?,
        };
        self.commit_runs(payload, move |snapshot, writes| {
            require_run(snapshot, &row.run_id)?;
            let key = run_key(&row.run_id);
            match snapshot.get(&AGENT_RUN_PROVENANCE, &key)? {
                Some(stored) if stored.value == row => Ok(()),
                Some(_) => Err(stale()),
                None => writes.put(&AGENT_RUN_PROVENANCE, &key, &row),
            }
        })
        .await
    }

    pub async fn list_tool_calls(&self, run_id: &AgentRunId) -> Result<Vec<ToolCallRecord>> {
        let run_hex = run_id.to_hex();
        self.read_runs(move |snapshot| {
            require_run(snapshot, &run_hex)?;
            let rows = snapshot.scan_prefix(&AGENT_TOOL_CALLS, &run_key(&run_hex))?;
            if i64::try_from(rows.len()).map_err(|_| corrupt(AGENT_TOOL_CALLS_TABLE))?
                > MAX_TOOL_CALLS_PER_RUN
            {
                return Err(list_limit_exceeded(
                    LIST_OPERATION,
                    AGENT_TOOL_CALLS_TABLE,
                    MAX_TOOL_CALLS_PER_RUN,
                ));
            }
            rows.into_iter().map(|(_, entry)| decode_call(entry.value)).collect()
        })
        .await
    }
}

fn decode_call(row: StoredAgentToolCall) -> Result<ToolCallRecord> {
    let record: ToolCallRecord =
        serde_json::from_str(&row.record_json).map_err(|_| corrupt(AGENT_TOOL_CALLS_TABLE))?;
    if row.run_id != record.run_id().to_hex()
        || row.sequence
            != i64::try_from(record.sequence()).map_err(|_| corrupt(AGENT_TOOL_CALLS_TABLE))?
        || row.fence
            != i64::try_from(record.fence()).map_err(|_| corrupt(AGENT_TOOL_CALLS_TABLE))?
    {
        return Err(corrupt(AGENT_TOOL_CALLS_TABLE));
    }
    Ok(record)
}

pub async fn append_tool_call(store: &SqlStore, record: &ToolCallRecord) -> Result<()> {
    store.append_tool_call(record).await
}

pub async fn put_model_provenance(store: &SqlStore, provenance: &ModelProvenance) -> Result<()> {
    store.put_model_provenance(provenance).await
}

pub async fn list_tool_calls(store: &SqlStore, run_id: &AgentRunId) -> Result<Vec<ToolCallRecord>> {
    store.list_tool_calls(run_id).await
}
