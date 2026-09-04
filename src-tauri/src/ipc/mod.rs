use shared_types::{BranchRef, CommitNode, RepositoryStatus};

use crate::error::IpcError;

const NOT_IMPLEMENTED_TICKET: &str = "NGG-10";
const GET_COMMIT_GRAPH: &str = "get_commit_graph";
const LIST_BRANCHES: &str = "list_branches";
const GET_REPOSITORY_STATUS: &str = "get_repository_status";

fn not_implemented(command: &'static str, repo_path: &str) -> shared_errors::Error {
    shared_errors::Error::Ipc {
        detail: format!(
            "{command} not implemented until {NOT_IMPLEMENTED_TICKET} (repo_path={repo_path})"
        ),
    }
}

#[tauri::command]
#[specta::specta]
pub fn get_commit_graph(repo_path: String) -> Result<Vec<CommitNode>, IpcError> {
    Err(not_implemented(GET_COMMIT_GRAPH, &repo_path).into())
}

#[tauri::command]
#[specta::specta]
pub fn list_branches(repo_path: String) -> Result<Vec<BranchRef>, IpcError> {
    Err(not_implemented(LIST_BRANCHES, &repo_path).into())
}

#[tauri::command]
#[specta::specta]
pub fn get_repository_status(repo_path: String) -> Result<RepositoryStatus, IpcError> {
    Err(not_implemented(GET_REPOSITORY_STATUS, &repo_path).into())
}
