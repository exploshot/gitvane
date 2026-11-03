use std::path::Path;
use std::sync::Arc;

use shared_errors::Error;
use shared_types::flow::FlowExecution;
use shared_types::programme::{
    ProgrammeApprovalReceipt, ProgrammePrApprovalState, ProgrammeQueuedBuild,
};
use tauri::{AppHandle, Manager, State};
use workspace_runtime::agent_runs::RunServices;

use crate::error::IpcError;
use crate::ipc::dispatch::repository_scope;

const RUN_SERVICES_UNAVAILABLE: &str = "run services unavailable";

#[tauri::command]
#[specta::specta]
pub async fn programme_approve(
    programme_id: String,
    pr_key: String,
    expected_revision: i64,
    approved_content_hash: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeApprovalReceipt, IpcError> {
    workspace_runtime::programme::approve(
        &store,
        &programme_id,
        &pr_key,
        expected_revision,
        &approved_content_hash,
    )
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_queued_builds(
    programme_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<ProgrammeQueuedBuild>, IpcError> {
    workspace_runtime::programme::load_queued_builds(&store, &programme_id).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_approval_states(
    programme_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<ProgrammePrApprovalState>, IpcError> {
    workspace_runtime::programme::load_approval_states(&store, &programme_id)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_start_ready_build(
    programme_id: String,
    pr_key: String,
    repository_path: String,
    target_branch: String,
    configured_flow_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
    app: AppHandle,
) -> Result<FlowExecution, IpcError> {
    repository_scope().require_granted_repository_path(Path::new(&repository_path))?;
    let gate = workspace_runtime::programme::ready_build_gate(&store, &programme_id, &pr_key)?;
    let services = app
        .try_state::<Arc<RunServices>>()
        .ok_or(Error::Ipc { detail: RUN_SERVICES_UNAVAILABLE.to_owned() })?;
    workspace_runtime::programme::start_ready_build(
        Arc::clone(store.inner()),
        crate::flow_commands::live_flow_runner(&store, &services, &app),
        gate,
        repository_path,
        target_branch,
        configured_flow_id,
    )
    .await
    .map_err(IpcError::from)
}
