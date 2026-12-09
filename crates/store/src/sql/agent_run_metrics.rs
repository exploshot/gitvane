use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::agent_run_metrics::AgentRunMetrics;
use shared_types::agent_runtime::AgentRunId;

use crate::engine::Snapshot;
use crate::sql::agent_run_usage::run_usage;
use crate::sql::agent_runs::{AGENT_RUN_PAGE_LIMIT, get_record, steps_since};
use crate::sql::worker::SqlStore;

pub(crate) fn run_metrics(snapshot: &Snapshot, run_id: AgentRunId) -> Result<AgentRunMetrics> {
    let state = get_record(snapshot, run_id)?.run.state;
    let steps = steps_since(snapshot, run_id, None, AGENT_RUN_PAGE_LIMIT)?;
    Ok(AgentRunMetrics::observe(state, &steps, run_usage(snapshot, run_id)?))
}

fn scoped_run_metrics(
    snapshot: &Snapshot,
    repository_id: &str,
    run_id: AgentRunId,
) -> Result<AgentRunMetrics> {
    if get_record(snapshot, run_id)?.run.repository_id != repository_id {
        return Err(Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest });
    }
    run_metrics(snapshot, run_id)
}

impl SqlStore {
    pub async fn list_agent_run_metrics(
        &self,
        repository_id: String,
        run_ids: Vec<AgentRunId>,
    ) -> Result<Vec<(AgentRunId, AgentRunMetrics)>> {
        self.read_runs(move |snapshot| {
            run_ids
                .into_iter()
                .map(|run_id| Ok((run_id, scoped_run_metrics(snapshot, &repository_id, run_id)?)))
                .collect()
        })
        .await
    }
}
