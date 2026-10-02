use std::sync::Arc;

use gitvane_core::provider_adapter::ReviewSubmission;
use gitvane_core::review_drafts::{
    ConnectedAccountIdentity, ReviewDraftProvider, ReviewProviderFuture,
    apply_review_draft_anchors, compute_anchor_context_hash_in_repository,
    confirm_review_draft_submission_impl, delete_draft_comment_impl, discard_review_draft_impl,
    plan_review_draft_anchors, reopen_unconfirmed_review_draft_impl, resolve_review_draft_anchors,
    save_review_draft_impl, submit_review_draft_impl, validate_review_draft_anchor_resolutions,
};
use providers::contract::time::SystemClock;
use shared_errors::Error;
use shared_types::provider::{ProviderRepository, ProviderReviewReceipt};
use shared_types::review_draft_ipc::{
    AnchorContextHashRequest, ReconcileReviewDraftAnchorsResponse, ReviewDraftDto,
    SaveReviewDraftRequest, SubmitReviewDraftReceipt, SubmitReviewDraftRequest,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_repository_operation, run_repository_workdir_operation,
};
use crate::provider_commands::{ProviderService, submit_review_to_provider};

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
        submission: ReviewSubmission,
    ) -> ReviewProviderFuture<'_, ProviderReviewReceipt> {
        Box::pin(submit_review_to_provider(self, repository, submission))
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

#[tauri::command]
#[specta::specta]
pub async fn reconcile_review_draft_anchors(
    store: State<'_, Arc<store::SqlStore>>,
    repo_path: String,
    review_draft_id: String,
) -> Result<ReconcileReviewDraftAnchorsResponse, IpcError> {
    let plan = plan_review_draft_anchors(&store, review_draft_id).await.map_err(IpcError::from)?;
    let requests = plan.stale_requests();
    let base_oid = plan.base_oid().to_string();
    let head_oid = plan.head_oid().to_string();
    let validated =
        run_repository_workdir_operation(repo_path, GitOperationKind::Read, move |path| {
            let admitted_path = path.to_string_lossy().into_owned();
            let resolutions = resolve_review_draft_anchors(
                admitted_path.clone(),
                base_oid.clone(),
                head_oid.clone(),
                requests.clone(),
            )?;
            validate_review_draft_anchor_resolutions(
                &admitted_path,
                &base_oid,
                &head_oid,
                requests,
                resolutions,
            )
        })
        .await?;
    apply_review_draft_anchors(&store, plan, validated, &SystemClock).await.map_err(IpcError::from)
}

#[cfg(test)]
#[path = "../tests/unit/anchor_context_hash.rs"]
mod anchor_context_hash_tests;
