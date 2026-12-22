use shared_errors::Error;
use shared_types::{
    BranchIntegrationOutcome, BranchIntegrationPreview, BranchIntegrationRequest,
    BranchIntegrationSession, ConflictResolution, MergeConflict, RebasePause,
};

pub fn preview_branch_integration_impl(
    repo_path: &str,
    source_ref: &str,
) -> Result<BranchIntegrationPreview, Error> {
    git_engine::preview_branch_integration(repo_path, source_ref)
}

pub fn preview_branch_integration_scoped_impl(
    repo_path: &str,
    source_ref: &str,
    target_ref: Option<&str>,
) -> Result<BranchIntegrationPreview, Error> {
    git_engine::preview_branch_integration_scoped(repo_path, source_ref, target_ref)
}

pub fn preview_branch_integration_undo_impl(
    repo_path: &str,
    branch_ref: &str,
    expected_current_oid: &str,
    previous_oid: &str,
) -> Result<(), Error> {
    git_engine::preview_undo_branch_integration(
        repo_path,
        branch_ref,
        expected_current_oid,
        previous_oid,
    )
}

pub fn list_branch_integration_sessions_impl(
    repo_path: &str,
) -> Result<Vec<BranchIntegrationSession>, Error> {
    git_engine::list_branch_integration_sessions(repo_path)
}

pub fn list_branch_integration_moved_commits_impl(
    repo_path: &str,
    source_oid: &str,
    target_oid: &str,
    offset: u32,
    limit: u32,
) -> Result<Vec<String>, Error> {
    git_engine::list_branch_integration_moved_commits(
        repo_path, source_oid, target_oid, offset, limit,
    )
}

pub fn integrate_branches_impl(
    data_dir: &std::path::Path,
    repo_path: &str,
    request: &BranchIntegrationRequest,
) -> Result<BranchIntegrationOutcome, Error> {
    git_engine::integrate_branches(
        repo_path,
        request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        crate::repository_settings::policy_at(data_dir, repo_path)?,
    )
}

pub fn get_branch_integration_conflicts_impl(
    repo_path: &str,
    source_worktree_path: Option<&str>,
    worktree_path: &str,
    request: &BranchIntegrationRequest,
    pause: Option<&RebasePause>,
) -> Result<Vec<MergeConflict>, Error> {
    git_engine::get_branch_integration_conflicts(
        repo_path,
        source_worktree_path,
        worktree_path,
        request,
        pause,
    )
}

pub fn resolve_branch_integration_conflicts_impl(
    repo_path: &str,
    source_worktree_path: Option<&str>,
    worktree_path: &str,
    request: &BranchIntegrationRequest,
    pause: Option<&RebasePause>,
    resolutions: &[ConflictResolution],
) -> Result<(), Error> {
    git_engine::resolve_branch_integration_conflicts(
        repo_path,
        source_worktree_path,
        worktree_path,
        request,
        pause,
        resolutions,
    )
}

pub fn continue_branch_integration_merge_impl(
    data_dir: &std::path::Path,
    repo_path: &str,
    worktree_path: &str,
    request: &BranchIntegrationRequest,
) -> Result<BranchIntegrationOutcome, Error> {
    git_engine::continue_branch_integration_merge(
        repo_path,
        worktree_path,
        request,
        crate::repository_settings::policy_at(data_dir, repo_path)?,
    )
}

pub fn abort_branch_integration_merge_impl(
    repo_path: &str,
    worktree_path: &str,
    request: &BranchIntegrationRequest,
) -> Result<(), Error> {
    git_engine::abort_branch_integration_merge(repo_path, worktree_path, request)
}

pub fn continue_branch_integration_rebase_impl(
    data_dir: &std::path::Path,
    repo_path: &str,
    source_worktree_path: &str,
    request: &BranchIntegrationRequest,
    pause: RebasePause,
) -> Result<BranchIntegrationOutcome, Error> {
    git_engine::continue_branch_integration_rebase(
        repo_path,
        source_worktree_path,
        request,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        crate::repository_settings::policy_at(data_dir, repo_path)?,
    )
}

pub fn abort_branch_integration_rebase_impl(
    repo_path: &str,
    source_worktree_path: &str,
    request: &BranchIntegrationRequest,
    pause: RebasePause,
    environment: git_engine::GitEnvironmentPolicy,
) -> Result<(), Error> {
    git_engine::abort_branch_integration_rebase(
        repo_path,
        source_worktree_path,
        request,
        pause,
        environment,
    )
}

pub fn undo_branch_integration_impl(
    repo_path: &str,
    branch_ref: &str,
    expected_current_oid: &str,
    previous_oid: &str,
) -> Result<BranchIntegrationOutcome, Error> {
    git_engine::undo_branch_integration(repo_path, branch_ref, expected_current_oid, previous_oid)
}
