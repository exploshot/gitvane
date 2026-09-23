use std::future::Future;
use std::pin::Pin;

use providers::contract::{
    sync::{
        PullRequestReviewDecision as ProviderReviewDecision,
        PullRequestReviewer as ProviderReviewer, PullRequestReviewerKind as ProviderReviewerKind,
        PullRequestReviewerState as ProviderReviewerState, PullRequestSyncCursor,
        PullRequestSyncItem, PullRequestSyncPage, PullRequestSyncState,
    },
    time::Clock,
};
use shared_errors::{Error, Result};
use store::{
    CommitOid, PullRequestObservation, PullRequestPage,
    PullRequestReviewDecision as StoreReviewDecision, PullRequestReviewer as StoreReviewer,
    PullRequestReviewerKind as StoreReviewerKind, PullRequestReviewerState as StoreReviewerState,
    PullRequestState, PullRequestSyncFailure, PullRequestSyncScope,
    PullRequestSyncState as StoreSyncState, SqlStore, PULL_REQUEST_SYNC_STATE_TABLE,
};

pub const MAX_SYNC_PAGE_COUNT: usize = 500;
const PULL_REQUEST_SYNC_FAIL_OPERATION: &str = "fail_pull_request_refresh";
const PR_NUMBER_OUT_OF_RANGE: &str = "pull request number must be positive and within i32 bounds";
const PAGE_LIMIT_EXCEEDED: &str = "pull request sync exceeded maximum page limit";
const INVALID_NEXT_CURSOR: &str = "pull request sync next cursor is missing a checkpoint";
pub const PROVIDER_RESPONSE_FAILURE_CODE: &str = "provider_response";
pub const PROVIDER_FAILURE_CODE: &str = "provider";
pub const UNCLASSIFIED_FAILURE_CODE: &str = "unclassified";
pub const UNCLASSIFIED_FAILURE_MESSAGE: &str =
    "pull request sync failed with an unclassified error";

// see NGG-322: a Partial row past this bound is resumable but no
// longer counts as an active walk; the checkpoint is unaffected.
pub const PARTIAL_SYNC_STALL_BOUND_SECONDS: i64 = 300;

pub fn partial_sync_in_progress(last_attempt_at: i64, now: i64) -> bool {
    now.saturating_sub(last_attempt_at) <= PARTIAL_SYNC_STALL_BOUND_SECONDS
}

pub fn map_pull_request_state(state: PullRequestSyncState) -> PullRequestState {
    match state {
        PullRequestSyncState::Open => PullRequestState::Open,
        PullRequestSyncState::Merged => PullRequestState::Merged,
        PullRequestSyncState::Closed => PullRequestState::Closed,
    }
}

pub fn map_review_decision(decision: ProviderReviewDecision) -> StoreReviewDecision {
    match decision {
        ProviderReviewDecision::Approved => StoreReviewDecision::Approved,
        ProviderReviewDecision::ChangesRequested => StoreReviewDecision::ChangesRequested,
        ProviderReviewDecision::ReviewRequired => StoreReviewDecision::ReviewRequired,
    }
}

pub fn map_reviewer_kind(kind: ProviderReviewerKind) -> StoreReviewerKind {
    match kind {
        ProviderReviewerKind::User => StoreReviewerKind::User,
        ProviderReviewerKind::Team => StoreReviewerKind::Team,
    }
}

pub fn map_reviewer_state(state: ProviderReviewerState) -> StoreReviewerState {
    match state {
        ProviderReviewerState::Requested => StoreReviewerState::Requested,
        ProviderReviewerState::Pending => StoreReviewerState::Pending,
        ProviderReviewerState::Commented => StoreReviewerState::Commented,
        ProviderReviewerState::Approved => StoreReviewerState::Approved,
        ProviderReviewerState::ChangesRequested => StoreReviewerState::ChangesRequested,
        ProviderReviewerState::Dismissed => StoreReviewerState::Dismissed,
    }
}

pub fn map_reviewer(reviewer: ProviderReviewer) -> StoreReviewer {
    StoreReviewer {
        login: reviewer.login,
        kind: map_reviewer_kind(reviewer.kind),
        state: map_reviewer_state(reviewer.state),
    }
}

pub fn map_observation(item: PullRequestSyncItem) -> Result<PullRequestObservation> {
    let number = i32::try_from(item.number)
        .map_err(|_| Error::Validation { reason: PR_NUMBER_OUT_OF_RANGE.to_owned() })?;
    let head_oid = CommitOid::parse(&item.head_oid)?;
    let base_oid = item.base_oid.as_deref().map(CommitOid::parse).transpose()?;
    let state = map_pull_request_state(item.state);
    let review_decision = item.review_decision.map(map_review_decision);
    let labels = Some(item.labels.into_iter().map(|l| l.as_str().to_owned()).collect());
    let reviewers = item.reviewers.map(|set| set.into_iter().map(map_reviewer).collect::<Vec<_>>());
    let provider_updated_at = Some(item.updated_at.epoch_seconds());
    let observation = PullRequestObservation {
        remote_pull_request_id: item.full_database_id.to_canonical_decimal(),
        number,
        title: item.title,
        state,
        head_oid,
        base_oid,
        author: item.author,
        labels,
        review_decision,
        provider_updated_at,
        reviewers,
    };
    observation.validated()?;
    Ok(observation)
}

pub fn classify_error_to_sync_failure(err: &Error) -> PullRequestSyncFailure {
    match err {
        Error::Dispatch { source, .. } => classify_error_to_sync_failure(source),
        Error::Authentication { .. } => PullRequestSyncFailure::Authentication,
        Error::Transport { .. } => PullRequestSyncFailure::Offline,
        Error::Validation { .. } => PullRequestSyncFailure::InvalidPage,
        Error::RateLimited { .. } => PullRequestSyncFailure::RateLimited,
        Error::ProviderResponse { status_code, .. } => {
            provider_failure(err, PROVIDER_RESPONSE_FAILURE_CODE, Some(*status_code))
        }
        Error::Provider { .. } => provider_failure(err, PROVIDER_FAILURE_CODE, None),
        Error::WorktreeOccupiedByAgent { .. }
        | Error::AgentLeaseNotFound { .. }
        | Error::RemoteTransport { .. }
        | Error::RemoteProtocol { .. }
        | Error::RemoteClone { .. }
        | Error::AccountRegistry { .. }
        | Error::RemoteDaemonArtifactUnavailable
        | Error::Repo { .. }
        | Error::Git { .. }
        | Error::Diff { .. }
        | Error::Staging { .. }
        | Error::Rebase { .. }
        | Error::RebasePlanEmpty
        | Error::RebasePlanCommitOutsideRange { .. }
        | Error::RebasePlanDuplicateCommit { .. }
        | Error::RebasePlanMissingCommit { .. }
        | Error::RebasePlanIllegalReorder { .. }
        | Error::RebaseConflict { .. }
        | Error::Conflict { .. }
        | Error::Worktree { .. }
        | Error::WorktreeLockedByAgent { .. }
        | Error::Store { .. }
        | Error::RecordNotFound { .. }
        | Error::Migration { .. }
        | Error::Agent { .. }
        | Error::Ipc { .. }
        | Error::CheckoutRefused { .. }
        | Error::Commit { .. }
        | Error::PushNonFastForward { .. }
        | Error::PushRejected { .. }
        | Error::RemoteBranchDeleteRefused { .. }
        | Error::MissingCredential { .. }
        | Error::RepositoryUriInvalid { .. }
        | Error::RepositoryEndpointUnsupported { .. }
        | Error::RepositoryNotInSession { .. }
        | Error::GitDirectoryAccessRefused { .. }
        | Error::NonRegularFileAccessRefused { .. }
        | Error::ExecutableFileAccessRefused { .. }
        | Error::WorkdirFileReplaced { .. }
        | Error::GraphCursorRejected { .. }
        | Error::JobCancelled { .. }
        | Error::JobNotFound { .. }
        | Error::SchedulerSaturated { .. }
        | Error::ViewStateRecovery { .. }
        | Error::WorkingFileStale { .. }
        | Error::WorkingFileUnsupported { .. }
        | Error::WorkingFilePublished { .. }
        | Error::WorkingFile { .. }
        | Error::ResetRefused { .. }
        | Error::BranchUpstreamRefused { .. }
        | Error::BranchRenameRefused { .. }
        | Error::TagExists { .. }
        | Error::TagTargetInvalid { .. }
        | Error::PatchRejected { .. }
        | Error::PatchPathRefused { .. }
        | Error::PatchConflict { .. }
        | Error::WorktreeLockRefused { .. }
        | Error::RevertRefused { .. }
        | Error::RevertConflict { .. }
        | Error::RevertMainlineInvalid { .. }
        | Error::HistoryEditRefused { .. }
        | Error::WorktreeRemovalPartiallySucceeded { .. }
        | Error::ReviewAnchor { .. }
        | Error::ReviewCapture { .. }
        | Error::ReviewRepository { .. }
        | Error::ReviewOrderRules { .. }
        | Error::DependencyInsights { .. }
        | Error::Stack { .. }
        | Error::StackCheckoutRefreshFailed { .. }
        | Error::BranchHygiene { .. }
        | Error::BranchRemoval { .. }
        | Error::SavedPrView { .. }
        | Error::LeaseSettlement { .. }
        | Error::RepositoryConfiguration { .. }
        | Error::SubmoduleUrlUnusable { .. }
        | Error::SubtreeTrailerMalformed { .. }
        | Error::SubtreeMutationRefused { .. }
        | Error::SubtreeMergeConflict { .. }
        | Error::GitRefNotFound { .. }
        | Error::SubmoduleRemovalRefused { .. }
        | Error::StashMutationRefused { .. }
        | Error::SubtreeRollbackFailed { .. } => PullRequestSyncFailure::provider(
            UNCLASSIFIED_FAILURE_CODE,
            None,
            UNCLASSIFIED_FAILURE_MESSAGE,
        ),
    }
}

fn provider_failure(err: &Error, code: &str, status_code: Option<u16>) -> PullRequestSyncFailure {
    PullRequestSyncFailure::provider(code, status_code, &err.to_string())
}

async fn fail_refresh_or_compose(
    store: &SqlStore,
    scope: PullRequestSyncScope,
    generation: i64,
    expected_revision: i64,
    failure: PullRequestSyncFailure,
    failed_at: i64,
    original: Error,
) -> Error {
    match store
        .fail_pull_request_refresh(scope, generation, expected_revision, failure, failed_at)
        .await
    {
        Ok(_) => original,
        Err(fail_err) => Error::Store {
            operation: PULL_REQUEST_SYNC_FAIL_OPERATION,
            table: PULL_REQUEST_SYNC_STATE_TABLE.to_owned(),
            detail: format!(
                "could not record sync failure ({fail_err}); original error: {original}"
            ),
        },
    }
}

pub trait PullRequestPageSource: Send + Sync {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor>;

    fn fetch_page(
        &self,
        cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>>;
}

pub async fn sync_pull_requests<S: PullRequestPageSource>(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    source: &S,
    clock: &dyn Clock,
) -> Result<StoreSyncState> {
    let started_at = clock.unix_seconds()?;
    let initial_state = store.begin_pull_request_refresh(scope.clone(), started_at).await?;
    let generation = initial_state.generation;
    let mut expected_revision = initial_state.revision;
    let mut current_checkpoint = initial_state.next_cursor;
    let mut page_count: usize = 0;

    loop {
        if page_count >= MAX_SYNC_PAGE_COUNT {
            let failed_at = clock.unix_seconds()?;
            let failure = PullRequestSyncFailure::PageCap;
            let original = Error::Validation { reason: PAGE_LIMIT_EXCEEDED.to_owned() };
            let error = fail_refresh_or_compose(
                store,
                scope.clone(),
                generation,
                expected_revision,
                failure,
                failed_at,
                original,
            )
            .await;
            return Err(error);
        }

        let cursor = match source.cursor(current_checkpoint.as_deref()) {
            Ok(cursor) => cursor,
            Err(err) => {
                let failure = classify_error_to_sync_failure(&err);
                let failed_at = clock.unix_seconds()?;
                let error = fail_refresh_or_compose(
                    store,
                    scope.clone(),
                    generation,
                    expected_revision,
                    failure,
                    failed_at,
                    err,
                )
                .await;
                return Err(error);
            }
        };

        let page = match source.fetch_page(cursor).await {
            Ok(page) => page,
            Err(err) => {
                let failure = classify_error_to_sync_failure(&err);
                let failed_at = clock.unix_seconds()?;
                let error = fail_refresh_or_compose(
                    store,
                    scope.clone(),
                    generation,
                    expected_revision,
                    failure,
                    failed_at,
                    err,
                )
                .await;
                return Err(error);
            }
        };

        let mut observations = Vec::with_capacity(page.items.len());
        for item in page.items {
            match map_observation(item) {
                Ok(obs) => observations.push(obs),
                Err(err) => {
                    let failure = classify_error_to_sync_failure(&err);
                    let failed_at = clock.unix_seconds()?;
                    let error = fail_refresh_or_compose(
                        store,
                        scope.clone(),
                        generation,
                        expected_revision,
                        failure,
                        failed_at,
                        err,
                    )
                    .await;
                    return Err(error);
                }
            }
        }

        let next_checkpoint = match page.next.as_ref() {
            Some(cursor) => match cursor.checkpoint() {
                Some(checkpoint) => Some(checkpoint.to_owned()),
                None => {
                    let err = Error::Validation { reason: INVALID_NEXT_CURSOR.to_owned() };
                    let failure = classify_error_to_sync_failure(&err);
                    let failed_at = clock.unix_seconds()?;
                    let error = fail_refresh_or_compose(
                        store,
                        scope.clone(),
                        generation,
                        expected_revision,
                        failure,
                        failed_at,
                        err,
                    )
                    .await;
                    return Err(error);
                }
            },
            None => None,
        };
        let observed_at = clock.unix_seconds()?;
        let ingest_page = PullRequestPage {
            scope: scope.clone(),
            generation,
            expected_revision,
            items: observations,
            next_cursor: next_checkpoint.clone(),
            observed_at,
        };

        let outcome = match store.ingest_pull_request_page(ingest_page).await {
            Ok(outcome) => outcome,
            Err(err) => {
                let failure = classify_error_to_sync_failure(&err);
                let failed_at = clock.unix_seconds()?;
                let error = fail_refresh_or_compose(
                    store,
                    scope.clone(),
                    generation,
                    expected_revision,
                    failure,
                    failed_at,
                    err,
                )
                .await;
                return Err(error);
            }
        };

        expected_revision = outcome.state.revision;
        current_checkpoint = next_checkpoint;
        page_count += 1;

        if current_checkpoint.is_none() {
            return Ok(outcome.state);
        }
    }
}
