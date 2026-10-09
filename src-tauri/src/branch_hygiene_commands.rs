use shared_types::{
    BranchHygieneReport, BranchRemovalOutcome, BranchRemovalRequest, BranchRemovalUndo,
};

use crate::error::IpcError;
use crate::ipc::dispatch::{run_repository_mutation, run_repository_read};
use crate::ipc::route;
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::service::RemoteConnectionService;
use std::sync::Arc;
use tauri::State;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{ReadOperation, ReadServices};

#[tauri::command]
#[specta::specta]
pub async fn classify_branch_hygiene(
    repo_path: String,
    base_ref: String,
    stale_after_days: u32,
    graph_cache: State<'_, Arc<crate::graph_cache::GraphCacheService>>,
    history_index: State<'_, Arc<workspace_runtime::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<BranchHygieneReport, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::BranchHygiene { base_ref, stale_after_days },
        ReadServices {
            graph_cache: Some(Arc::clone(graph_cache.inner())),
            history_index: Some(Arc::clone(history_index.inner())),
            ..ReadServices::default()
        },
        None,
    )
    .await
    .and_then(|result| result.into_branch_hygiene().map_err(IpcError::from))
}

#[tauri::command]
#[specta::specta]
pub async fn remove_branch_and_worktree(
    repo_path: String,
    base_ref: String,
    request: BranchRemovalRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<BranchRemovalOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::RemoveBranchAndWorktree { base_ref, request },
        None,
    )
    .await?
    .into_remove_branch_and_worktree()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn undo_branch_removal(
    repo_path: String,
    branch_name: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<BranchRemovalUndo, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::UndoBranchRemoval { branch_name },
        None,
    )
    .await?
    .into_undo_branch_removal()
    .map_err(IpcError::from)
}
