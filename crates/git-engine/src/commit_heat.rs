use git2::Oid;
use shared_errors::{Error, Result};

use crate::repository::{git_err, open_repository};

const OPERATION: &str = "commit_heat";
const MAX_COMMITS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitHeat {
    pub files_changed: u64,
    pub churn: u64,
}

pub fn commit_heat_batch(
    repo_path: &str,
    shas: &[String],
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Vec<CommitHeat>> {
    if shas.is_empty() || shas.len() > MAX_COMMITS {
        return Err(Error::Validation { reason: "commit heat batch size is invalid".to_string() });
    }
    let repo = open_repository(repo_path)?;
    let mut result = Vec::with_capacity(shas.len());
    for sha in shas {
        checkpoint()?;
        let oid = Oid::from_str(sha).map_err(|error| git_err(OPERATION, error))?;
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        let tree = commit.tree().map_err(|error| git_err(OPERATION, error))?;
        let parent_tree = if commit.parent_count() == 0 {
            None
        } else {
            Some(
                commit
                    .parent(0)
                    .map_err(|error| git_err(OPERATION, error))?
                    .tree()
                    .map_err(|error| git_err(OPERATION, error))?,
            )
        };
        let diff = repo
            .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)
            .map_err(|error| git_err(OPERATION, error))?;
        let stats = diff.stats().map_err(|error| git_err(OPERATION, error))?;
        let churn = stats.insertions().checked_add(stats.deletions()).ok_or_else(|| {
            Error::Validation { reason: "commit churn exceeds the supported range".to_string() }
        })?;
        result.push(CommitHeat {
            files_changed: u64::try_from(stats.files_changed()).map_err(|_| Error::Validation {
                reason: "commit file count exceeds the supported range".to_string(),
            })?,
            churn: u64::try_from(churn).map_err(|_| Error::Validation {
                reason: "commit churn exceeds the supported range".to_string(),
            })?,
        });
    }
    checkpoint()?;
    Ok(result)
}
