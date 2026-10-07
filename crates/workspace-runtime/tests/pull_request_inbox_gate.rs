use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::{future::Future, pin::Pin};

use shared_errors::Error;
use shared_types::{MIN_PR_INBOX_LIST_LIMIT, PrInboxBucket, PrInboxFilter, PrTeamMembershipStatus};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, PullRequestInboxStatus,
    PullRequestSyncFailure, RecordId, SqlStore, StoredDeployment, StoredProviderKind,
    open_app_sql_store,
};
use workspace_runtime::pull_request_inbox_sweep::{
    InboxFetch, InboxFetchFuture, InboxPage, InboxPageSource, PR_INBOX_BUCKETS,
    PullRequestInboxGate, sweep_account,
};

const RETIRED_ACCOUNTS: usize = 64;
const TEST_POLL_INTERVAL_SECONDS: u32 = 60;
const BASE_TIMESTAMP: i64 = 1_700_000_000;
const ACCOUNT_HOST: &str = "github.com";
const ACCOUNT_ORIGIN: &str = "https://github.com:443";
const ACCOUNT_REMOTE_ID: &str = "inbox-status-account";
const ACCOUNT_CREDENTIAL: &str = "keychain:github.com/inbox-status-account";
const STORE_DIRECTORY: &str = "app";
const FETCH_FAILURE_REASON: &str = "inbox page failed";
const COMPLETE_MODE: u8 = 0;
const OFFLINE_MODE: u8 = 1;
const RATE_LIMITED_MODE: u8 = 2;

struct StatusSource(AtomicU8);

impl InboxPageSource for StatusSource {
    type Cursor = ();

    fn first_cursor(&self, _bucket: PrInboxBucket) -> Self::Cursor {}

    fn fetch_page(
        &self,
        _bucket: PrInboxBucket,
        _cursor: Self::Cursor,
    ) -> InboxFetchFuture<'_, Self::Cursor> {
        let mode = self.0.load(Ordering::SeqCst);
        Box::pin(async move {
            if mode == COMPLETE_MODE {
                Ok(InboxFetch::Page(InboxPage { observations: Vec::new(), next: None }))
            } else {
                Err(Error::Validation { reason: FETCH_FAILURE_REASON.to_owned() })
            }
        })
    }

    fn verify_next(&self, _next: &Self::Cursor, _bucket: PrInboxBucket) -> Result<(), Error> {
        Ok(())
    }

    fn classify_failure(&self, _error: &Error) -> PullRequestSyncFailure {
        match self.0.load(Ordering::SeqCst) {
            RATE_LIMITED_MODE => PullRequestSyncFailure::RateLimited,
            _ => PullRequestSyncFailure::Offline,
        }
    }

    fn refresh_membership<'a>(
        &'a self,
        _store: &'a SqlStore,
        _account: &'a RecordId,
        _now: &'a (dyn Fn() -> Result<i64, Error> + Send + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<PrTeamMembershipStatus, Error>> + Send + 'a>> {
        Box::pin(async { Ok(PrTeamMembershipStatus::Refreshed { teams: 0 }) })
    }
}

#[tokio::test]
async fn inbox_status_and_failure_transitions_emit_change_without_items() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("sql store");
    let account = RecordId::generate().expect("account id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse(ACCOUNT_HOST).expect("account host"),
            origin: ACCOUNT_ORIGIN.to_owned(),
            remote_account_id: ACCOUNT_REMOTE_ID.to_owned(),
            credential_reference: CredentialReference::parse(ACCOUNT_CREDENTIAL)
                .expect("account credential"),
            login: None,
        })
        .await
        .expect("account persisted");
    let source = StatusSource(AtomicU8::new(COMPLETE_MODE));
    let now = || Ok(BASE_TIMESTAMP);

    let complete = sweep_account(&store, &account, &source, &now).await.expect("complete sweep");
    assert_eq!(complete.len(), PR_INBOX_BUCKETS.len());
    assert!(!complete.is_empty(), "bucket population");
    assert!(complete.iter().all(|bucket| bucket.changed));
    assert!(complete.iter().all(|bucket| bucket.state.status == PullRequestInboxStatus::Complete));

    source.0.store(OFFLINE_MODE, Ordering::SeqCst);
    let failed = sweep_account(&store, &account, &source, &now).await.expect("failed sweep");
    assert_eq!(failed.len(), PR_INBOX_BUCKETS.len());
    assert!(!failed.is_empty(), "bucket population");
    assert!(failed.iter().all(|bucket| bucket.changed));
    assert!(failed.iter().all(|bucket| bucket.state.status == PullRequestInboxStatus::Failed));
    assert!(
        failed.iter().all(|bucket| bucket.state.failure == Some(PullRequestSyncFailure::Offline))
    );

    source.0.store(RATE_LIMITED_MODE, Ordering::SeqCst);
    let reclassified =
        sweep_account(&store, &account, &source, &now).await.expect("reclassified sweep");
    assert_eq!(reclassified.len(), PR_INBOX_BUCKETS.len());
    assert!(!reclassified.is_empty(), "bucket population");
    assert!(reclassified.iter().all(|bucket| bucket.changed));
    assert!(
        reclassified
            .iter()
            .all(|bucket| { bucket.state.failure == Some(PullRequestSyncFailure::RateLimited) })
    );

    let repeated = sweep_account(&store, &account, &source, &now).await.expect("repeated sweep");
    assert_eq!(repeated.len(), PR_INBOX_BUCKETS.len());
    assert!(!repeated.is_empty(), "bucket population");
    assert!(repeated.iter().all(|bucket| !bucket.changed));

    let listing = store
        .list_pull_request_inbox(
            vec![account],
            PrInboxBucket::Authored.into(),
            PrInboxFilter { query: None, include_drafts: false },
            MIN_PR_INBOX_LIST_LIMIT,
        )
        .await
        .expect("persisted inbox states");
    assert_eq!(listing.states.len(), PR_INBOX_BUCKETS.len());
    assert!(!listing.states.is_empty(), "persisted bucket population");
    assert!(listing.states.iter().all(|state| state.status == PullRequestInboxStatus::Failed));
    assert!(
        listing
            .states
            .iter()
            .all(|state| { state.failure == Some(PullRequestSyncFailure::RateLimited) })
    );
}

#[tokio::test]
async fn retired_account_locks_do_not_accumulate() {
    let gate = PullRequestInboxGate::default();
    let mut created = 0;
    for index in 0..RETIRED_ACCOUNTS {
        let connection_id = format!("retired-{index}");
        let lock = gate.account_lock(&connection_id).await;
        created += 1;
        let weak = Arc::downgrade(&lock);
        drop(lock);
        gate.retire_account(&connection_id).await;
        assert!(weak.upgrade().is_none());
    }
    assert!(created > 1, "account population");
    assert_eq!(gate.retained_account_count().await, 0);
}

#[tokio::test]
async fn retirement_waits_for_an_active_account_lock() {
    let gate = Arc::new(PullRequestInboxGate::default());
    let lock = gate.account_lock("active-account").await;
    assert_eq!(gate.retained_account_count().await, 1, "active account population");
    let held = Arc::clone(&lock).lock_owned().await;
    let weak = Arc::downgrade(&lock);
    drop(lock);
    let retiring = Arc::clone(&gate);
    let task = tokio::spawn(async move { retiring.retire_account("active-account").await });
    tokio::task::yield_now().await;
    assert!(!task.is_finished());
    assert!(weak.upgrade().is_some());
    drop(held);
    task.await.expect("retirement task");
    assert!(weak.upgrade().is_none());
    assert_eq!(gate.retained_account_count().await, 0);
}

#[tokio::test]
async fn retiring_account_clears_its_poll_schedule() {
    let gate = PullRequestInboxGate::default();
    let connection_id = "reconnected-account";
    let lock = gate.account_lock(connection_id).await;
    gate.schedule_account_poll(connection_id, i64::MAX, TEST_POLL_INTERVAL_SECONDS).await;
    assert!(!gate.account_poll_due(connection_id, 0).await);
    drop(lock);

    gate.retire_account(connection_id).await;

    assert!(gate.account_poll_due(connection_id, 0).await);
}
