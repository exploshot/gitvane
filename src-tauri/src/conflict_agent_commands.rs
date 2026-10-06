use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::conflict_agent::PausedNodeTarget;
use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::agent_runtime::{AgentRun, AgentRunId};
use shared_types::{
    ConflictAgentBundle, ConflictAgentDraft, ConflictAgentLane, ConflictAgentProposal,
};
use tauri::{AppHandle, Manager, State};
use workspace_runtime::agent_runs::RunServices;

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::dispatch::{self, GitOperationKind};
use crate::remote_connections::RemoteWindowRegistry;

fn local_repository(repo_path: &str) -> bool {
    matches!(crate::remote_connections::routing::is_remote(repo_path), Ok(false))
}

fn local_window(window: &tauri::Window, windows: &RemoteWindowRegistry) -> bool {
    matches!(windows.resolve_optional(window.label()), Ok(None))
}

fn unavailable() -> Error {
    Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable }
}

fn map_unavailable(error: IpcError) -> IpcError {
    match error.code {
        IpcErrorCode::Repo
        | IpcErrorCode::RepositoryNotFound
        | IpcErrorCode::RepositoryPathUnavailable
        | IpcErrorCode::RepositoryNotInSession
        | IpcErrorCode::Worktree => IpcError::from(unavailable()),
        _ => error,
    }
}

fn map_core_error(error: Error) -> IpcError {
    map_unavailable(IpcError::from(error))
}

pub async fn conflict_agent_identity(repo_path: String) -> Result<PathBuf, IpcError> {
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        Ok::<PathBuf, Error>,
    )
    .await
    .map_err(map_unavailable)
}

#[tauri::command]
#[specta::specta]
pub async fn conflict_agent_available(
    repo_path: String,
    window: tauri::Window,
    windows: State<'_, RemoteWindowRegistry>,
    services: State<'_, Arc<RunServices>>,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Option<ConflictAgentLane>, IpcError> {
    if !local_repository(&repo_path)
        || !local_window(&window, windows.inner())
        || dispatch::run_repository_identity_operation(
            repo_path,
            GitOperationKind::Read,
            Ok::<PathBuf, Error>,
        )
        .await
        .is_err()
    {
        return Ok(None);
    }
    let Some(family) = services.conflict_model_family().map_err(map_core_error)? else {
        return Ok(None);
    };
    let snapshot = crate::agent_run_commands::get_model_provider_snapshot(app, store).await?;
    Ok(gitvane_core::conflict_agent::eligible_conflict_lane(&snapshot, &family))
}

#[tauri::command]
#[specta::specta]
pub async fn get_conflict_agent_bundle(
    repo_path: String,
    operation_id: String,
    branch_name: String,
    window: tauri::Window,
    windows: State<'_, RemoteWindowRegistry>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ConflictAgentBundle, IpcError> {
    if !local_repository(&repo_path) || !local_window(&window, windows.inner()) {
        return Err(IpcError::from(unavailable()));
    }
    let identity = dispatch::run_repository_identity_operation(
        repo_path.clone(),
        GitOperationKind::Read,
        Ok::<PathBuf, Error>,
    )
    .await
    .map_err(map_unavailable)?;
    gitvane_core::conflict_agent::bundle(
        store.inner().as_ref(),
        identity,
        &repo_path,
        operation_id,
        &branch_name,
    )
    .await
    .map_err(map_core_error)
}

#[tauri::command]
#[specta::specta]
#[expect(clippy::too_many_arguments, reason = "Tauri injects native window and services")]
pub async fn dispatch_conflict_agent(
    repo_path: String,
    operation_id: String,
    branch_name: String,
    account_id: String,
    model_id: String,
    window: tauri::Window,
    windows: State<'_, RemoteWindowRegistry>,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
) -> Result<AgentRun, IpcError> {
    if !local_repository(&repo_path) || !local_window(&window, windows.inner()) {
        return Err(IpcError::from(unavailable()));
    }
    let identity = dispatch::run_repository_identity_operation(
        repo_path.clone(),
        GitOperationKind::Read,
        Ok::<PathBuf, Error>,
    )
    .await
    .map_err(map_unavailable)?;
    gitvane_core::conflict_agent::dispatch(
        store.inner().as_ref(),
        services.inner().as_ref(),
        PausedNodeTarget {
            identity_path: identity,
            repository_path: &repo_path,
            operation_id,
            branch_name: &branch_name,
        },
        account_id,
        model_id,
    )
    .await
    .map_err(map_core_error)
}

#[tauri::command]
#[specta::specta]
#[expect(clippy::too_many_arguments, reason = "Tauri injects native window and services")]
pub async fn get_conflict_agent_proposal(
    repo_path: String,
    operation_id: String,
    branch_name: String,
    run_id: AgentRunId,
    window: tauri::Window,
    windows: State<'_, RemoteWindowRegistry>,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
) -> Result<ConflictAgentProposal, IpcError> {
    if !local_repository(&repo_path) || !local_window(&window, windows.inner()) {
        return Err(IpcError::from(unavailable()));
    }
    let identity = dispatch::run_repository_identity_operation(
        repo_path.clone(),
        GitOperationKind::Read,
        Ok::<PathBuf, Error>,
    )
    .await
    .map_err(map_unavailable)?;
    let root = app.path().app_data_dir().map_err(|_| IpcError::from(unavailable()))?;
    gitvane_core::conflict_agent::proposal(
        Arc::clone(store.inner()),
        services.inner().as_ref(),
        &root,
        PausedNodeTarget {
            identity_path: identity,
            repository_path: &repo_path,
            operation_id,
            branch_name: &branch_name,
        },
        run_id,
    )
    .await
    .map_err(map_core_error)
}

#[tauri::command]
#[specta::specta]
pub async fn get_conflict_agent_draft(
    repo_path: String,
    operation_id: String,
    branch_name: String,
    window: tauri::Window,
    windows: State<'_, RemoteWindowRegistry>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Option<ConflictAgentDraft>, IpcError> {
    if !local_repository(&repo_path) || !local_window(&window, windows.inner()) {
        return Err(IpcError::from(unavailable()));
    }
    let identity = dispatch::run_repository_identity_operation(
        repo_path.clone(),
        GitOperationKind::Read,
        Ok::<PathBuf, Error>,
    )
    .await
    .map_err(map_unavailable)?;
    gitvane_core::conflict_agent::latest_draft(
        store.inner().as_ref(),
        identity,
        &repo_path,
        operation_id,
        &branch_name,
    )
    .await
    .map_err(map_core_error)
}

#[tauri::command]
#[specta::specta]
pub async fn discard_conflict_agent_proposal(
    repo_path: String,
    operation_id: String,
    branch_name: String,
    run_id: AgentRunId,
    window: tauri::Window,
    windows: State<'_, RemoteWindowRegistry>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<(), IpcError> {
    if !local_repository(&repo_path) || !local_window(&window, windows.inner()) {
        return Err(IpcError::from(unavailable()));
    }
    let identity = dispatch::run_repository_identity_operation(
        repo_path.clone(),
        GitOperationKind::Read,
        Ok::<PathBuf, Error>,
    )
    .await
    .map_err(map_unavailable)?;
    gitvane_core::conflict_agent::discard_draft(
        store.inner().as_ref(),
        identity,
        &operation_id,
        &branch_name,
        run_id,
    )
    .await
    .map_err(map_core_error)
}

#[tauri::command]
#[specta::specta]
#[expect(clippy::too_many_arguments, reason = "Tauri injects native window and store")]
pub async fn accept_conflict_agent_proposal(
    repo_path: String,
    operation_id: String,
    branch_name: String,
    run_id: AgentRunId,
    accepted: bool,
    window: tauri::Window,
    windows: State<'_, RemoteWindowRegistry>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<(), IpcError> {
    if !local_repository(&repo_path) || !local_window(&window, windows.inner()) {
        return Err(IpcError::from(unavailable()));
    }
    if !accepted {
        return Err(IpcError::from(Error::ConflictAgentRefused {
            reason: ConflictAgentRefusal::AcceptanceRequired,
        }));
    }
    conflict_agent_identity(repo_path.clone()).await?;
    let store = Arc::clone(store.inner());
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, _| {
        gitvane_core::stack_journal::block_on(gitvane_core::conflict_agent::accept_stored(
            store.as_ref(),
            canonical.to_str().ok_or_else(unavailable)?,
            operation_id,
            branch_name,
            run_id,
            accepted,
        ))
    })
    .await
    .map_err(map_unavailable)
}
