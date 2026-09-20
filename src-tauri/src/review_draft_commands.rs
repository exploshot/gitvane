use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use providers::contract::dto::ReviewVerdict;
use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::provider::ProviderReviewReceipt;
use shared_types::review_draft_ipc::{
    AnchorContextHashRequest, AnchorStateDto, DraftCommentAnchorOutcome, DraftCommentDto,
    ReconcileReviewDraftAnchorsResponse, ReviewDraftDto, ReviewDraftStateDto,
    ReviewDraftVerdictDto, SaveReviewDraftRequest, SubmitReviewDraftReceipt,
    SubmitReviewDraftRequest,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{run_repository_operation, GitOperationKind};
use crate::provider_commands::{submit_review_to_provider, ProviderService};

const UNREPRESENTABLE_LINE_START: &str =
    "comment line_start is not representable as an unsigned line index";
const UNREPRESENTABLE_LINE_END: &str =
    "comment line_end is not representable as an unsigned line index";
const RELOCATED_LINE_START: &str = "relocated line_start is not representable as a stored line";
const RELOCATED_LINE_END: &str = "relocated line_end is not representable as a stored line";
const UNREPRESENTABLE_PROVIDER_LINE: &str =
    "comment line number is not representable as an unsigned line index";
const MISSING_PREVIOUS_TEXT: &str = "anchor source text is unavailable at the anchor head";
const MISSING_ANCHOR_RESOLUTION: &str =
    "the repository anchor pass returned fewer resolutions than the plan requested";
const MISSING_ANCHOR_SOURCE: &str = "anchor source text is unavailable at the requested revision";
const SUBMISSION_TARGET_MISMATCH: &str =
    "submit request repository and number do not match the review draft's own pull request";
const UNREPRESENTABLE_STORED_PULL_REQUEST_NUMBER: &str =
    "stored pull request number is not representable as an unsigned index";
const SUBMISSION_RECEIPT_LOST: &str =
    "provider accepted the submission but the confirmed state could not be persisted";
const SUBMISSION_ROLLBACK_FAILED: &str =
    "provider submission failed and the rollback to drafting also failed";
const SUBMISSION_TIMED_OUT: &str =
    "the provider did not answer the submission in time; check the change request before reopening";
const SUBMIT_REVIEW_PROVIDER_TIMEOUT: Duration = Duration::from_secs(120);

fn anchor_revision_oid(request: &AnchorContextHashRequest) -> String {
    match request.side {
        shared_types::DiffSide::Old => request.base_oid.clone(),
        shared_types::DiffSide::New => request.head_oid.clone(),
    }
}

fn anchor_side(side: store::DiffSide) -> shared_types::DiffSide {
    match side {
        store::DiffSide::Original => shared_types::DiffSide::Old,
        store::DiffSide::Modified => shared_types::DiffSide::New,
    }
}

fn store_side_from_anchor(side: shared_types::DiffSide) -> store::DiffSide {
    match side {
        shared_types::DiffSide::Old => store::DiffSide::Original,
        shared_types::DiffSide::New => store::DiffSide::Modified,
    }
}

fn provider_side(side: store::DiffSide) -> providers::contract::dto::DiffSide {
    match side {
        store::DiffSide::Original => providers::contract::dto::DiffSide::Original,
        store::DiffSide::Modified => providers::contract::dto::DiffSide::Modified,
    }
}

fn draft_state(state: store::ReviewDraftState) -> ReviewDraftStateDto {
    match state {
        store::ReviewDraftState::Drafting => ReviewDraftStateDto::Drafting,
        store::ReviewDraftState::Submitting => ReviewDraftStateDto::Submitting,
        store::ReviewDraftState::Submitted => ReviewDraftStateDto::Submitted,
        store::ReviewDraftState::Discarded => ReviewDraftStateDto::Discarded,
        store::ReviewDraftState::Unconfirmed => ReviewDraftStateDto::Unconfirmed,
    }
}

fn draft_verdict(verdict: store::ReviewDraftVerdict) -> ReviewDraftVerdictDto {
    match verdict {
        store::ReviewDraftVerdict::Approved => ReviewDraftVerdictDto::Approved,
        store::ReviewDraftVerdict::ChangesRequested => ReviewDraftVerdictDto::ChangesRequested,
        store::ReviewDraftVerdict::Commented => ReviewDraftVerdictDto::Commented,
        store::ReviewDraftVerdict::Pending => ReviewDraftVerdictDto::Pending,
        store::ReviewDraftVerdict::Dismissed => ReviewDraftVerdictDto::Dismissed,
    }
}

fn store_verdict(verdict: ReviewDraftVerdictDto) -> store::ReviewDraftVerdict {
    match verdict {
        ReviewDraftVerdictDto::Approved => store::ReviewDraftVerdict::Approved,
        ReviewDraftVerdictDto::ChangesRequested => store::ReviewDraftVerdict::ChangesRequested,
        ReviewDraftVerdictDto::Commented => store::ReviewDraftVerdict::Commented,
        ReviewDraftVerdictDto::Pending => store::ReviewDraftVerdict::Pending,
        ReviewDraftVerdictDto::Dismissed => store::ReviewDraftVerdict::Dismissed,
    }
}

fn provider_verdict(verdict: store::ReviewDraftVerdict) -> ReviewVerdict {
    match verdict {
        store::ReviewDraftVerdict::Approved => ReviewVerdict::Approved,
        store::ReviewDraftVerdict::ChangesRequested => ReviewVerdict::ChangesRequested,
        store::ReviewDraftVerdict::Commented => ReviewVerdict::Commented,
        store::ReviewDraftVerdict::Pending => ReviewVerdict::Pending,
        store::ReviewDraftVerdict::Dismissed => ReviewVerdict::Dismissed,
    }
}

fn anchor_state(state: store::AnchorState) -> AnchorStateDto {
    match state {
        store::AnchorState::Fresh => AnchorStateDto::Fresh,
        store::AnchorState::Stale => AnchorStateDto::Stale,
    }
}

fn draft_comment_dto(stored: store::StoredDraftComment) -> DraftCommentDto {
    DraftCommentDto {
        id: stored.comment.id.as_str().to_string(),
        review_draft_id: stored.comment.review_draft_id.as_str().to_string(),
        path: stored.comment.path.as_str().to_string(),
        side: anchor_side(stored.comment.side),
        line_start: stored.comment.line_start,
        line_end: stored.comment.line_end,
        context_hash: stored.comment.context_hash,
        body: stored.comment.body,
        anchor_head_oid: stored.comment.anchor_head_oid.as_str().to_string(),
        anchor_state: anchor_state(stored.anchor_state),
        updated_at: stored.comment.updated_at,
    }
}

fn review_draft_dto(
    draft: store::ReviewDraftRecord,
    comments: Vec<store::StoredDraftComment>,
) -> ReviewDraftDto {
    ReviewDraftDto {
        id: draft.id.as_str().to_string(),
        pull_request_id: draft.pull_request_id.as_str().to_string(),
        local_repository_id: draft.local_repository_id.as_str().to_string(),
        worktree_id: draft.worktree_id.map(|id| id.as_str().to_string()),
        base_oid: draft.base_oid.as_str().to_string(),
        head_oid: draft.head_oid.as_str().to_string(),
        state: draft_state(draft.state),
        verdict: draft_verdict(draft.verdict),
        body: draft.body,
        updated_at: draft.updated_at,
        comments: comments.into_iter().map(draft_comment_dto).collect(),
    }
}

fn invalid_line(reason: &str) -> IpcError {
    IpcError::from(Error::Validation { reason: reason.to_string() })
}

pub async fn save_review_draft_impl(
    store: &store::SqlStore,
    draft: SaveReviewDraftRequest,
) -> Result<ReviewDraftDto, IpcError> {
    let record = store::ReviewDraftRecord {
        id: store::RecordId::parse(&draft.id).map_err(IpcError::from)?,
        pull_request_id: store::RecordId::parse(&draft.pull_request_id).map_err(IpcError::from)?,
        local_repository_id: store::RecordId::parse(&draft.local_repository_id)
            .map_err(IpcError::from)?,
        worktree_id: match &draft.worktree_id {
            Some(raw) => Some(store::RecordId::parse(raw).map_err(IpcError::from)?),
            None => None,
        },
        base_oid: store::CommitOid::parse(&draft.base_oid).map_err(IpcError::from)?,
        head_oid: store::CommitOid::parse(&draft.head_oid).map_err(IpcError::from)?,
        // NGG-343: state is lifecycle-owned; save_metadata ignores this.
        state: store::ReviewDraftState::Drafting,
        verdict: store_verdict(draft.verdict),
        body: draft.body,
        updated_at: draft.updated_at,
    };
    let mut comments = Vec::with_capacity(draft.comments.len());
    for comment in draft.comments {
        comments.push(store::DraftCommentRecord {
            id: store::RecordId::parse(&comment.id).map_err(IpcError::from)?,
            review_draft_id: store::RecordId::parse(&comment.review_draft_id)
                .map_err(IpcError::from)?,
            path: store::RepoRelativePath::parse(&comment.path).map_err(IpcError::from)?,
            side: store_side_from_anchor(comment.side),
            line_start: comment.line_start,
            line_end: comment.line_end,
            context_hash: comment.context_hash,
            body: comment.body,
            anchor_head_oid: store::CommitOid::parse(&comment.anchor_head_oid)
                .map_err(IpcError::from)?,
            updated_at: comment.updated_at,
        });
    }
    let draft_id = record.id.clone();
    store.save_review_draft(record, comments).await.map_err(IpcError::from)?;
    let persisted =
        store.find_review_draft(draft_id.clone()).await.map_err(IpcError::from)?.ok_or_else(
            || IpcError::not_found(format!("review draft {} not found after save", draft.id)),
        )?;
    let stored_comments = store.list_draft_comments(draft_id).await.map_err(IpcError::from)?;
    Ok(review_draft_dto(persisted, stored_comments))
}

pub async fn delete_draft_comment_impl(
    store: &store::SqlStore,
    comment_id: String,
) -> Result<bool, IpcError> {
    let id = store::RecordId::parse(&comment_id).map_err(IpcError::from)?;
    store.delete_draft_comment(id).await.map_err(IpcError::from)
}

pub async fn discard_review_draft_impl(
    store: &store::SqlStore,
    review_draft_id: String,
    clock: &dyn Clock,
) -> Result<(), IpcError> {
    let id = store::RecordId::parse(&review_draft_id).map_err(IpcError::from)?;
    store.discard_review_draft(id, clock.unix_seconds()?).await.map_err(IpcError::from)
}

pub async fn confirm_review_draft_submission_impl(
    store: &store::SqlStore,
    review_draft_id: String,
    clock: &dyn Clock,
) -> Result<(), IpcError> {
    let id = store::RecordId::parse(&review_draft_id).map_err(IpcError::from)?;
    store.confirm_review_draft_submission(id, clock.unix_seconds()?).await.map_err(IpcError::from)
}

pub async fn reopen_unconfirmed_review_draft_impl(
    store: &store::SqlStore,
    review_draft_id: String,
    clock: &dyn Clock,
) -> Result<(), IpcError> {
    let id = store::RecordId::parse(&review_draft_id).map_err(IpcError::from)?;
    store.reopen_unconfirmed_review_draft(id, clock.unix_seconds()?).await.map_err(IpcError::from)
}

// NGG-345: binds the submit request to the draft's own stored pull
// request and provider account before any state transition or provider
// call, so a mismatch makes zero provider calls and the state is unchanged.
async fn ensure_submission_target_matches_draft(
    store: &store::SqlStore,
    provider: &ProviderService,
    draft: &store::ReviewDraftRecord,
    request: &SubmitReviewDraftRequest,
) -> Result<(), IpcError> {
    let pull_request = store
        .find_pull_request(draft.pull_request_id.clone())
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| {
            IpcError::not_found(format!("pull request {} not found", draft.pull_request_id))
        })?;
    let provider_repository = store
        .find_provider_repository(pull_request.provider_repository_id.clone())
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| {
            IpcError::not_found(format!(
                "provider repository {} not found",
                pull_request.provider_repository_id
            ))
        })?;
    let provider_account = store
        .find_provider_account(provider_repository.provider_account_id.clone())
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| {
            IpcError::not_found(format!(
                "provider account {} not found",
                provider_repository.provider_account_id
            ))
        })?;
    let requested_identity = provider
        .connected_account_identity(&request.repository.connection_id)
        .await
        .map_err(IpcError::from)?;
    let stored_number = u64::try_from(pull_request.number)
        .map_err(|_| invalid_line(UNREPRESENTABLE_STORED_PULL_REQUEST_NUMBER))?;
    let matches = stored_number == request.number
        && provider_repository.remote_repository_id == request.repository.remote_id
        && provider_account.provider_kind == requested_identity.provider_kind
        && provider_account.deployment == requested_identity.deployment
        && provider_account.host == requested_identity.host
        && provider_account.remote_account_id == requested_identity.remote_account_id;
    if !matches {
        return Err(IpcError::from(Error::Validation {
            reason: format!("{SUBMISSION_TARGET_MISMATCH}: draft {}", draft.id),
        }));
    }
    Ok(())
}

pub async fn submit_review_draft_impl(
    store: &store::SqlStore,
    provider: &ProviderService,
    clock: &dyn Clock,
    request: SubmitReviewDraftRequest,
) -> Result<SubmitReviewDraftReceipt, IpcError> {
    submit_review_draft_within(store, provider, clock, request, SUBMIT_REVIEW_PROVIDER_TIMEOUT)
        .await
}

pub async fn submit_review_draft_within(
    store: &store::SqlStore,
    provider: &ProviderService,
    clock: &dyn Clock,
    request: SubmitReviewDraftRequest,
    provider_timeout: Duration,
) -> Result<SubmitReviewDraftReceipt, IpcError> {
    let draft_id = store::RecordId::parse(&request.review_draft_id).map_err(IpcError::from)?;
    let draft =
        store.find_review_draft(draft_id.clone()).await.map_err(IpcError::from)?.ok_or_else(
            || IpcError::not_found(format!("review draft {} not found", request.review_draft_id)),
        )?;
    ensure_submission_target_matches_draft(store, provider, &draft, &request).await?;
    let stored_comments =
        store.list_draft_comments(draft_id.clone()).await.map_err(IpcError::from)?;

    store
        .transition_review_draft_state(
            draft_id.clone(),
            store::ReviewDraftState::Drafting,
            store::ReviewDraftState::Submitting,
            clock.unix_seconds()?,
        )
        .await
        .map_err(IpcError::from)?;

    let verdict = provider_verdict(draft.verdict);
    let mut comments = Vec::with_capacity(stored_comments.len());
    for stored in stored_comments {
        comments.push(providers::contract::dto::DraftComment {
            path: stored.comment.path.as_str().to_string(),
            side: provider_side(stored.comment.side),
            line: u64::try_from(stored.comment.line_start)
                .map_err(|_| invalid_line(UNREPRESENTABLE_PROVIDER_LINE))?,
            body: stored.comment.body,
        });
    }

    let submission = tokio::time::timeout(
        provider_timeout,
        submit_review_to_provider(
            provider,
            request.repository,
            request.number,
            draft.head_oid.as_str().to_string(),
            verdict,
            draft.body,
            comments,
        ),
    )
    .await;

    match submission {
        Ok(Ok(receipt)) => land_provider_receipt(store, clock, draft_id, receipt).await,
        Err(elapsed) => {
            let receipt = ProviderReviewReceipt {
                confirmed: false,
                receipt_id: None,
                detail: format!("{SUBMISSION_TIMED_OUT}: {elapsed}"),
            };
            land_provider_receipt(store, clock, draft_id, receipt).await
        }
        Ok(Err(err)) => {
            match store
                .transition_review_draft_state(
                    draft_id,
                    store::ReviewDraftState::Submitting,
                    store::ReviewDraftState::Drafting,
                    clock.unix_seconds()?,
                )
                .await
            {
                Ok(()) => Err(err),
                Err(rollback_error) => Err(IpcError::from(Error::Validation {
                    reason: format!(
                        "{SUBMISSION_ROLLBACK_FAILED}: submission_error={err:?} rollback_error={rollback_error}"
                    ),
                })),
            }
        }
    }
}

async fn land_provider_receipt(
    store: &store::SqlStore,
    clock: &dyn Clock,
    draft_id: store::RecordId,
    receipt: ProviderReviewReceipt,
) -> Result<SubmitReviewDraftReceipt, IpcError> {
    // NGG-343: an unconfirmed write may or may not have landed on
    // the provider, so it lands in a terminal state that autosave
    // cannot revive into a re-submittable Drafting row.
    let landed = if receipt.confirmed {
        store::ReviewDraftState::Submitted
    } else {
        store::ReviewDraftState::Unconfirmed
    };
    match store
        .transition_review_draft_state(
            draft_id,
            store::ReviewDraftState::Submitting,
            landed,
            clock.unix_seconds()?,
        )
        .await
    {
        Ok(()) => Ok(SubmitReviewDraftReceipt {
            confirmed: receipt.confirmed,
            receipt_id: receipt.receipt_id,
            detail: receipt.detail,
        }),
        Err(store_error) => Err(IpcError::from(Error::Validation {
            reason: format!(
                "{SUBMISSION_RECEIPT_LOST}: receipt_id={:?} confirmed={} detail={:?} store_error={store_error}",
                receipt.receipt_id, receipt.confirmed, receipt.detail
            ),
        })),
    }
}

#[derive(Clone)]
pub(crate) struct StaleAnchorRequest {
    pub(crate) path: String,
    pub(crate) side: shared_types::DiffSide,
    pub(crate) line_start: u32,
    pub(crate) line_end: u32,
    pub(crate) anchor_head_oid: String,
}

pub(crate) enum PlannedAnchor {
    Fresh(store::RecordId),
    Stale { comment_id: store::RecordId, request: StaleAnchorRequest },
}

pub(crate) struct AnchorReconciliationPlan {
    pub(crate) base_oid: String,
    pub(crate) head_oid: String,
    anchors: Vec<PlannedAnchor>,
}

impl AnchorReconciliationPlan {
    pub(crate) fn stale_requests(&self) -> Vec<StaleAnchorRequest> {
        self.anchors
            .iter()
            .filter_map(|planned| match planned {
                PlannedAnchor::Stale { request, .. } => Some(request.clone()),
                PlannedAnchor::Fresh(_) => None,
            })
            .collect()
    }
}

pub(crate) async fn plan_review_draft_anchors(
    store: &store::SqlStore,
    review_draft_id: String,
) -> Result<AnchorReconciliationPlan, IpcError> {
    let draft_id = store::RecordId::parse(&review_draft_id).map_err(IpcError::from)?;
    let draft =
        store.find_review_draft(draft_id.clone()).await.map_err(IpcError::from)?.ok_or_else(
            || IpcError::not_found(format!("review draft {review_draft_id} not found")),
        )?;
    let stored_comments = store.list_draft_comments(draft_id).await.map_err(IpcError::from)?;

    let mut anchors = Vec::with_capacity(stored_comments.len());
    for stored in stored_comments {
        if stored.anchor_state == store::AnchorState::Fresh {
            anchors.push(PlannedAnchor::Fresh(stored.comment.id));
            continue;
        }
        anchors.push(PlannedAnchor::Stale {
            comment_id: stored.comment.id.clone(),
            request: StaleAnchorRequest {
                path: stored.comment.path.as_str().to_string(),
                side: anchor_side(stored.comment.side),
                line_start: u32::try_from(stored.comment.line_start)
                    .map_err(|_| invalid_line(UNREPRESENTABLE_LINE_START))?,
                line_end: u32::try_from(stored.comment.line_end)
                    .map_err(|_| invalid_line(UNREPRESENTABLE_LINE_END))?,
                anchor_head_oid: stored.comment.anchor_head_oid.as_str().to_string(),
            },
        });
    }
    Ok(AnchorReconciliationPlan {
        base_oid: draft.base_oid.as_str().to_string(),
        head_oid: draft.head_oid.as_str().to_string(),
        anchors,
    })
}

pub(crate) async fn apply_review_draft_anchors(
    store: &store::SqlStore,
    plan: AnchorReconciliationPlan,
    resolutions: Vec<shared_types::AnchorResolution>,
    clock: &dyn Clock,
) -> Result<ReconcileReviewDraftAnchorsResponse, IpcError> {
    let mut resolved = resolutions.into_iter();
    let mut outcomes = Vec::with_capacity(plan.anchors.len());
    for planned in plan.anchors {
        let (stored_id, resolution) = match planned {
            PlannedAnchor::Fresh(comment_id) => {
                outcomes.push(DraftCommentAnchorOutcome::Unchanged {
                    comment_id: comment_id.as_str().to_string(),
                });
                continue;
            }
            PlannedAnchor::Stale { comment_id, .. } => {
                let resolution = resolved.next().ok_or_else(|| {
                    IpcError::from(Error::Validation {
                        reason: MISSING_ANCHOR_RESOLUTION.to_string(),
                    })
                })?;
                (comment_id, resolution)
            }
        };
        let comment_id = stored_id.as_str().to_string();
        match resolution {
            shared_types::AnchorResolution::Exact { .. } => {
                outcomes.push(DraftCommentAnchorOutcome::Unchanged { comment_id });
            }
            shared_types::AnchorResolution::Relocated { anchor, line_shift, .. } => {
                let relocated_start = i32::try_from(anchor.line_start)
                    .map_err(|_| invalid_line(RELOCATED_LINE_START))?;
                let relocated_end =
                    i32::try_from(anchor.line_end).map_err(|_| invalid_line(RELOCATED_LINE_END))?;
                let anchor_head_oid =
                    store::CommitOid::parse(&anchor.head_oid).map_err(IpcError::from)?;
                store
                    .relocate_draft_comment(
                        stored_id,
                        relocated_start,
                        relocated_end,
                        anchor_head_oid,
                        clock.unix_seconds()?,
                    )
                    .await
                    .map_err(IpcError::from)?;
                outcomes.push(DraftCommentAnchorOutcome::Relocated {
                    comment_id,
                    line_start: relocated_start,
                    line_end: relocated_end,
                    line_shift,
                });
            }
            shared_types::AnchorResolution::Orphaned { previous, reason, snippet } => {
                outcomes.push(DraftCommentAnchorOutcome::Orphaned {
                    comment_id,
                    previous,
                    reason,
                    snippet,
                });
            }
        }
    }
    Ok(ReconcileReviewDraftAnchorsResponse { outcomes })
}

#[tauri::command]
#[specta::specta]
pub async fn save_review_draft(
    store: State<'_, Arc<store::SqlStore>>,
    draft: SaveReviewDraftRequest,
) -> Result<ReviewDraftDto, IpcError> {
    save_review_draft_impl(&store, draft).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_draft_comment(
    store: State<'_, Arc<store::SqlStore>>,
    comment_id: String,
) -> Result<bool, IpcError> {
    delete_draft_comment_impl(&store, comment_id).await
}

#[tauri::command]
#[specta::specta]
pub async fn discard_review_draft(
    store: State<'_, Arc<store::SqlStore>>,
    review_draft_id: String,
) -> Result<(), IpcError> {
    discard_review_draft_impl(&store, review_draft_id, &SystemClock).await
}

#[tauri::command]
#[specta::specta]
pub async fn confirm_review_draft_submission(
    store: State<'_, Arc<store::SqlStore>>,
    review_draft_id: String,
) -> Result<(), IpcError> {
    confirm_review_draft_submission_impl(&store, review_draft_id, &SystemClock).await
}

#[tauri::command]
#[specta::specta]
pub async fn reopen_unconfirmed_review_draft(
    store: State<'_, Arc<store::SqlStore>>,
    review_draft_id: String,
) -> Result<(), IpcError> {
    reopen_unconfirmed_review_draft_impl(&store, review_draft_id, &SystemClock).await
}

#[tauri::command]
#[specta::specta]
pub async fn submit_review_draft(
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    request: SubmitReviewDraftRequest,
) -> Result<SubmitReviewDraftReceipt, IpcError> {
    submit_review_draft_impl(&store, &provider, &SystemClock, request).await
}

#[tauri::command]
#[specta::specta]
pub async fn reconcile_review_draft_anchors(
    store: State<'_, Arc<store::SqlStore>>,
    review_draft_id: String,
    repo_path: String,
) -> Result<ReconcileReviewDraftAnchorsResponse, IpcError> {
    let plan = plan_review_draft_anchors(&store, review_draft_id).await?;
    let requests = plan.stale_requests();
    let base_oid = plan.base_oid.clone();
    let head_oid = plan.head_oid.clone();
    let workdir = repo_path.clone();
    let resolutions = run_repository_operation(
        repo_path,
        GitOperationKind::Read,
        move || -> shared_errors::Result<Vec<shared_types::AnchorResolution>> {
            let source = git_engine::RevisionBlobSource::open(&workdir)?;
            let head_reader = source.revision(&head_oid)?;
            let mut anchor_readers: HashMap<String, git_engine::RevisionBlobReader<'_>> =
                HashMap::new();
            let mut resolved = Vec::with_capacity(requests.len());
            for request in &requests {
                let previous_reader = match anchor_readers.entry(request.anchor_head_oid.clone()) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        entry.insert(source.revision(&request.anchor_head_oid)?)
                    }
                };
                let previous_source =
                    previous_reader.read_blob_text(&request.path)?.ok_or_else(|| {
                        Error::Validation {
                            reason: format!("{MISSING_PREVIOUS_TEXT}: {}", request.path),
                        }
                    })?;
                let previous_text = git_engine::RevisionText::from_text(&previous_source)?;
                let next_text = head_reader
                    .read_blob_text(&request.path)?
                    .map(|text| git_engine::RevisionText::from_text(&text))
                    .transpose()?;
                let anchor = git_engine::build_anchor(
                    &git_engine::AnchorRequest {
                        file_path: &request.path,
                        side: request.side,
                        line_start: request.line_start,
                        line_end: request.line_end,
                        base_oid: &base_oid,
                        head_oid: &request.anchor_head_oid,
                    },
                    &previous_text,
                )?;
                let transition = shared_types::HeadTransition {
                    previous_base_oid: base_oid.clone(),
                    previous_head_oid: request.anchor_head_oid.clone(),
                    next_base_oid: base_oid.clone(),
                    next_head_oid: head_oid.clone(),
                    renames: Vec::new(),
                };
                resolved.push(git_engine::reconcile_anchor(
                    &git_engine::AnchorReconciliationRequest {
                        anchor: &anchor,
                        transition: &transition,
                        previous: &previous_text,
                        next: next_text.as_ref(),
                    },
                )?);
            }
            Ok(resolved)
        },
    )
    .await?;
    apply_review_draft_anchors(&store, plan, resolutions, &SystemClock).await
}

// see NGG-342
pub async fn compute_anchor_context_hash_impl(
    request: AnchorContextHashRequest,
) -> Result<String, IpcError> {
    compute_anchor_context_hash(request).await
}

#[tauri::command]
#[specta::specta]
pub async fn compute_anchor_context_hash(
    request: AnchorContextHashRequest,
) -> Result<String, IpcError> {
    let workdir = request.repo_path.clone();
    let repo_path = request.repo_path.clone();
    let file_path = request.file_path.clone();
    let side = request.side;
    let line_start = request.line_start.get();
    let line_end = request.line_end.get();
    let base_oid = request.base_oid.clone();
    let head_oid = request.head_oid.clone();
    let revision_oid = anchor_revision_oid(&request);
    run_repository_operation(
        repo_path,
        GitOperationKind::Read,
        move || -> shared_errors::Result<String> {
            let source = git_engine::RevisionBlobSource::open(&workdir)?;
            let reader = source.revision(&revision_oid)?;
            let blob_text = reader.read_blob_text(&file_path)?.ok_or_else(|| {
                Error::Validation { reason: format!("{MISSING_ANCHOR_SOURCE}: {file_path}") }
            })?;
            let revision = git_engine::RevisionText::from_text(&blob_text)?;
            let anchor = git_engine::build_anchor(
                &git_engine::AnchorRequest {
                    file_path: &file_path,
                    side,
                    line_start,
                    line_end,
                    base_oid: &base_oid,
                    head_oid: &head_oid,
                },
                &revision,
            )?;
            Ok(anchor.context_hash)
        },
    )
    .await
}

#[cfg(test)]
#[path = "../tests/unit/anchor_context_hash.rs"]
mod anchor_context_hash_tests;
