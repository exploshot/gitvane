use std::collections::HashMap;

use git_engine::RevisionBlobSource;
use shared_errors::{Error, Result};
use shared_types::AgentCli;
use shared_types::agent_runtime::AgentRunId;
use store::{AgentRunTool, SqlStore, StoredAgentRunDelivery, StoredDeliveredCommits};

use crate::blocking::run_blocking;

const OPERATION: &str = "agent_commit_marks";
const MAX_RUN_COMMITS: usize = 5_000;
const MILLIS_PER_SECOND: i64 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCommitMark {
    pub run_id: AgentRunId,
    pub cli: Option<AgentCli>,
    pub run_name: Option<String>,
    pub delivered_at_ms: i64,
    pub changed: bool,
}

pub type AgentCommitMarks = HashMap<String, AgentCommitMark>;

struct DeliveredRun {
    mark: AgentCommitMark,
    commits: StoredDeliveredCommits,
    created_at_seconds: i64,
}

pub async fn agent_commit_marks(
    store: &SqlStore,
    repository_path: String,
) -> Result<AgentCommitMarks> {
    let path = repository_path.clone();
    let repository_id = run_blocking(OPERATION, move || {
        git_engine::repository_identity(&path)?
            .into_os_string()
            .into_string()
            .map_err(|path| Error::RepositoryPathUnavailable { path: path.into() })
    })
    .await?;
    let deliveries = store.list_agent_run_deliveries(repository_id.clone()).await?;
    if deliveries.is_empty() {
        return Ok(AgentCommitMarks::new());
    }
    let mut runs = Vec::new();
    let known = store.list_agent_run_tools(repository_id).await?;
    let mut delivered: HashMap<String, StoredAgentRunDelivery> =
        deliveries.into_iter().map(|delivery| (delivery.run_id.clone(), delivery)).collect();
    for (run_id, tool) in known {
        let Some(delivery) = delivered.remove(&run_id.to_hex()) else {
            continue;
        };
        let Some(commits) = delivery.commits else {
            continue;
        };
        let AgentRunTool { cli, display_name, created_at_ms, .. } = tool;
        runs.push(DeliveredRun {
            mark: AgentCommitMark {
                run_id,
                cli,
                run_name: display_name,
                delivered_at_ms: delivery.delivered_at_ms,
                changed: false,
            },
            commits,
            created_at_seconds: created_at_ms / MILLIS_PER_SECOND,
        });
    }
    run_blocking(OPERATION, move || marked(&repository_path, runs)).await
}

fn marked(repository_path: &str, runs: Vec<DeliveredRun>) -> Result<AgentCommitMarks> {
    let mut marks = AgentCommitMarks::new();
    if runs.is_empty() {
        return Ok(marks);
    }
    let source = RevisionBlobSource::open(repository_path)?;
    for run in runs {
        let commits = source.first_parent_commits_since(
            &run.commits.base_oid,
            &run.commits.head_oid,
            run.created_at_seconds,
            MAX_RUN_COMMITS,
        )?;
        for sha in commits.into_iter().flatten() {
            marks.insert(sha, run.mark.clone());
        }
    }
    mark_amended(&mut marks, &git_engine::amended_commits(repository_path)?);
    Ok(marks)
}

fn mark_amended(marks: &mut AgentCommitMarks, amended: &[(String, String)]) {
    let mut found = true;
    while found {
        found = false;
        for (replaced, replacement) in amended {
            if marks.contains_key(replacement) {
                continue;
            }
            if let Some(mark) = marks.get(replaced) {
                let mark = AgentCommitMark { changed: true, ..mark.clone() };
                marks.insert(replacement.clone(), mark);
                found = true;
            }
        }
    }
}
