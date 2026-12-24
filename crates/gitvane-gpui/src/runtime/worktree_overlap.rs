use super::*;

const WORKTREE_OVERLAP_OPERATION: &str = "worktree_overlaps";
const WORKTREE_OVERLAP_CACHE_POISONED: &str = "the worktree overlap cache lock was poisoned";

impl RepositoryRuntime {
    pub fn worktree_overlaps(
        &self,
        path: PathBuf,
        worktrees: Vec<Worktree>,
    ) -> RuntimeFuture<WorktreeOverlapReport> {
        let cache = Arc::clone(&self.overlap_index_cache);
        run_on(&self.handle, async move {
            run_blocking(WORKTREE_OVERLAP_OPERATION, move || {
                local_path(&path)?;
                let repo_path = path_text(&path)?.to_owned();
                let mut cache = cache.lock().map_err(|_| Error::Validation {
                    reason: WORKTREE_OVERLAP_CACHE_POISONED.to_owned(),
                })?;
                cache.entry(path.clone()).or_default().assess_overlaps(&repo_path, &worktrees, &[])
            })
            .await
        })
    }
}
