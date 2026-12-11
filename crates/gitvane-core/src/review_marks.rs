use std::sync::Arc;

use shared_errors::Error;
use shared_types::review_marks::{ReviewMarkRequest, ReviewMarkSet};
use shared_types::{ReviewAnalysisScope, WorkspaceReview};

use crate::provider_service::ProviderService;
use crate::review_analysis::validate_review_mark_scope;

pub async fn set_review_mark_impl(
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    request: ReviewMarkRequest,
) -> Result<ReviewMarkSet, Error> {
    let content_anchor = validate_review_mark_scope(
        &request.review,
        &request.scope,
        Some(&request.node_id),
        store,
        provider,
    )
    .await?;
    store
        .set_review_mark_for_current_scope(request.scope.clone(), request.node_id, content_anchor)
        .await?;
    store.list_review_marks(request.scope).await
}

pub async fn clear_review_mark_impl(
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    request: ReviewMarkRequest,
) -> Result<ReviewMarkSet, Error> {
    validate_review_mark_scope(
        &request.review,
        &request.scope,
        Some(&request.node_id),
        store,
        provider,
    )
    .await?;
    store.clear_review_mark(request.scope.clone(), request.node_id).await?;
    store.list_review_marks(request.scope).await
}

pub async fn list_review_marks_impl(
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    review: &WorkspaceReview,
    scope: ReviewAnalysisScope,
) -> Result<ReviewMarkSet, Error> {
    validate_review_mark_scope(review, &scope, None, store, provider).await?;
    store.list_review_marks(scope).await
}
