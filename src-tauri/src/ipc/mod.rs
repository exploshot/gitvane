use shared_types::{BranchRef, CommitNode, DiffFile, DiffHunk, DiffTarget, RepositoryStatus};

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

#[tauri::command]
#[specta::specta]
pub fn stage_file(repo_path: String, path: String) -> Result<(), IpcError> {
    git_engine::stage_file(&repo_path, &path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn unstage_file(repo_path: String, path: String) -> Result<(), IpcError> {
    git_engine::unstage_file(&repo_path, &path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn stage_hunk(repo_path: String, file: DiffFile, hunk: DiffHunk) -> Result<(), IpcError> {
    git_engine::stage_hunk(&repo_path, &file, &hunk).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn unstage_hunk(repo_path: String, file: DiffFile, hunk: DiffHunk) -> Result<(), IpcError> {
    git_engine::unstage_hunk(&repo_path, &file, &hunk).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn discard_hunk(repo_path: String, file: DiffFile, hunk: DiffHunk) -> Result<(), IpcError> {
    git_engine::discard_hunk(&repo_path, &file, &hunk).map_err(IpcError::from)
}
