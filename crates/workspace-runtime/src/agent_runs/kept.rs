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

const fn ended(state: RunState) -> bool {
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
            let Some(owner) = row.owner else {
                continue;
            };
            let record = self.store.get_agent_run(owner.run_id).await?;
            let identity = recorded_worktree_identity(&record)?;
            let holds = agent_worktree_holdings(&repository_path, &identity)
                .map_err(|error| error.to_string());
            kept.push(KeptRow {
                run_id: owner.run_id,
                path: identity.canonical_path,
                updated_at_ms: record.run.updated_at_ms,
                in_use: !ended(record.run.state) || row.worktree.locked,
                holds,
            });
        }
        Ok(kept)
    }

    pub async fn discard_kept_worktree(&self, run_id: AgentRunId) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        let identity = recorded_worktree_identity(&record)?;
        let worktree_path = identity.canonical_path.display().to_string();
        if !ended(record.run.state) {
            return Err(Error::WorktreeRemoveLocked { worktree_path });
        }
        let admission = self.admit_source(&record)?;
        let source = admission
            .canonical()
            .to_str()
            .ok_or_else(|| Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))?;
        if !agent_worktree_holdings(source, &identity)?.is_empty() {
            return Err(Error::WorktreeRemoveDirty { worktree_path });
        }
        self.remove_run_worktree(&record).await
    }
}
