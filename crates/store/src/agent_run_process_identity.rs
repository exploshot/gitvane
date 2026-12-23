use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_runtime::{AgentRunId, RunAttempt};

use crate::SqlStore;
use crate::agent_records::StoredAgentRunProcessIdentity;
use crate::engine::{AGENT_RUN_PROCESS_IDENTITY, RecordKey};

pub struct AgentRunProcessIdentity {
    pub attempt: RunAttempt,
    pub fence: u64,
    pub identity_json: Option<String>,
}

fn identity_key(run_id: AgentRunId) -> RecordKey {
    RecordKey::new().text(&run_id.to_hex())
}

fn persistence() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

pub fn put_agent_run_process_identity(
    store: &SqlStore,
    run_id: AgentRunId,
    attempt: RunAttempt,
    fence: u64,
    identity_json: Option<String>,
) -> Result<()> {
    let stored = StoredAgentRunProcessIdentity {
        run_id: run_id.to_hex(),
        attempt: i64::try_from(attempt.value()).map_err(|_| persistence())?,
        fence: i64::try_from(fence).map_err(|_| persistence())?,
        identity_json,
        observed_exit: 0,
    };
    store.durable().put(&AGENT_RUN_PROCESS_IDENTITY, &identity_key(run_id), &stored)
}

pub fn get_agent_run_process_identity(
    store: &SqlStore,
    run_id: AgentRunId,
) -> Result<Option<AgentRunProcessIdentity>> {
    let Some(record) = store.durable().get(&AGENT_RUN_PROCESS_IDENTITY, &identity_key(run_id))?
    else {
        return Ok(None);
    };
    let stored = record.value;
    if stored.run_id != run_id.to_hex() {
        return Err(persistence());
    }
    Ok(Some(AgentRunProcessIdentity {
        attempt: RunAttempt::new(u64::try_from(stored.attempt).map_err(|_| persistence())?),
        fence: u64::try_from(stored.fence).map_err(|_| persistence())?,
        identity_json: stored.identity_json,
    }))
}

pub fn clear_agent_run_process_identity(store: &SqlStore, run_id: AgentRunId) -> Result<()> {
    store.durable().delete_if_present(&AGENT_RUN_PROCESS_IDENTITY, &identity_key(run_id))?;
    Ok(())
}
