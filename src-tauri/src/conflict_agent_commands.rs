use std::path::PathBuf;
use std::sync::Arc;

use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::agent_runtime::{AgentRun, AgentRunId};
use shared_types::{ConflictAgentBundle, ConflictAgentProposal};
use tauri::{AppHandle, Manager, State};
use workspace_runtime::agent_runs::RunServices;

use crate::error::IpcError;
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

async fn identity(repo_path: String) -> Result<PathBuf, IpcError> {
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        Ok::<PathBuf, Error>,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn conflict_agent_available(
    repo_path: String,
    window: tauri::Window,
    windows: State<'_, RemoteWindowRegistry>,
    services: State<'_, Arc<RunServices>>,
) -> bool {
    local_repository(&repo_path)
        && local_window(&window, windows.inner())
        && services.conflict_available()
        && identity(repo_path).await.is_ok()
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
    let identity = identity(repo_path.clone()).await?;
    gitvane_core::conflict_agent::bundle(
        store.inner().as_ref(),
        identity,
        &repo_path,
        operation_id,
        &branch_name,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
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
    let identity = identity(repo_path.clone()).await?;
    gitvane_core::conflict_agent::dispatch(
        store.inner().as_ref(),
        services.inner().as_ref(),
        identity,
        &repo_path,
        operation_id,
        &branch_name,
        account_id,
        model_id,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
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
    let identity = identity(repo_path.clone()).await?;
    let root = app.path().app_data_dir().map_err(|_| IpcError::from(unavailable()))?;
    gitvane_core::conflict_agent::proposal(
        Arc::clone(store.inner()),
        services.inner().as_ref(),
        &root,
        identity,
        &repo_path,
        operation_id,
        &branch_name,
        run_id,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn accept_conflict_agent_proposal(
    repo_path: String,
    operation_id: String,
    branch_name: String,
    run_id: AgentRunId,
    accepted: bool,
    window: tauri::Window,
    windows: State<'_, RemoteWindowRegistry>,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
) -> Result<(), IpcError> {
    if !local_repository(&repo_path) || !local_window(&window, windows.inner()) {
        return Err(IpcError::from(unavailable()));
    }
    if !accepted {
        return Err(IpcError::from(Error::ConflictAgentRefused {
            reason: ConflictAgentRefusal::AcceptanceRequired,
        }));
    }
    let identity = identity(repo_path.clone()).await?;
    let root = app.path().app_data_dir().map_err(|_| IpcError::from(unavailable()))?;
    let bundle = gitvane_core::conflict_agent::bundle(
        store.inner().as_ref(),
        identity.clone(),
        &repo_path,
        operation_id.clone(),
        &branch_name,
    )
    .await
    .map_err(IpcError::from)?;
    let proposal = gitvane_core::conflict_agent::proposal(
        Arc::clone(store.inner()),
        services.inner().as_ref(),
        &root,
        identity,
        &repo_path,
        operation_id.clone(),
        &branch_name,
        run_id,
    )
    .await
    .map_err(IpcError::from)?;
    let store = Arc::clone(store.inner());
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, _| {
        let identity = git_engine::repository_identity(canonical.to_str().ok_or_else(unavailable)?)
            .map_err(|_| unavailable())?;
        let operation = gitvane_core::stack_journal::block_on(
            gitvane_core::stack_commands::get_stack_operation_impl(
                &gitvane_core::stack_commands::STACK_SERVICES,
                store.as_ref(),
                identity,
                operation_id,
            ),
        )
        .map_err(|error| match error {
            Error::RecordNotFound { .. } => unavailable(),
            other => other,
        })?;
        gitvane_core::conflict_agent::accept(
            canonical.to_str().ok_or_else(unavailable)?,
            &operation,
            &bundle,
            proposal,
            accepted,
        )
    })
    .await
}
