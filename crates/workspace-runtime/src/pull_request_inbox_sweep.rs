use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use shared_errors::Error;
use shared_types::{
    DASHBOARD_RECENT_PR_MAX_PAGES, MAX_PR_INBOX_PAGES_PER_BUCKET, PR_INBOX_STATE_SCOPES,
    PrInboxBucket, PrInboxStateScope, PrTeamMembershipStatus,
};
use store::{
    PullRequestInboxObservation, PullRequestInboxState, PullRequestInboxSweepOutcome,
    PullRequestSyncFailure, RecordId, SqlStore,
};
use tokio::sync::Mutex;

pub const PR_INBOX_BUCKETS: [PrInboxBucket; 2] =
    [PrInboxBucket::Authored, PrInboxBucket::ReviewRequested];
pub const PR_INBOX_RECENT_SWEEP_SECONDS: i64 = 900;
const MISSING_POLL_SCHEDULE: &str = "inbox account poll schedule is missing";
const POLL_DELAY_UNREPRESENTABLE: &str = "inbox account poll delay is unrepresentable";
const INBOX_LOCK_TASK_FAILED: &str = "inbox account lock task failed";
const INBOX_LOCK_OPERATION: &str = "pull_request_inbox_lock";
const INBOX_LOCK_TABLE: &str = "pull_request_inbox_state";

pub async fn acquire_account_inbox_lock(
    store: &SqlStore,
    account: &RecordId,
) -> Result<store::PullRequestInboxLockGuard, Error> {
    let lock = store.pull_request_inbox_lock();
    let account = account.clone();
    tokio::task::spawn_blocking(move || lock.acquire(&account)).await.map_err(|error| {
        Error::Store {
            operation: INBOX_LOCK_OPERATION,
            table: INBOX_LOCK_TABLE.to_owned(),
            detail: format!("{INBOX_LOCK_TASK_FAILED}: {error}"),
        }
    })?
}

pub struct InboxPage<C> {
    pub observations: Vec<PullRequestInboxObservation>,
    pub next: Option<C>,
}

pub type InboxFetchFuture<'a, C> =
    Pin<Box<dyn Future<Output = Result<InboxFetch<C>, Error>> + Send + 'a>>;

pub enum InboxFetch<C> {
    Page(InboxPage<C>),
    Unavailable { capability: String, detail: String },
}

pub trait InboxPageSource: Send + Sync {
    type Cursor: Send;

    fn first_cursor(&self, bucket: PrInboxBucket, scope: PrInboxStateScope) -> Self::Cursor;

    fn fetch_page(
        &self,
        bucket: PrInboxBucket,
        cursor: Self::Cursor,
    ) -> InboxFetchFuture<'_, Self::Cursor>;

    fn verify_next(
        &self,
        next: &Self::Cursor,
        bucket: PrInboxBucket,
        scope: PrInboxStateScope,
    ) -> Result<(), Error>;

    fn classify_failure(&self, error: &Error) -> PullRequestSyncFailure;

    fn refresh_membership<'a>(
        &'a self,
        store: &'a SqlStore,
        account: &'a RecordId,
        now: &'a (dyn Fn() -> Result<i64, Error> + Send + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<PrTeamMembershipStatus, Error>> + Send + 'a>>;
}

pub struct InboxSweepAccount<'a, S> {
    pub connection_id: &'a str,
    pub provider_account_id: &'a RecordId,
    pub source: Result<S, &'a Error>,
}

pub struct InboxSweepResult {
    pub changed: bool,
    pub team_memberships: HashMap<String, PrTeamMembershipStatus>,
}

// see NGG-336: one lock per account serializes sweep, poll and commit.
#[derive(Default)]
pub struct PullRequestInboxGate {
    accounts: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    next_polls: Mutex<HashMap<String, (i64, Option<u32>)>>,
}

impl PullRequestInboxGate {
    pub async fn account_lock(&self, connection_id: &str) -> Arc<Mutex<()>> {
        let mut accounts = self.accounts.lock().await;
        accounts.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = accounts.get(connection_id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        accounts.insert(connection_id.to_string(), Arc::downgrade(&lock));
        lock
    }

    pub async fn retire_account(&self, connection_id: &str) {
        let lock = {
            let accounts = self.accounts.lock().await;
            accounts.get(connection_id).and_then(Weak::upgrade)
        };
        if let Some(lock) = lock {
            let _held = lock.lock().await;
            let mut accounts = self.accounts.lock().await;
            if accounts
                .get(connection_id)
                .is_some_and(|current| current.ptr_eq(&Arc::downgrade(&lock)))
            {
                if Arc::strong_count(&lock) == 1 {
                    accounts.remove(connection_id);
                }
                self.next_polls.lock().await.remove(connection_id);
            }
        } else {
            let mut accounts = self.accounts.lock().await;
            if accounts.get(connection_id).and_then(Weak::upgrade).is_none() {
                accounts.remove(connection_id);
                self.next_polls.lock().await.remove(connection_id);
            }
        }
    }

    pub async fn account_poll_due(&self, connection_id: &str, now: i64) -> bool {
        let next_polls = self.next_polls.lock().await;
        match next_polls.get(connection_id) {
            Some((next_poll, _)) => now >= *next_poll,
            None => true,
        }
    }

    pub async fn schedule_account_poll(&self, connection_id: &str, next_poll: i64, interval: u32) {
        self.next_polls.lock().await.insert(connection_id.to_owned(), (next_poll, Some(interval)));
    }

    pub async fn reschedule_account_poll(&self, connection_id: &str, next_poll: i64) {
        let mut next_polls = self.next_polls.lock().await;
        let interval = next_polls.get(connection_id).and_then(|(_, interval)| *interval);
        next_polls.insert(connection_id.to_owned(), (next_poll, interval));
    }

    pub async fn account_poll_intervals(&self, connection_ids: &[String]) -> Vec<(String, u32)> {
        let next_polls = self.next_polls.lock().await;
        connection_ids
            .iter()
            .filter_map(|connection_id| {
                next_polls.get(connection_id).and_then(|(_, interval)| {
                    interval.map(|interval| (connection_id.clone(), interval))
                })
            })
            .collect()
    }

    pub async fn retain_account_polls(&self, connection_ids: &[String]) {
        self.next_polls
            .lock()
            .await
            .retain(|connection_id, _| connection_ids.iter().any(|active| active == connection_id));
    }

    pub async fn next_poll_delay_seconds(
        &self,
        connection_ids: &[String],
        now: i64,
    ) -> Result<Option<u32>, Error> {
        let next_polls = self.next_polls.lock().await;
        let mut earliest = None;
        for connection_id in connection_ids {
            let (next_poll, _) = next_polls
                .get(connection_id)
                .ok_or_else(|| Error::Validation { reason: MISSING_POLL_SCHEDULE.to_owned() })?;
            let remaining = next_poll.saturating_sub(now).max(0);
            let remaining = u32::try_from(remaining)
                .map_err(|_| Error::Validation { reason: POLL_DELAY_UNREPRESENTABLE.to_owned() })?;
            earliest = Some(earliest.map_or(remaining, |current: u32| current.min(remaining)));
        }
        Ok(earliest)
    }

    pub async fn retained_account_count(&self) -> usize {
        self.accounts.lock().await.len()
    }
}

pub struct BucketSweep {
    pub state: PullRequestInboxState,
    pub changed: bool,
    pub changed_remote_ids: Vec<String>,
}

const CAPABILITY_UNAVAILABLE_CODE: &str = "capability_unavailable";
const CAPABILITY_UNAVAILABLE_MESSAGE: &str = "Provider inbox capability is unavailable";
const CAPABILITY_DETAIL_SEPARATOR: &str = ": ";

// see NGG-329: only provider faults become a failed sweep; store and clock
// faults propagate instead of being reported as provider failures.
async fn walk_bucket<S: InboxPageSource>(
    store: &SqlStore,
    sweep: &store::PullRequestInboxSweep,
    source: &S,
    bucket: PrInboxBucket,
    now: &(dyn Fn() -> Result<i64, Error> + Send + Sync),
    applied: &mut usize,
    changed_remote_ids: &mut Vec<String>,
) -> Result<PullRequestInboxSweepOutcome, Error> {
    let mut cursor = source.first_cursor(bucket, sweep.scope);
    for _ in 0..page_bound(sweep.scope) {
        let fetched = match source.fetch_page(bucket, cursor).await {
            Ok(fetched) => fetched,
            Err(error) => {
                return Ok(PullRequestInboxSweepOutcome::Failed(source.classify_failure(&error)));
            }
        };
        let page = match fetched {
            InboxFetch::Page(page) => page,
            InboxFetch::Unavailable { capability, detail } => {
                return Ok(PullRequestInboxSweepOutcome::Failed(PullRequestSyncFailure::provider(
                    CAPABILITY_UNAVAILABLE_CODE,
                    None,
                    &format!(
                        "{CAPABILITY_UNAVAILABLE_MESSAGE}{CAPABILITY_DETAIL_SEPARATOR}{capability}{CAPABILITY_DETAIL_SEPARATOR}{detail}"
                    ),
                )));
            }
        };
        let outcome =
            store.apply_pull_request_inbox_page(sweep.clone(), page.observations, now()?).await?;
        *applied += outcome.applied;
        changed_remote_ids.extend(outcome.changed_remote_ids);
        let Some(next) = page.next else {
            return Ok(PullRequestInboxSweepOutcome::Complete);
        };
        if let Err(error) = source.verify_next(&next, bucket, sweep.scope) {
            return Ok(PullRequestInboxSweepOutcome::Failed(source.classify_failure(&error)));
        }
        cursor = next;
    }
    Ok(PullRequestInboxSweepOutcome::Truncated)
}

fn page_bound(scope: PrInboxStateScope) -> u32 {
    match scope {
        PrInboxStateScope::Open => MAX_PR_INBOX_PAGES_PER_BUCKET,
        PrInboxStateScope::Recent => DASHBOARD_RECENT_PR_MAX_PAGES,
    }
}

async fn sweep_bucket<S: InboxPageSource>(
    store: &SqlStore,
    account: &RecordId,
    source: &S,
    bucket: PrInboxBucket,
    scope: PrInboxStateScope,
    now: &(dyn Fn() -> Result<i64, Error> + Send + Sync),
) -> Result<BucketSweep, Error> {
    let sweep =
        store.begin_pull_request_inbox_sweep(account.clone(), bucket.into(), scope, now()?).await?;
    let previous_status = sweep.previous_status;
    let previous_failure = sweep.previous_failure.clone();
    let mut applied = 0;
    let mut changed_remote_ids = Vec::new();
    let outcome =
        walk_bucket(store, &sweep, source, bucket, now, &mut applied, &mut changed_remote_ids)
            .await?;
    let finish = store.finish_pull_request_inbox_sweep(sweep, outcome, now()?).await?;
    changed_remote_ids.extend(finish.changed_remote_ids);
    changed_remote_ids.sort();
    changed_remote_ids.dedup();
    let changed = applied > 0
        || finish.evicted > 0
        || previous_status != Some(finish.state.status)
        || previous_failure != finish.state.failure;
    Ok(BucketSweep { state: finish.state, changed, changed_remote_ids })
}

async fn scope_sweep_due(
    store: &SqlStore,
    account: &RecordId,
    bucket: PrInboxBucket,
    scope: PrInboxStateScope,
    now: &(dyn Fn() -> Result<i64, Error> + Send + Sync),
) -> Result<bool, Error> {
    if scope == PrInboxStateScope::Open {
        return Ok(true);
    }
    let state = store.pull_request_inbox_scope_state(account.clone(), bucket.into(), scope).await?;
    let now = now()?;
    Ok(state.is_none_or(|state| {
        state
            .last_complete_at
            .is_none_or(|completed| now.saturating_sub(completed) >= PR_INBOX_RECENT_SWEEP_SECONDS)
    }))
}

pub async fn sweep_account<S: InboxPageSource>(
    store: &SqlStore,
    account: &RecordId,
    source: &S,
    now: &(dyn Fn() -> Result<i64, Error> + Send + Sync),
) -> Result<Vec<BucketSweep>, Error> {
    let mut sweeps = Vec::with_capacity(PR_INBOX_BUCKETS.len() * PR_INBOX_STATE_SCOPES.len());
    for scope in PR_INBOX_STATE_SCOPES {
        for bucket in PR_INBOX_BUCKETS {
            if !scope_sweep_due(store, account, bucket, scope, now).await? {
                continue;
            }
            sweeps.push(sweep_bucket(store, account, source, bucket, scope, now).await?);
        }
    }
    Ok(sweeps)
}

pub async fn record_account_failure(
    store: &SqlStore,
    account: &RecordId,
    failure: PullRequestSyncFailure,
    now: &(dyn Fn() -> Result<i64, Error> + Send + Sync),
) -> Result<(), Error> {
    for bucket in PR_INBOX_BUCKETS {
        let sweep = store
            .begin_pull_request_inbox_sweep(
                account.clone(),
                bucket.into(),
                PrInboxStateScope::Open,
                now()?,
            )
            .await?;
        store
            .finish_pull_request_inbox_sweep(
                sweep,
                PullRequestInboxSweepOutcome::Failed(failure.clone()),
                now()?,
            )
            .await?;
    }
    Ok(())
}

pub async fn sweep_connected_accounts<S: InboxPageSource>(
    store: &SqlStore,
    gate: &PullRequestInboxGate,
    accounts: &[InboxSweepAccount<'_, S>],
    now: &(dyn Fn() -> Result<i64, Error> + Send + Sync),
    classify_failure: fn(&Error) -> PullRequestSyncFailure,
) -> Result<InboxSweepResult, Error> {
    let mut changed = false;
    let mut team_memberships = HashMap::new();
    for account in accounts {
        let lock = gate.account_lock(account.connection_id).await;
        let _held = lock.lock().await;
        let _account_lock = acquire_account_inbox_lock(store, account.provider_account_id).await?;
        match &account.source {
            Ok(source) => {
                let membership =
                    source.refresh_membership(store, account.provider_account_id, now).await?;
                team_memberships.insert(account.connection_id.to_string(), membership);
                for sweep in sweep_account(store, account.provider_account_id, source, now).await? {
                    changed |= sweep.changed;
                }
            }
            Err(error) => {
                team_memberships.insert(
                    account.connection_id.to_string(),
                    PrTeamMembershipStatus::RefreshFailed { detail: error.to_string() },
                );
                record_account_failure(
                    store,
                    account.provider_account_id,
                    classify_failure(error),
                    now,
                )
                .await?;
            }
        }
    }
    Ok(InboxSweepResult { changed, team_memberships })
}
