use std::future::Future;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::time::Duration;

use crate::provider_adapter::{ReviewPresence, ReviewSubmission};
use crate::stack_submission::definite_post_send_refusal;
use providers::contract::dto::ReviewVerdict;
use providers::contract::time::Clock;
use shared_errors::{DispatchPhase, Error, ReviewAnchorRejection};
use shared_types::provider::{ProviderRepository, ProviderReviewReceipt};
use shared_types::review_draft_ipc::{
    AnchorContextHashRequest, AnchorStateDto, DraftCommentAnchorOutcome, DraftCommentDto,
    ReconcileReviewDraftAnchorsResponse, ReconcileReviewDraftSubmissionOutcome, ReviewDraftDto,
    ReviewDraftReconciliationStatus, ReviewDraftVerdictDto, SaveReviewDraftRequest,
    SubmitReviewDraftReceipt, SubmitReviewDraftRequest,
};
use store::engine::{DRAFT_COMMENTS, REVIEW_DRAFTS};
use store::{PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_TABLE, PULL_REQUEST_TABLE};
use workspace_runtime::blocking::run_blocking;

pub const REVIEW_DRAFT_HEAD_MOVED: &str = "The pull request has new commits since these comments were written. Check them once they are placed on the new commits, then send again";
pub const REVIEW_DRAFT_STALE_UNDECIDED: &str = "The code of some pending comments has changed. For each comment marked Stale choose Send on the file, or delete it";
pub const REVIEW_DRAFT_APPROVAL_ON_FILE: &str = "A GitLab approval cannot carry a comment placed on the file. Send the review as a comment and approve it afterwards, or delete the comments marked Stale";
pub const REVIEW_DRAFT_BASE_UNFETCHED: &str = "The target branch commit of this pull request is not in the local repository, so comments on removed lines cannot be placed. Fetch the repository, then refresh the review";
pub const REVIEW_DRAFT_COMMIT_GONE: &str = "The commit some pending comments were written on is no longer available, most likely after a force-push. They stay on their files; send each on the file or delete it";
pub const REVIEW_DRAFT_CHANGED: &str = "the review draft changed since it was shown";
pub const REVIEW_DRAFT_LOCKED: &str =
    "The pending comments are locked by an earlier submission. Resolve them in the Pending tab";
const REVIEW_DRAFT_BASE_MISSING: &str = "The provider did not report the base commit";
pub const REVIEW_DRAFT_LINE_INVALID: &str = "The commented line number is out of range";
const REVIEW_DRAFT_NOT_FOUND: &str = "The pending comment no longer exists";
const ANCHOR_HASH_OPERATION: &str = "review_draft_anchor_hash";
const SETTLE_OPERATION: &str = "review_draft_settle";
const UNKNOWN_FILE_COMMENT: &str =
    "a comment chosen for the file is not a stale comment of this draft";
const REVIEW_DRAFT_CHECKOUT_MISSING: &str = "the checkout of the review draft is not known";
const FILE_NOTE_UNQUOTABLE: &str = "The old lines are no longer available locally";
const FILE_NOTE_HEADING: &str = "On an earlier version of the code";
const FILE_NOTE_INDENT: &str = "    ";

pub struct DraftPlace {
    pub pull_request_id: String,
    pub local_repository_id: String,
    pub repo_path: String,
    pub base_oid: Option<String>,
    pub head_oid: String,
    pub anchor_base: AnchorBase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnchorBase {
    Draft,
    Shown(String),
}

pub struct DraftLines {
    pub path: String,
    pub side: shared_types::DiffSide,
    pub first: u32,
    pub line: u32,
}

pub enum DraftChange {
    Add(DraftLines, String),
    Replace { id: String, body: String, revision: Option<String> },
}

fn head_moved() -> Error {
    Error::ReviewHeadChanged { reason: REVIEW_DRAFT_HEAD_MOVED.to_owned() }
}

fn refused(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

async fn anchored_comment(
    place: &DraftPlace,
    draft_id: &str,
    base_oid: &str,
    target: DraftLines,
    body: String,
    updated_at: i64,
) -> Result<DraftCommentDto, Error> {
    let invalid = || refused(REVIEW_DRAFT_LINE_INVALID);
    let first = NonZeroU32::new(target.first).ok_or_else(invalid)?;
    let line = NonZeroU32::new(target.line).ok_or_else(invalid)?;
    let line_start = i32::try_from(target.first).map_err(|_| invalid())?;
    let line_end = i32::try_from(target.line).map_err(|_| invalid())?;
    let hash_request = AnchorContextHashRequest {
        repo_path: place.repo_path.clone(),
        file_path: target.path.clone(),
        side: target.side,
        line_start: first,
        line_end: line,
        base_oid: base_oid.to_owned(),
        head_oid: place.head_oid.clone(),
    };
    let context_hash = run_blocking(ANCHOR_HASH_OPERATION, move || {
        compute_anchor_context_hash_in_repository(&hash_request)
    })
    .await?;
    Ok(DraftCommentDto {
        id: store::RecordId::generate()?.as_str().to_owned(),
        review_draft_id: draft_id.to_owned(),
        path: target.path,
        side: target.side,
        line_start,
        line_end,
        context_hash,
        body,
        anchor_head_oid: place.head_oid.clone(),
        anchor_state: AnchorStateDto::Fresh,
        updated_at,
    })
}

pub fn review_draft_request(
    draft: ReviewDraftDto,
    verdict: ReviewDraftVerdictDto,
    body: String,
    clock: &dyn Clock,
) -> Result<SaveReviewDraftRequest, Error> {
    Ok(SaveReviewDraftRequest {
        id: draft.id,
        pull_request_id: draft.pull_request_id,
        local_repository_id: draft.local_repository_id,
        worktree_id: draft.worktree_id,
        base_oid: draft.base_oid,
        head_oid: draft.head_oid,
        verdict,
        body,
        updated_at: clock.unix_seconds()?,
        revision: Some(draft.revision),
        comments: draft.comments,
    })
}

pub async fn remove_review_draft_comment_impl(
    store: &store::SqlStore,
    clock: &dyn Clock,
    pull_request_id: &str,
    comment_id: &str,
    revision: &str,
) -> Result<(), Error> {
    let draft = load_review_draft_impl(store, pull_request_id)
        .await?
        .filter(|draft| draft.revision == revision)
        .ok_or_else(|| refused(REVIEW_DRAFT_CHANGED))?;
    if draft.state != store::OutboxState::Queued {
        return Err(refused(REVIEW_DRAFT_LOCKED));
    }
    let (verdict, body) = (draft.verdict, draft.body.clone());
    let mut request = review_draft_request(draft, verdict, body, clock)?;
    request.comments.retain(|comment| comment.id != comment_id);
    save_review_draft_impl(store, request).await.map(drop)
}

pub async fn change_review_draft_impl(
    store: &store::SqlStore,
    clock: &dyn Clock,
    place: DraftPlace,
    change: DraftChange,
) -> Result<ReviewDraftDto, Error> {
    let mut request = match load_review_draft_impl(store, &place.pull_request_id).await? {
        Some(draft) => {
            if draft.state != store::OutboxState::Queued {
                return Err(refused(REVIEW_DRAFT_LOCKED));
            }
            let (verdict, body) = (draft.verdict, draft.body.clone());
            review_draft_request(draft, verdict, body, clock)?
        }
        None => SaveReviewDraftRequest {
            id: store::RecordId::generate()?.as_str().to_owned(),
            pull_request_id: place.pull_request_id.clone(),
            local_repository_id: place.local_repository_id.clone(),
            worktree_id: None,
            base_oid: place.base_oid.clone().ok_or_else(|| refused(REVIEW_DRAFT_BASE_MISSING))?,
            head_oid: place.head_oid.clone(),
            verdict: ReviewDraftVerdictDto::Pending,
            body: String::new(),
            updated_at: clock.unix_seconds()?,
            revision: None,
            comments: Vec::new(),
        },
    };
    match change {
        DraftChange::Add(lines, body) => {
            let anchor_base = match &place.anchor_base {
                AnchorBase::Draft => &request.base_oid,
                AnchorBase::Shown(oid) => oid,
            };
            let comment =
                anchored_comment(&place, &request.id, anchor_base, lines, body, request.updated_at)
                    .await?;
            request.comments.push(comment);
        }
        DraftChange::Replace { id, body, revision } => {
            if revision.is_some() && revision != request.revision {
                return Err(refused(REVIEW_DRAFT_CHANGED));
            }
            let comment = request
                .comments
                .iter_mut()
                .find(|comment| comment.id == id)
                .ok_or_else(|| refused(REVIEW_DRAFT_NOT_FOUND))?;
            comment.body = body;
            comment.updated_at = request.updated_at;
        }
    }
    save_review_draft_impl(store, request).await
}

pub struct ConnectedAccountIdentity {
    pub provider_kind: store::StoredProviderKind,
    pub deployment: store::StoredDeployment,
    pub host: store::ProviderHost,
    pub origin: providers::transport::origin::InstanceOrigin,
    pub remote_account_id: String,
}

pub type ReviewProviderFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

pub trait ReviewDraftProvider {
    fn connected_account_identity<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ReviewProviderFuture<'a, ConnectedAccountIdentity>;

    fn submit_review(
        &self,
        repository: ProviderRepository,
        submission: ReviewSubmission,
    ) -> ReviewProviderFuture<'_, ProviderReviewReceipt>;

    fn server_clock_seconds(
        &self,
        repository: ProviderRepository,
    ) -> ReviewProviderFuture<'_, Option<i64>>;

    fn reconcile_review(
        &self,
        repository: ProviderRepository,
        submission: ReviewSubmission,
        server_started_at: Option<i64>,
    ) -> ReviewProviderFuture<'_, ReviewPresence>;
}

fn missing_record(table: &'static str, detail: String) -> Error {
    Error::RecordNotFound { table, detail }
}

const UNREPRESENTABLE_LINE_START: &str =
    "comment line_start is not representable as an unsigned line index";
const UNREPRESENTABLE_LINE_END: &str =
    "comment line_end is not representable as an unsigned line index";
const RELOCATED_LINE_START: &str = "relocated line_start is not representable as a stored line";
const RELOCATED_LINE_END: &str = "relocated line_end is not representable as a stored line";
const UNREPRESENTABLE_PROVIDER_LINE: &str =
    "comment line number is not representable as an unsigned line index";
const INVERTED_COMMENT_RANGE: &str = "comment range ends before it starts";
const MISSING_PREVIOUS_TEXT: &str = "anchor source text is unavailable at the anchor head";
const MISSING_ANCHOR_RESOLUTION: &str =
    "the repository anchor pass returned fewer resolutions than the plan requested";
const DELETED_DURING_RELOCATION: &str = "draft comment deleted during anchor relocation";
const STALE_ANCHOR_PLAN: &str = "draft anchor changed after reconciliation was planned";
const MISSING_ANCHOR_SOURCE: &str = "anchor source text is unavailable at the requested revision";
const SUBMISSION_REQUIRES_DRAFTING: &str =
    "only a review draft in the drafting state can be submitted";
const SUBMISSION_TARGET_MISMATCH: &str =
    "submit request repository and number do not match the review draft's own pull request";
const UNREPRESENTABLE_STORED_PULL_REQUEST_NUMBER: &str =
    "stored pull request number is not representable as an unsigned index";
const SUBMISSION_RECEIPT_LOST: &str = "GitVane could not save what happened to this review. It may already be on the pull request, so look there before you send it again";
const SUBMISSION_ROLLBACK_FAILED: &str =
    "provider submission failed and the rollback to drafting also failed";
const SUBMISSION_TIMED_OUT: &str =
    "the provider did not answer the submission in time; check the change request before reopening";
const TOO_MANY_DRAFT_COMMENTS: &str = "review draft comment count exceeds the store ceiling";
const SUBMIT_REVIEW_PROVIDER_TIMEOUT: Duration = Duration::from_secs(120);
const RECONCILE_REQUIRES_UNCONFIRMED: &str =
    "only an unconfirmed review draft can be reconciled with the provider";
const RECONCILE_SUBMITTED_DETAIL: &str = "the provider holds the whole review";
const RECONCILE_RETURNED_DETAIL: &str = "the provider holds none of the review";
const RECONCILE_PARTIAL_DETAIL: &str =
    "the provider holds only part of the review; resolve it there or discard the draft";
const RECONCILE_STAGED_DETAIL: &str = "unpublished GitLab draft notes from this account remain on the change request; delete them there without publishing, then reconcile again";
const RECONCILE_UNDETERMINED_DETAIL: &str = "the provider cannot confirm what it holds, for example because the submission predates start-time tracking, the review head moved after submitting, or the provider clock or approvals were unreadable; check the change request, then confirm or discard the draft";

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
) -> Result<ReviewDraftDto, Error> {
    let revision = store::review_draft_revision(&draft, &comments)?;
    Ok(ReviewDraftDto {
        id: draft.id.as_str().to_string(),
        pull_request_id: draft.pull_request_id.as_str().to_string(),
        local_repository_id: draft.local_repository_id.as_str().to_string(),
        worktree_id: draft.worktree_id.map(|id| id.as_str().to_string()),
        base_oid: draft.base_oid.as_str().to_string(),
        head_oid: draft.head_oid.as_str().to_string(),
        state: draft.state,
        verdict: draft_verdict(draft.verdict),
        body: draft.body,
        updated_at: draft.updated_at,
        revision,
        comments: comments.into_iter().map(draft_comment_dto).collect(),
    })
}

fn invalid_line(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

pub async fn save_review_draft_impl(
    store: &store::SqlStore,
    draft: SaveReviewDraftRequest,
) -> Result<ReviewDraftDto, Error> {
    let comment_count = i64::try_from(draft.comments.len())
        .map_err(|_| Error::Validation { reason: TOO_MANY_DRAFT_COMMENTS.to_string() })?;
    if comment_count > store::MAX_DRAFT_COMMENTS_PER_DRAFT {
        return Err(Error::Validation {
            reason: format!(
                "{TOO_MANY_DRAFT_COMMENTS}: {comment_count} exceeds {}",
                store::MAX_DRAFT_COMMENTS_PER_DRAFT
            ),
        });
    }
    let record = store::ReviewDraftRecord {
        id: store::RecordId::parse(&draft.id)?,
        pull_request_id: store::RecordId::parse(&draft.pull_request_id)?,
        local_repository_id: store::RecordId::parse(&draft.local_repository_id)?,
        worktree_id: match &draft.worktree_id {
            Some(raw) => Some(store::RecordId::parse(raw)?),
            None => None,
        },
        base_oid: store::CommitOid::parse(&draft.base_oid)?,
        head_oid: store::CommitOid::parse(&draft.head_oid)?,
        // State is lifecycle-owned; save_metadata ignores this.
        state: store::OutboxState::Queued,
        verdict: store_verdict(draft.verdict),
        body: draft.body,
        updated_at: draft.updated_at,
    };
    let stored = store.find_review_draft(record.id.clone()).await?;
    if stored.is_some_and(|stored| stored.head_oid != record.head_oid) {
        return Err(head_moved());
    }
    let mut comments = Vec::with_capacity(draft.comments.len());
    for comment in draft.comments {
        u32::try_from(comment.line_start).map_err(|_| invalid_line(UNREPRESENTABLE_LINE_START))?;
        u32::try_from(comment.line_end).map_err(|_| invalid_line(UNREPRESENTABLE_LINE_END))?;
        comments.push(store::DraftCommentRecord {
            id: store::RecordId::parse(&comment.id)?,
            review_draft_id: store::RecordId::parse(&comment.review_draft_id)?,
            path: store::RepoRelativePath::parse(&comment.path)?,
            side: store_side_from_anchor(comment.side),
            line_start: comment.line_start,
            line_end: comment.line_end,
            context_hash: comment.context_hash,
            body: comment.body,
            anchor_head_oid: store::CommitOid::parse(&comment.anchor_head_oid)?,
            updated_at: comment.updated_at,
        });
    }
    let draft_id = record.id.clone();
    let revision = store.save_review_draft_for_revision(record, comments, draft.revision).await?;
    let persisted = store.find_review_draft(draft_id.clone()).await?.ok_or_else(|| {
        missing_record(
            REVIEW_DRAFTS.name(),
            format!("review draft {} not found after save", draft.id),
        )
    })?;
    let stored_comments = store.list_draft_comments(draft_id).await?;
    Ok(ReviewDraftDto { revision, ..review_draft_dto(persisted, stored_comments)? })
}

pub async fn load_review_draft_impl(
    store: &store::SqlStore,
    pull_request_id: &str,
) -> Result<Option<ReviewDraftDto>, Error> {
    let id = store::RecordId::parse(pull_request_id)?;
    let live = store
        .list_review_drafts_for_pull_request(id)
        .await?
        .into_iter()
        .filter(|draft| {
            matches!(
                draft.state,
                store::OutboxState::Queued
                    | store::OutboxState::Sending
                    | store::OutboxState::Uncertain
            )
        })
        .max_by_key(|draft| draft.updated_at);
    match live {
        Some(draft) => {
            let comments = store.list_draft_comments(draft.id.clone()).await?;
            review_draft_dto(draft, comments).map(Some)
        }
        None => Ok(None),
    }
}

pub async fn delete_draft_comment_impl(
    store: &store::SqlStore,
    comment_id: String,
) -> Result<bool, Error> {
    let id = store::RecordId::parse(&comment_id)?;
    store.delete_draft_comment(id).await
}

pub async fn discard_review_draft_impl(
    store: &store::SqlStore,
    review_draft_id: String,
    clock: &dyn Clock,
) -> Result<(), Error> {
    let id = store::RecordId::parse(&review_draft_id)?;
    store.discard_review_draft(id, clock.unix_seconds()?).await
}

pub async fn confirm_review_draft_submission_impl(
    store: &store::SqlStore,
    review_draft_id: String,
    clock: &dyn Clock,
) -> Result<(), Error> {
    let id = store::RecordId::parse(&review_draft_id)?;
    store.confirm_review_draft_submission(id, clock.unix_seconds()?).await
}

pub async fn reopen_unconfirmed_review_draft_impl(
    store: &store::SqlStore,
    review_draft_id: String,
    clock: &dyn Clock,
) -> Result<(), Error> {
    let id = store::RecordId::parse(&review_draft_id)?;
    store.reopen_unconfirmed_review_draft(id, clock.unix_seconds()?).await
}

// Binds the submit request to the draft's own stored pull
// request and provider account before any state transition or provider
// call, so a mismatch makes zero provider calls and the state is unchanged.
async fn ensure_submission_target_matches_draft(
    store: &store::SqlStore,
    provider: &impl ReviewDraftProvider,
    draft: &store::ReviewDraftRecord,
    request: &SubmitReviewDraftRequest,
) -> Result<(String, bool), Error> {
    let pull_request =
        store.find_pull_request(draft.pull_request_id.clone()).await?.ok_or_else(|| {
            missing_record(
                PULL_REQUEST_TABLE,
                format!("pull request {} not found", draft.pull_request_id),
            )
        })?;
    let provider_repository = store
        .find_provider_repository(pull_request.provider_repository_id.clone())
        .await?
        .ok_or_else(|| {
            missing_record(
                PROVIDER_REPOSITORY_TABLE,
                format!("provider repository {} not found", pull_request.provider_repository_id),
            )
        })?;
    let provider_account = store
        .find_provider_account(provider_repository.provider_account_id.clone())
        .await?
        .ok_or_else(|| {
            missing_record(
                PROVIDER_ACCOUNT_TABLE,
                format!("provider account {} not found", provider_repository.provider_account_id),
            )
        })?;
    let requested_identity =
        provider.connected_account_identity(&request.repository.connection_id).await?;
    let stored_number = u64::try_from(pull_request.number)
        .map_err(|_| invalid_line(UNREPRESENTABLE_STORED_PULL_REQUEST_NUMBER))?;
    let matches = stored_number == request.number
        && provider_repository.remote_repository_id == request.repository.remote_id
        && provider_account.provider_kind == requested_identity.provider_kind
        && provider_account.deployment == requested_identity.deployment
        && providers::transport::origin::InstanceOrigin::parse(&provider_account.origin)?
            == requested_identity.origin
        && provider_account.remote_account_id == requested_identity.remote_account_id;
    if !matches {
        return Err(Error::Validation {
            reason: format!("{SUBMISSION_TARGET_MISMATCH}: draft {}", draft.id),
        });
    }
    let gitlab = requested_identity.provider_kind == store::StoredProviderKind::GitLab;
    Ok((provider_repository.full_path, gitlab))
}

pub async fn submit_review_draft_impl(
    store: &store::SqlStore,
    provider: &impl ReviewDraftProvider,
    clock: &dyn Clock,
    request: SubmitReviewDraftRequest,
) -> Result<SubmitReviewDraftReceipt, Error> {
    submit_review_draft_within(store, provider, clock, request, SUBMIT_REVIEW_PROVIDER_TIMEOUT)
        .await
}

pub async fn submit_review_draft_within(
    store: &store::SqlStore,
    provider: &impl ReviewDraftProvider,
    clock: &dyn Clock,
    request: SubmitReviewDraftRequest,
    provider_timeout: Duration,
) -> Result<SubmitReviewDraftReceipt, Error> {
    submit_held_review_draft(store, provider, clock, request, None, &[], provider_timeout).await
}

pub async fn submit_review_draft_on_file(
    store: &store::SqlStore,
    provider: &impl ReviewDraftProvider,
    clock: &dyn Clock,
    request: SubmitReviewDraftRequest,
    on_file: &[String],
) -> Result<SubmitReviewDraftReceipt, Error> {
    let timeout = SUBMIT_REVIEW_PROVIDER_TIMEOUT;
    submit_held_review_draft(store, provider, clock, request, None, on_file, timeout).await
}

pub(crate) async fn submit_review_draft_at_revision(
    store: &store::SqlStore,
    provider: &impl ReviewDraftProvider,
    clock: &dyn Clock,
    request: SubmitReviewDraftRequest,
    revision: String,
    on_file: &[String],
) -> Result<SubmitReviewDraftReceipt, Error> {
    let timeout = SUBMIT_REVIEW_PROVIDER_TIMEOUT;
    let revision = Some(revision);
    submit_held_review_draft(store, provider, clock, request, revision, on_file, timeout).await
}

async fn submit_held_review_draft(
    store: &store::SqlStore,
    provider: &impl ReviewDraftProvider,
    clock: &dyn Clock,
    request: SubmitReviewDraftRequest,
    expected_revision: Option<String>,
    on_file: &[String],
    provider_timeout: Duration,
) -> Result<SubmitReviewDraftReceipt, Error> {
    let draft_id = store::RecordId::parse(&request.review_draft_id)?;
    let draft = store.find_review_draft(draft_id.clone()).await?.ok_or_else(|| {
        missing_record(
            REVIEW_DRAFTS.name(),
            format!("review draft {} not found", request.review_draft_id),
        )
    })?;
    let settling = request.clone();
    if draft.state != store::OutboxState::Queued {
        return Err(Error::Validation {
            reason: format!("{SUBMISSION_REQUIRES_DRAFTING}: draft {}", draft.id),
        });
    }
    let (current_path, gitlab) =
        ensure_submission_target_matches_draft(store, provider, &draft, &request).await?;
    let server_started_at = provider.server_clock_seconds(request.repository.clone()).await?;
    let (draft, stored_comments, _submission_guard) = store
        .begin_review_draft_submission(
            draft_id.clone(),
            draft.pull_request_id,
            clock.unix_seconds()?,
            server_started_at,
            expected_revision,
        )
        .await?;

    let approves_with_note =
        gitlab && !on_file.is_empty() && draft.verdict == store::ReviewDraftVerdict::Approved;
    let allowed = base_unfetched(store, &draft, &stored_comments)
        .await
        .and_then(|unfetched| {
            let undecided = match unfetched {
                true => REVIEW_DRAFT_BASE_UNFETCHED,
                false => REVIEW_DRAFT_STALE_UNDECIDED,
            };
            refuse_unchosen(&stored_comments, on_file, undecided)
        })
        .and_then(|()| match approves_with_note {
            true => Err(refused(REVIEW_DRAFT_APPROVAL_ON_FILE)),
            false => Ok(()),
        });
    let prepared = match allowed {
        Ok(()) => outgoing(store, &draft, stored_comments).await,
        Err(refusal) => Err(refusal),
    };
    let (body, comments) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            return_to_drafting(store, clock, draft_id, &error).await?;
            return Err(error);
        }
    };
    let verdict = provider_verdict(draft.verdict);

    let submission = tokio::time::timeout(
        provider_timeout,
        provider.submit_review(
            ProviderRepository { full_path: current_path, ..request.repository },
            ReviewSubmission {
                number: request.number,
                expected_head: draft.head_oid.as_str().to_string(),
                expected_base: Some(draft.base_oid.as_str().to_string()),
                verdict,
                body,
                comments,
            },
        ),
    )
    .await;

    let receipt = match submission {
        Ok(Ok(receipt)) => receipt,
        Err(elapsed) => ProviderReviewReceipt {
            confirmed: false,
            receipt_id: None,
            detail: format!("{SUBMISSION_TIMED_OUT}: {elapsed}"),
        },
        Ok(Err(err)) if refused_before_write(&err) => {
            return_to_drafting(store, clock, draft_id, &err).await?;
            return Err(err);
        }
        Ok(Err(err)) => {
            let receipt = ProviderReviewReceipt {
                confirmed: false,
                receipt_id: None,
                detail: err.to_string(),
            };
            land_provider_receipt(store, clock, draft_id, receipt).await?;
            return Err(err);
        }
    };
    let confirmed = receipt.confirmed;
    match land_provider_receipt(store, clock, draft_id, receipt.clone()).await {
        Ok(()) => Ok(SubmitReviewDraftReceipt {
            confirmed,
            receipt_id: receipt.receipt_id,
            detail: receipt.detail,
        }),
        Err(lost) => settle_lost_receipt(store, provider, clock, settling, receipt, lost).await,
    }
}

async fn settle_lost_receipt(
    store: &store::SqlStore,
    provider: &impl ReviewDraftProvider,
    clock: &dyn Clock,
    request: SubmitReviewDraftRequest,
    receipt: ProviderReviewReceipt,
    lost: Error,
) -> Result<SubmitReviewDraftReceipt, Error> {
    let draft_id = store::RecordId::parse(&request.review_draft_id)?;
    if land_provider_receipt(store, clock, draft_id, receipt.clone()).await.is_err() {
        return Err(lost);
    }
    let confirmed = receipt.confirmed
        || reconcile_review_draft_submission_impl(store, provider, clock, request).await?.status
            == ReviewDraftReconciliationStatus::Submitted;
    Ok(SubmitReviewDraftReceipt {
        confirmed,
        receipt_id: receipt.receipt_id,
        detail: receipt.detail,
    })
}

async fn return_to_drafting(
    store: &store::SqlStore,
    clock: &dyn Clock,
    draft_id: store::RecordId,
    cause: &Error,
) -> Result<(), Error> {
    let (from, to) = (store::OutboxState::Sending, store::OutboxState::Queued);
    store
        .transition_review_draft_state(draft_id, from, to, clock.unix_seconds()?)
        .await
        .map_err(|rollback_error| Error::Validation {
            reason: format!(
                "{SUBMISSION_ROLLBACK_FAILED}: submission_error={cause:?} rollback_error={rollback_error}"
            ),
        })
}

fn refuse_unchosen(
    stored: &[store::StoredDraftComment],
    on_file: &[String],
    undecided_reason: &str,
) -> Result<(), Error> {
    let stale =
        |comment: &&store::StoredDraftComment| comment.anchor_state == store::AnchorState::Stale;
    let chosen = |comment: &store::StoredDraftComment| {
        on_file.iter().any(|id| id == comment.comment.id.as_str())
    };
    if on_file.len() != stored.iter().filter(stale).filter(|comment| chosen(comment)).count() {
        return Err(refused(UNKNOWN_FILE_COMMENT));
    }
    let undecided: Vec<String> = stored
        .iter()
        .filter(stale)
        .filter(|comment| !chosen(comment))
        .map(|stored| {
            let (path, line) = (stored.comment.path.as_str(), stored.comment.line_end);
            format!("{path}:{line} ({})", stored.comment.id.as_str())
        })
        .collect();
    match undecided.is_empty() {
        true => Ok(()),
        false => Err(Error::Validation {
            reason: format!("{undecided_reason}: {}", undecided.join(", ")),
        }),
    }
}

async fn outgoing(
    store: &store::SqlStore,
    draft: &store::ReviewDraftRecord,
    stored: Vec<store::StoredDraftComment>,
) -> Result<(String, Vec<providers::contract::dto::DraftComment>), Error> {
    let (filed, inline): (Vec<_>, Vec<_>) =
        stored.into_iter().partition(|stored| stored.anchor_state == store::AnchorState::Stale);
    let mut sections = Vec::from_iter((!draft.body.is_empty()).then(|| draft.body.clone()));
    if !filed.is_empty() {
        let workdir = draft_workdir(store, draft).await?;
        sections.extend(file_notes(&workdir, draft.base_oid.as_str(), &filed)?);
    }
    Ok((sections.join("\n\n"), provider_comments(inline)?))
}

fn refused_before_write(error: &Error) -> bool {
    match error {
        Error::Dispatch { phase: DispatchPhase::PreSend, .. } => true,
        Error::Dispatch { source, .. } => definite_post_send_refusal(source),
        Error::Validation { .. }
        | Error::ProviderAccountNotConnected
        | Error::ReviewHeadChanged { .. }
        | Error::Authentication { .. }
        | Error::OAuthSessionUnavailable
        | Error::ProviderAccountMismatch { .. }
        | Error::ProviderRepositoryNotAdmitted { .. }
        | Error::ProviderRepositoryIdentityChanged { .. } => true,
        other => definite_post_send_refusal(other),
    }
}

fn outcome(
    status: ReviewDraftReconciliationStatus,
    posted: usize,
    expected: usize,
    detail: String,
) -> Result<ReconcileReviewDraftSubmissionOutcome, Error> {
    Ok(ReconcileReviewDraftSubmissionOutcome {
        status,
        posted: presence_count(posted)?,
        expected: presence_count(expected)?,
        detail,
    })
}

fn provider_comments(
    stored_comments: Vec<store::StoredDraftComment>,
) -> Result<Vec<providers::contract::dto::DraftComment>, Error> {
    stored_comments
        .into_iter()
        .map(|stored| -> Result<_, Error> {
            let line_start = u64::try_from(stored.comment.line_start)
                .map_err(|_| invalid_line(UNREPRESENTABLE_PROVIDER_LINE))?;
            let line_end = u64::try_from(stored.comment.line_end)
                .map_err(|_| invalid_line(UNREPRESENTABLE_PROVIDER_LINE))?;
            if line_end < line_start {
                return Err(invalid_line(INVERTED_COMMENT_RANGE));
            }
            Ok(providers::contract::dto::DraftComment {
                path: stored.comment.path.as_str().to_string(),
                side: provider_side(stored.comment.side),
                start_line: (line_start < line_end).then_some(line_start),
                line: line_end,
                body: stored.comment.body,
            })
        })
        .collect()
}

fn presence_count(count: usize) -> Result<u32, Error> {
    u32::try_from(count).map_err(|_| invalid_line(TOO_MANY_DRAFT_COMMENTS))
}

pub async fn reconcile_review_draft_submission_impl(
    store: &store::SqlStore,
    provider: &impl ReviewDraftProvider,
    clock: &dyn Clock,
    request: SubmitReviewDraftRequest,
) -> Result<ReconcileReviewDraftSubmissionOutcome, Error> {
    let draft_id = store::RecordId::parse(&request.review_draft_id)?;
    let draft = store.find_review_draft(draft_id.clone()).await?.ok_or_else(|| {
        missing_record(
            REVIEW_DRAFTS.name(),
            format!("review draft {} not found", request.review_draft_id),
        )
    })?;
    if draft.state != store::OutboxState::Uncertain {
        return Err(Error::Validation {
            reason: format!("{RECONCILE_REQUIRES_UNCONFIRMED}: draft {}", draft.id),
        });
    }
    ensure_submission_target_matches_draft(store, provider, &draft, &request).await?;
    let stored_comments = store.list_draft_comments(draft_id.clone()).await?;
    let filed_any =
        stored_comments.iter().any(|stored| stored.anchor_state == store::AnchorState::Stale);
    let sent_inline = match filed_any {
        true => Some(provider_comments(stored_comments.clone())?),
        false => None,
    };
    let (body, comments) = outgoing(store, &draft, stored_comments).await?;
    let server_started_at = store.find_review_draft_submission_started_at(draft_id.clone()).await?;
    let mut presence = provider
        .reconcile_review(
            request.repository.clone(),
            ReviewSubmission {
                number: request.number,
                expected_head: draft.head_oid.as_str().to_string(),
                expected_base: Some(draft.base_oid.as_str().to_string()),
                verdict: provider_verdict(draft.verdict),
                body,
                comments,
            },
            server_started_at,
        )
        .await?;
    if matches!(presence, ReviewPresence::NotPosted { .. })
        && let Some(comments) = sent_inline
    {
        let inline = provider
            .reconcile_review(
                request.repository,
                ReviewSubmission {
                    number: request.number,
                    expected_head: draft.head_oid.as_str().to_string(),
                    expected_base: Some(draft.base_oid.as_str().to_string()),
                    verdict: provider_verdict(draft.verdict),
                    body: draft.body.clone(),
                    comments,
                },
                server_started_at,
            )
            .await?;
        if !matches!(inline, ReviewPresence::NotPosted { .. }) {
            presence = inline;
        }
    }
    match presence {
        ReviewPresence::Posted { expected } => {
            store.confirm_review_draft_submission(draft_id, clock.unix_seconds()?).await?;
            outcome(
                ReviewDraftReconciliationStatus::Submitted,
                expected,
                expected,
                RECONCILE_SUBMITTED_DETAIL.to_owned(),
            )
        }
        ReviewPresence::NotPosted { expected } => {
            store.reopen_unconfirmed_review_draft(draft_id, clock.unix_seconds()?).await?;
            outcome(
                ReviewDraftReconciliationStatus::ReturnedToDraft,
                0,
                expected,
                RECONCILE_RETURNED_DETAIL.to_owned(),
            )
        }
        ReviewPresence::Partial { posted, expected } => outcome(
            ReviewDraftReconciliationStatus::Partial,
            posted,
            expected,
            RECONCILE_PARTIAL_DETAIL.to_owned(),
        ),
        ReviewPresence::Staged { staged, expected } => outcome(
            ReviewDraftReconciliationStatus::Staged,
            0,
            expected,
            format!("{staged} {RECONCILE_STAGED_DETAIL}"),
        ),
        ReviewPresence::Undetermined { expected } => outcome(
            ReviewDraftReconciliationStatus::Undetermined,
            0,
            expected,
            RECONCILE_UNDETERMINED_DETAIL.to_owned(),
        ),
    }
}

async fn land_provider_receipt(
    store: &store::SqlStore,
    clock: &dyn Clock,
    draft_id: store::RecordId,
    receipt: ProviderReviewReceipt,
) -> Result<(), Error> {
    // An unconfirmed write may or may not have landed on
    // the provider, so it lands in a terminal state that autosave
    // cannot revive into a re-submittable Drafting row.
    let landed =
        if receipt.confirmed { store::OutboxState::Sent } else { store::OutboxState::Uncertain };
    store
        .transition_review_draft_state(
            draft_id,
            store::OutboxState::Sending,
            landed,
            clock.unix_seconds()?,
        )
        .await
        .map_err(|store_error| {
            tracing::warn!(%store_error, "{SUBMISSION_RECEIPT_LOST}");
            Error::Validation { reason: SUBMISSION_RECEIPT_LOST.to_owned() }
        })
}

#[derive(Clone)]
pub struct StaleAnchorRequest {
    pub path: String,
    pub side: shared_types::DiffSide,
    pub line_start: u32,
    pub line_end: u32,
    pub previous_oid: String,
}

#[derive(Clone)]
pub enum PlannedAnchor {
    Fresh(store::RecordId),
    Stale { comment: Box<store::StoredDraftComment>, request: StaleAnchorRequest },
}

#[derive(Clone)]
pub struct AnchorReconciliationPlan {
    draft: store::ReviewDraftRecord,
    anchors: Vec<PlannedAnchor>,
    base_tip: Option<String>,
    commented_base: String,
    base_oid: String,
}

#[derive(Clone, serde::Serialize)]
pub struct ValidatedAnchorResolutions {
    resolutions: Vec<shared_types::AnchorResolution>,
}

impl AnchorReconciliationPlan {
    pub fn commented_on(&mut self, base: Option<String>) {
        if let Some(base) = base {
            self.commented_base = base;
        }
    }

    pub fn base_oid(&self) -> &str {
        &self.base_oid
    }

    pub fn head_oid(&self) -> &str {
        self.draft.head_oid.as_str()
    }

    pub fn stale_requests(&self) -> Vec<StaleAnchorRequest> {
        self.anchors
            .iter()
            .filter_map(|planned| match planned {
                PlannedAnchor::Stale { request, .. } => Some(request.clone()),
                PlannedAnchor::Fresh(_) => None,
            })
            .collect()
    }

    fn unplaced_reason(&self, workdir: &str) -> Result<Option<String>, Error> {
        let mut gone = false;
        let mut removed = false;
        for request in self.stale_requests() {
            if !holds_commit(workdir, &request.previous_oid)? {
                gone = true;
            } else if request.side == shared_types::DiffSide::Old {
                removed = true;
            }
        }
        let unfetched = match &self.base_tip {
            Some(tip) if removed => !holds_commit(workdir, tip)?,
            _ => false,
        };
        let reasons: Vec<&str> = [
            gone.then_some(REVIEW_DRAFT_COMMIT_GONE),
            unfetched.then_some(REVIEW_DRAFT_BASE_UNFETCHED),
        ]
        .into_iter()
        .flatten()
        .collect();
        Ok((!reasons.is_empty()).then(|| reasons.join(". ")))
    }

    fn place(&mut self, workdir: &str) -> Result<(), Error> {
        if self.stale_requests().is_empty() {
            return Ok(());
        }
        let history = CommentedHistory::open(workdir)?;
        let head = self.draft.head_oid.as_str();
        let tip = match &self.base_tip {
            Some(tip) if history.source.commit_time(tip)?.is_some() => Some(tip),
            _ => None,
        };
        let held = tip.unwrap_or(&self.commented_base);
        let next_base = history.shared_base(held, head)?;
        for planned in std::mem::take(&mut self.anchors) {
            match planned {
                PlannedAnchor::Stale { request, .. } if !history.holds(&request)? => {}
                PlannedAnchor::Stale { comment, mut request }
                    if request.side == shared_types::DiffSide::Old =>
                {
                    let found = match tip.and(next_base.as_ref()) {
                        Some(_) => history.old_revision(
                            &self.commented_base,
                            &request,
                            &comment.comment.context_hash,
                        )?,
                        None => None,
                    };
                    if let Some(revision) = found {
                        request.previous_oid = revision;
                        self.anchors.push(PlannedAnchor::Stale { comment, request });
                    }
                }
                other => self.anchors.push(other),
            }
        }
        if let Some(next_base) = next_base {
            self.base_oid = next_base;
        }
        Ok(())
    }
}

struct CommentedHistory {
    repository: git_engine::StackRepository,
    source: git_engine::RevisionBlobSource,
}

impl CommentedHistory {
    fn open(workdir: &str) -> Result<Self, Error> {
        Ok(Self {
            repository: git_engine::StackRepository::open(
                workdir,
                git_engine::STACK_ANCESTRY_MAX_COMMITS,
            )?,
            source: git_engine::RevisionBlobSource::open(workdir)?,
        })
    }

    fn holds(&self, request: &StaleAnchorRequest) -> Result<bool, Error> {
        if self.source.commit_time(&request.previous_oid)?.is_none() {
            return Ok(false);
        }
        let previous = self.source.revision(&request.previous_oid)?;
        Ok(previous.read_blob_text(&request.path)?.is_some())
    }

    fn shared_base(&self, one: &str, other: &str) -> Result<Option<String>, Error> {
        for oid in [one, other] {
            if self.source.commit_time(oid)?.is_none() {
                return Ok(None);
            }
        }
        self.repository.merge_base(one, other)
    }

    fn quoted(
        &self,
        recorded_base: &str,
        request: &StaleAnchorRequest,
        context_hash: &str,
    ) -> Result<Option<String>, Error> {
        if !self.holds(request)? {
            return Ok(None);
        }
        let revision = match request.side {
            shared_types::DiffSide::Old => {
                self.old_revision(recorded_base, request, context_hash)?
            }
            shared_types::DiffSide::New => Some(request.previous_oid.clone()),
        };
        let Some(revision) = revision else {
            return Ok(None);
        };
        let first = usize::try_from(request.line_start)
            .map_err(|_| invalid_line(UNREPRESENTABLE_LINE_START))?;
        let last = usize::try_from(request.line_end)
            .map_err(|_| invalid_line(UNREPRESENTABLE_LINE_END))?;
        let text = self.source.revision(&revision)?.read_blob_text(&request.path)?;
        Ok(text.map(|text| {
            let lines = text.lines().take(last).skip(first.saturating_sub(1));
            lines.map(|line| format!("{FILE_NOTE_INDENT}{line}")).collect::<Vec<_>>().join("\n")
        }))
    }

    fn old_revision(
        &self,
        recorded_base: &str,
        request: &StaleAnchorRequest,
        context_hash: &str,
    ) -> Result<Option<String>, Error> {
        let merge_base = self.shared_base(recorded_base, &request.previous_oid)?;
        let last = usize::try_from(request.line_end)
            .map_err(|_| invalid_line(UNREPRESENTABLE_LINE_END))?;
        for revision in merge_base.iter().map(String::as_str).chain([recorded_base]) {
            if self.source.commit_time(revision)?.is_none() {
                continue;
            }
            let Some(text) = self.source.revision(revision)?.read_blob_text(&request.path)? else {
                continue;
            };
            if text.lines().count() < last {
                continue;
            }
            let anchor = git_engine::build_anchor(
                &git_engine::AnchorRequest {
                    file_path: &request.path,
                    side: request.side,
                    line_start: request.line_start,
                    line_end: request.line_end,
                    base_oid: revision,
                    head_oid: &request.previous_oid,
                },
                &git_engine::RevisionText::from_text(&text)?,
            )?;
            if anchor.context_hash == context_hash {
                return Ok(Some(revision.to_owned()));
            }
        }
        Ok(None)
    }
}

pub async fn plan_review_draft_anchors(
    store: &store::SqlStore,
    review_draft_id: String,
) -> Result<AnchorReconciliationPlan, Error> {
    let draft_id = store::RecordId::parse(&review_draft_id)?;
    let draft = store.find_review_draft(draft_id.clone()).await?.ok_or_else(|| {
        missing_record(REVIEW_DRAFTS.name(), format!("review draft {review_draft_id} not found"))
    })?;
    let stored_comments = store.list_draft_comments(draft_id).await?;

    let mut anchors = Vec::with_capacity(stored_comments.len());
    for stored in stored_comments {
        if stored.anchor_state == store::AnchorState::Fresh {
            anchors.push(PlannedAnchor::Fresh(stored.comment.id));
            continue;
        }
        anchors.push(PlannedAnchor::Stale {
            comment: Box::new(stored.clone()),
            request: StaleAnchorRequest {
                path: stored.comment.path.as_str().to_string(),
                side: anchor_side(stored.comment.side),
                line_start: u32::try_from(stored.comment.line_start)
                    .map_err(|_| invalid_line(UNREPRESENTABLE_LINE_START))?,
                line_end: u32::try_from(stored.comment.line_end)
                    .map_err(|_| invalid_line(UNREPRESENTABLE_LINE_END))?,
                previous_oid: stored.comment.anchor_head_oid.as_str().to_string(),
            },
        });
    }
    let pull_request = store.find_pull_request(draft.pull_request_id.clone()).await?;
    let base_tip = pull_request
        .filter(|record| record.head_oid == draft.head_oid)
        .and_then(|record| record.base_oid);
    let base_tip = base_tip.map(|oid| oid.as_str().to_owned());
    let base_oid = draft.base_oid.as_str().to_owned();
    let commented_base = base_oid.clone();
    Ok(AnchorReconciliationPlan { draft, anchors, base_tip, commented_base, base_oid })
}

pub async fn apply_review_draft_anchors(
    store: &store::SqlStore,
    plan: AnchorReconciliationPlan,
    validated: ValidatedAnchorResolutions,
    clock: &dyn Clock,
) -> Result<ReconcileReviewDraftAnchorsResponse, Error> {
    ensure_review_draft_anchor_plan_current(store, &plan).await?;
    let resolutions = validated.resolutions;
    let expected_draft = plan.draft;
    let mut resolved = resolutions.into_iter();
    let mut relocated_at = None;
    let mut outcomes = Vec::with_capacity(plan.anchors.len());
    for planned in plan.anchors {
        let (stored_comment, resolution) = match planned {
            PlannedAnchor::Fresh(comment_id) => {
                outcomes.push(DraftCommentAnchorOutcome::Unchanged {
                    comment_id: comment_id.as_str().to_string(),
                });
                continue;
            }
            PlannedAnchor::Stale { comment, .. } => {
                let resolution = resolved.next().ok_or_else(|| Error::Validation {
                    reason: MISSING_ANCHOR_RESOLUTION.to_string(),
                })?;
                (*comment, resolution)
            }
        };
        let comment_id = stored_comment.comment.id.as_str().to_string();
        let (anchor, line_shift) = match resolution {
            shared_types::AnchorResolution::Exact { anchor } => (anchor, None),
            shared_types::AnchorResolution::Relocated { anchor, line_shift, .. } => {
                (anchor, Some(line_shift))
            }
            shared_types::AnchorResolution::Orphaned { previous, reason, snippet } => {
                outcomes.push(DraftCommentAnchorOutcome::Orphaned {
                    comment_id,
                    previous,
                    reason,
                    snippet,
                });
                continue;
            }
        };
        let relocated_at = match relocated_at {
            Some(timestamp) => timestamp,
            None => {
                let timestamp = clock.unix_seconds()?;
                relocated_at = Some(timestamp);
                timestamp
            }
        };
        let relocated_start =
            i32::try_from(anchor.line_start).map_err(|_| invalid_line(RELOCATED_LINE_START))?;
        let relocated_end =
            i32::try_from(anchor.line_end).map_err(|_| invalid_line(RELOCATED_LINE_END))?;
        let anchor_head_oid = expected_draft.head_oid.clone();
        let placement = store::CommentPlacement {
            line_start: relocated_start,
            line_end: relocated_end,
            anchor_head_oid,
            context_hash: anchor.context_hash,
            updated_at: relocated_at,
        };
        let updated = store
            .relocate_draft_comment_if_current(
                expected_draft.clone(),
                stored_comment.clone(),
                placement,
            )
            .await?;
        if !updated {
            let current_comments = store.list_draft_comments(expected_draft.id.clone()).await?;
            if !current_comments
                .iter()
                .any(|current| current.comment.id == stored_comment.comment.id)
            {
                return Err(missing_record(
                    DRAFT_COMMENTS.name(),
                    format!("{DELETED_DURING_RELOCATION}: {comment_id}"),
                ));
            }
            return Err(Error::Validation { reason: format!("{STALE_ANCHOR_PLAN}: {comment_id}") });
        }
        outcomes.push(match line_shift {
            Some(line_shift) => DraftCommentAnchorOutcome::Relocated {
                comment_id,
                line_start: relocated_start,
                line_end: relocated_end,
                line_shift,
            },
            None => DraftCommentAnchorOutcome::Unchanged { comment_id },
        });
    }
    Ok(ReconcileReviewDraftAnchorsResponse { outcomes })
}

pub async fn ensure_review_draft_anchor_plan_current(
    store: &store::SqlStore,
    plan: &AnchorReconciliationPlan,
) -> Result<(), Error> {
    let current_draft = store.find_review_draft(plan.draft.id.clone()).await?.ok_or_else(|| {
        missing_record(REVIEW_DRAFTS.name(), format!("review draft {} not found", plan.draft.id))
    })?;
    if current_draft != plan.draft {
        return Err(Error::Validation { reason: STALE_ANCHOR_PLAN.to_string() });
    }
    let current_comments = store.list_draft_comments(plan.draft.id.clone()).await?;
    for planned in &plan.anchors {
        if let PlannedAnchor::Stale { comment, .. } = planned {
            let current = current_comments
                .iter()
                .find(|current| current.comment.id == comment.comment.id)
                .ok_or_else(|| {
                    missing_record(
                        DRAFT_COMMENTS.name(),
                        format!("{DELETED_DURING_RELOCATION}: {}", comment.comment.id),
                    )
                })?;
            if current != comment.as_ref() {
                return Err(Error::Validation {
                    reason: format!("{STALE_ANCHOR_PLAN}: {}", comment.comment.id),
                });
            }
        }
    }
    Ok(())
}

pub fn validate_review_draft_anchor_resolutions(
    workdir: &str,
    base_oid: &str,
    head_oid: &str,
    requests: Vec<StaleAnchorRequest>,
    resolutions: Vec<shared_types::AnchorResolution>,
) -> Result<ValidatedAnchorResolutions, Error> {
    let expected_resolutions = resolve_review_draft_anchors(
        workdir.to_string(),
        base_oid.to_string(),
        head_oid.to_string(),
        requests,
    )?;
    if resolutions != expected_resolutions {
        return Err(Error::ReviewAnchor { reason: ReviewAnchorRejection::ResolutionMismatch });
    }
    for resolution in &resolutions {
        require_in_target_diff(workdir, base_oid, head_oid, resolution)?;
    }
    Ok(ValidatedAnchorResolutions { resolutions })
}

fn require_in_target_diff(
    workdir: &str,
    base_oid: &str,
    head_oid: &str,
    resolution: &shared_types::AnchorResolution,
) -> Result<(), Error> {
    if let shared_types::AnchorResolution::Relocated { anchor, .. }
    | shared_types::AnchorResolution::Exact { anchor } = resolution
    {
        let target_diff = git_engine::checked_review_file_diff(
            workdir,
            base_oid,
            head_oid,
            &anchor.file_path,
            None,
            git_engine::ReviewDiffContent::Committed,
            &|| Ok(()),
        )?;
        let line_count = target_diff
            .and_then(|diff| diff.context)
            .map(|context| match anchor.side {
                shared_types::DiffSide::Old => context.old_line_count,
                shared_types::DiffSide::New => context.new_line_count,
            })
            .ok_or(Error::ReviewAnchor {
                reason: ReviewAnchorRejection::RelocatedLineOutsideTargetDiff,
            })?;
        if anchor.line_start == 0
            || anchor.line_start > anchor.line_end
            || anchor.line_end > line_count
        {
            return Err(Error::ReviewAnchor {
                reason: ReviewAnchorRejection::RelocatedLineOutsideTargetDiff,
            });
        }
        if anchor.side == shared_types::DiffSide::Old {
            let source = git_engine::RevisionBlobSource::open(workdir)?;
            let reader = source.revision(base_oid)?;
            let text = reader.read_blob_text(&anchor.file_path)?.ok_or(Error::ReviewAnchor {
                reason: ReviewAnchorRejection::RelocatedLineOutsideTargetDiff,
            })?;
            let revision = git_engine::RevisionText::from_text(&text)?;
            let base_anchor = git_engine::build_anchor(
                &git_engine::AnchorRequest {
                    file_path: &anchor.file_path,
                    side: anchor.side,
                    line_start: anchor.line_start,
                    line_end: anchor.line_end,
                    base_oid,
                    head_oid,
                },
                &revision,
            )?;
            if base_anchor.target_hash != anchor.target_hash
                || base_anchor.context_hash != anchor.context_hash
            {
                return Err(Error::ReviewAnchor {
                    reason: ReviewAnchorRejection::RelocatedLineOutsideTargetDiff,
                });
            }
        }
    }
    Ok(())
}

pub fn resolve_planned_review_draft_anchors(
    workdir: &str,
    plan: &mut AnchorReconciliationPlan,
) -> Result<ValidatedAnchorResolutions, Error> {
    plan.place(workdir)?;
    let base_oid = plan.base_oid().to_owned();
    let head_oid = plan.head_oid().to_owned();
    let mut resolutions = Vec::with_capacity(plan.anchors.len());
    for planned in std::mem::take(&mut plan.anchors) {
        let PlannedAnchor::Stale { request, .. } = &planned else {
            plan.anchors.push(planned);
            continue;
        };
        match resolve_in_target_diff(workdir, &base_oid, &head_oid, request) {
            Ok(resolution) => {
                resolutions.push(resolution);
                plan.anchors.push(planned);
            }
            Err(
                Error::ReviewAnchor { .. }
                | Error::Validation { .. }
                | Error::RevisionNotFound { .. }
                | Error::Git { .. },
            ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(ValidatedAnchorResolutions { resolutions })
}

fn resolve_in_target_diff(
    workdir: &str,
    base_oid: &str,
    head_oid: &str,
    request: &StaleAnchorRequest,
) -> Result<shared_types::AnchorResolution, Error> {
    let resolution = resolve_review_draft_anchors(
        workdir.to_owned(),
        base_oid.to_owned(),
        head_oid.to_owned(),
        vec![request.clone()],
    )?
    .pop()
    .ok_or_else(|| refused(MISSING_ANCHOR_RESOLUTION))?;
    require_in_target_diff(workdir, base_oid, head_oid, &resolution)?;
    Ok(resolution)
}

pub async fn follow_recorded_head(
    store: &store::SqlStore,
    clock: &dyn Clock,
    review_draft_id: &str,
) -> Result<Option<String>, Error> {
    let id = store::RecordId::parse(review_draft_id)?;
    let Some(draft) = store.find_review_draft(id).await? else {
        return Err(missing_record(REVIEW_DRAFTS.name(), review_draft_id.to_owned()));
    };
    let record =
        store.find_pull_request(draft.pull_request_id.clone()).await?.ok_or_else(|| {
            missing_record(PULL_REQUEST_TABLE, draft.pull_request_id.as_str().to_owned())
        })?;
    if draft.state != store::OutboxState::Queued {
        return Ok(None);
    }
    if record.head_oid != draft.head_oid {
        let observed_at = clock.unix_seconds()?;
        store
            .advance_pull_request_head(
                draft.pull_request_id.clone(),
                record.head_oid.clone(),
                observed_at,
            )
            .await?;
    }
    let Some(base) = record.base_oid.filter(|base| *base != draft.base_oid) else {
        return Ok(None);
    };
    let workdir = draft_workdir(store, &draft).await?;
    let (before, after) = (draft.base_oid.as_str().to_owned(), base.as_str().to_owned());
    let head = record.head_oid.as_str().to_owned();
    let moved =
        run_blocking(SETTLE_OPERATION, move || merge_base_moved(&workdir, &before, &after, &head))
            .await?;
    store.follow_review_draft_base(draft.id, base, moved, clock.unix_seconds()?).await?;
    Ok(Some(draft.base_oid.as_str().to_owned()))
}

fn merge_base_moved(workdir: &str, before: &str, after: &str, head: &str) -> Result<bool, Error> {
    let history = CommentedHistory::open(workdir)?;
    let shared = history.shared_base(before, head)?;
    Ok(shared.is_none() || shared != history.shared_base(after, head)?)
}

async fn draft_workdir(
    store: &store::SqlStore,
    draft: &store::ReviewDraftRecord,
) -> Result<String, Error> {
    let repository =
        store.find_repository(draft.local_repository_id.clone()).await?.ok_or_else(|| {
            missing_record(REVIEW_DRAFTS.name(), REVIEW_DRAFT_CHECKOUT_MISSING.to_owned())
        })?;
    Ok(repository.canonical_git_dir.as_str().to_owned())
}

fn holds_commit(workdir: &str, oid: &str) -> Result<bool, Error> {
    Ok(git_engine::RevisionBlobSource::open(workdir)?.commit_time(oid)?.is_some())
}

fn stale_on_removed_line(stored: &store::StoredDraftComment) -> bool {
    stored.anchor_state == store::AnchorState::Stale
        && stored.comment.side == store::DiffSide::Original
}

async fn base_unfetched(
    store: &store::SqlStore,
    draft: &store::ReviewDraftRecord,
    stored: &[store::StoredDraftComment],
) -> Result<bool, Error> {
    if !stored.iter().any(stale_on_removed_line) {
        return Ok(false);
    }
    let workdir = draft_workdir(store, draft).await?;
    Ok(!holds_commit(&workdir, draft.base_oid.as_str())?)
}

pub async fn settle_review_draft(
    store: &store::SqlStore,
    clock: &dyn Clock,
    workdir: &str,
    pull_request_id: &str,
    shown_head: Option<&str>,
) -> Result<(), Error> {
    let live = load_review_draft_impl(store, pull_request_id).await?;
    let Some(draft) = live.filter(|draft| draft.state == store::OutboxState::Queued) else {
        return Ok(());
    };
    let id = store::RecordId::parse(pull_request_id)?;
    let record = store.find_pull_request(id).await?;
    let followed = record.is_some_and(|record| {
        let recorded = record.head_oid.as_str();
        recorded == draft.head_oid || shown_head == Some(recorded)
    });
    let commented_base = match followed {
        true => follow_recorded_head(store, clock, &draft.id).await?,
        false => None,
    };
    let mut plan = plan_review_draft_anchors(store, draft.id).await?;
    if plan.stale_requests().is_empty() {
        return Ok(());
    }
    plan.commented_on(commented_base);
    let workdir = workdir.to_owned();
    let (plan, validated, unplaced) = run_blocking(SETTLE_OPERATION, move || {
        let unplaced = plan.unplaced_reason(&workdir)?;
        let validated = resolve_planned_review_draft_anchors(&workdir, &mut plan)?;
        Ok((plan, validated, unplaced))
    })
    .await?;
    match apply_review_draft_anchors(store, plan, validated, clock).await {
        Err(Error::Validation { reason }) if reason.starts_with(STALE_ANCHOR_PLAN) => Ok(()),
        Err(error) => Err(error),
        Ok(_) => match unplaced {
            Some(reason) => Err(Error::Validation { reason }),
            None => Ok(()),
        },
    }
}

fn file_notes(
    workdir: &str,
    recorded_base: &str,
    filed: &[store::StoredDraftComment],
) -> Result<Vec<String>, Error> {
    let history = CommentedHistory::open(workdir)?;
    let mut notes = Vec::with_capacity(filed.len());
    for stored in filed {
        let comment = &stored.comment;
        let path = comment.path.as_str();
        let request = StaleAnchorRequest {
            path: path.to_owned(),
            side: anchor_side(comment.side),
            line_start: u32::try_from(comment.line_start)
                .map_err(|_| invalid_line(UNREPRESENTABLE_LINE_START))?,
            line_end: u32::try_from(comment.line_end)
                .map_err(|_| invalid_line(UNREPRESENTABLE_LINE_END))?,
            previous_oid: comment.anchor_head_oid.as_str().to_owned(),
        };
        let quoted = history.quoted(recorded_base, &request, &comment.context_hash)?;
        let quoted = match &quoted {
            Some(lines) => lines.as_str(),
            None => FILE_NOTE_UNQUOTABLE,
        };
        notes.push(format!("**`{path}`** {FILE_NOTE_HEADING}:\n\n{quoted}\n\n{}", comment.body));
    }
    Ok(notes)
}

pub fn resolve_review_draft_anchors(
    workdir: String,
    base_oid: String,
    head_oid: String,
    requests: Vec<StaleAnchorRequest>,
) -> Result<Vec<shared_types::AnchorResolution>, Error> {
    let source = git_engine::RevisionBlobSource::open(&workdir)?;
    let mut resolved = Vec::with_capacity(requests.len());
    for request in &requests {
        let previous = source.revision(&request.previous_oid)?;
        let previous_source = previous.read_blob_text(&request.path)?.ok_or_else(|| {
            Error::Validation { reason: format!("{MISSING_PREVIOUS_TEXT}: {}", request.path) }
        })?;
        let next_oid = match request.side {
            shared_types::DiffSide::Old => &base_oid,
            shared_types::DiffSide::New => &head_oid,
        };
        let previous_text = git_engine::RevisionText::from_text(&previous_source)?;
        let next_text = source
            .revision(next_oid)?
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
                head_oid: &request.previous_oid,
            },
            &previous_text,
        )?;
        let transition = shared_types::HeadTransition {
            previous_base_oid: base_oid.clone(),
            previous_head_oid: request.previous_oid.clone(),
            next_base_oid: base_oid.clone(),
            next_head_oid: head_oid.clone(),
            renames: Vec::new(),
        };
        resolved.push(git_engine::carry_anchor(&git_engine::AnchorReconciliationRequest {
            anchor: &anchor,
            transition: &transition,
            previous: &previous_text,
            next: next_text.as_ref(),
        })?);
    }
    Ok(resolved)
}

pub fn compute_anchor_context_hash_in_repository(
    request: &AnchorContextHashRequest,
) -> Result<String, Error> {
    let workdir = request.repo_path.clone();
    let file_path = request.file_path.clone();
    let side = request.side;
    let line_start = request.line_start.get();
    let line_end = request.line_end.get();
    let base_oid = request.base_oid.clone();
    let head_oid = request.head_oid.clone();
    let revision_oid = anchor_revision_oid(request);
    let source = git_engine::RevisionBlobSource::open(&workdir)?;
    let reader = source.revision(&revision_oid)?;
    let blob_text = reader.read_blob_text(&file_path)?.ok_or_else(|| Error::Validation {
        reason: format!("{MISSING_ANCHOR_SOURCE}: {file_path}"),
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
}
