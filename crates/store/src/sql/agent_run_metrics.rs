use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_run_metrics::AgentRunMetrics;
use shared_types::agent_runtime::{AgentRunId, RunState};

use crate::engine::Snapshot;
use crate::sql::agent_run_usage::run_usage;
use crate::sql::agent_runs::{AGENT_RUN_PAGE_LIMIT, get_record, steps_since};
use crate::sql::worker::SqlStore;

pub(crate) fn run_metrics(snapshot: &Snapshot, run_id: AgentRunId) -> Result<AgentRunMetrics> {
    let state = get_record(snapshot, run_id)?.run.state;
    observe_run(snapshot, run_id, state)
}

fn observe_run(
    snapshot: &Snapshot,
    run_id: AgentRunId,
    state: RunState,
) -> Result<AgentRunMetrics> {
    let mut steps = Vec::new();
    let mut after_sequence = None;
    loop {
        let page = steps_since(snapshot, run_id, after_sequence, AGENT_RUN_PAGE_LIMIT)?;
        let Some(last) = page.last() else { break };
        after_sequence = Some(last.sequence);
        steps.extend(page);
    }
    Ok(AgentRunMetrics::observe(state, &steps, run_usage(snapshot, run_id)?))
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
    observe_run(snapshot, run_id, run.state)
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
