use std::sync::Arc;

use gitvane_core::review_marks::{
    clear_review_mark_impl, list_review_marks_impl, set_review_mark_impl,
};
use shared_types::review_marks::{ReviewMarkRequest, ReviewMarkSet};
use shared_types::{ReviewAnalysisScope, WorkspaceReview};
use tauri::State;

use crate::error::IpcError;
use crate::provider_commands::ProviderService;

#[tauri::command]
#[specta::specta]
pub async fn set_review_mark(
    request: ReviewMarkRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ReviewMarkSet, IpcError> {
    set_review_mark_impl(store.inner(), provider.inner().as_ref(), request)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn clear_review_mark(
    request: ReviewMarkRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ReviewMarkSet, IpcError> {
    clear_review_mark_impl(store.inner(), provider.inner().as_ref(), request)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_review_marks(
    review: WorkspaceReview,
    scope: ReviewAnalysisScope,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ReviewMarkSet, IpcError> {
    list_review_marks_impl(store.inner(), provider.inner().as_ref(), &review, scope)
        .await
        .map_err(IpcError::from)
}
