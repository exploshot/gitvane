use std::sync::Arc;

pub mod dispatch;

use dispatch::{run_git_operation, GitOperationKind};
use shared_types::{
    BranchRef, CheckoutOutcome, CheckoutRequest, CommitNode, ConflictResolution,
    DiffContextRequest, DiffFile, DiffLine, DiffTarget, HunkSelection, MergeConflict,
    RebaseExecution, RebasePause, RebasePlan, RepositoryStatus, Worktree, WorktreeState,
};
use tauri::State;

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
pub async fn get_commit_graph(
    repo_path: String,
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<Vec<CommitNode>, IpcError> {
    let store_handle = Arc::clone(store_handle.inner());
    run_git_operation(GitOperationKind::HeavyRead, move || {
        validate_repository_directory(&repo_path)?;
        let snapshot = git_engine::capture_commit_graph_refs(&repo_path)?;
        let cache_seed_tips: Vec<_> =
            snapshot.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect();
        let cache_key = store::commit_graph_cache_key(snapshot.repository_id(), &cache_seed_tips);
        store::get_or_compute_commit_graph(store_handle.as_ref(), &cache_key, || {
            git_engine::get_commit_graph_from_snapshot(&snapshot)
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_branches(repo_path: String) -> Result<Vec<BranchRef>, IpcError> {
    run_git_operation(GitOperationKind::Read, move || {
        validate_repository_directory(&repo_path)?;
        git_engine::list_branches(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn checkout_branch(
    repo_path: String,
    request: CheckoutRequest,
) -> Result<CheckoutOutcome, IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        validate_repository_directory(&repo_path)?;
        git_engine::checkout_branch(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_status(repo_path: String) -> Result<RepositoryStatus, IpcError> {
    run_git_operation(GitOperationKind::Read, move || {
        validate_repository_directory(&repo_path)?;
        git_engine::get_repository_status(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_change_token(repo_path: String) -> Result<String, IpcError> {
    run_git_operation(GitOperationKind::Read, move || {
        validate_repository_directory(&repo_path)?;
        git_engine::get_repository_change_token(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_diff(repo_path: String, target: DiffTarget) -> Result<Vec<DiffFile>, IpcError> {
    run_git_operation(GitOperationKind::HeavyRead, move || {
        git_engine::get_diff(&repo_path, &target)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_diff_context(
    repo_path: String,
    request: DiffContextRequest,
) -> Result<Vec<DiffLine>, IpcError> {
    run_git_operation(GitOperationKind::HeavyRead, move || {
        validate_repository_directory(&repo_path)?;
        git_engine::get_diff_context(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn stage_file(repo_path: String, path: String) -> Result<(), IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || git_engine::stage_file(&repo_path, &path))
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn unstage_file(repo_path: String, path: String) -> Result<(), IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        git_engine::unstage_file(&repo_path, &path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn stage_hunk(repo_path: String, selection: HunkSelection) -> Result<(), IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        git_engine::stage_hunk(&repo_path, &selection)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn unstage_hunk(repo_path: String, selection: HunkSelection) -> Result<(), IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        git_engine::unstage_hunk(&repo_path, &selection)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn discard_hunk(repo_path: String, selection: HunkSelection) -> Result<(), IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        git_engine::discard_hunk(&repo_path, &selection)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn build_rebase_plan(
    repo_path: String,
    upstream_oid: String,
    head_oid: String,
) -> Result<RebasePlan, IpcError> {
    run_git_operation(GitOperationKind::Read, move || {
        git_engine::build_rebase_plan(&repo_path, &upstream_oid, &head_oid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn parse_rebase_plan(
    repo_path: String,
    plan: RebasePlan,
) -> Result<RebasePlan, IpcError> {
    run_git_operation(GitOperationKind::Read, move || {
        git_engine::parse_rebase_plan(&repo_path, plan)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn execute_rebase_plan(
    repo_path: String,
    plan: RebasePlan,
) -> Result<RebaseExecution, IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        git_engine::execute_rebase_plan(&repo_path, plan)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn continue_rebase_plan(
    repo_path: String,
    pause: RebasePause,
) -> Result<RebaseExecution, IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        git_engine::continue_rebase_plan(&repo_path, pause)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_merge_conflicts(repo_path: String) -> Result<Vec<MergeConflict>, IpcError> {
    run_git_operation(GitOperationKind::Read, move || git_engine::get_merge_conflicts(&repo_path))
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_merge_conflicts(
    repo_path: String,
    resolutions: Vec<ConflictResolution>,
) -> Result<(), IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        git_engine::resolve_merge_conflicts(&repo_path, &resolutions)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_worktrees(repo_path: String) -> Result<Vec<Worktree>, IpcError> {
    run_git_operation(GitOperationKind::Read, move || git_engine::list_worktrees(&repo_path)).await
}

#[tauri::command]
#[specta::specta]
pub async fn add_worktree(
    repo_path: String,
    name: String,
    worktree_path: String,
    branch_name: String,
) -> Result<WorktreeState, IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        git_engine::add_worktree(&repo_path, &name, &worktree_path, &branch_name)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_worktree(
    repo_path: String,
    worktree_path: String,
) -> Result<WorktreeState, IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || {
        git_engine::remove_worktree(&repo_path, &worktree_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn prune_worktrees(repo_path: String) -> Result<Vec<Worktree>, IpcError> {
    run_git_operation(GitOperationKind::Mutation, move || git_engine::prune_worktrees(&repo_path))
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_worktree_state(
    repo_path: String,
    worktree_path: String,
) -> Result<WorktreeState, IpcError> {
    run_git_operation(GitOperationKind::Read, move || {
        git_engine::get_worktree_state(&repo_path, &worktree_path)
    })
    .await
}
