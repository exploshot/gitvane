use std::collections::HashMap;

use shared_errors::{Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::{AgentCli, StackBranchSummary};
use store::{SqlStore, StoredAgentRunCommits};

use crate::blocking::run_blocking;
use crate::operational_settings::app_settings;

const OPERATION: &str = "agent_commit_marks";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCommitMark {
    pub run_id: AgentRunId,
    pub cli: Option<AgentCli>,
    pub run_name: Option<String>,
    pub written_at_ms: i64,
    pub changed: bool,
}

pub type AgentCommitMarks = HashMap<String, AgentCommitMark>;

pub struct LoadedCommitMarks {
    pub clock: u64,
    pub marks: AgentCommitMarks,
}

pub async fn agent_commit_marks(
    store: &SqlStore,
    repository_path: String,
    known_clock: Option<u64>,
) -> Result<Option<LoadedCommitMarks>> {
    let path = repository_path.clone();
    let repository_id = run_blocking(OPERATION, move || {
        git_engine::repository_identity(&path)?
            .into_os_string()
            .into_string()
            .map_err(|path| Error::RepositoryPathUnavailable { path: path.into() })
    })
    .await?;
    let clock = store.agent_run_event_clock().await?;
    if known_clock == Some(clock) {
        return Ok(None);
    }
    let marks = written_marks(store, repository_id).await?;
    if marks.is_empty() {
        return Ok(Some(LoadedCommitMarks { clock, marks }));
    }
    run_blocking(OPERATION, move || {
        let mut marks = marks;
        mark_amended(&mut marks, &git_engine::amended_commits(&repository_path)?);
        Ok(Some(LoadedCommitMarks { clock, marks }))
    })
    .await
}

pub async fn mark_stack_commits(
    store: &SqlStore,
    repository_path: String,
    rows: &mut [StackBranchSummary],
) -> Result<()> {
    let marks = enabled_marks(store, repository_path).await?;
    for commit in rows.iter_mut().flat_map(|row| &mut row.commits) {
        commit.agent_run = marks.get(&commit.oid).map(|mark| mark.run_id.to_hex());
    }
    Ok(())
}

pub async fn enabled_marks(store: &SqlStore, repository_path: String) -> Result<AgentCommitMarks> {
    if !app_settings(store)?.appearance.mark_agent_commits {
        return Ok(AgentCommitMarks::new());
    }
    let loaded = agent_commit_marks(store, repository_path, None).await?;
    Ok(loaded.map(|loaded| loaded.marks).into_iter().flatten().collect())
}

async fn written_marks(store: &SqlStore, repository_id: String) -> Result<AgentCommitMarks> {
    let mut marks = AgentCommitMarks::new();
    let written = store.list_agent_run_commits(repository_id.clone()).await?;
    if written.is_empty() {
        return Ok(marks);
    }
    let mut written: HashMap<String, StoredAgentRunCommits> =
        written.into_iter().map(|record| (record.run_id.clone(), record)).collect();
    for (run_id, tool) in store.list_agent_run_tools(repository_id).await? {
        let Some(record) = written.remove(&run_id.to_hex()) else {
            continue;
        };
        let mark = AgentCommitMark {
            run_id,
            cli: tool.cli,
            run_name: tool.display_name,
            written_at_ms: record.written_at_ms,
            changed: false,
        };
        marks.extend(record.commits.into_iter().map(|sha| (sha, mark.clone())));
    }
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
