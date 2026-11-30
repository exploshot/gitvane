use shared_errors::Result;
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

impl SqlStore {
    pub async fn list_agent_run_metrics(
        &self,
        run_ids: Vec<AgentRunId>,
    ) -> Result<Vec<(AgentRunId, AgentRunMetrics)>> {
        self.read_runs(move |snapshot| {
            run_ids.into_iter().map(|run_id| Ok((run_id, run_metrics(snapshot, run_id)?))).collect()
        })
        .await
    }
}
