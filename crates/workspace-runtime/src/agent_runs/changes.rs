use super::*;
use crate::agent_author::{AuthorTask, authored_pull_request, parse_author_task, run_review_range};
use git_engine::{LocalPullRequest, LocalPullRequestId, OpenLocalPullRequestOutcome};
use shared_types::agent_history::AgentRunLog;
use shared_types::agent_run_changes::{AgentRunChanges, AgentRunChangesUnavailable};
use std::time::{Duration, Instant};
use store::StoredDeliveredCommits;

const READ_BOUND: Duration = Duration::from_secs(20);
const READ_DEADLINE_PASSED: &str = "reading the changed files of the run took too long";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutputRead {
    Finished(AgentRunOutput),
    Working(Option<AgentRunLog>),
}

impl RunServices {
    pub async fn current_output(&self, run_id: AgentRunId) -> Result<RunOutputRead> {
        let state = self.get(run_id).await?.state;
        if !matches!(
            state,
            RunState::Queued
                | RunState::WaitingForAccount
                | RunState::Preparing
                | RunState::Running
                | RunState::Pausing
                | RunState::Cancelling
        ) {
            let read = Box::pin(self.read_validated_output(run_id));
            if let Ok(output) = tokio::time::timeout(READ_BOUND, read).await {
                return output.map(RunOutputRead::Finished);
            }
        }
        Ok(RunOutputRead::Working(self.live_log_tail(run_id)?))
    }

    pub async fn run_changes(&self, run_id: AgentRunId) -> Result<AgentRunChanges> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        let repository = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?
            .to_str()
            .ok_or_else(persistence)?
            .to_owned();
        let delivered = self
            .store
            .list_agent_run_deliveries(record.run.repository_id.clone())
            .await?
            .into_iter()
            .find(|delivery| delivery.run_id == run_id.to_hex())
            .and_then(|delivery| delivery.commits);
        let deadline = Instant::now() + READ_BOUND;
        let read = tokio::task::spawn_blocking(move || {
            let checkpoint = || {
                if Instant::now() < deadline {
                    Ok(())
                } else {
                    Err(Error::Diff { detail: READ_DEADLINE_PASSED.to_owned() })
                }
            };
            read_changes(&repository, &record, delivered, &checkpoint)
        });
        match tokio::time::timeout(READ_BOUND, read).await {
            Ok(joined) => {
                let changes = joined.map_err(|_| persistence())?;
                match changes {
                    Err(_) if Instant::now() >= deadline => Ok(AgentRunChanges::NotReadInTime),
                    changes => changes,
                }
            }
            Err(_) => Ok(AgentRunChanges::NotReadInTime),
        }
    }
}

fn read_changes(
    repository: &str,
    record: &AgentRunRecord,
    delivered: Option<StoredDeliveredCommits>,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<AgentRunChanges> {
    let author_base = match record.run.kind {
        RunKind::Author => parse_author_task(&record.task_ref)?.map(
            |(AuthorTask::New { base_oid, .. } | AuthorTask::Revision { base_oid, .. })| base_oid,
        ),
        _ => None,
    };
    let planned = match run_review_range(record.run.kind, &record.task_ref)? {
        Some(range) => Some(range.head_oid),
        None => author_base.clone(),
    };
    let worktree = if record.run.worktree_id.is_some()
        && record.run.worktree_path.is_some()
        && record.worktree_admin_identity.is_some()
    {
        git_engine::agent_worktree_changes(
            repository,
            &recorded_worktree_identity(record)?,
            planned.as_deref(),
            checkpoint,
        )?
    } else {
        let reason = match record.run.disposition {
            WorktreeDisposition::Removed => AgentRunChangesUnavailable::WorktreeGone,
            _ => AgentRunChangesUnavailable::NotStarted,
        };
        AgentRunChanges::NoLongerAvailable { reason }
    };
    if !matches!(worktree, AgentRunChanges::NoLongerAvailable { .. }) {
        return Ok(worktree);
    }
    let published = match authored_pull_request(record)? {
        Some(id) => {
            match git_engine::open_local_pull_request(repository, &LocalPullRequestId::parse(&id)?)?
            {
                OpenLocalPullRequestOutcome::Found(pull_request) => Some(pull_request),
                OpenLocalPullRequestOutcome::Missing | OpenLocalPullRequestOutcome::Refused(_) => {
                    None
                }
            }
        }
        None => None,
    };
    let branch = published.as_ref().and_then(|pull_request| pull_request.head_branch.as_deref());
    let range = match (&delivered, &published, &author_base) {
        (Some(commits), _, _) => Some((commits.base_oid.as_str(), commits.head_oid.as_str())),
        (None, Some(LocalPullRequest { head_oid, .. }), Some(base)) => {
            Some((base.as_str(), head_oid.as_str()))
        }
        _ => None,
    };
    match range {
        Some((base, head)) => {
            git_engine::agent_commit_range_changes(repository, base, head, branch, checkpoint)
        }
        None => Ok(worktree),
    }
}
