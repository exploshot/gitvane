use shared_types::JobId;
use shared_types::history_purge::{PurgeManifest, PurgeReport, PurgeRequest, RefScope};
use shared_types::repository_insights::{HistorySizeOutcome, HistorySizeUnavailable};
use tauri::State;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{ReadOperation, ReadServices};

use crate::error::{IpcError, IpcErrorCode};
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::service::RemoteConnectionService;

use super::dispatch::{run_repository_mutation, run_repository_read};
use super::route;

#[tauri::command]
#[specta::specta]
pub async fn purge_history(
    repo_path: String,
    request: PurgeRequest,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<PurgeReport, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::PurgeHistory { request },
        Some(job),
    )
    .await?
    .into_purge_history()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn undo_history_purge(
    repo_path: String,
    purge_id: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<PurgeReport, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::UndoHistoryPurge { purge_id },
        None,
    )
    .await?
    .into_undo_history_purge()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn finalize_history_purge(
    repo_path: String,
    purge_id: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::FinalizeHistoryPurge { purge_id },
        None,
    )
    .await?
    .into_finalize_history_purge()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_history_purges(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<PurgeManifest>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::HistoryPurges {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_list_history_purges()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_history_size(
    repo_path: String,
    scope: RefScope,
    job: JobId,
    graph_cache: State<'_, std::sync::Arc<crate::graph_cache::GraphCacheService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<HistorySizeOutcome, IpcError> {
    let read = run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::HistorySize { scope },
        ReadServices {
            graph_cache: Some(std::sync::Arc::clone(graph_cache.inner())),
            ..ReadServices::default()
        },
        Some(job),
    )
    .await;
    match read {
        Ok(result) => result.into_history_size().map_err(IpcError::from),
        Err(error) => match error.code {
            IpcErrorCode::RepositoryNotFound
            | IpcErrorCode::RepositoryPathUnavailable
            | IpcErrorCode::RepositoryNotInSession
            | IpcErrorCode::Repo
            | IpcErrorCode::Git
            | IpcErrorCode::Validation
            | IpcErrorCode::WorktreeNotAWorkingTree
            | IpcErrorCode::NotFound => {
                Ok(HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Repository })
            }
            IpcErrorCode::RemoteProtocol
            | IpcErrorCode::RemoteConnect
            | IpcErrorCode::Transport
            | IpcErrorCode::RemoteDaemonArtifactUnavailable
            | IpcErrorCode::RemoteRequestCapacityBusy => Ok(HistorySizeOutcome::Unavailable {
                reason: HistorySizeUnavailable::RemoteSession,
            }),
            _ => Err(error),
        },
    }
}
