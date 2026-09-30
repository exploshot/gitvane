use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::inbox_filters::{
    delete_saved_pr_inbox_filter_impl, get_pr_inbox_last_used_filter_impl,
    list_saved_pr_inbox_filters_impl, set_pr_inbox_last_used_filter_impl,
    upsert_saved_pr_inbox_filter_impl, validated_query,
};
use providers::contract::{
    capability::CapabilityOutcome,
    identity::{AccountScope, ProviderKind},
    inbox::{InboxSignal, PullRequestInboxCursor, PullRequestInboxItem, PullRequestInboxPage},
    time::{Clock, SystemClock},
};
use providers::transport::conditional::{InboxSignalPoll, ValidatorCapture};
use shared_errors::Error;
use shared_types::pull_request_inbox::{
    PrInboxAccountState, PrInboxAccountStatus, PrInboxBucket, PrInboxChangedEvent, PrInboxFilter,
    PrInboxLastUsedFilter, PrInboxListRequest, PrInboxPage, PrInboxPollOutcome,
    PrInboxProviderFailure, PrInboxRow, PrInboxStaleReason, PrInboxSyncSummary,
    SavedPrInboxFilterDto, SavedPrInboxFilterInput, SavedPrInboxFilterPage,
    MAX_PR_INBOX_PAGES_PER_BUCKET, MIN_PR_INBOX_LIST_LIMIT, PR_INBOX_CHANGED_EVENT,
};
use shared_types::{PrTeamMembershipStatus, PrTeamMembershipUnavailableReason};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Mutex;

use crate::error::IpcError;
use crate::provider_commands::{app_fact_refresh_emitter, Connection, ProviderService};
use gitvane_core::pull_request_sync::{
    classify_error_to_sync_failure, map_observation, partial_sync_in_progress,
};
use gitvane_core::pull_request_teams::{refresh_viewer_teams, TeamMembershipSource};
use gitvane_core::pull_requests::normalize_pull_request;

pub const MIN_PR_INBOX_POLL_SECONDS: u32 = 60;
pub const PR_INBOX_FALLBACK_SWEEP_SECONDS: i64 = 300;
pub const PR_INBOX_BUCKETS: [PrInboxBucket; 2] =
    [PrInboxBucket::Authored, PrInboxBucket::ReviewRequested];

const INBOX_STATE_TABLE: &str = "pull_request_inbox_state";
const DERIVE_INBOX_STATE_OPERATION: &str = "derive_pr_inbox_account_state";
const FAILED_STATE_WITHOUT_REASON: &str = "failed inbox state missing failure reason";
const UNLISTED_INBOX_ACCOUNT: &str = "inbox row belongs to an account that was not requested";
const MISSING_NEXT_CHECKPOINT: &str = "pull request inbox next cursor carries no checkpoint";
const POLL_INTERVAL_UNREPRESENTABLE: &str = "provider poll interval is unrepresentable as u32";
const CAPABILITY_UNAVAILABLE_CODE: &str = "capability_unavailable";
const CAPABILITY_UNAVAILABLE_MESSAGE: &str = "Provider inbox capability is unavailable";
const CAPABILITY_DETAIL_SEPARATOR: &str = ": ";

type SourceFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxAccountId {
    pub connection_id: String,
    pub provider_account_id: store::RecordId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconnectAccount {
    pub connection_id: String,
    pub provider_account_id: Option<store::RecordId>,
}

pub struct InboxAccount<S> {
    pub id: InboxAccountId,
    pub source: Result<S, Error>,
}

pub trait PullRequestInboxSource: TeamMembershipSource + Send + Sync {
    fn scope(&self) -> &AccountScope;

    fn fetch_page(
        &self,
        bucket: PrInboxBucket,
        cursor: PullRequestInboxCursor,
    ) -> SourceFuture<'_, CapabilityOutcome<PullRequestInboxPage>>;

    fn poll_signal(&self) -> SourceFuture<'_, InboxSignalPoll>;

    fn commit_signal(&self, pending: &[ValidatorCapture]) -> Result<(), Error>;
}

pub struct ConnectionInboxSource {
    connection: Arc<Connection>,
}

impl ConnectionInboxSource {
    pub fn new(connection: Arc<Connection>) -> Self {
        Self { connection }
    }
}

impl TeamMembershipSource for ConnectionInboxSource {
    fn viewer_teams(&self) -> SourceFuture<'_, shared_types::ViewerTeamsOutcome> {
        Box::pin(self.connection.adapter.viewer_teams())
    }
}

impl PullRequestInboxSource for ConnectionInboxSource {
    fn scope(&self) -> &AccountScope {
        self.connection.adapter.scope()
    }

    fn fetch_page(
        &self,
        bucket: PrInboxBucket,
        cursor: PullRequestInboxCursor,
    ) -> SourceFuture<'_, CapabilityOutcome<PullRequestInboxPage>> {
        Box::pin(self.connection.adapter.list_pull_request_inbox_page(bucket, cursor))
    }

    fn poll_signal(&self) -> SourceFuture<'_, InboxSignalPoll> {
        Box::pin(self.connection.adapter.poll_inbox_signal())
    }

    fn commit_signal(&self, pending: &[ValidatorCapture]) -> Result<(), Error> {
        self.connection.adapter.commit_inbox_signal(pending)
    }
}

pub trait PrInboxChangeSink: Send + Sync {
    fn inbox_changed(&self, event: PrInboxChangedEvent) -> Result<(), Error>;
}

impl PrInboxChangeSink for AppHandle {
    fn inbox_changed(&self, event: PrInboxChangedEvent) -> Result<(), Error> {
        self.emit(PR_INBOX_CHANGED_EVENT, event)
            .map_err(|error| Error::Ipc { detail: error.to_string() })
    }
}

// see NGG-336: one lock per account serializes sweep, poll and commit.
#[derive(Default)]
pub struct PullRequestInboxGate {
    accounts: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl PullRequestInboxGate {
    async fn account_lock(&self, connection_id: &str) -> Arc<Mutex<()>> {
        let mut accounts = self.accounts.lock().await;
        Arc::clone(
            accounts.entry(connection_id.to_string()).or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }
}

struct BucketSweep {
    state: store::PullRequestInboxState,
    changed: bool,
}

struct AccountPoll {
    changed: bool,
    poll_interval: Option<Duration>,
}

fn settled(status: store::PullRequestInboxStatus) -> bool {
    matches!(
        status,
        store::PullRequestInboxStatus::Complete | store::PullRequestInboxStatus::Truncated
    )
}

pub(crate) fn every_bucket_filter() -> PrInboxFilter {
    PrInboxFilter { query: None, include_drafts: true }
}

fn observation(item: PullRequestInboxItem) -> Result<store::PullRequestInboxObservation, Error> {
    Ok(store::PullRequestInboxObservation {
        repository_remote_id: item.repository.remote_id().as_str().to_string(),
        repository_full_path: item.repository.locator().full_path(),
        is_draft: item.is_draft,
        pull_request: map_observation(item.item)?,
    })
}

// see NGG-329: only provider faults become a failed sweep; store and clock
// faults propagate instead of being reported as provider failures.
fn failed_sweep(error: &Error) -> store::PullRequestInboxSweepOutcome {
    store::PullRequestInboxSweepOutcome::Failed(classify_error_to_sync_failure(error))
}

fn checked_next(
    next: &PullRequestInboxCursor,
    scope: &AccountScope,
    bucket: PrInboxBucket,
) -> Result<(), Error> {
    next.verify(scope, bucket)?;
    next.checkpoint()
        .ok_or_else(|| Error::Validation { reason: MISSING_NEXT_CHECKPOINT.to_string() })?;
    Ok(())
}

async fn walk_bucket<S: PullRequestInboxSource>(
    store: &store::SqlStore,
    sweep: &store::PullRequestInboxSweep,
    source: &S,
    bucket: PrInboxBucket,
    clock: &dyn Clock,
    applied: &mut usize,
) -> Result<store::PullRequestInboxSweepOutcome, Error> {
    let mut cursor = PullRequestInboxCursor::first(source.scope(), bucket);
    for _ in 0..MAX_PR_INBOX_PAGES_PER_BUCKET {
        let fetched = match source.fetch_page(bucket, cursor).await {
            Ok(fetched) => fetched,
            Err(error) => return Ok(failed_sweep(&error)),
        };
        let page = match fetched {
            CapabilityOutcome::Available(page) => page,
            CapabilityOutcome::Unavailable { capability, detail } => {
                return Ok(store::PullRequestInboxSweepOutcome::Failed(
                    store::PullRequestSyncFailure::provider(
                        CAPABILITY_UNAVAILABLE_CODE,
                        None,
                        &format!(
                            "{CAPABILITY_UNAVAILABLE_MESSAGE}{CAPABILITY_DETAIL_SEPARATOR}{}{CAPABILITY_DETAIL_SEPARATOR}{detail}",
                            capability.label(),
                        ),
                    ),
                ))
            }
        };
        let (items, next, _) = page.into_parts();
        let observations =
            match items.into_iter().map(observation).collect::<Result<Vec<_>, Error>>() {
                Ok(observations) => observations,
                Err(error) => return Ok(failed_sweep(&error)),
            };
        let outcome = store
            .apply_pull_request_inbox_page(sweep.clone(), observations, clock.unix_seconds()?)
            .await?;
        *applied += outcome.applied;
        let Some(next) = next else {
            return Ok(store::PullRequestInboxSweepOutcome::Complete);
        };
        if let Err(error) = checked_next(&next, source.scope(), bucket) {
            return Ok(failed_sweep(&error));
        }
        cursor = next;
    }
    Ok(store::PullRequestInboxSweepOutcome::Truncated)
}

async fn sweep_bucket<S: PullRequestInboxSource>(
    store: &store::SqlStore,
    account: &InboxAccountId,
    source: &S,
    bucket: PrInboxBucket,
    clock: &dyn Clock,
) -> Result<BucketSweep, Error> {
    let sweep = store
        .begin_pull_request_inbox_sweep(
            account.provider_account_id.clone(),
            bucket.into(),
            clock.unix_seconds()?,
        )
        .await?;
    let mut applied = 0;
    let outcome = walk_bucket(store, &sweep, source, bucket, clock, &mut applied).await?;
    let finish =
        store.finish_pull_request_inbox_sweep(sweep, outcome, clock.unix_seconds()?).await?;
    Ok(BucketSweep { state: finish.state, changed: applied > 0 || finish.evicted > 0 })
}

async fn sweep_account<S: PullRequestInboxSource>(
    store: &store::SqlStore,
    account: &InboxAccountId,
    source: &S,
    clock: &dyn Clock,
) -> Result<Vec<BucketSweep>, Error> {
    let mut sweeps = Vec::with_capacity(PR_INBOX_BUCKETS.len());
    for bucket in PR_INBOX_BUCKETS {
        sweeps.push(sweep_bucket(store, account, source, bucket, clock).await?);
    }
    Ok(sweeps)
}

async fn record_account_failure(
    store: &store::SqlStore,
    account: &InboxAccountId,
    error: &Error,
    clock: &dyn Clock,
) -> Result<(), Error> {
    let failure = classify_error_to_sync_failure(error);
    for bucket in PR_INBOX_BUCKETS {
        let sweep = store
            .begin_pull_request_inbox_sweep(
                account.provider_account_id.clone(),
                bucket.into(),
                clock.unix_seconds()?,
            )
            .await?;
        store
            .finish_pull_request_inbox_sweep(
                sweep,
                store::PullRequestInboxSweepOutcome::Failed(failure.clone()),
                clock.unix_seconds()?,
            )
            .await?;
    }
    Ok(())
}

async fn account_states(
    store: &store::SqlStore,
    ids: Vec<store::RecordId>,
) -> Result<Vec<store::PullRequestInboxState>, Error> {
    let listing = store
        .list_pull_request_inbox(
            ids,
            PrInboxBucket::Authored.into(),
            every_bucket_filter(),
            MIN_PR_INBOX_LIST_LIMIT,
        )
        .await?;
    Ok(listing.states)
}

pub(crate) fn provider_account_ids(accounts: &[InboxAccountId]) -> Vec<store::RecordId> {
    accounts.iter().map(|account| account.provider_account_id.clone()).collect()
}

fn stale_reason(failure: &store::PullRequestSyncFailure) -> PrInboxStaleReason {
    match failure {
        store::PullRequestSyncFailure::Authentication => PrInboxStaleReason::Authentication,
        store::PullRequestSyncFailure::RateLimited => PrInboxStaleReason::RateLimited,
        store::PullRequestSyncFailure::InvalidPage => PrInboxStaleReason::InvalidPage,
        store::PullRequestSyncFailure::PageCap => PrInboxStaleReason::PageCap,
        store::PullRequestSyncFailure::Offline => PrInboxStaleReason::Offline,
        store::PullRequestSyncFailure::Provider(cause) => {
            PrInboxStaleReason::Provider(PrInboxProviderFailure {
                code: cause.code().to_owned(),
                status_code: cause.status_code(),
                message: cause.message().to_owned(),
            })
        }
    }
}

fn account_state(
    state: &store::PullRequestInboxState,
    now: i64,
) -> Result<PrInboxAccountState, Error> {
    match state.status {
        store::PullRequestInboxStatus::Complete => Ok(PrInboxAccountState::Complete),
        store::PullRequestInboxStatus::Truncated => Ok(PrInboxAccountState::Truncated),
        store::PullRequestInboxStatus::Partial => {
            if partial_sync_in_progress(state.last_attempt_at, now) {
                Ok(PrInboxAccountState::Partial)
            } else {
                Ok(PrInboxAccountState::Failed { reason: PrInboxStaleReason::RefreshStalled })
            }
        }
        store::PullRequestInboxStatus::Failed => match state.failure.as_ref() {
            Some(failure) => Ok(PrInboxAccountState::Failed { reason: stale_reason(failure) }),
            None => Err(Error::Store {
                operation: DERIVE_INBOX_STATE_OPERATION,
                table: INBOX_STATE_TABLE.to_string(),
                detail: FAILED_STATE_WITHOUT_REASON.to_string(),
            }),
        },
    }
}

fn find_state<'a>(
    states: &'a [store::PullRequestInboxState],
    provider_account_id: &store::RecordId,
    bucket: PrInboxBucket,
) -> Option<&'a store::PullRequestInboxState> {
    let bucket = store::PullRequestInboxBucket::from(bucket);
    states
        .iter()
        .find(|state| state.provider_account_id == *provider_account_id && state.bucket == bucket)
}

fn oldest_completion(
    states: &[store::PullRequestInboxState],
    provider_account_id: &store::RecordId,
) -> Option<i64> {
    PR_INBOX_BUCKETS
        .iter()
        .map(|bucket| {
            find_state(states, provider_account_id, *bucket)
                .and_then(|state| state.last_complete_at)
        })
        .collect::<Option<Vec<i64>>>()?
        .into_iter()
        .min()
}

pub(crate) async fn account_statuses(
    store: &store::SqlStore,
    connected: &[InboxAccountId],
    connected_states: &[store::PullRequestInboxState],
    reconnect: &[ReconnectAccount],
    clock: &dyn Clock,
    team_memberships: &HashMap<String, PrTeamMembershipStatus>,
) -> Result<Vec<PrInboxAccountStatus>, Error> {
    let now = clock.unix_seconds()?;
    let mut statuses =
        Vec::with_capacity(connected.len() * PR_INBOX_BUCKETS.len() + reconnect.len());
    for account in connected {
        for bucket in PR_INBOX_BUCKETS {
            let (state, last_complete_at) =
                match find_state(connected_states, &account.provider_account_id, bucket) {
                    Some(stored) => (account_state(stored, now)?, stored.last_complete_at),
                    None => (PrInboxAccountState::NeverSynced, None),
                };
            statuses.push(PrInboxAccountStatus {
                connection_id: account.connection_id.clone(),
                provider_account_id: Some(account.provider_account_id.as_str().to_string()),
                bucket: Some(bucket),
                state,
                last_complete_at,
                team_membership: team_memberships.get(&account.connection_id).cloned(),
            });
        }
    }
    let registered =
        reconnect.iter().filter_map(|account| account.provider_account_id.clone()).collect();
    let reconnect_states = account_states(store, registered).await?;
    for account in reconnect {
        let last_complete_at = account
            .provider_account_id
            .as_ref()
            .and_then(|id| oldest_completion(&reconnect_states, id));
        statuses.push(PrInboxAccountStatus {
            connection_id: account.connection_id.clone(),
            provider_account_id: account
                .provider_account_id
                .as_ref()
                .map(|id| id.as_str().to_string()),
            bucket: None,
            state: PrInboxAccountState::ReconnectRequired,
            last_complete_at,
            team_membership: None,
        });
    }
    Ok(statuses)
}

pub async fn sweep_pull_request_inbox_with<S: PullRequestInboxSource>(
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    accounts: &[InboxAccount<S>],
    reconnect: &[ReconnectAccount],
    clock: &dyn Clock,
) -> Result<PrInboxSyncSummary, Error> {
    let mut changed = false;
    let mut team_memberships = HashMap::new();
    for account in accounts {
        let lock = gate.account_lock(&account.id.connection_id).await;
        let _held = lock.lock().await;
        match &account.source {
            Ok(source) => {
                let membership = if source.scope().instance().kind() == ProviderKind::GitLab {
                    PrTeamMembershipStatus::Unavailable {
                        reason: PrTeamMembershipUnavailableReason::UnsupportedProvider,
                    }
                } else {
                    refresh_viewer_teams(
                        store,
                        &account.id.provider_account_id,
                        source,
                        clock.unix_seconds()?,
                    )
                    .await?
                };
                team_memberships.insert(account.id.connection_id.clone(), membership);
                for sweep in sweep_account(store, &account.id, source, clock).await? {
                    changed |= sweep.changed;
                }
            }
            Err(error) => {
                team_memberships.insert(
                    account.id.connection_id.clone(),
                    PrTeamMembershipStatus::RefreshFailed { detail: error.to_string() },
                );
                record_account_failure(store, &account.id, error, clock).await?;
            }
        }
    }
    let connected: Vec<InboxAccountId> =
        accounts.iter().map(|account| account.id.clone()).collect();
    let states = account_states(store, provider_account_ids(&connected)).await?;
    let statuses =
        account_statuses(store, &connected, &states, reconnect, clock, &team_memberships).await?;
    Ok(PrInboxSyncSummary { accounts: statuses, changed })
}

fn fallback_sweep_due(
    states: &[store::PullRequestInboxState],
    account: &InboxAccountId,
    now: i64,
) -> bool {
    PR_INBOX_BUCKETS.iter().any(|bucket| {
        match find_state(states, &account.provider_account_id, *bucket) {
            Some(state) => match state.last_complete_at {
                Some(completed) => now.saturating_sub(completed) >= PR_INBOX_FALLBACK_SWEEP_SECONDS,
                None => true,
            },
            None => true,
        }
    })
}

fn all_buckets_settled(states: &[store::PullRequestInboxState], account: &InboxAccountId) -> bool {
    PR_INBOX_BUCKETS.iter().all(|bucket| {
        find_state(states, &account.provider_account_id, *bucket)
            .is_some_and(|state| settled(state.status))
    })
}

async fn persist_validators(
    store: &store::SqlStore,
    pending: &[ValidatorCapture],
) -> Result<(), Error> {
    for capture in pending {
        match capture {
            ValidatorCapture::Stored(record) => {
                store.upsert_conditional_validator(record.as_ref().clone()).await?;
            }
            ValidatorCapture::Absent(slot) | ValidatorCapture::Rejected(slot) => {
                store
                    .delete_conditional_validator(
                        slot.account_scope().to_string(),
                        slot.request_key().to_string(),
                    )
                    .await?;
            }
        }
    }
    Ok(())
}

async fn poll_account<S: PullRequestInboxSource>(
    store: &store::SqlStore,
    account: &InboxAccountId,
    source: &S,
    clock: &dyn Clock,
) -> Result<AccountPoll, Error> {
    let states = account_states(store, vec![account.provider_account_id.clone()]).await?;
    let polled = match source.poll_signal().await {
        Ok(polled) => polled,
        Err(error) => {
            record_account_failure(store, account, &error, clock).await?;
            return Ok(AccountPoll { changed: false, poll_interval: None });
        }
    };
    let now = clock.unix_seconds()?;
    let (triggered, poll_interval) = match &polled.signal {
        InboxSignal::Changed { poll_interval } => (
            polled.pending.iter().any(|capture| capture.stored().is_some())
                || fallback_sweep_due(&states, account, now),
            *poll_interval,
        ),
        InboxSignal::Unchanged { poll_interval } => (false, *poll_interval),
        InboxSignal::Unsupported => (fallback_sweep_due(&states, account, now), None),
    };
    if all_buckets_settled(&states, account) && !triggered {
        return Ok(AccountPoll { changed: false, poll_interval });
    }
    let sweeps = sweep_account(store, account, source, clock).await?;
    let changed = sweeps.iter().any(|sweep| sweep.changed);
    if sweeps.iter().all(|sweep| settled(sweep.state.status)) {
        source.commit_signal(&polled.pending)?;
        persist_validators(store, &polled.pending).await?;
    }
    Ok(AccountPoll { changed, poll_interval })
}

fn poll_seconds(poll_interval: Option<Duration>) -> Result<u32, Error> {
    let requested = match poll_interval {
        Some(interval) => u32::try_from(interval.as_secs())
            .map_err(|_| Error::Validation { reason: POLL_INTERVAL_UNREPRESENTABLE.to_string() })?,
        None => MIN_PR_INBOX_POLL_SECONDS,
    };
    Ok(requested.max(MIN_PR_INBOX_POLL_SECONDS))
}

pub async fn poll_pull_request_inbox_with<S: PullRequestInboxSource, K: PrInboxChangeSink>(
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    accounts: &[InboxAccount<S>],
    sink: &K,
    clock: &dyn Clock,
) -> Result<PrInboxPollOutcome, Error> {
    let mut changed_connection_ids = Vec::new();
    let mut next_poll_after_seconds = MIN_PR_INBOX_POLL_SECONDS;
    for account in accounts {
        let lock = gate.account_lock(&account.id.connection_id).await;
        let _held = lock.lock().await;
        match &account.source {
            Ok(source) => {
                let polled = poll_account(store, &account.id, source, clock).await?;
                if polled.changed {
                    changed_connection_ids.push(account.id.connection_id.clone());
                }
                next_poll_after_seconds =
                    next_poll_after_seconds.max(poll_seconds(polled.poll_interval)?);
            }
            Err(error) => record_account_failure(store, &account.id, error, clock).await?,
        }
    }
    let changed = !changed_connection_ids.is_empty();
    if changed {
        sink.inbox_changed(PrInboxChangedEvent { connection_ids: changed_connection_ids })?;
    }
    Ok(PrInboxPollOutcome { changed, next_poll_after_seconds })
}

pub async fn poll_pull_request_inbox_with_refresh<
    S: PullRequestInboxSource,
    K: PrInboxChangeSink,
    F: Future<Output = ()>,
>(
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    accounts: &[InboxAccount<S>],
    sink: &K,
    clock: &dyn Clock,
    refresh: F,
) -> Result<PrInboxPollOutcome, Error> {
    let outcome = poll_pull_request_inbox_with(store, gate, accounts, sink, clock).await?;
    refresh.await;
    Ok(outcome)
}

pub async fn list_pull_request_inbox_with(
    store: &store::SqlStore,
    connected: &[InboxAccountId],
    reconnect: &[ReconnectAccount],
    request: PrInboxListRequest,
    clock: &dyn Clock,
) -> Result<PrInboxPage, Error> {
    if let Some(query) = &request.filter.query {
        validated_query(query)?;
    }
    let listing = store
        .list_pull_request_inbox(
            provider_account_ids(connected),
            request.bucket.into(),
            request.filter,
            request.limit,
        )
        .await?;
    let connections: HashMap<&store::RecordId, &str> = connected
        .iter()
        .map(|account| (&account.provider_account_id, account.connection_id.as_str()))
        .collect();
    let mut items = Vec::with_capacity(listing.rows.len());
    for row in listing.rows {
        let connection_id =
            connections.get(&row.provider_account_id).ok_or_else(|| Error::Validation {
                reason: format!("{UNLISTED_INBOX_ACCOUNT}: {}", row.provider_account_id.as_str()),
            })?;
        let change_size_too_large = is_gitlab_change_size_too_large(
            row.provider_kind,
            &row.pull_request.facts,
            &row.pull_request.head_oid,
            row.pull_request.base_oid.as_ref(),
        );
        items.push(PrInboxRow {
            ci_status: row.pull_request.facts.ci_status.clone(),
            additions: row.pull_request.facts.additions,
            deletions: row.pull_request.facts.deletions,
            changes_count: row.pull_request.facts.changes_count,
            change_size_too_large,
            connection_id: (*connection_id).to_string(),
            provider_account_id: row.provider_account_id.as_str().to_string(),
            provider_kind: match row.provider_kind {
                store::StoredProviderKind::GitHub => shared_types::provider::ProviderKind::GitHub,
                store::StoredProviderKind::GitLab => shared_types::provider::ProviderKind::GitLab,
            },
            provider_host: row.provider_host.as_str().to_string(),
            is_draft: row.is_draft,
            repository_remote_id: row.repository_remote_id,
            repository_full_path: row.repository_full_path,
            pull_request: normalize_pull_request(row.pull_request),
        });
    }
    let accounts =
        account_statuses(store, connected, &listing.states, reconnect, clock, &HashMap::new())
            .await?;
    Ok(PrInboxPage {
        bucket: request.bucket,
        items,
        authored_count: listing.authored_count,
        review_requested_count: listing.review_requested_count,
        all_count: listing.all_count,
        truncated: listing.truncated,
        accounts,
    })
}

pub(crate) fn is_gitlab_change_size_too_large(
    provider_kind: store::StoredProviderKind,
    facts: &store::PullRequestFacts,
    head_oid: &store::CommitOid,
    base_oid: Option<&store::CommitOid>,
) -> bool {
    provider_kind == store::StoredProviderKind::GitLab
        && facts.change_size_status
            == Some(shared_types::pull_request_change_size::ChangeSizeStatus::TooLarge)
        && facts.change_size_head_oid.as_ref() == Some(head_oid)
        && facts.change_size_base_oid.as_ref() == base_oid
}

fn connected_ids(
    listing: &shared_types::provider::ProviderAccountListing,
) -> Result<Vec<InboxAccountId>, Error> {
    listing
        .accounts
        .iter()
        .map(|view| {
            Ok(InboxAccountId {
                connection_id: view.connection_id.clone(),
                provider_account_id: store::RecordId::parse(&view.provider_account_id)?,
            })
        })
        .collect()
}

async fn connected_accounts(
    provider: &ProviderService,
) -> Result<Vec<InboxAccount<ConnectionInboxSource>>, Error> {
    let listing = provider.accounts().await?;
    let mut accounts = Vec::with_capacity(listing.accounts.len());
    for id in connected_ids(&listing)? {
        let source = provider.connection(&id.connection_id).await.map(ConnectionInboxSource::new);
        accounts.push(InboxAccount { id, source });
    }
    Ok(accounts)
}

async fn enqueue_gitlab_fact_refreshes(
    provider: &Arc<ProviderService>,
    accounts: &[InboxAccount<ConnectionInboxSource>],
    app: AppHandle,
) {
    let emit = app_fact_refresh_emitter(app);
    for account in accounts {
        if account
            .source
            .as_ref()
            .is_ok_and(|source| source.scope().instance().kind() == ProviderKind::GitLab)
        {
            provider
                .enqueue_fact_refresh_for_account(
                    account.id.provider_account_id.as_str().to_owned(),
                    Arc::clone(&emit),
                )
                .await;
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn sweep_pull_request_inbox(
    app: AppHandle,
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    gate: State<'_, Arc<PullRequestInboxGate>>,
) -> Result<PrInboxSyncSummary, IpcError> {
    let accounts = connected_accounts(&provider).await?;
    let reconnect = provider.reconnect_required().await?;
    let summary = sweep_pull_request_inbox_with(&store, &gate, &accounts, &reconnect, &SystemClock)
        .await
        .map_err(IpcError::from)?;
    enqueue_gitlab_fact_refreshes(provider.inner(), &accounts, app).await;
    Ok(summary)
}

#[tauri::command]
#[specta::specta]
pub async fn poll_pull_request_inbox(
    app: tauri::AppHandle,
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    gate: State<'_, Arc<PullRequestInboxGate>>,
) -> Result<PrInboxPollOutcome, IpcError> {
    let accounts = connected_accounts(&provider).await?;
    let outcome = poll_pull_request_inbox_with_refresh(
        &store,
        &gate,
        &accounts,
        &app,
        &SystemClock,
        enqueue_gitlab_fact_refreshes(provider.inner(), &accounts, app.clone()),
    )
    .await
    .map_err(IpcError::from)?;
    Ok(outcome)
}

#[tauri::command]
#[specta::specta]
pub async fn list_pull_request_inbox(
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    request: PrInboxListRequest,
) -> Result<PrInboxPage, IpcError> {
    let listing = provider.accounts().await?;
    let connected = connected_ids(&listing)?;
    let reconnect = provider.reconnect_required().await?;
    list_pull_request_inbox_with(&store, &connected, &reconnect, request, &SystemClock)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_saved_pr_inbox_filters(
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<SavedPrInboxFilterPage, IpcError> {
    list_saved_pr_inbox_filters_impl(&store).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn upsert_saved_pr_inbox_filter(
    store: State<'_, Arc<store::SqlStore>>,
    filter: SavedPrInboxFilterInput,
) -> Result<SavedPrInboxFilterDto, IpcError> {
    upsert_saved_pr_inbox_filter_impl(&store, filter, &SystemClock).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_saved_pr_inbox_filter(
    store: State<'_, Arc<store::SqlStore>>,
    filter_id: String,
) -> Result<(), IpcError> {
    delete_saved_pr_inbox_filter_impl(&store, filter_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_pr_inbox_last_used_filter(
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Option<PrInboxLastUsedFilter>, IpcError> {
    get_pr_inbox_last_used_filter_impl(&store).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn set_pr_inbox_last_used_filter(
    store: State<'_, Arc<store::SqlStore>>,
    last_used: PrInboxLastUsedFilter,
) -> Result<PrInboxLastUsedFilter, IpcError> {
    set_pr_inbox_last_used_filter_impl(&store, last_used, &SystemClock)
        .await
        .map_err(IpcError::from)
}
