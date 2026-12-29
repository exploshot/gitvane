use std::ffi::OsStr;

use git_engine::{AgentWorktreeHoldings, agent_worktree_holdings};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptRow {
    pub run_id: AgentRunId,
    pub path: PathBuf,
    pub updated_at_ms: i64,
    pub in_use: bool,
    pub holds: std::result::Result<AgentWorktreeHoldings, String>,
}

pub(super) const fn ended(state: RunState) -> bool {
    matches!(state, RunState::Completed | RunState::Failed | RunState::Cancelled)
}

impl RunServices {
    pub async fn kept_worktrees(&self, repository_path: String) -> Result<Vec<KeptRow>> {
        let snapshot = self.list_worktree_ownership(repository_path.clone()).await?;
        let AgentWorktreeOwnershipSnapshot::Available { rows } = snapshot else {
            return Err(Error::RepositoryNotInSession { path: None });
        };
        let mut kept = Vec::new();
        for row in rows {
            let run_id = match row.owner {
                Some(owner) => Some(owner.run_id),
                None => self.unadopted_run(&repository_path, &row.worktree.path).await?,
            };
            let Some(run_id) = run_id else {
                continue;
            };
            let record = self.store.get_agent_run(run_id).await?;
            let (path, holds) = match recorded_worktree_identity(&record) {
                Ok(identity) => {
                    let holds = agent_worktree_holdings(&repository_path, &identity);
                    (identity.canonical_path, holds)
                }
                Err(error) => (PathBuf::from(&row.worktree.path), Err(error)),
            };
            kept.push(KeptRow {
                run_id,
                path,
                updated_at_ms: record.run.updated_at_ms,
                in_use: !ended(record.run.state) || row.worktree.locked,
                holds: holds.map_err(|error| error.to_string()),
            });
        }
        Ok(kept)
    }

    async fn unadopted_run(
        &self,
        repository_path: &str,
        worktree_path: &str,
    ) -> Result<Option<AgentRunId>> {
        let Some(folder) = Path::new(worktree_path).parent() else {
            return Ok(None);
        };
        let Some(name) = folder.file_name().and_then(OsStr::to_str) else {
            return Ok(None);
        };
        let Ok(run_id) = AgentRunId::try_from(name.to_owned()) else {
            return Ok(None);
        };
        if agent_worktree_path(repository_path, run_id)? != folder {
            return Ok(None);
        }
        match self.store.get_agent_run(run_id).await {
            Ok(record) => {
                Ok((ended(record.run.state) && record.run.worktree_id.is_none()).then_some(run_id))
            }
            Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub async fn discard_kept_worktree(&self, run_id: AgentRunId) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        let identity = recorded_worktree_identity(&record)?;
        let worktree_path = identity.canonical_path.display().to_string();
        if !ended(record.run.state) {
            return Err(Error::WorktreeRemoveLocked { worktree_path });
        }
        self.remove_run_worktree(&record, git_engine::remove_unheld_agent_worktree).await
    }
}
