use std::future::Future;
use std::pin::Pin;

use providers::contract::{
    sync::{
        MAX_SYNC_CURSOR_HISTORY, PullRequestReviewDecision as ProviderReviewDecision,
        PullRequestReviewer as ProviderReviewer, PullRequestReviewerKind as ProviderReviewerKind,
        PullRequestReviewerState as ProviderReviewerState, PullRequestSyncCursor,
        PullRequestSyncItem, PullRequestSyncPage, PullRequestSyncState,
    },
    time::Clock,
};
use shared_errors::{Error, Result};
pub use shared_errors::{PROVIDER_FAILURE_CODE, PROVIDER_RESPONSE_FAILURE_CODE};
use store::{
    CommitOid, PULL_REQUEST_SYNC_STATE_TABLE, PullRequestObservation, PullRequestPage,
    PullRequestReviewDecision as StoreReviewDecision, PullRequestReviewer as StoreReviewer,
    PullRequestReviewerKind as StoreReviewerKind, PullRequestReviewerState as StoreReviewerState,
    PullRequestState, PullRequestSyncFailure, PullRequestSyncScope,
    PullRequestSyncState as StoreSyncState, SqlStore,
};

pub const MAX_SYNC_PAGE_COUNT: usize = MAX_SYNC_CURSOR_HISTORY;
pub const MAX_SYNC_REVISION_RESTARTS: usize = 3;
const PULL_REQUEST_SYNC_FAIL_OPERATION: &str = "fail_pull_request_refresh";
const PR_NUMBER_OUT_OF_RANGE: &str = "pull request number must be positive and within i32 bounds";
const PAGE_LIMIT_EXCEEDED: &str = "pull request sync exceeded maximum page limit";
const INVALID_NEXT_CURSOR: &str = "pull request sync next cursor is missing a checkpoint";
pub const UNCLASSIFIED_FAILURE_MESSAGE: &str =
    "pull request sync failed with an unclassified error";

// see NGG-322: a Partial row past this bound is resumable but no
// longer counts as an active walk; the checkpoint is unaffected.
pub const PARTIAL_SYNC_STALL_BOUND_SECONDS: i64 = 300;

pub fn partial_sync_in_progress(last_attempt_at: i64, now: i64) -> bool {
    (0..=PARTIAL_SYNC_STALL_BOUND_SECONDS).contains(&now.saturating_sub(last_attempt_at))
}

pub fn map_pull_request_state(state: PullRequestSyncState) -> PullRequestState {
    match state {
        PullRequestSyncState::Open => PullRequestState::Open,
        PullRequestSyncState::Merged => PullRequestState::Merged,
        PullRequestSyncState::Closed => PullRequestState::Closed,
        PullRequestSyncState::Locked => PullRequestState::Locked,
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
    let facts = store::PullRequestFacts {
        created_at: item.facts.created_at,
        closed_at: item.facts.closed_at,
        first_review_at: item.facts.first_review_at,
        review_rounds: item.facts.review_rounds,
        presence: item.facts.presence,
        assignees: item.facts.assignees,
        ci_status: item.facts.ci_status,
        has_conflict: item.facts.has_conflict,
        conflict_target_oid: item
            .facts
            .conflict_target_oid
            .as_deref()
            .map(CommitOid::parse)
            .transpose()?,
        conflict_attempt_head_oid: item
            .facts
            .conflict_attempt_head_oid
            .as_deref()
            .map(CommitOid::parse)
            .transpose()?,
        conflict_retry_after: item.facts.conflict_retry_after,
        is_stacked: item.facts.is_stacked,
        additions: item.facts.additions,
        deletions: item.facts.deletions,
        change_size_head_oid: item
            .facts
            .change_size_head_oid
            .as_deref()
            .map(CommitOid::parse)
            .transpose()?,
        change_size_base_oid: item
            .facts
            .change_size_base_oid
            .as_deref()
            .map(CommitOid::parse)
            .transpose()?,
        change_size_status: item.facts.change_size_status,
        changes_count: item.facts.changes_count,
        head_ref_name: item.facts.head_ref_name,
        base_ref_name: item.facts.base_ref_name,
    };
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
        facts,
        display: item.display,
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
        Error::RateLimited { reset_at, .. } => {
            PullRequestSyncFailure::RateLimited { reset_at: *reset_at }
        }
        Error::ProviderResponse { status_code, .. } => {
            provider_failure(err, PROVIDER_RESPONSE_FAILURE_CODE, Some(*status_code))
        }
        Error::Provider { .. } => provider_failure(err, PROVIDER_FAILURE_CODE, None),
        Error::ProviderAccountMismatch { .. } => provider_failure(err, err.code(), None),
        _ => unclassified_failure(err.code()),
    }
}

fn unclassified_failure(code: &str) -> PullRequestSyncFailure {
    PullRequestSyncFailure::provider(code, None, UNCLASSIFIED_FAILURE_MESSAGE)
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
        Err(superseded @ Error::PullRequestSyncSuperseded { .. }) => superseded,
        Err(fail_err) => Error::Store {
            operation: PULL_REQUEST_SYNC_FAIL_OPERATION,
            table: PULL_REQUEST_SYNC_STATE_TABLE.to_owned(),
            detail: format!(
                "could not record sync failure ({fail_err}); original error: {original}"
            ),
        },
    }
}

async fn clock_or_fail_refresh(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    generation: i64,
    expected_revision: i64,
    last_valid_timestamp: i64,
    clock: &dyn Clock,
) -> Result<i64> {
    match clock.unix_seconds() {
        Ok(timestamp) => Ok(timestamp),
        Err(original) => {
            let failure = classify_error_to_sync_failure(&original);
            let error = fail_refresh_or_compose(
                store,
                scope.clone(),
                generation,
                expected_revision,
                failure,
                last_valid_timestamp,
                original,
            )
            .await;
            Err(error)
        }
    }
}

pub trait PullRequestPageSource: Send + Sync {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor>;

    fn fetch_page(
        &self,
        cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>>;

    fn take_page_error(&self) -> Result<Option<Error>> {
        Ok(None)
    }

    fn incremental_passes(&self) -> Option<IncrementalSyncPasses> {
        None
    }

    fn page_ingested(&self) {}

    fn begin_attempt(&self) -> Result<()> {
        Ok(())
    }

    fn newly_degraded_page_size(&self) -> Option<usize> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncProgress {
    PageIngested,
    PageDegraded { page_size: usize },
}

pub type SyncProgressSender = tokio::sync::mpsc::UnboundedSender<SyncProgress>;

#[derive(Debug, Clone, Copy)]
pub struct IncrementalSyncPasses {
    pub open_start: &'static str,
    pub history_prefix: &'static str,
}

pub async fn sync_pull_requests<S: PullRequestPageSource>(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    source: &S,
    clock: &dyn Clock,
) -> Result<StoreSyncState> {
    sync_pull_requests_with_mode(store, scope, source, clock, false).await
}

pub async fn sync_pull_requests_full<S: PullRequestPageSource>(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    source: &S,
    clock: &dyn Clock,
) -> Result<StoreSyncState> {
    sync_pull_requests_with_mode(store, scope, source, clock, true).await
}

async fn sync_pull_requests_with_mode<S: PullRequestPageSource>(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    source: &S,
    clock: &dyn Clock,
    full_refresh: bool,
) -> Result<StoreSyncState> {
    let mut restarts: usize = 0;
    let mut stored_cursor_discarded = false;
    loop {
        let mut stored_cursor_rejected = false;
        match run_sync_attempt(
            store,
            scope,
            source,
            clock,
            full_refresh,
            &mut stored_cursor_rejected,
        )
        .await
        {
            Err(Error::PullRequestSyncRevisionFenced { .. })
                if restarts < MAX_SYNC_REVISION_RESTARTS =>
            {
                restarts += 1;
            }
            Err(Error::Validation { .. }) if stored_cursor_rejected && !stored_cursor_discarded => {
                stored_cursor_discarded = true;
            }
            Err(superseded @ Error::PullRequestSyncSuperseded { .. }) => {
                return match store.find_pull_request_sync_state(scope.clone()).await? {
                    Some(state) => Ok(state),
                    None => Err(superseded),
                };
            }
            outcome => return outcome,
        }
    }
}

async fn is_unchanged_history(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    observations: &[PullRequestObservation],
) -> Result<bool> {
    if observations.iter().all(|observation| observation.state == PullRequestState::Open) {
        return Ok(false);
    }
    for observation in observations {
        let stored = store
            .find_pull_request_by_provider_repository_and_number(
                scope.provider_repository_id.clone(),
                observation.number,
            )
            .await?;
        let unchanged = stored.is_some_and(|record| {
            record.provider_updated_at.is_some()
                && record.provider_updated_at == observation.provider_updated_at
        });
        if !unchanged {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn run_sync_attempt<S: PullRequestPageSource>(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    source: &S,
    clock: &dyn Clock,
    full_refresh: bool,
    stored_cursor_rejected: &mut bool,
) -> Result<StoreSyncState> {
    source.begin_attempt()?;
    let started_at = clock.unix_seconds()?;
    let initial_state = if full_refresh {
        store.begin_pull_request_full_refresh(scope.clone(), started_at).await?
    } else {
        store.begin_pull_request_refresh(scope.clone(), started_at).await?
    };
    let generation = initial_state.generation;
    let mut expected_revision = initial_state.revision;
    let mut current_checkpoint = initial_state.next_cursor;
    let started_from_stored_cursor = current_checkpoint.is_some();
    let passes = source.incremental_passes().filter(|_| !full_refresh);
    if let Some(passes) = passes.filter(|_| current_checkpoint.is_none()) {
        current_checkpoint = Some(passes.open_start.to_owned());
    }
    let mut page_count: usize = 0;
    let mut last_valid_timestamp = started_at;
    let mut pending_page_error = None;

    loop {
        if page_count >= MAX_SYNC_PAGE_COUNT {
            let failed_at = clock_or_fail_refresh(
                store,
                scope,
                generation,
                expected_revision,
                last_valid_timestamp,
                clock,
            )
            .await?;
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
                *stored_cursor_rejected = started_from_stored_cursor
                    && page_count == 0
                    && matches!(err, Error::Validation { .. });
                let failure = classify_error_to_sync_failure(&err);
                let failed_at = clock_or_fail_refresh(
                    store,
                    scope,
                    generation,
                    expected_revision,
                    last_valid_timestamp,
                    clock,
                )
                .await?;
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
                *stored_cursor_rejected = started_from_stored_cursor
                    && page_count == 0
                    && matches!(err, Error::Validation { .. });
                let failure = classify_error_to_sync_failure(&err);
                let failed_at = clock_or_fail_refresh(
                    store,
                    scope,
                    generation,
                    expected_revision,
                    last_valid_timestamp,
                    clock,
                )
                .await?;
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
                    let failed_at = clock_or_fail_refresh(
                        store,
                        scope,
                        generation,
                        expected_revision,
                        last_valid_timestamp,
                        clock,
                    )
                    .await?;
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

        let in_history_pass = passes
            .zip(current_checkpoint.as_deref())
            .is_some_and(|(passes, checkpoint)| checkpoint.starts_with(passes.history_prefix));
        let history_unchanged = match (in_history_pass, page.next.as_ref()) {
            (true, Some(_)) => match is_unchanged_history(store, scope, &observations).await {
                Ok(unchanged) => unchanged,
                Err(err) => {
                    let failure = classify_error_to_sync_failure(&err);
                    let failed_at = clock_or_fail_refresh(
                        store,
                        scope,
                        generation,
                        expected_revision,
                        last_valid_timestamp,
                        clock,
                    )
                    .await?;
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
            _ => false,
        };
        pending_page_error = pending_page_error.or(source.take_page_error()?);
        let next_checkpoint = match page.next.as_ref() {
            Some(_) if history_unchanged => None,
            Some(cursor) => match cursor.checkpoint() {
                Some(checkpoint) => Some(checkpoint.to_owned()),
                None => {
                    let err = Error::Validation { reason: INVALID_NEXT_CURSOR.to_owned() };
                    let failure = classify_error_to_sync_failure(&err);
                    let failed_at = clock_or_fail_refresh(
                        store,
                        scope,
                        generation,
                        expected_revision,
                        last_valid_timestamp,
                        clock,
                    )
                    .await?;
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
        let observed_at = clock_or_fail_refresh(
            store,
            scope,
            generation,
            expected_revision,
            last_valid_timestamp,
            clock,
        )
        .await?;
        last_valid_timestamp = observed_at;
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
            Err(
                err @ (Error::PullRequestSyncRevisionFenced { .. }
                | Error::PullRequestSyncSuperseded { .. }),
            ) => return Err(err),
            Err(err) => {
                let failure = classify_error_to_sync_failure(&err);
                let failed_at = clock_or_fail_refresh(
                    store,
                    scope,
                    generation,
                    expected_revision,
                    last_valid_timestamp,
                    clock,
                )
                .await?;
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
        source.page_ingested();

        if current_checkpoint.is_none() {
            if let Some(err) = pending_page_error {
                let failure = classify_error_to_sync_failure(&err);
                let failed = store.begin_pull_request_refresh(scope.clone(), observed_at).await?;
                let error = fail_refresh_or_compose(
                    store,
                    scope.clone(),
                    failed.generation,
                    failed.revision,
                    failure,
                    observed_at,
                    err,
                )
                .await;
                return Err(error);
            }
            return Ok(outcome.state);
        }
    }
}
