use std::sync::Arc;

use shared_types::review_marks::{ReviewMarkRequest, ReviewMarkSet};
use shared_types::{ReviewAnalysisScope, WorkspaceReview};
use tauri::State;

use crate::error::IpcError;
use crate::provider_commands::ProviderService;
use crate::review_analysis_commands::validate_review_mark_scope;

#[tauri::command]
#[specta::specta]
pub async fn set_review_mark(
    request: ReviewMarkRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ReviewMarkSet, IpcError> {
    let content_anchor = validate_review_mark_scope(
        &request.review,
        &request.scope,
        Some(&request.node_id),
        &store,
        &provider,
    )
    .await?;
    store
        .set_review_mark_for_current_scope(request.scope.clone(), request.node_id, content_anchor)
        .await
        .map_err(IpcError::from)?;
    store.list_review_marks(request.scope).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn clear_review_mark(
    request: ReviewMarkRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ReviewMarkSet, IpcError> {
    validate_review_mark_scope(
        &request.review,
        &request.scope,
        Some(&request.node_id),
        &store,
        &provider,
    )
    .await?;
    store
        .clear_review_mark(request.scope.clone(), request.node_id)
        .await
        .map_err(IpcError::from)?;
    store.list_review_marks(request.scope).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_review_marks(
    review: WorkspaceReview,
    scope: ReviewAnalysisScope,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ReviewMarkSet, IpcError> {
    validate_review_mark_scope(&review, &scope, None, &store, &provider).await?;
    store.list_review_marks(scope).await.map_err(IpcError::from)
}
