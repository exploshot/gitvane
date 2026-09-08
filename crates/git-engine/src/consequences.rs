use shared_errors::Error;
use shared_types::{DestructiveOperation, OperationConsequence, WorktreeRemoveWithBranchRequest};

use crate::{
    history_edit::preview_drop_commit, reset::reset_hard_consequence,
    revert::revert_commit_consequence, worktrees::preview_worktree_removal_with_branch,
};

pub(crate) const MAX_CONSEQUENCE_ENTRIES: usize = 5_000;
pub(crate) const MAX_CONSEQUENCE_DISCARDED_PATHS: usize = 1_000;

pub fn preview_destructive_operation(
    repo_path: &str,
    operation: &DestructiveOperation,
) -> Result<OperationConsequence, Error> {
    match operation {
        DestructiveOperation::ResetHard { branch_name, target_oid } => {
            reset_hard_consequence(repo_path, branch_name, target_oid)
        }
        DestructiveOperation::DropCommit { commit_oid } => {
            preview_drop_commit(repo_path, commit_oid)
        }
        DestructiveOperation::RevertCommit { commit_oid, mainline_parent_index } => {
            revert_commit_consequence(repo_path, commit_oid, *mainline_parent_index)
        }
        DestructiveOperation::RemoveWorktreeWithBranch { worktree_path, branch_name } => {
            preview_worktree_removal_with_branch(
                repo_path,
                &WorktreeRemoveWithBranchRequest {
                    worktree_path: worktree_path.clone(),
                    branch_name: branch_name.clone(),
                },
            )
        }
    }
}
