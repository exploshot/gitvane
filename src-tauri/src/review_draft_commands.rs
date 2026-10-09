use std::path::Path;
use std::sync::Arc;

use gitvane_core::cli_provider::{
    recover_interrupted_submission_for_checkout_impl, require_draft_for_checkout_impl,
};
use gitvane_core::provider_adapter::{ReviewPresence, ReviewSubmission};
use gitvane_core::provider_service::{
    reconcile_review_with_provider, server_clock_seconds_from_provider,
};
use gitvane_core::review_drafts::{
    ConnectedAccountIdentity, ReviewDraftProvider, ReviewProviderFuture,
    apply_review_draft_anchors, compute_anchor_context_hash_in_repository,
    confirm_review_draft_submission_impl, delete_draft_comment_impl, discard_review_draft_impl,
    plan_review_draft_anchors, reconcile_review_draft_submission_impl,
    reopen_unconfirmed_review_draft_impl, resolve_planned_review_draft_anchors,
    save_review_draft_impl, submit_review_draft_impl,
};
use providers::contract::time::SystemClock;
use shared_errors::Error;
use shared_types::provider::{ProviderRepository, ProviderReviewReceipt};
use shared_types::review_draft_ipc::{
    AnchorContextHashRequest, ReconcileReviewDraftAnchorsResponse,
    ReconcileReviewDraftSubmissionOutcome, ReviewDraftDto, SaveReviewDraftRequest,
    SubmitReviewDraftReceipt, SubmitReviewDraftRequest,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    self, GitOperationKind, run_repository_operation, run_repository_workdir_operation,
};
use crate::provider_commands::{ProviderService, submit_review_to_provider};

const RECOVERY_DRAFT_MISSING: &str = "review draft was not found";
const RECOVERY_REPOSITORY_MISSING: &str = "review draft repository was not found";
const RECOVERY_PATH_NOT_UTF8: &str = "review draft repository path is not UTF-8";

impl ReviewDraftProvider for ProviderService {
    fn connected_account_identity<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ReviewProviderFuture<'a, ConnectedAccountIdentity> {
        Box::pin(self.connected_account_identity_from_connection(connection_id))
    }

    fn submit_review(
        &self,
        repository: ProviderRepository,
        submission: ReviewSubmission,
    ) -> ReviewProviderFuture<'_, ProviderReviewReceipt> {
        Box::pin(submit_review_to_provider(self, repository, submission))
    }

    fn server_clock_seconds(
        &self,
        repository: ProviderRepository,
    ) -> ReviewProviderFuture<'_, Option<i64>> {
        Box::pin(server_clock_seconds_from_provider(self, repository))
    }

    fn reconcile_review(
        &self,
        repository: ProviderRepository,
        submission: ReviewSubmission,
        server_started_at: Option<i64>,
    ) -> ReviewProviderFuture<'_, ReviewPresence> {
        Box::pin(reconcile_review_with_provider(self, repository, submission, server_started_at))
    }
}

fn review_draft_error(error: Error) -> IpcError {
    match error {
        Error::RecordNotFound { detail, .. } => IpcError::not_found(detail),
        other => IpcError::from(other),
    }
}

pub(crate) async fn interrupted_submission_path(
    store: &store::SqlStore,
    review_draft_id: &str,
) -> Result<Option<String>, IpcError> {
    let draft = find_review_draft(store, review_draft_id).await?;
    if draft.state != store::ReviewDraftState::Submitting {
        return Ok(None);
    }
    Ok(Some(review_draft_repository_path(store, &draft).await?))
}

async fn find_review_draft(
    store: &store::SqlStore,
    review_draft_id: &str,
) -> Result<store::ReviewDraftRecord, IpcError> {
    let id = store::RecordId::parse(review_draft_id).map_err(review_draft_error)?;
    store
        .find_review_draft(id)
        .await
        .map_err(review_draft_error)?
        .ok_or_else(|| IpcError::not_found(RECOVERY_DRAFT_MISSING.to_owned()))
}

async fn review_draft_repository_path(
    store: &store::SqlStore,
    draft: &store::ReviewDraftRecord,
) -> Result<String, IpcError> {
    let repository = store
        .find_repository(draft.local_repository_id.clone())
        .await
        .map_err(review_draft_error)?
        .ok_or_else(|| IpcError::repository_path_unavailable(RECOVERY_REPOSITORY_MISSING))?;
    let path = dispatch::admitted_worktree_for_common_directory(Path::new(
        repository.canonical_git_dir.as_str(),
    ))
    .map_err(review_draft_error)?;
    let path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: RECOVERY_PATH_NOT_UTF8.to_owned() })?;
    Ok(path.to_owned())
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
    if let Some(repo_path) = interrupted_submission_path(&store, &review_draft_id).await? {
        let store = Arc::clone(&store);
        return dispatch::run_repository_stack_mutation(
            None,
            repo_path,
            None,
            move |canonical, context| {
                context.checkpoint()?;
                let common = dispatch::repository_scope().admit(&canonical)?.common().to_path_buf();
                gitvane_core::stack_journal::block_on(async {
                    recover_interrupted_submission_for_checkout_impl(
                        &store,
                        &common,
                        &review_draft_id,
                        &SystemClock,
                    )
                    .await?;
                    discard_review_draft_impl(&store, review_draft_id, &SystemClock).await
                })
            },
        )
        .await;
    }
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
    let draft = find_review_draft(&store, &request.review_draft_id).await?;
    let repo_path = review_draft_repository_path(&store, &draft).await?;
    let store = Arc::clone(&store);
    let provider = Arc::clone(&provider);
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, context| {
        context.checkpoint()?;
        let common = dispatch::repository_scope().admit(&canonical)?.common().to_path_buf();
        gitvane_core::stack_journal::block_on(async {
            require_draft_for_checkout_impl(&store, &common, &request.review_draft_id).await?;
            submit_review_draft_impl(&store, provider.as_ref(), &SystemClock, request).await
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn reconcile_review_draft_submission(
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    request: SubmitReviewDraftRequest,
) -> Result<ReconcileReviewDraftSubmissionOutcome, IpcError> {
    if let Some(repo_path) = interrupted_submission_path(&store, &request.review_draft_id).await? {
        let store = Arc::clone(&store);
        let provider = Arc::clone(&provider);
        return dispatch::run_repository_stack_mutation(
            None,
            repo_path,
            None,
            move |canonical, context| {
                context.checkpoint()?;
                let common = dispatch::repository_scope().admit(&canonical)?.common().to_path_buf();
                gitvane_core::stack_journal::block_on(async {
                    recover_interrupted_submission_for_checkout_impl(
                        &store,
                        &common,
                        &request.review_draft_id,
                        &SystemClock,
                    )
                    .await?;
                    reconcile_review_draft_submission_impl(
                        &store,
                        provider.as_ref(),
                        &SystemClock,
                        request,
                    )
                    .await
                })
            },
        )
        .await;
    }
    reconcile_review_draft_submission_impl(&store, provider.inner().as_ref(), &SystemClock, request)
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
    let resolved_plan = plan.clone();
    let validated =
        run_repository_workdir_operation(repo_path, GitOperationKind::Read, move |path| {
            resolve_planned_review_draft_anchors(&path.to_string_lossy(), &resolved_plan)
        })
        .await?;
    apply_review_draft_anchors(&store, plan, validated, &SystemClock).await.map_err(IpcError::from)
}

#[cfg(test)]
#[path = "../tests/unit/anchor_context_hash.rs"]
mod anchor_context_hash_tests;
