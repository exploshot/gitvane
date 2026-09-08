use shared_types::{FeedbackDraft, FeedbackKind, FeedbackReceipt};

use crate::error::IpcError;

#[tauri::command]
#[specta::specta]
pub async fn get_feedback_kinds() -> Result<Vec<FeedbackKind>, IpcError> {
    providers::feedback::feedback_kinds().await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn submit_feedback(draft: FeedbackDraft) -> Result<FeedbackReceipt, IpcError> {
    providers::feedback::submit_feedback(draft).await.map_err(IpcError::from)
}
