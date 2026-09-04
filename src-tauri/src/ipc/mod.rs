use shared_types::{BranchRef, CommitNode, DiffFile, DiffTarget, RepositoryStatus};

use crate::error::IpcError;

#[tauri::command]
#[specta::specta]
pub fn get_commit_graph(repo_path: String) -> Result<Vec<CommitNode>, IpcError> {
    git_engine::get_commit_graph(&repo_path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn list_branches(repo_path: String) -> Result<Vec<BranchRef>, IpcError> {
    git_engine::list_branches(&repo_path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn get_repository_status(repo_path: String) -> Result<RepositoryStatus, IpcError> {
    git_engine::get_repository_status(&repo_path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn get_diff(repo_path: String, target: DiffTarget) -> Result<Vec<DiffFile>, IpcError> {
    git_engine::get_diff(&repo_path, &target).map_err(IpcError::from)
}
