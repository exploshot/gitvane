use shared_errors::Error;
use shared_types::{
    BranchIntegrationOutcome, BranchIntegrationPreview, BranchIntegrationRequest,
    ConflictResolution, MergeConflict,
};

pub fn preview_branch_integration_impl(
    repo_path: &str,
    source_ref: &str,
) -> Result<BranchIntegrationPreview, Error> {
    git_engine::preview_branch_integration(repo_path, source_ref)
}

pub fn integrate_branches_impl(
    repo_path: &str,
    request: &BranchIntegrationRequest,
) -> Result<BranchIntegrationOutcome, Error> {
    git_engine::integrate_branches(repo_path, request)
}

pub fn get_branch_integration_conflicts_impl(
    repo_path: &str,
    source_worktree_path: &str,
    sequencer_path: &str,
) -> Result<Vec<MergeConflict>, Error> {
    git_engine::get_branch_integration_conflicts(repo_path, source_worktree_path, sequencer_path)
}

pub fn resolve_branch_integration_conflicts_impl(
    repo_path: &str,
    source_worktree_path: &str,
    sequencer_path: &str,
    resolutions: &[ConflictResolution],
) -> Result<(), Error> {
    git_engine::resolve_branch_integration_conflicts(
        repo_path,
        source_worktree_path,
        sequencer_path,
        resolutions,
    )
}
