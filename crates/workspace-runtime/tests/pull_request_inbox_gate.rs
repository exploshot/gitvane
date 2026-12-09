use shared_types::pr_query::PrQueryState;
use shared_types::pull_request_inbox::{PR_INBOX_STATE_SCOPES, PrInboxStateScope};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::{future::Future, pin::Pin};
use tokio::sync::Notify;

use shared_errors::Error;
use shared_types::{MIN_PR_INBOX_LIST_LIMIT, PrInboxBucket, PrInboxFilter, PrTeamMembershipStatus};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, PullRequestInboxStatus,
    PullRequestSyncFailure, RecordId, SqlStore, StoredDeployment, StoredProviderKind,
    open_app_sql_store,
};
use workspace_runtime::pull_request_inbox_sweep::{
    InboxFetch, InboxFetchFuture, InboxPage, InboxPageSource, InboxSweepAccount, PR_INBOX_BUCKETS,
    PullRequestInboxGate, sweep_account, sweep_connected_accounts,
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
const CROSS_PROCESS_WAIT_MS: u64 = 50;

struct ConcurrentSource {
    entered: Arc<AtomicUsize>,
    started: Arc<Notify>,
    release: Option<Arc<Notify>>,
}

impl InboxPageSource for ConcurrentSource {
    type Cursor = ();

    fn first_cursor(&self, _bucket: PrInboxBucket, _scope: PrInboxStateScope) -> Self::Cursor {}

    fn fetch_page(
        &self,
        _bucket: PrInboxBucket,
        _cursor: Self::Cursor,
    ) -> InboxFetchFuture<'_, Self::Cursor> {
        Box::pin(async { Ok(InboxFetch::Page(InboxPage { observations: Vec::new(), next: None })) })
    }

    fn verify_next(
        &self,
        _next: &Self::Cursor,
        _bucket: PrInboxBucket,
        _scope: PrInboxStateScope,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn classify_failure(&self, _error: &Error) -> PullRequestSyncFailure {
        PullRequestSyncFailure::Offline
    }

    fn refresh_membership<'a>(
        &'a self,
        _store: &'a SqlStore,
        _account: &'a RecordId,
        _now: &'a (dyn Fn() -> Result<i64, Error> + Send + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<PrTeamMembershipStatus, Error>> + Send + 'a>> {
        Box::pin(async move {
            self.entered.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            if let Some(release) = &self.release {
                release.notified().await;
            }
            Ok(PrTeamMembershipStatus::Refreshed { teams: 0 })
        })
    }
}

#[cfg(unix)]
#[tokio::test]
async fn peer_sweep_waits_for_active_gui_account_sweep() {
    let directory = tempfile::tempdir().expect("store directory");
    let gui = open_app_sql_store(directory.path()).expect("gui store");
    let peer = store::open_peer_sql_store(directory.path()).expect("peer store");
    let account = RecordId::generate().expect("account id");
    gui.upsert_provider_account(ProviderAccountRecord {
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
    let first_entered = Arc::new(AtomicUsize::new(0));
    let second_entered = Arc::new(AtomicUsize::new(0));
    let first_started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let first_source = ConcurrentSource {
        entered: Arc::clone(&first_entered),
        started: Arc::clone(&first_started),
        release: Some(Arc::clone(&release)),
    };
    let second_source = ConcurrentSource {
        entered: Arc::clone(&second_entered),
        started: Arc::new(Notify::new()),
        release: None,
    };
    let first_account = account.clone();
    let first = tokio::spawn(async move {
        let accounts = [InboxSweepAccount {
            connection_id: "gui",
            provider_account_id: &first_account,
            source: Ok(first_source),
        }];
        sweep_connected_accounts(
            &gui,
            &PullRequestInboxGate::default(),
            &accounts,
            &|| Ok(BASE_TIMESTAMP),
            |_| PullRequestSyncFailure::Offline,
        )
        .await
    });
    first_started.notified().await;
    assert_eq!(first_entered.load(Ordering::SeqCst), 1);
    let second_started = Arc::new(Notify::new());
    let second_start = Arc::clone(&second_started);
    let second = tokio::spawn(async move {
        second_start.notify_one();
        let accounts = [InboxSweepAccount {
            connection_id: "cli",
            provider_account_id: &account,
            source: Ok(second_source),
        }];
        sweep_connected_accounts(
            &peer,
            &PullRequestInboxGate::default(),
            &accounts,
            &|| Ok(BASE_TIMESTAMP),
            |_| PullRequestSyncFailure::Offline,
        )
        .await
    });
    second_started.notified().await;
    tokio::time::sleep(std::time::Duration::from_millis(CROSS_PROCESS_WAIT_MS)).await;
    assert_eq!(second_entered.load(Ordering::SeqCst), 0);
    release.notify_one();
    first.await.expect("gui task").expect("gui sweep");
    second.await.expect("peer task").expect("peer sweep");
    assert_eq!(second_entered.load(Ordering::SeqCst), 1);
}

struct StatusSource(AtomicU8);

impl InboxPageSource for StatusSource {
    type Cursor = ();

    fn first_cursor(&self, _bucket: PrInboxBucket, _scope: PrInboxStateScope) -> Self::Cursor {}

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

    fn verify_next(
        &self,
        _next: &Self::Cursor,
        _bucket: PrInboxBucket,
        _scope: PrInboxStateScope,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn classify_failure(&self, _error: &Error) -> PullRequestSyncFailure {
        match self.0.load(Ordering::SeqCst) {
            RATE_LIMITED_MODE => PullRequestSyncFailure::RateLimited { reset_at: None },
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
    assert_eq!(complete.len(), PR_INBOX_BUCKETS.len() * PR_INBOX_STATE_SCOPES.len());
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
    assert!(reclassified.iter().all(|bucket| {
        bucket.state.failure == Some(PullRequestSyncFailure::RateLimited { reset_at: None })
    }));

    let repeated = sweep_account(&store, &account, &source, &now).await.expect("repeated sweep");
    assert_eq!(repeated.len(), PR_INBOX_BUCKETS.len());
    assert!(!repeated.is_empty(), "bucket population");
    assert!(repeated.iter().all(|bucket| !bucket.changed));

    let listing = store
        .list_pull_request_inbox(
            vec![account],
            PrInboxBucket::Authored.into(),
            PrQueryState::Open,
            PrInboxFilter { query: None, include_drafts: false },
            MIN_PR_INBOX_LIST_LIMIT,
        )
        .await
        .expect("persisted inbox states");
    assert_eq!(listing.states.len(), PR_INBOX_BUCKETS.len());
    assert!(!listing.states.is_empty(), "persisted bucket population");
    assert!(listing.states.iter().all(|state| state.status == PullRequestInboxStatus::Failed));
    assert!(listing.states.iter().all(|state| {
        state.failure == Some(PullRequestSyncFailure::RateLimited { reset_at: None })
    }));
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

#[tokio::test]
async fn peer_reschedule_preserves_known_interval_and_omits_unknown_interval() {
    let gate = PullRequestInboxGate::default();
    let connection_id = "peer-account";
    let connection_ids = vec![connection_id.to_owned()];
    let next_poll = BASE_TIMESTAMP + i64::from(TEST_POLL_INTERVAL_SECONDS);

    gate.reschedule_account_poll(connection_id, next_poll).await;
    assert!(gate.account_poll_intervals(&connection_ids).await.is_empty());
    assert!(!gate.account_poll_due(connection_id, BASE_TIMESTAMP).await);

    gate.schedule_account_poll(connection_id, next_poll, TEST_POLL_INTERVAL_SECONDS).await;
    gate.reschedule_account_poll(connection_id, next_poll + i64::from(TEST_POLL_INTERVAL_SECONDS))
        .await;
    assert_eq!(
        gate.account_poll_intervals(&connection_ids).await,
        vec![(connection_id.to_owned(), TEST_POLL_INTERVAL_SECONDS)]
    );
    assert!(!gate.account_poll_due(connection_id, next_poll).await);
}
