use shared_errors::{Error, Result};
use shared_types::agent_runtime::{AgentRunId, validate_repository_id};
use shared_types::repository_insights::AgentRunUsage;

use crate::agent_records::StoredAgentRunUsage;
use crate::engine::{AGENT_RUN_USAGE, AGENT_RUNS, RecordKey, RecordVersion, Snapshot};
use crate::error::store_failure;
use crate::sql::subjects::AGENT_RUN_USAGE_TABLE;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const RECORD: &str = "record_agent_run_usage";
const LIST: &str = "list_agent_run_usage";
const INVALID: &str = "agent run usage is invalid";

fn invalid(operation: &'static str) -> Error {
    store_failure(operation, AGENT_RUN_USAGE_TABLE, INVALID)
}

fn to_stored(run_id: &AgentRunId, usage: &AgentRunUsage) -> Result<StoredAgentRunUsage> {
    let convert =
        |value: Option<u64>| value.map(i64::try_from).transpose().map_err(|_| invalid(RECORD));
    Ok(StoredAgentRunUsage {
        run_id: run_id.to_hex(),
        input_tokens: convert(usage.input_tokens)?,
        output_tokens: convert(usage.output_tokens)?,
        cached_input_tokens: convert(usage.cached_input_tokens)?,
        cache_creation_input_tokens: convert(usage.cache_creation_input_tokens)?,
        cost_micros_usd: convert(usage.cost_micros_usd)?,
    })
}

fn from_row(
    row: StoredAgentRunUsage,
    operation: &'static str,
) -> Result<(AgentRunId, AgentRunUsage)> {
    let run_id = AgentRunId::try_from(row.run_id).map_err(|_| invalid(operation))?;
    let usage = AgentRunUsage {
        input_tokens: row
            .input_tokens
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
        output_tokens: row
            .output_tokens
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
        cached_input_tokens: row
            .cached_input_tokens
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
        cache_creation_input_tokens: row
            .cache_creation_input_tokens
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
        cost_micros_usd: row
            .cost_micros_usd
            .map(u64::try_from)
            .transpose()
            .map_err(|_| invalid(operation))?,
    };
    if !usage.valid() {
        return Err(invalid(operation));
    }
    Ok((run_id, usage))
}

pub(crate) fn run_usage(snapshot: &Snapshot, run_id: AgentRunId) -> Result<Option<AgentRunUsage>> {
    snapshot
        .get(&AGENT_RUN_USAGE, &RecordKey::new().text(&run_id.to_hex()))?
        .map(|record| from_row(record.value, LIST).map(|(_, usage)| usage))
        .transpose()
}

fn add_tokens(left: Option<u64>, right: Option<u64>) -> Result<Option<u64>> {
    match (left, right) {
        (Some(left), Some(right)) => {
            Ok(Some(left.checked_add(right).ok_or_else(|| invalid(RECORD))?))
        }
        (Some(tokens), None) | (None, Some(tokens)) => Ok(Some(tokens)),
        (None, None) => Ok(None),
    }
}

fn add(left: AgentRunUsage, right: AgentRunUsage) -> Result<AgentRunUsage> {
    let usage = AgentRunUsage {
        input_tokens: add_tokens(left.input_tokens, right.input_tokens)?,
        output_tokens: add_tokens(left.output_tokens, right.output_tokens)?,
        cached_input_tokens: add_tokens(left.cached_input_tokens, right.cached_input_tokens)?,
        cache_creation_input_tokens: add_tokens(
            left.cache_creation_input_tokens,
            right.cache_creation_input_tokens,
        )?,
        cost_micros_usd: match (left.cost_micros_usd, right.cost_micros_usd) {
            (Some(left), Some(right)) => {
                Some(left.checked_add(right).ok_or_else(|| invalid(RECORD))?)
            }
            (Some(cost), None) | (None, Some(cost)) => Some(cost),
            (None, None) => None,
        },
    };
    if !usage.valid() {
        return Err(invalid(RECORD));
    }
    Ok(usage)
}

impl SqlStore {
    pub async fn record_agent_run_usage(
        &self,
        run_id: AgentRunId,
        usage: AgentRunUsage,
    ) -> Result<()> {
        if !usage.valid() {
            return Err(invalid(RECORD));
        }
        self.commit_runs(payload_bytes_of(&(&run_id, &usage))?, move |snapshot, writes| {
            let key = RecordKey::new().text(&run_id.to_hex());
            let previous = snapshot.get(&AGENT_RUN_USAGE, &key)?;
            let version = previous.as_ref().map_or(RecordVersion::ABSENT, |record| record.version);
            let combined = match previous {
                Some(record) => add(from_row(record.value, RECORD)?.1, usage)?,
                None => usage,
            };
            writes.put_if(&AGENT_RUN_USAGE, &key, version, &to_stored(&run_id, &combined)?)?;
            Ok(())
        })
        .await
    }

    pub async fn list_agent_run_usage(
        &self,
        repository_id: String,
    ) -> Result<Vec<(AgentRunId, AgentRunUsage)>> {
        validate_repository_id(&repository_id)?;
        self.read_runs(move |snapshot| {
            let mut usages = Vec::new();
            for (_, record) in snapshot.scan_prefix(&AGENT_RUN_USAGE, &RecordKey::new())? {
                let in_repository = snapshot
                    .get(&AGENT_RUNS, &RecordKey::new().text(&record.value.run_id))?
                    .is_some_and(|run| run.value.repository_id == repository_id);
                if in_repository {
                    usages.push(from_row(record.value, LIST)?);
                }
            }
            Ok(usages)
        })
        .await
    }
}
