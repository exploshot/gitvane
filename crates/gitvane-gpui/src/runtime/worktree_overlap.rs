use std::collections::BTreeMap;

use git_engine::ReviewDiffFileEvidence;

use super::*;
use crate::model::WorktreeCommittedTouch;

const WORKTREE_COMMITTED_OPERATION: &str = "worktree_committed_paths";
const WORKTREE_COMMITTED_PATH_LIMIT: usize = 5000;

fn committed_files(repo_path: &str, base_oid: &str, head_oid: &str) -> Result<BTreeSet<String>> {
    let changed =
        ReviewDiffFileEvidence::tree_to_tree_changed_paths(repo_path, base_oid, head_oid)?;
    let mut files = BTreeSet::new();
    for bytes in changed.into_iter().flat_map(|file| [file.old_path, file.new_path]).flatten() {
        files.insert(String::from_utf8_lossy(&bytes).into_owned());
        if files.len() >= WORKTREE_COMMITTED_PATH_LIMIT {
            break;
        }
    }
    Ok(files)
}

impl RepositoryRuntime {
    pub fn worktree_committed_touches(
        &self,
        path: PathBuf,
        main_head: String,
        candidates: Vec<(String, String)>,
        remembered: BTreeMap<String, WorktreeCommittedTouch>,
    ) -> RuntimeFuture<BTreeMap<String, WorktreeCommittedTouch>> {
        run_on(&self.handle, async move {
            run_blocking(WORKTREE_COMMITTED_OPERATION, move || {
                local_path(&path)?;
                let repo_path = path_text(&path)?;
                let mut touches = BTreeMap::new();
                for (worktree_path, head_oid) in candidates {
                    if head_oid == main_head {
                        continue;
                    }
                    let base = git_engine::resolve_merge_base(repo_path, &main_head, &head_oid);
                    let base_oid = match base {
                        Ok(base_oid) => base_oid,
                        Err(error) => {
                            tracing::debug!(%error, "worktree left out of the overlap check");
                            continue;
                        }
                    };
                    if let Some(previous) = remembered.get(&worktree_path)
                        && previous.head_oid == head_oid
                        && previous.base_oid == base_oid
                    {
                        touches.insert(worktree_path, previous.clone());
                        continue;
                    }
                    match committed_files(repo_path, &base_oid, &head_oid) {
                        Ok(files) => {
                            let touch = WorktreeCommittedTouch { head_oid, base_oid, files };
                            touches.insert(worktree_path, touch);
                        }
                        Err(error) => {
                            tracing::debug!(%error, "worktree left out of the overlap check");
                        }
                    }
                }
                Ok(touches)
            })
            .await
        })
    }
}
