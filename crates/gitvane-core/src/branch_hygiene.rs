use shared_errors::Result;
use shared_types::{
    BranchHygieneReport, BranchRemovalOutcome, BranchRemovalRequest, BranchRemovalUndo,
};

pub fn classify(repo_path: &str, base_ref: &str) -> Result<BranchHygieneReport> {
    git_engine::classify_local_branches(
        repo_path,
        base_ref,
        git_engine::BranchHygieneLimits::standard(),
    )
}

pub fn remove(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
) -> Result<BranchRemovalOutcome> {
    git_engine::remove_branch_and_worktree(repo_path, base_ref, request)
}

pub fn undo(repo_path: &str, branch_name: &str) -> Result<BranchRemovalUndo> {
    git_engine::undo_branch_removal(repo_path, branch_name)
}
