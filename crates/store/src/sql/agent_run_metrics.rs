use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_run_metrics::AgentRunMetrics;
use shared_types::agent_runtime::{AgentRun, AgentRunId};

use crate::engine::Snapshot;
use crate::sql::agent_run_usage::run_usage;
use crate::sql::agent_runs::{get_record, run_step, run_steps};
use crate::sql::worker::SqlStore;

pub(crate) fn run_metrics(snapshot: &Snapshot, run: &AgentRun) -> Result<AgentRunMetrics> {
    let steps = run_steps(snapshot, &run.run_id.to_hex())?
        .into_iter()
        .map(run_step)
        .collect::<Result<Vec<_>>>()?;
    Ok(AgentRunMetrics::observe(run.state, &steps, run_usage(snapshot, run.run_id)?))
}

fn scoped_run_metrics(
    snapshot: &Snapshot,
    repository_id: &str,
    run_id: AgentRunId,
) -> Result<AgentRunMetrics> {
    let run = get_record(snapshot, run_id)?.run;
    if run.repository_id != repository_id {
        return Err(Error::AgentRun {
            reason: AgentRunError::NotFound { run_id: run_id.to_hex() },
        });
    }
    run_metrics(snapshot, &run)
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
