use tauri::State;

use shared_types::{
    BranchRef, CommitNode, ConflictResolution, DiffFile, DiffHunk, DiffTarget, MergeConflict,
    RebaseExecution, RebasePause, RebasePlan, RepositoryStatus, Worktree, WorktreeState,
};

use crate::error::IpcError;

const VALIDATE_REPOSITORY_DIRECTORY_OPERATION: &str = "validate_repository_directory";
const REPOSITORY_DIRECTORY_REQUIRED: &str = "repository path must identify a directory";

fn validate_repository_directory(repo_path: &str) -> shared_errors::Result<()> {
    let path = std::path::Path::new(repo_path);
    let metadata = path.metadata().map_err(|err| shared_errors::Error::Repo {
        operation: VALIDATE_REPOSITORY_DIRECTORY_OPERATION,
        path: Some(path.to_path_buf()),
        detail: err.to_string(),
    })?;
    if !metadata.is_dir() {
        return Err(shared_errors::Error::Validation {
            reason: REPOSITORY_DIRECTORY_REQUIRED.to_string(),
        });
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_commit_graph(
    repo_path: String,
    store_handle: State<'_, store::StoreHandle>,
) -> Result<Vec<CommitNode>, IpcError> {
    validate_repository_directory(&repo_path)?;
    let seed_tips = git_engine::get_commit_graph_seed_tips(&repo_path).map_err(IpcError::from)?;
    let cache_seed_tips: Vec<_> =
        seed_tips.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect();
    let cache_key = store::commit_graph_cache_key(seed_tips.repository_id(), &cache_seed_tips);

    store::get_or_compute_commit_graph(store_handle.inner(), &cache_key, || {
        git_engine::get_commit_graph(&repo_path)
    })
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn list_branches(repo_path: String) -> Result<Vec<BranchRef>, IpcError> {
    validate_repository_directory(&repo_path)?;
    git_engine::list_branches(&repo_path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn get_repository_status(repo_path: String) -> Result<RepositoryStatus, IpcError> {
    validate_repository_directory(&repo_path)?;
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

#[tauri::command]
#[specta::specta]
pub fn build_rebase_plan(
    repo_path: String,
    upstream_oid: String,
    head_oid: String,
) -> Result<RebasePlan, IpcError> {
    git_engine::build_rebase_plan(&repo_path, &upstream_oid, &head_oid).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn parse_rebase_plan(repo_path: String, plan: RebasePlan) -> Result<RebasePlan, IpcError> {
    git_engine::parse_rebase_plan(&repo_path, plan).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn execute_rebase_plan(
    repo_path: String,
    plan: RebasePlan,
) -> Result<RebaseExecution, IpcError> {
    git_engine::execute_rebase_plan(&repo_path, plan).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn continue_rebase_plan(
    repo_path: String,
    pause: RebasePause,
) -> Result<RebaseExecution, IpcError> {
    git_engine::continue_rebase_plan(&repo_path, pause).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn get_merge_conflicts(repo_path: String) -> Result<Vec<MergeConflict>, IpcError> {
    git_engine::get_merge_conflicts(&repo_path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn resolve_merge_conflicts(
    repo_path: String,
    resolutions: Vec<ConflictResolution>,
) -> Result<(), IpcError> {
    git_engine::resolve_merge_conflicts(&repo_path, &resolutions).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn list_worktrees(repo_path: String) -> Result<Vec<Worktree>, IpcError> {
    git_engine::list_worktrees(&repo_path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn add_worktree(
    repo_path: String,
    name: String,
    worktree_path: String,
    branch_name: String,
) -> Result<WorktreeState, IpcError> {
    git_engine::add_worktree(&repo_path, &name, &worktree_path, &branch_name)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn remove_worktree(
    repo_path: String,
    worktree_path: String,
) -> Result<WorktreeState, IpcError> {
    git_engine::remove_worktree(&repo_path, &worktree_path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn prune_worktrees(repo_path: String) -> Result<Vec<Worktree>, IpcError> {
    git_engine::prune_worktrees(&repo_path).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn get_worktree_state(
    repo_path: String,
    worktree_path: String,
) -> Result<WorktreeState, IpcError> {
    git_engine::get_worktree_state(&repo_path, &worktree_path).map_err(IpcError::from)
}
