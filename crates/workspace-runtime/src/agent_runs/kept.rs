use std::sync::atomic::{AtomicBool, Ordering};

use shared_types::agent_history::PoolHistoryRetentionSettings;

use super::*;
use crate::agent_history::configure_pool_history_retention_and_wait;
use crate::app_data::app_data_dir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptWorktree {
    pub run_id: AgentRunId,
    pub path: PathBuf,
    pub updated_at_ms: i64,
    pub dirty: bool,
    pub in_use: bool,
}

const fn ended(state: RunState) -> bool {
    matches!(state, RunState::Completed | RunState::Failed | RunState::Cancelled)
}

impl RunServices {
    pub fn history_retention(&self) -> Result<PoolHistoryRetentionSettings> {
        Ok(self.store.load_pool_history_retention_outcome()?.settings)
    }

    pub async fn set_history_retention(
        &self,
        settings: PoolHistoryRetentionSettings,
    ) -> Result<()> {
        let store = Arc::clone(&self.store);
        configure_pool_history_retention_and_wait(store, app_data_dir(), settings).await?;
        Ok(())
    }

    pub async fn kept_worktrees(&self, repository_path: String) -> Result<Vec<KeptWorktree>> {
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
            let dirty = git_engine::inspect_agent_worktree(&repository_path, &identity)?.dirty;
            kept.push(KeptWorktree {
                run_id: owner.run_id,
                path: identity.canonical_path,
                updated_at_ms: record.run.updated_at_ms,
                dirty,
                in_use: !ended(record.run.state) || row.worktree.locked,
            });
        }
        Ok(kept)
    }

    pub async fn discard_kept_worktree(&self, run_id: AgentRunId) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        if !ended(record.run.state) {
            let identity = recorded_worktree_identity(&record)?;
            return Err(Error::WorktreeRemoveLocked {
                worktree_path: identity.canonical_path.display().to_string(),
            });
        }
        self.remove_run_worktree(&record, git_engine::discard_agent_worktree).await
    }
}

pub fn directory_bytes(root: &Path, cancel: &AtomicBool) -> std::io::Result<Option<u64>> {
    let mut pending = vec![root.to_path_buf()];
    let mut total = 0_u64;
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory)? {
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let entry = entry?;
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                pending.push(entry.path());
            } else {
                total = total.saturating_add(metadata.len());
            }
        }
    }
    Ok(Some(total))
}
