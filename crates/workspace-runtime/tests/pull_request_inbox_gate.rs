use shared_errors::Error;
use shared_types::pull_request_inbox::PrInboxStateScope;
use shared_types::{PrInboxBucket, PrTeamMembershipStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{future::Future, pin::Pin};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, PullRequestSyncFailure, RecordId,
    SqlStore, StoredDeployment, StoredProviderKind, open_app_sql_store,
};
use tokio::sync::Notify;
use workspace_runtime::pull_request_inbox_sweep::{
    InboxFetch, InboxFetchFuture, InboxPage, InboxPageSource, InboxSweepAccount,
    PullRequestInboxGate, sweep_connected_accounts,
};
const BASE_TIMESTAMP: i64 = 1_700_000_000;
const ACCOUNT_HOST: &str = "github.com";
const ACCOUNT_ORIGIN: &str = "https://github.com:443";
const ACCOUNT_REMOTE_ID: &str = "inbox-status-account";
const ACCOUNT_CREDENTIAL: &str = "keychain:github.com/inbox-status-account";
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
        Box::pin(async {
            Ok(InboxFetch::Page(InboxPage {
                observations: Vec::new(),
                next: None,
                row_failure: None,
            }))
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
