use std::sync::Arc;

use shared_types::programme::{
    ProgrammeApprovalReceipt, ProgrammePrApprovalState, ProgrammeQueuedBuild,
};
use tauri::State;

use crate::error::IpcError;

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
