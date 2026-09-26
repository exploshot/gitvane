use std::sync::Arc;

use gitvane_core::provider_adapter::ReviewSubmission;
use gitvane_core::review_drafts::{
    apply_review_draft_anchors, compute_anchor_context_hash_in_repository,
    confirm_review_draft_submission_impl, delete_draft_comment_impl, discard_review_draft_impl,
    plan_review_draft_anchors, reopen_unconfirmed_review_draft_impl, resolve_review_draft_anchors,
    save_review_draft_impl, submit_review_draft_impl, ConnectedAccountIdentity,
    ReviewDraftProvider, ReviewProviderFuture,
};
use providers::contract::dto::{DraftComment, ReviewVerdict};
use providers::contract::time::SystemClock;
use shared_errors::Error;
use shared_types::provider::{ProviderRepository, ProviderReviewReceipt};
use shared_types::review_draft_ipc::{
    AnchorContextHashRequest, ReconcileReviewDraftAnchorsResponse, ReviewDraftDto,
    SaveReviewDraftRequest, SubmitReviewDraftReceipt, SubmitReviewDraftRequest,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{run_repository_operation, GitOperationKind};
use crate::provider_commands::{submit_review_to_provider, ProviderService};

impl ReviewDraftProvider for ProviderService {
    fn connected_account_identity<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ReviewProviderFuture<'a, ConnectedAccountIdentity> {
        Box::pin(ProviderService::connected_account_identity_from_connection(self, connection_id))
    }

    fn submit_review(
        &self,
        repository: ProviderRepository,
        number: u64,
        base_oid: String,
        expected_head: String,
        verdict: ReviewVerdict,
        body: String,
        comments: Vec<DraftComment>,
    ) -> ReviewProviderFuture<'_, ProviderReviewReceipt> {
        Box::pin(submit_review_to_provider(
            self,
            repository,
            ReviewSubmission {
                number,
                base_oid: Some(base_oid),
                expected_head,
                verdict,
                body,
                comments,
            },
        ))
    }
}

fn review_draft_error(error: Error) -> IpcError {
    match error {
        Error::RecordNotFound { detail, .. } => IpcError::not_found(detail),
        other => IpcError::from(other),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn save_review_draft(
    store: State<'_, Arc<store::SqlStore>>,
    draft: SaveReviewDraftRequest,
) -> Result<ReviewDraftDto, IpcError> {
    save_review_draft_impl(&store, draft).await.map_err(review_draft_error)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_draft_comment(
    store: State<'_, Arc<store::SqlStore>>,
    comment_id: String,
) -> Result<bool, IpcError> {
    delete_draft_comment_impl(&store, comment_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn discard_review_draft(
    store: State<'_, Arc<store::SqlStore>>,
    review_draft_id: String,
) -> Result<(), IpcError> {
    discard_review_draft_impl(&store, review_draft_id, &SystemClock).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn confirm_review_draft_submission(
    store: State<'_, Arc<store::SqlStore>>,
    review_draft_id: String,
) -> Result<(), IpcError> {
    confirm_review_draft_submission_impl(&store, review_draft_id, &SystemClock)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn reopen_unconfirmed_review_draft(
    store: State<'_, Arc<store::SqlStore>>,
    review_draft_id: String,
) -> Result<(), IpcError> {
    reopen_unconfirmed_review_draft_impl(&store, review_draft_id, &SystemClock)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn submit_review_draft(
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    request: SubmitReviewDraftRequest,
) -> Result<SubmitReviewDraftReceipt, IpcError> {
    submit_review_draft_impl(&store, provider.inner().as_ref(), &SystemClock, request)
        .await
        .map_err(review_draft_error)
}

#[tauri::command]
#[specta::specta]
pub async fn reconcile_review_draft_anchors(
    store: State<'_, Arc<store::SqlStore>>,
    review_draft_id: String,
    repo_path: String,
) -> Result<ReconcileReviewDraftAnchorsResponse, IpcError> {
    let plan =
        plan_review_draft_anchors(&store, review_draft_id).await.map_err(review_draft_error)?;
    let requests = plan.stale_requests();
    let base_oid = plan.base_oid.clone();
    let head_oid = plan.head_oid.clone();
    let workdir = repo_path.clone();
    let resolutions = run_repository_operation(repo_path, GitOperationKind::Read, move || {
        resolve_review_draft_anchors(workdir, base_oid, head_oid, requests)
    })
    .await?;
    apply_review_draft_anchors(&store, plan, resolutions, &SystemClock)
        .await
        .map_err(IpcError::from)
}

// see NGG-342
#[tauri::command]
#[specta::specta]
pub async fn compute_anchor_context_hash(
    request: AnchorContextHashRequest,
) -> Result<String, IpcError> {
    let repo_path = request.repo_path.clone();
    run_repository_operation(repo_path, GitOperationKind::Read, move || {
        compute_anchor_context_hash_in_repository(&request)
    })
    .await
}

#[cfg(test)]
#[path = "../tests/unit/anchor_context_hash.rs"]
mod anchor_context_hash_tests;
