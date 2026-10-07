use shared_types::{
    BranchHygieneReport, BranchRemovalOutcome, BranchRemovalRequest, BranchRemovalUndo,
};

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_mutation, run_repository_workdir_operation,
};

#[tauri::command]
#[specta::specta]
pub async fn classify_branch_hygiene(
    repo_path: String,
    base_ref: String,
) -> Result<BranchHygieneReport, IpcError> {
    run_repository_workdir_operation(repo_path, GitOperationKind::Read, move |path| {
        workspace_runtime::branch_hygiene::classify(&path.to_string_lossy(), &base_ref)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_branch_and_worktree(
    repo_path: String,
    base_ref: String,
    request: BranchRemovalRequest,
) -> Result<BranchRemovalOutcome, IpcError> {
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        workspace_runtime::branch_hygiene::remove(&path.to_string_lossy(), &base_ref, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn undo_branch_removal(
    repo_path: String,
    branch_name: String,
) -> Result<BranchRemovalUndo, IpcError> {
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        workspace_runtime::branch_hygiene::undo(&path.to_string_lossy(), &branch_name)
    })
    .await
}
