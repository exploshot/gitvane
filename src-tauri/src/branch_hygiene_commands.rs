use shared_types::BranchHygieneReport;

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
