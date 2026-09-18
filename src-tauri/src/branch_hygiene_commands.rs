use shared_types::{
    BranchHygieneReport, BranchRemovalOutcome, BranchRemovalRequest, BranchRemovalUndo,
};

use crate::error::IpcError;
use crate::ipc::dispatch::{self, GitOperationKind};

#[tauri::command]
#[specta::specta]
pub async fn classify_branch_hygiene(
    repo_path: String,
    base_ref: String,
) -> Result<BranchHygieneReport, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| -> shared_errors::Result<BranchHygieneReport> {
            git_engine::classify_local_branches(
                &target,
                &base_ref,
                git_engine::BranchHygieneLimits::standard(),
            )
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_branch_and_worktree(
    repo_path: String,
    base_ref: String,
    request: BranchRemovalRequest,
) -> Result<BranchRemovalOutcome, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |_canonical, _context| -> shared_errors::Result<BranchRemovalOutcome> {
            git_engine::remove_branch_and_worktree(&target, &base_ref, &request)
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn undo_branch_removal(
    repo_path: String,
    branch_name: String,
) -> Result<BranchRemovalUndo, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |_canonical, _context| -> shared_errors::Result<BranchRemovalUndo> {
            git_engine::undo_branch_removal(&target, &branch_name)
        },
    )
    .await
}
