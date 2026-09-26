use shared_types::{
    BranchHygieneReport, BranchRemovalOutcome, BranchRemovalRequest, BranchRemovalUndo,
};

use crate::error::IpcError;
use crate::ipc::dispatch::{self, GitOperationKind};

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not UTF-8";

fn canonical_repository_path(path: &std::path::Path) -> shared_errors::Result<&str> {
    path.to_str().ok_or_else(|| shared_errors::Error::Validation {
        reason: NON_UTF8_REPOSITORY_PATH.to_owned(),
    })
}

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
            gitvane_core::branch_hygiene::classify_branch_hygiene_impl(&target, &base_ref)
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
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |canonical, _context| -> shared_errors::Result<BranchRemovalOutcome> {
            git_engine::remove_branch_and_worktree(
                canonical_repository_path(&canonical)?,
                &base_ref,
                &request,
            )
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
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |canonical, _context| -> shared_errors::Result<BranchRemovalUndo> {
            git_engine::undo_branch_removal(canonical_repository_path(&canonical)?, &branch_name)
        },
    )
    .await
}
