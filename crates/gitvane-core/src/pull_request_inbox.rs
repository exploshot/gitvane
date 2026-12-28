use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use providers::contract::{
    capability::CapabilityOutcome,
    identity::{AccountScope, ProviderKind},
    inbox::{InboxSignal, PullRequestInboxCursor, PullRequestInboxItem, PullRequestInboxPage},
    time::Clock,
};
use providers::transport::conditional::{InboxSignalPoll, ValidatorCapture};
use shared_errors::Error;
use shared_types::pull_request_inbox::{
    MIN_PR_INBOX_LIST_LIMIT, PrInboxAccountPollInterval, PrInboxAccountState, PrInboxAccountStatus,
    PrInboxBucket, PrInboxChangedEvent, PrInboxChangedRepository, PrInboxFilter,
    PrInboxListRequest, PrInboxPage, PrInboxPollOutcome, PrInboxProviderFailure, PrInboxRow,
    PrInboxStaleReason, PrInboxSyncSummary,
};
use shared_types::{
    PrInboxStateScope, PrQueryState, PrTeamMembershipStatus, PrTeamMembershipUnavailableReason,
};
use workspace_runtime::pull_request_inbox_sweep::{
    self, InboxFetch, InboxPage, InboxPageSource, InboxSweepAccount,
};

use crate::inbox_filters::validated_query;
use crate::pr_fact_refresh::FactRefreshEmitter;
use crate::provider_service::{Connection, ProviderService};
use crate::pull_request_sync::{
    classify_error_to_sync_failure, map_observation, partial_sync_in_progress,
};
use crate::pull_request_teams::{TeamMembershipSource, refresh_viewer_teams};
use crate::pull_requests::{cached_open_pull_requests, normalize_pull_request};
use crate::remote_stacks::mark_stacks;
use crate::stack_convert::stored_provider_kind_to_dto;

pub const MIN_PR_INBOX_POLL_SECONDS: u32 = 60;
pub const MAX_PR_INBOX_RATE_LIMIT_WAIT_SECONDS: i64 = 3_600;
pub const PR_INBOX_FALLBACK_SWEEP_SECONDS: i64 = 300;
pub use workspace_runtime::pull_request_inbox_sweep::{PR_INBOX_BUCKETS, PullRequestInboxGate};

const INBOX_STATE_TABLE: &str = "pull_request_inbox_state";
const DERIVE_INBOX_STATE_OPERATION: &str = "derive_pr_inbox_account_state";
const FAILED_STATE_WITHOUT_REASON: &str = "failed inbox state missing failure reason";
const UNLISTED_INBOX_ACCOUNT: &str = "inbox row belongs to an account that was not requested";
pub(crate) const INVALID_PAGE_CODE: &str = "invalid_page";
const MISSING_NEXT_CHECKPOINT: &str = "pull request inbox next cursor carries no checkpoint";
const POLL_INTERVAL_UNREPRESENTABLE: &str = "provider poll interval is unrepresentable as u32";
const POLL_SCHEDULE_UNREPRESENTABLE: &str = "provider poll schedule is unrepresentable";
const INBOX_ACCOUNT_NOT_CONNECTED: &str = "inbox account is not connected";

type SourceFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

pub use crate::provider_service::{InboxAccountId, ReconnectAccount};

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

    fn forget_cached_pages(&self) -> SourceFuture<'_, ()>;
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

    fn forget_cached_pages(&self) -> SourceFuture<'_, ()> {
        Box::pin(async move {
            self.connection.adapter.forget_cached_inbox_pages().await;
            Ok(())
        })
    }
}

pub trait PrInboxChangeSink: Send + Sync {
    fn inbox_changed(&self, event: PrInboxChangedEvent) -> Result<(), Error>;
}

struct AccountPoll {
    changed: bool,
    poll_interval: Option<Duration>,
    changed_remote_ids: Vec<String>,
    rate_limit_reset: Option<i64>,
}

fn inbox_failure(error: &Error) -> store::PullRequestSyncFailure {
    match classify_error_to_sync_failure(error) {
        store::PullRequestSyncFailure::InvalidPage => {
            store::PullRequestSyncFailure::provider(INVALID_PAGE_CODE, None, &error.to_string())
        }
        failure => failure,
    }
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

fn checked_next(
    next: &PullRequestInboxCursor,
    scope: &AccountScope,
    bucket: PrInboxBucket,
    state: PrInboxStateScope,
) -> Result<(), Error> {
    next.verify(scope, bucket, state)?;
    next.checkpoint()
        .ok_or_else(|| Error::Validation { reason: MISSING_NEXT_CHECKPOINT.to_string() })?;
    Ok(())
}

struct InboxSweepSource<'a, S>(&'a S);

impl<S: PullRequestInboxSource> InboxPageSource for InboxSweepSource<'_, S> {
    type Cursor = PullRequestInboxCursor;

    fn first_cursor(&self, bucket: PrInboxBucket, scope: PrInboxStateScope) -> Self::Cursor {
        PullRequestInboxCursor::first(self.0.scope(), bucket, scope)
    }

    fn fetch_page(
        &self,
        bucket: PrInboxBucket,
        cursor: Self::Cursor,
    ) -> SourceFuture<'_, InboxFetch<Self::Cursor>> {
        Box::pin(async move {
            match self.0.fetch_page(bucket, cursor).await? {
                CapabilityOutcome::Available(page) => {
                    let row_failure = page.row_error().map(inbox_failure);
                    let (items, next, _) = page.into_parts();
                    let observations =
                        items.into_iter().map(observation).collect::<Result<_, _>>()?;
                    Ok(InboxFetch::Page(InboxPage { observations, next, row_failure }))
                }
                CapabilityOutcome::Unavailable { capability, detail } => {
                    Ok(InboxFetch::Unavailable {
                        capability: capability.label().to_owned(),
                        detail,
                    })
                }
            }
        })
    }

    fn verify_next(
        &self,
        next: &Self::Cursor,
        bucket: PrInboxBucket,
        scope: PrInboxStateScope,
    ) -> Result<(), Error> {
        checked_next(next, self.0.scope(), bucket, scope)
    }

    fn classify_failure(&self, error: &Error) -> store::PullRequestSyncFailure {
        inbox_failure(error)
    }

    fn refresh_membership<'a>(
        &'a self,
        store: &'a store::SqlStore,
        account: &'a store::RecordId,
        now: &'a (dyn Fn() -> Result<i64, Error> + Send + Sync),
    ) -> SourceFuture<'a, PrTeamMembershipStatus> {
        Box::pin(async move {
            if self.0.scope().instance().kind() != ProviderKind::GitHub {
                Ok(PrTeamMembershipStatus::Unavailable {
                    reason: PrTeamMembershipUnavailableReason::UnsupportedProvider,
                })
            } else {
                refresh_viewer_teams(store, account, self.0, now()?).await
            }
        })
    }
}

async fn sweep_account<S: PullRequestInboxSource>(
    store: &store::SqlStore,
    account: &InboxAccountId,
    source: &S,
    clock: &dyn Clock,
) -> Result<Vec<pull_request_inbox_sweep::BucketSweep>, Error> {
    pull_request_inbox_sweep::sweep_account(
        store,
        &account.provider_account_id,
        &InboxSweepSource(source),
        &|| clock.unix_seconds(),
    )
    .await
}

async fn record_account_failure(
    store: &store::SqlStore,
    account: &InboxAccountId,
    error: &Error,
    clock: &dyn Clock,
) -> Result<(), Error> {
    pull_request_inbox_sweep::record_account_failure(
        store,
        &account.provider_account_id,
        inbox_failure(error),
        &|| clock.unix_seconds(),
    )
    .await
}

async fn account_states(
    store: &store::SqlStore,
    ids: Vec<store::RecordId>,
) -> Result<Vec<store::PullRequestInboxState>, Error> {
    let listing = store
        .list_pull_request_inbox(
            ids,
            PrInboxBucket::Authored.into(),
            PrQueryState::Open,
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
        store::PullRequestSyncFailure::RateLimited { reset_at } => {
            PrInboxStaleReason::RateLimited { reset_at: *reset_at }
        }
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
    let recent_states = store
        .pull_request_inbox_scope_states(provider_account_ids(connected), PrInboxStateScope::Recent)
        .await?;
    for account in connected {
        if reconnect.iter().any(|entry| entry.connection_id == account.connection_id) {
            continue;
        }
        for bucket in PR_INBOX_BUCKETS {
            let recent = find_state(&recent_states, &account.provider_account_id, bucket)
                .filter(|recent| recent.status == store::PullRequestInboxStatus::Failed);
            let open = find_state(connected_states, &account.provider_account_id, bucket);
            let shown = match (open, recent) {
                (Some(open), Some(recent)) if settled(open.status) => Some(recent),
                _ => open,
            };
            let (state, last_complete_at) = match shown {
                Some(stored) => (account_state(stored, now)?, stored.last_complete_at),
                None => (PrInboxAccountState::NeverSynced, None),
            };
            let failed_at = shown
                .filter(|_| matches!(state, PrInboxAccountState::Failed { .. }))
                .map(|stored| stored.last_attempt_at);
            statuses.push(PrInboxAccountStatus {
                connection_id: account.connection_id.clone(),
                provider_account_id: Some(account.provider_account_id.as_str().to_string()),
                bucket: Some(bucket),
                state,
                last_complete_at,
                failed_at,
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
            state: if account.credential_pending {
                PrInboxAccountState::CredentialPending
            } else {
                PrInboxAccountState::ReconnectRequired
            },
            last_complete_at,
            failed_at: None,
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
    for account in accounts {
        if let Ok(source) = &account.source {
            source.forget_cached_pages().await?;
        }
    }
    sweep_keeping_cached_pages(store, gate, accounts, reconnect, clock).await
}

async fn sweep_keeping_cached_pages<S: PullRequestInboxSource>(
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    accounts: &[InboxAccount<S>],
    reconnect: &[ReconnectAccount],
    clock: &dyn Clock,
) -> Result<PrInboxSyncSummary, Error> {
    let adapted: Vec<_> = accounts
        .iter()
        .map(|account| InboxSweepAccount {
            connection_id: &account.id.connection_id,
            provider_account_id: &account.id.provider_account_id,
            source: account.source.as_ref().map(InboxSweepSource),
        })
        .collect();
    let result = pull_request_inbox_sweep::sweep_connected_accounts(
        store,
        gate,
        &adapted,
        &|| clock.unix_seconds(),
        inbox_failure,
    )
    .await?;
    let connected: Vec<InboxAccountId> =
        accounts.iter().map(|account| account.id.clone()).collect();
    let states = account_states(store, provider_account_ids(&connected)).await?;
    let statuses =
        account_statuses(store, &connected, &states, reconnect, clock, &result.team_memberships)
            .await?;
    Ok(PrInboxSyncSummary { accounts: statuses, changed: result.changed })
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
            return Ok(AccountPoll {
                changed: false,
                poll_interval: None,
                changed_remote_ids: Vec::new(),
                rate_limit_reset: failure_rate_limit_reset(&inbox_failure(&error)),
            });
        }
    };
    let now = clock.unix_seconds()?;
    let (triggered, poll_interval) = match &polled.signal {
        InboxSignal::Changed { poll_interval } => (true, *poll_interval),
        InboxSignal::Unchanged { poll_interval } => (false, *poll_interval),
        InboxSignal::Unsupported => (fallback_sweep_due(&states, account, now), None),
    };
    if all_buckets_settled(&states, account) && !triggered {
        return Ok(AccountPoll {
            changed: false,
            poll_interval,
            changed_remote_ids: Vec::new(),
            rate_limit_reset: latest_rate_limit_reset(&states),
        });
    }
    let failed_before = states.iter().any(|state| state.failure.is_some());
    let sweeps = sweep_account(store, account, source, clock).await?;
    let settled_now = sweeps.iter().all(|sweep| settled(sweep.state.status));
    let changed = sweeps.iter().any(|sweep| sweep.changed) || failed_before && settled_now;
    if settled_now {
        source.commit_signal(&polled.pending)?;
        persist_validators(store, &polled.pending).await?;
    }
    let rate_limit_reset = latest_rate_limit_reset(sweeps.iter().map(|sweep| &sweep.state));
    let changed_remote_ids =
        sweeps.into_iter().flat_map(|sweep| sweep.changed_remote_ids).collect();
    Ok(AccountPoll { changed, poll_interval, changed_remote_ids, rate_limit_reset })
}

fn failure_rate_limit_reset(failure: &store::PullRequestSyncFailure) -> Option<i64> {
    match failure {
        store::PullRequestSyncFailure::RateLimited { reset_at } => *reset_at,
        _ => None,
    }
}

fn latest_rate_limit_reset<'a>(
    states: impl IntoIterator<Item = &'a store::PullRequestInboxState>,
) -> Option<i64> {
    states
        .into_iter()
        .filter(|state| state.status == store::PullRequestInboxStatus::Failed)
        .filter_map(|state| state.failure.as_ref().and_then(failure_rate_limit_reset))
        .max()
}

fn rate_limit_wait(latest_reset: Option<i64>, now: i64) -> Result<u32, Error> {
    let Some(reset_at) = latest_reset else {
        return Ok(0);
    };
    let wait = reset_at.saturating_sub(now).clamp(0, MAX_PR_INBOX_RATE_LIMIT_WAIT_SECONDS);
    u32::try_from(wait)
        .map_err(|_| Error::Validation { reason: POLL_INTERVAL_UNREPRESENTABLE.to_string() })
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
    retain_connected_polls: bool,
) -> Result<PrInboxPollOutcome, Error> {
    let mut changed_connection_ids = Vec::new();
    let mut changed_repositories = BTreeSet::new();
    let connection_ids: Vec<String> =
        accounts.iter().map(|account| account.id.connection_id.clone()).collect();
    if retain_connected_polls {
        gate.retain_account_polls(&connection_ids).await;
    }
    for account in accounts {
        let lock = gate.account_lock(&account.id.connection_id).await;
        let _held = lock.lock().await;
        let _account_lock = pull_request_inbox_sweep::acquire_account_inbox_lock(
            store,
            &account.id.provider_account_id,
        )
        .await?;
        let now = clock.unix_seconds()?;
        let claim = store
            .claim_pull_request_inbox_poll(
                account.id.provider_account_id.clone(),
                now,
                MIN_PR_INBOX_POLL_SECONDS,
            )
            .await?;
        if !claim.claimed {
            gate.reschedule_account_poll(&account.id.connection_id, claim.next_poll_at).await;
            continue;
        }
        gate.reschedule_account_poll(&account.id.connection_id, claim.next_poll_at).await;
        let (poll_interval, rate_limit_reset) = match &account.source {
            Ok(source) => {
                let polled = poll_account(store, &account.id, source, clock).await?;
                if polled.changed {
                    changed_connection_ids.push(account.id.connection_id.clone());
                }
                for remote_id in polled.changed_remote_ids {
                    changed_repositories.insert((account.id.connection_id.clone(), remote_id));
                }
                (poll_seconds(polled.poll_interval)?, polled.rate_limit_reset)
            }
            Err(error) => {
                record_account_failure(store, &account.id, error, clock).await?;
                (MIN_PR_INBOX_POLL_SECONDS, failure_rate_limit_reset(&inbox_failure(error)))
            }
        };
        let scheduled_at = clock.unix_seconds()?;
        let poll_interval = poll_interval.max(rate_limit_wait(rate_limit_reset, scheduled_at)?);
        let next_poll = scheduled_at.checked_add(i64::from(poll_interval)).ok_or_else(|| {
            Error::Validation { reason: POLL_SCHEDULE_UNREPRESENTABLE.to_owned() }
        })?;
        let next_poll = store
            .extend_pull_request_inbox_poll(account.id.provider_account_id.clone(), next_poll)
            .await?;
        gate.schedule_account_poll(&account.id.connection_id, next_poll, poll_interval).await;
    }
    let now = clock.unix_seconds()?;
    let next_poll_after_seconds = match gate.next_poll_delay_seconds(&connection_ids, now).await? {
        Some(delay) => delay.max(MIN_PR_INBOX_POLL_SECONDS),
        None => MIN_PR_INBOX_POLL_SECONDS,
    };
    let changed = !changed_connection_ids.is_empty();
    let changed_repositories: Vec<PrInboxChangedRepository> = changed_repositories
        .into_iter()
        .map(|(connection_id, remote_id)| PrInboxChangedRepository { connection_id, remote_id })
        .collect();
    if changed {
        sink.inbox_changed(PrInboxChangedEvent {
            connection_ids: changed_connection_ids.clone(),
            repositories: changed_repositories.clone(),
        })?;
    }
    let account_poll_intervals = gate
        .account_poll_intervals(&connection_ids)
        .await
        .into_iter()
        .map(|(connection_id, seconds)| PrInboxAccountPollInterval { connection_id, seconds })
        .collect();
    Ok(PrInboxPollOutcome {
        changed,
        next_poll_after_seconds,
        account_poll_intervals,
        changed_connection_ids,
        changed_repositories,
    })
}

async fn mark_inbox_stacks(store: &store::SqlStore, items: &mut [PrInboxRow]) -> Result<(), Error> {
    let repositories: BTreeSet<(String, String)> = items
        .iter()
        .map(|item| {
            (item.provider_account_id.clone(), item.pull_request.provider_repository_id.clone())
        })
        .collect();
    for (account, repository) in repositories {
        let scope = store::PullRequestSyncScope {
            provider_account_id: store::RecordId::parse(&account)?,
            provider_repository_id: store::RecordId::parse(&repository)?,
        };
        let all = cached_open_pull_requests(store, scope).await?;
        mark_stacks(items.iter_mut().map(|item| &mut item.pull_request), &all);
    }
    Ok(())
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
        .list_pull_request_inbox_page(
            provider_account_ids(connected),
            request.bucket.into(),
            request.state,
            request.filter,
            request.limit,
            request.offset,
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
        let change_size_too_large = crate::pull_requests::is_gitlab_change_size_too_large(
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
            provider_kind: stored_provider_kind_to_dto(row.provider_kind),
            provider_host: row.provider_host.as_str().to_string(),
            is_draft: row.is_draft,
            repository_remote_id: row.repository_remote_id,
            repository_full_path: row.repository_full_path,
            pull_request: normalize_pull_request(row.pull_request),
        });
    }
    mark_inbox_stacks(store, &mut items).await?;
    let accounts =
        account_statuses(store, connected, &listing.states, reconnect, clock, &HashMap::new())
            .await?;
    Ok(PrInboxPage {
        bucket: request.bucket,
        items,
        authored_count: listing.authored_count,
        review_requested_count: listing.review_requested_count,
        all_count: listing.all_count,
        state_counts: listing.state_counts,
        truncated: listing.truncated,
        accounts,
    })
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
    provider_account_id: Option<&store::RecordId>,
) -> Result<Vec<InboxAccount<ConnectionInboxSource>>, Error> {
    let listing = provider.accounts().await?;
    let ids = select_connected_ids(connected_ids(&listing)?, provider_account_id);
    let mut accounts = Vec::with_capacity(ids.len());
    for id in ids {
        let source = provider.connection(&id.connection_id).await.map(ConnectionInboxSource::new);
        accounts.push(InboxAccount { id, source });
    }
    Ok(accounts)
}

fn select_connected_ids(
    accounts: Vec<InboxAccountId>,
    provider_account_id: Option<&store::RecordId>,
) -> Vec<InboxAccountId> {
    match provider_account_id {
        Some(id) => {
            accounts.into_iter().filter(|account| &account.provider_account_id == id).collect()
        }
        None => accounts,
    }
}

fn select_reconnect_accounts(
    reconnect: Vec<ReconnectAccount>,
    provider_account_id: Option<&store::RecordId>,
) -> Vec<ReconnectAccount> {
    match provider_account_id {
        Some(id) => reconnect
            .into_iter()
            .filter(|account| account.provider_account_id.as_ref() == Some(id))
            .collect(),
        None => reconnect,
    }
}

fn require_selected_account(
    provider_account_id: Option<&store::RecordId>,
    connected_count: usize,
    reconnect_count: usize,
) -> Result<(), Error> {
    if provider_account_id.is_some() && connected_count == 0 && reconnect_count == 0 {
        return Err(Error::Validation { reason: INBOX_ACCOUNT_NOT_CONNECTED.to_owned() });
    }
    Ok(())
}

pub async fn sweep_pull_request_inbox_service(
    provider: &ProviderService,
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    clock: &dyn Clock,
) -> Result<PrInboxSyncSummary, Error> {
    sweep_pull_request_inbox_service_scoped(provider, store, gate, None, clock).await
}

pub async fn sweep_pull_request_inbox_service_scoped(
    provider: &ProviderService,
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    provider_account_id: Option<&str>,
    clock: &dyn Clock,
) -> Result<PrInboxSyncSummary, Error> {
    let scope = provider_account_id.map(store::RecordId::parse).transpose()?;
    let accounts = connected_accounts(provider, scope.as_ref()).await?;
    let reconnect = select_reconnect_accounts(provider.reconnect_required().await?, scope.as_ref());
    require_selected_account(scope.as_ref(), accounts.len(), reconnect.len())?;
    sweep_pull_request_inbox_with(store, gate, &accounts, &reconnect, clock).await
}

pub async fn poll_pull_request_inbox_service<K: PrInboxChangeSink>(
    provider: &ProviderService,
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    sink: &K,
    clock: &dyn Clock,
) -> Result<PrInboxPollOutcome, Error> {
    poll_pull_request_inbox_service_scoped(provider, store, gate, None, sink, clock).await
}

pub async fn poll_pull_request_inbox_service_scoped<K: PrInboxChangeSink>(
    provider: &ProviderService,
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    provider_account_id: Option<&str>,
    sink: &K,
    clock: &dyn Clock,
) -> Result<PrInboxPollOutcome, Error> {
    let scope = provider_account_id.map(store::RecordId::parse).transpose()?;
    let accounts = connected_accounts(provider, scope.as_ref()).await?;
    let reconnect_count = match scope.as_ref() {
        Some(id) => select_reconnect_accounts(provider.reconnect_required().await?, Some(id)).len(),
        None => 0,
    };
    require_selected_account(scope.as_ref(), accounts.len(), reconnect_count)?;
    poll_pull_request_inbox_with(store, gate, &accounts, sink, clock, provider_account_id.is_none())
        .await
}

pub async fn list_pull_request_inbox_service(
    provider: &ProviderService,
    store: &store::SqlStore,
    request: PrInboxListRequest,
    clock: &dyn Clock,
) -> Result<PrInboxPage, Error> {
    list_pull_request_inbox_service_scoped(provider, store, None, request, clock).await
}

pub async fn list_pull_request_inbox_service_scoped(
    provider: &ProviderService,
    store: &store::SqlStore,
    provider_account_id: Option<&str>,
    request: PrInboxListRequest,
    clock: &dyn Clock,
) -> Result<PrInboxPage, Error> {
    let scope = provider_account_id.map(store::RecordId::parse).transpose()?;
    let (cached, unavailable) = provider.cached_inbox_accounts().await?;
    let mut connected = select_connected_ids(cached, scope.as_ref());
    let mut reconnect = select_reconnect_accounts(unavailable, scope.as_ref());
    if let Some(connection_id) = request.connection_id.as_deref() {
        connected.retain(|account| account.connection_id == connection_id);
        reconnect.retain(|account| account.connection_id == connection_id);
        if connected.is_empty() && reconnect.is_empty() {
            return Err(Error::Validation { reason: INBOX_ACCOUNT_NOT_CONNECTED.to_owned() });
        }
    }
    require_selected_account(scope.as_ref(), connected.len(), reconnect.len())?;
    list_pull_request_inbox_with(store, &connected, &reconnect, request, clock).await
}

async fn enqueue_fact_refreshes_for_connected_accounts(
    provider: &ProviderService,
    emit: FactRefreshEmitter,
) -> Result<(), Error> {
    let listing = provider.accounts().await?;
    provider.enqueue_fact_refreshes_for_listing(&listing, emit).await;
    Ok(())
}

pub async fn sweep_pull_request_inbox_refreshing_facts(
    provider: &ProviderService,
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    clock: &dyn Clock,
    emit: FactRefreshEmitter,
) -> Result<PrInboxSyncSummary, Error> {
    let summary = sweep_pull_request_inbox_service(provider, store, gate, clock).await?;
    enqueue_fact_refreshes_for_connected_accounts(provider, emit).await?;
    Ok(summary)
}

pub async fn revalidate_pull_request_inbox_refreshing_facts(
    provider: &ProviderService,
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    clock: &dyn Clock,
    emit: FactRefreshEmitter,
) -> Result<PrInboxSyncSummary, Error> {
    let accounts = connected_accounts(provider, None).await?;
    let reconnect = select_reconnect_accounts(provider.reconnect_required().await?, None);
    let summary = sweep_keeping_cached_pages(store, gate, &accounts, &reconnect, clock).await?;
    enqueue_fact_refreshes_for_connected_accounts(provider, emit).await?;
    Ok(summary)
}

pub async fn poll_pull_request_inbox_refreshing_facts<K: PrInboxChangeSink>(
    provider: &ProviderService,
    store: &store::SqlStore,
    gate: &PullRequestInboxGate,
    sink: &K,
    clock: &dyn Clock,
    emit: FactRefreshEmitter,
) -> Result<PrInboxPollOutcome, Error> {
    let outcome = poll_pull_request_inbox_service(provider, store, gate, sink, clock).await?;
    if outcome.changed {
        enqueue_fact_refreshes_for_connected_accounts(provider, emit).await?;
    }
    Ok(outcome)
}
