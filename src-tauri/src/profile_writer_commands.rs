use shared_types::profile_writer::ProfileWriterState;
use workspace_runtime::profile_writer::derive_profile_writer_state;

use crate::error::IpcError;

#[tauri::command]
#[specta::specta]
pub async fn get_profile_writer_state() -> Result<ProfileWriterState, IpcError> {
    Ok(derive_profile_writer_state(None).await)
}
