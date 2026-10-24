use crate::agent_runs::RunServices;
use crate::repository_scope::RepositoryAdmission;
use serde::{Deserialize, Serialize};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_history::AgentRunDetail;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunOutput, AgentRunPage, AgentRunReplay, AgentRunRequest,
};
use shared_types::repository_insights::RepositoryAgentRunStatsOutcome;
use std::path::Path;

pub const PERSISTENT_AGENT_RUN_HOST: &str = "persistent agent run host";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum AgentRunOperation {
    Start(Box<AgentRunRequest>),
    Show {
        run_id: AgentRunId,
    },
    Detail {
        run_id: AgentRunId,
        after_step_sequence: Option<u64>,
        after_artifact_id: Option<String>,
        limit: u32,
    },
    ReadOutput {
        run_id: AgentRunId,
    },
    List {
        cursor: Option<String>,
        limit: u32,
    },
    Stats,
    Replay {
        since_sequence: u64,
    },
    Pause {
        run_id: AgentRunId,
        revision: u64,
        expected_fence: Option<u64>,
    },
    Resume {
        run_id: AgentRunId,
        revision: u64,
        expected_fence: Option<u64>,
    },
    Cancel {
        run_id: AgentRunId,
        revision: u64,
        expected_fence: Option<u64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum AgentRunResult {
    Run(AgentRun),
    Detail(AgentRunDetail),
    Output(AgentRunOutput),
    List(AgentRunPage),
    Stats(RepositoryAgentRunStatsOutcome),
    Replay(AgentRunReplay),
}

impl AgentRunResult {
    pub fn matches(&self, operation: &AgentRunOperation) -> bool {
        matches!(
            (self, operation),
            (Self::Run(_), AgentRunOperation::Start(_))
                | (Self::Run(_), AgentRunOperation::Show { .. })
                | (Self::Run(_), AgentRunOperation::Pause { .. })
                | (Self::Run(_), AgentRunOperation::Resume { .. })
                | (Self::Run(_), AgentRunOperation::Cancel { .. })
                | (Self::Detail(_), AgentRunOperation::Detail { .. })
                | (Self::Output(_), AgentRunOperation::ReadOutput { .. })
                | (Self::List(_), AgentRunOperation::List { .. })
                | (Self::Stats(_), AgentRunOperation::Stats)
                | (Self::Replay(_), AgentRunOperation::Replay { .. })
        )
    }
}

fn refused() -> Error {
    Error::RepositoryNotInSession { path: None }
}

fn repository_path(admission: &RepositoryAdmission) -> Result<String> {
    admission
        .canonical()
        .to_str()
        .map(str::to_owned)
        .ok_or(Error::AgentRun { reason: AgentRunError::InvalidRequest })
}

async fn admitted_run(
    services: &RunServices,
    admission: &RepositoryAdmission,
    run_id: AgentRunId,
) -> Result<AgentRun> {
    let run = services.get(run_id).await?;
    if Path::new(&run.repository_id) != admission.common() {
        return Err(refused());
    }
    Ok(run)
}

pub async fn execute(
    services: &RunServices,
    admission: &RepositoryAdmission,
    operation: AgentRunOperation,
) -> Result<AgentRunResult> {
    match operation {
        AgentRunOperation::Start(request) => {
            if Path::new(&request.repository_path) != admission.canonical() {
                return Err(refused());
            }
            services.submit_external(*request).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::Show { run_id } => {
            admitted_run(services, admission, run_id).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::Detail { run_id, after_step_sequence, after_artifact_id, limit } => {
            let detail =
                services.detail(run_id, after_step_sequence, after_artifact_id, limit).await?;
            if Path::new(&detail.run.repository_id) != admission.common() {
                return Err(refused());
            }
            Ok(AgentRunResult::Detail(detail))
        }
        AgentRunOperation::ReadOutput { run_id } => {
            admitted_run(services, admission, run_id).await?;
            services.read_validated_output(run_id).await.map(AgentRunResult::Output)
        }
        AgentRunOperation::List { cursor, limit } => services
            .list(repository_path(admission)?, cursor, limit)
            .await
            .map(AgentRunResult::List),
        AgentRunOperation::Stats => {
            crate::agent_stats::repository_agent_run_stats(services, repository_path(admission)?)
                .await
                .map(AgentRunResult::Stats)
        }
        AgentRunOperation::Replay { since_sequence } => services
            .replay_events_since(repository_path(admission)?, since_sequence)
            .await
            .map(AgentRunResult::Replay),
        AgentRunOperation::Pause { run_id, revision, expected_fence } => {
            admitted_run(services, admission, run_id).await?;
            if let Some(fence) = expected_fence {
                services.verify_fence(run_id, fence).await?;
            }
            services.pause(run_id, revision).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::Resume { run_id, revision, expected_fence } => {
            admitted_run(services, admission, run_id).await?;
            if let Some(fence) = expected_fence {
                services.verify_fence(run_id, fence).await?;
            }
            services.resume(run_id, revision).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::Cancel { run_id, revision, expected_fence } => {
            admitted_run(services, admission, run_id).await?;
            if let Some(fence) = expected_fence {
                services.verify_fence(run_id, fence).await?;
            }
            services.cancel(run_id, revision).await.map(AgentRunResult::Run)
        }
    }
}
