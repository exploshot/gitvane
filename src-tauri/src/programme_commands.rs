use std::sync::Arc;

use shared_types::programme::ProgrammeAnalysis;
use tauri::State;

use crate::error::IpcError;

#[tauri::command]
#[specta::specta]
pub fn programme_show(
    store: State<'_, Arc<store::SqlStore>>,
    programme_id: String,
    current_pr_id: Option<String>,
) -> Result<ProgrammeAnalysis, IpcError> {
    workspace_runtime::programme::load_and_analyse_programme(
        &store,
        &programme_id,
        current_pr_id.as_deref(),
    )
    .map_err(IpcError::from)
}
