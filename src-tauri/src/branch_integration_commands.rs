use shared_types::{
    BranchIntegrationOutcome, BranchIntegrationPreview, BranchIntegrationRequest,
    ConflictResolution, MergeConflict,
};

use crate::error::IpcError;
use crate::ipc::dispatch::{self, GitOperationKind};

#[tauri::command]
#[specta::specta]
pub async fn preview_branch_integration(
    repo_path: String,
    source_ref: String,
) -> Result<BranchIntegrationPreview, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| {
            gitvane_core::branch_integration::preview_branch_integration_impl(&target, &source_ref)
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn integrate_branches(
    repo_path: String,
    request: BranchIntegrationRequest,
) -> Result<BranchIntegrationOutcome, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |_canonical, _context| {
        gitvane_core::branch_integration::integrate_branches_impl(&target, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_branch_integration_conflicts(
    repo_path: String,
    source_worktree_path: String,
    sequencer_path: String,
) -> Result<Vec<MergeConflict>, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| {
            gitvane_core::branch_integration::get_branch_integration_conflicts_impl(
                &target,
                &source_worktree_path,
                &sequencer_path,
            )
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_branch_integration_conflicts(
    repo_path: String,
    source_worktree_path: String,
    sequencer_path: String,
    resolutions: Vec<ConflictResolution>,
) -> Result<(), IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |_canonical, _context| {
        gitvane_core::branch_integration::resolve_branch_integration_conflicts_impl(
            &target,
            &source_worktree_path,
            &sequencer_path,
            &resolutions,
        )
    })
    .await
}
