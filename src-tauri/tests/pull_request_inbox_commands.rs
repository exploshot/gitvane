use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use gitvane_core::inbox_filters::{
    delete_saved_pr_inbox_filter_impl, get_pr_inbox_last_used_filter_impl,
    list_saved_pr_inbox_filters_impl, set_pr_inbox_last_used_filter_impl,
    upsert_saved_pr_inbox_filter_impl,
};
use gitvane_core::pull_request_inbox::list_pull_request_inbox_service_scoped;
use gitvane_core::pull_request_teams::TeamMembershipSource;
use ngg::provider_commands::ProviderService;
use ngg::pull_request_inbox_commands::{
    InboxAccount, InboxAccountId, MIN_PR_INBOX_POLL_SECONDS, PrInboxChangeSink,
    PullRequestInboxGate, PullRequestInboxSource, ReconnectAccount, list_pull_request_inbox_with,
    poll_pull_request_inbox_with, sweep_pull_request_inbox_with,
};
use providers::contract::{
    auth::{ApiCredentialStore, ApiToken},
    capability::CapabilityOutcome,
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::{
        InboxRepositoryRef, InboxSignal, PullRequestInboxCursor, PullRequestInboxItem,
        PullRequestInboxPage,
    },
    sync::{FullDatabaseId, PullRequestSyncItem, PullRequestSyncState},
    time::{Clock, Timestamp},
};
use providers::transport::conditional::{InboxSignalPoll, ValidatorCapture};
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::RateLimit;
use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind as ProfileKind, ProviderProfile,
    ProviderTokenKind,
};
use shared_types::pull_request_inbox::{
    ConditionalValidatorRecord, PrInboxAccountState, PrInboxBucket, PrInboxFilter,
    PrInboxLastUsedFilter, PrInboxListRequest, SavedPrInboxFilterInput,
};
use shared_types::pull_request_inbox::{
    PrInboxAccountPollInterval, PrInboxChangedEvent, PrInboxChangedRepository,
    PrInboxProviderFailure, PrInboxStaleReason,
};
use shared_types::saved_pr_view_ipc::SavedPrViewOrigin;
use shared_types::{
    PrTeamMembershipStatus, PrTeamMembershipUnavailableReason, ViewerTeams, ViewerTeamsOutcome,
};
use store::{
    CredentialReference, MAX_PULL_REQUEST_SYNC_FAILURE_MESSAGE_BYTES, ProviderAccountRecord,
    RecordId, SqlStore, StoredDeployment, StoredProviderKind, open_peer_sql_store,
};
use tempfile::TempDir;

const BASE_TIMESTAMP: i64 = 1_700_000_000;
const INBOX_RATE_LIMIT_WAIT_SECONDS: u32 = 1_800;
const INBOX_RATE_LIMIT_RESET_AT: i64 = BASE_TIMESTAMP + 1_800;
const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const GITHUB_HOST: &str = "github.com";
const SQL_APP_DIRECTORY: &str = "app";
const DEEP_PATH_ORIGIN: &str = "https://git.example.com:443/a/b/c/d/e/f/g/h/i";
const SIGNAL_REQUEST_KEY: &str = "https://api.github.com/notifications";
const SIGNAL_ETAG: &str = "\"inbox-etag\"";
const PROVIDER_POLL_SECONDS: u32 = 120;
const SLOW_PROVIDER_POLL_SECONDS: u64 = 3_600;
const BUCKET_COUNT: usize = 2;
const PROVIDER_FAILURE_STATUS: u16 = 503;
const PROVIDER_FAILURE_CODE: &str = "provider_response";
const PROVIDER_FAILURE_DETAIL: &str = "endpoint unavailable";
const PROVIDER_FAILURE_MESSAGE: &str = "provider 'github' returned HTTP 503: endpoint unavailable";
const LOCAL_READ_DEADLINE: Duration = Duration::from_secs(2);
const CACHED_PR_POPULATION_FLOOR: usize = 2;

struct TestClock(AtomicI64);

impl TestClock {
    fn new(start: i64) -> Self {
        Self(AtomicI64::new(start))
    }

    fn advance_by(&self, seconds: i64) {
        self.0.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

type ScriptedPage = Result<CapabilityOutcome<PullRequestInboxPage>>;
type FakeFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

struct FakeSource {
    scope: AccountScope,
    pages: Mutex<HashMap<PrInboxBucket, VecDeque<ScriptedPage>>>,
    signals: Mutex<VecDeque<Result<InboxSignalPoll>>>,
    commits: Mutex<Vec<Vec<ValidatorCapture>>>,
    fetches: AtomicUsize,
    teams: Mutex<VecDeque<Result<ViewerTeamsOutcome>>>,
}

impl FakeSource {
    fn new(remote_account: &str) -> Self {
        Self::with_scope(account_scope(remote_account))
    }

    fn new_gitlab(remote_account: &str) -> Self {
        Self::with_scope(gitlab_account_scope(remote_account))
    }

    fn with_scope(scope: AccountScope) -> Self {
        Self {
            scope,
            pages: Mutex::new(HashMap::new()),
            signals: Mutex::new(VecDeque::new()),
            commits: Mutex::new(Vec::new()),
            fetches: AtomicUsize::new(0),
            teams: Mutex::new(VecDeque::new()),
        }
    }

    fn script_page(&self, bucket: PrInboxBucket, page: ScriptedPage) {
        self.pages.lock().unwrap().entry(bucket).or_default().push_back(page);
    }

    fn script_signal(&self, signal: Result<InboxSignalPoll>) {
        self.signals.lock().unwrap().push_back(signal);
    }

    fn script_teams(&self, teams: Result<ViewerTeamsOutcome>) {
        self.teams.lock().unwrap().push_back(teams);
    }
}

impl TeamMembershipSource for FakeSource {
    fn viewer_teams(&self) -> FakeFuture<'_, ViewerTeamsOutcome> {
        let outcome = self
            .teams
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(ViewerTeamsOutcome::Available(ViewerTeams::none())));
        Box::pin(async move { outcome })
    }
}

impl PullRequestInboxSource for FakeSource {
    fn scope(&self) -> &AccountScope {
        &self.scope
    }

    fn fetch_page(
        &self,
        bucket: PrInboxBucket,
        _cursor: PullRequestInboxCursor,
    ) -> FakeFuture<'_, CapabilityOutcome<PullRequestInboxPage>> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        let scripted = self.pages.lock().unwrap().get_mut(&bucket).and_then(VecDeque::pop_front);
        Box::pin(async move {
            match scripted {
                Some(page) => page,
                None => Ok(CapabilityOutcome::Available(page(Vec::new()))),
            }
        })
    }

    fn poll_signal(&self) -> FakeFuture<'_, InboxSignalPoll> {
        let scripted = self.signals.lock().unwrap().pop_front().unwrap();
        Box::pin(async move { scripted })
    }

    fn commit_signal(&self, pending: &[ValidatorCapture]) -> Result<()> {
        self.commits.lock().unwrap().push(pending.to_vec());
        Ok(())
    }
}

#[derive(Default)]
struct RecordingSink(Mutex<Vec<PrInboxChangedEvent>>);

impl RecordingSink {
    fn events(&self) -> Vec<PrInboxChangedEvent> {
        self.0.lock().unwrap().clone()
    }
}

impl PrInboxChangeSink for RecordingSink {
    fn inbox_changed(&self, event: PrInboxChangedEvent) -> Result<()> {
        self.0.lock().unwrap().push(event);
        Ok(())
    }
}

#[derive(Default)]
struct Credentials {
    present: Mutex<HashSet<String>>,
    pending: Mutex<HashSet<String>>,
    unavailable: Mutex<HashMap<String, CredentialStoreUnavailableReason>>,
}

impl ApiCredentialStore for Credentials {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken> {
        if let Some(reason) = self.unavailable.lock().unwrap().get(&scope.id()) {
            return Err(Error::CredentialStoreUnavailable { reason: *reason });
        }
        if self.pending.lock().unwrap().contains(&scope.id()) {
            return Err(Error::CredentialStoreUnavailable {
                reason: CredentialStoreUnavailableReason::PromptPending,
            });
        }
        if !self.present.lock().unwrap().contains(&scope.id()) {
            return Err(Error::Provider {
                provider: "fixture".into(),
                detail: "API credential is not connected".into(),
            });
        }
        ApiToken::new("fixture-credential-never-in-profile")
    }
    fn save(&self, scope: &AccountScope, _token: &ApiToken) -> Result<()> {
        self.present.lock().unwrap().insert(scope.id());
        Ok(())
    }
    fn disconnect(&self, scope: &AccountScope) -> Result<()> {
        self.present.lock().unwrap().remove(&scope.id());
        Ok(())
    }
}

struct StalledCredentials {
    started: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl ApiCredentialStore for StalledCredentials {
    fn load(&self, _scope: &AccountScope) -> Result<ApiToken> {
        self.started.send(()).map_err(|error| Error::Provider {
            provider: "fixture".into(),
            detail: error.to_string(),
        })?;
        self.release.lock().unwrap().recv().map_err(|error| Error::Provider {
            provider: "fixture".into(),
            detail: error.to_string(),
        })?;
        ApiToken::new("fixture-credential-never-in-profile")
    }

    fn save(&self, _scope: &AccountScope, _token: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _scope: &AccountScope) -> Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn unavailable_credentials_keep_typed_failure_and_are_not_pending() {
    for reason in [
        CredentialStoreUnavailableReason::Locked,
        CredentialStoreUnavailableReason::Denied,
        CredentialStoreUnavailableReason::ServiceMissing,
        CredentialStoreUnavailableReason::Unrecognised,
    ] {
        let directory = TempDir::new().unwrap();
        let database = sql_store(&directory);
        let account = profile(7);
        let connection_id = account.account.connection_id.clone();
        store::put_provider_profile(&database, &account).unwrap();
        let sql = sql_store(&directory);
        let credentials = Arc::new(Credentials::default());
        credentials.unavailable.lock().unwrap().insert(connection_id.clone(), reason);
        let service =
            ProviderService::with_credentials(Arc::clone(&database), Arc::clone(&sql), credentials)
                .unwrap();

        let listing = service.accounts().await.unwrap();
        assert_eq!(listing.unavailable.len(), 1);
        assert_eq!(listing.unavailable[0].error_code, "credential_store_unavailable");
        assert_eq!(
            listing.unavailable[0].detail,
            format!("credential store unavailable: {reason}")
        );
        assert_eq!(listing.unavailable[0].credential_store_reason, Some(reason));
        let serialized = serde_json::to_value(&listing.unavailable[0]).unwrap();
        let expected_reason = match reason {
            CredentialStoreUnavailableReason::Locked => "locked",
            CredentialStoreUnavailableReason::Denied => "denied",
            CredentialStoreUnavailableReason::PromptPending => "promptPending",
            CredentialStoreUnavailableReason::Slow => "slow",
            CredentialStoreUnavailableReason::ServiceMissing => "serviceMissing",
            CredentialStoreUnavailableReason::Unrecognised => "unrecognised",
        };
        assert_eq!(serialized["credentialStoreReason"], expected_reason);
        assert!(matches!(service.connection(&connection_id).await,
            Err(Error::CredentialStoreUnavailable { reason: observed }) if observed == reason));
        let reconnect = service.reconnect_required().await.unwrap();
        assert_eq!(reconnect.len(), 1);
        assert!(!reconnect[0].credential_pending);
    }
}

fn account_scope(remote_account: &str) -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    );
    AccountScope::new(instance, AccountId::new(remote_account).unwrap())
}

fn gitlab_account_scope(remote_account: &str) -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::Cloud,
        InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
        InstanceOrigin::parse("https://gitlab.com").unwrap(),
    );
    AccountScope::new(instance, AccountId::new(remote_account).unwrap())
}

fn profile(id: u64) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|https://api.github.com:443|{id}"),
            kind: ProfileKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: id.to_string(),
            login: format!("reviewer-{id}"),
            api_origin: "https://api.github.com:443".into(),
            web_origin: "https://github.com:443".into(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

fn deep_path_profile(id: u64) -> ProviderProfile {
    let mut deep = profile(id);
    deep.account.api_origin = DEEP_PATH_ORIGIN.into();
    deep.account.web_origin = DEEP_PATH_ORIGIN.into();
    deep.account.connection_id = format!("github|{DEEP_PATH_ORIGIN}|{id}");
    deep
}

fn sql_store(directory: &TempDir) -> Arc<SqlStore> {
    Arc::new(open_peer_sql_store(&directory.path().join(SQL_APP_DIRECTORY)).unwrap())
}

async fn register_account(store: &SqlStore, remote_account: &str) -> RecordId {
    let id = RecordId::generate().unwrap();
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: store::ProviderHost::parse(GITHUB_HOST).unwrap(),
            origin: format!("https://{}:443", GITHUB_HOST),
            remote_account_id: remote_account.to_owned(),
            credential_reference: CredentialReference::parse(&format!(
                "keychain:github.com/{remote_account}"
            ))
            .unwrap(),
            login: Some(format!("login-{remote_account}")),
        })
        .await
        .unwrap();
    id
}

async fn register_gitlab_account(store: &SqlStore, remote_account: &str) -> RecordId {
    let id = RecordId::generate().unwrap();
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: id.clone(),
            provider_kind: StoredProviderKind::GitLab,
            deployment: StoredDeployment::Cloud,
            host: store::ProviderHost::parse("gitlab.com").unwrap(),
            origin: format!("https://{}:443", "gitlab.com"),
            remote_account_id: remote_account.to_owned(),
            credential_reference: CredentialReference::parse(&format!(
                "keychain:gitlab.com/{remote_account}"
            ))
            .unwrap(),
            login: Some(format!("login-{remote_account}")),
        })
        .await
        .unwrap();
    id
}

fn sync_item(id: i64, number: u32, title: &str) -> PullRequestSyncItem {
    PullRequestSyncItem {
        full_database_id: FullDatabaseId::parse(&serde_json::json!(id)).unwrap(),
        number,
        title: title.to_owned(),
        state: PullRequestSyncState::Open,
        head_oid: OID_A.to_owned(),
        base_oid: Some(OID_B.to_owned()),
        author: Some("octocat".to_owned()),
        review_decision: None,
        labels: Vec::new(),
        reviewers: None,
        facts: Default::default(),
        display: Default::default(),
        updated_at: Timestamp::from_epoch_seconds(BASE_TIMESTAMP).unwrap(),
    }
}

fn inbox_item(repository_id: u64, id: i64, number: u32, is_draft: bool) -> PullRequestInboxItem {
    PullRequestInboxItem {
        repository: InboxRepositoryRef::parse(repository_id, &format!("org/repo-{repository_id}"))
            .unwrap(),
        item: sync_item(id, number, &format!("change {id}")),
        is_draft,
    }
}

fn page(items: Vec<PullRequestInboxItem>) -> PullRequestInboxPage {
    PullRequestInboxPage::new(items, None, RateLimit::default()).unwrap()
}

fn validator_capture(scope: &AccountScope) -> ValidatorCapture {
    ValidatorCapture::Stored(Box::new(
        ConditionalValidatorRecord::new(
            scope.id(),
            SIGNAL_REQUEST_KEY.to_owned(),
            Some(SIGNAL_ETAG.to_owned()),
            None,
            BASE_TIMESTAMP,
        )
        .unwrap(),
    ))
}

fn changed_signal(scope: &AccountScope) -> InboxSignalPoll {
    InboxSignalPoll {
        signal: InboxSignal::Changed {
            poll_interval: Some(Duration::from_secs(u64::from(PROVIDER_POLL_SECONDS))),
        },
        pending: vec![validator_capture(scope)],
    }
}

fn changed_signal_without_validator(poll_interval: Duration) -> InboxSignalPoll {
    InboxSignalPoll {
        signal: InboxSignal::Changed { poll_interval: Some(poll_interval) },
        pending: Vec::new(),
    }
}

fn account_id(connection_id: &str, provider_account_id: &RecordId) -> InboxAccountId {
    InboxAccountId {
        connection_id: connection_id.to_owned(),
        provider_account_id: provider_account_id.clone(),
    }
}

fn every_row() -> PrInboxFilter {
    PrInboxFilter { query: None, include_drafts: true }
}

#[tokio::test]
async fn stalled_keychain_does_not_delay_cached_pull_request_service_listing() {
    let directory = TempDir::new().unwrap();
    let sql = sql_store(&directory);
    let saved = profile(1001);
    let connection_id = saved.account.connection_id.clone();
    store::put_provider_profile(&sql, &saved).unwrap();
    let provider_account_id = register_account(&sql, "1001").await;
    let source = FakeSource::new("1001");
    source.script_page(
        PrInboxBucket::Authored,
        Ok(CapabilityOutcome::Available(page(vec![
            inbox_item(11, 1, 1, false),
            inbox_item(11, 2, 2, false),
            inbox_item(12, 3, 3, false),
        ]))),
    );
    let accounts = vec![InboxAccount {
        id: account_id(&connection_id, &provider_account_id),
        source: Ok(source),
    }];
    sweep_pull_request_inbox_with(
        &sql,
        &PullRequestInboxGate::default(),
        &accounts,
        &[],
        &TestClock::new(BASE_TIMESTAMP),
    )
    .await
    .unwrap();
    let stored = sql
        .list_pull_request_inbox(
            vec![provider_account_id.clone()],
            store::PullRequestInboxBucket::Authored,
            every_row(),
            50,
        )
        .await
        .unwrap();
    let population = stored.rows.len();
    assert!(population >= CACHED_PR_POPULATION_FLOOR);

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let credentials =
        Arc::new(StalledCredentials { started: started_tx, release: Mutex::new(release_rx) });
    let service = Arc::new(
        ProviderService::deferred_with_credentials(Arc::clone(&sql), Arc::clone(&sql), credentials)
            .unwrap(),
    );
    let restoring = {
        let service = Arc::clone(&service);
        tokio::spawn(async move { service.restore().await })
    };
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(LOCAL_READ_DEADLINE))
        .await
        .unwrap()
        .unwrap();
    assert!(!restoring.is_finished());
    let listed = tokio::time::timeout(
        LOCAL_READ_DEADLINE,
        list_pull_request_inbox_service_scoped(
            &service,
            &sql,
            None,
            PrInboxListRequest {
                bucket: PrInboxBucket::Authored,
                filter: every_row(),
                limit: 50,
                provider_account_id: None,
                connection_id: Some(connection_id.clone()),
            },
            &TestClock::new(BASE_TIMESTAMP),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(listed.items.len(), population);
    assert!(listed.items.iter().all(|item| item.connection_id == connection_id));
    assert_eq!(listed.accounts.len(), 1);
    assert_eq!(listed.accounts[0].state, PrInboxAccountState::CredentialPending);
    assert!(!restoring.is_finished());
    release_tx.send(()).unwrap();
    restoring.await.unwrap().unwrap();
}

#[tokio::test]
async fn sweep_covers_every_connected_account_and_reports_reconnect_and_failures() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let first_id = register_account(&store, "1001").await;
    let second_id = register_account(&store, "1002").await;
    let offline_id = register_account(&store, "1003").await;
    let reconnect_id = register_account(&store, "1004").await;
    let unauthenticated_id = register_account(&store, "1005").await;

    let first = FakeSource::new("1001");
    first.script_page(
        PrInboxBucket::Authored,
        Ok(CapabilityOutcome::Available(page(vec![inbox_item(11, 1, 1, false)]))),
    );
    let second = FakeSource::new("1002");
    second.script_page(
        PrInboxBucket::Authored,
        Ok(CapabilityOutcome::Available(page(vec![inbox_item(22, 2, 2, false)]))),
    );
    second.script_page(
        PrInboxBucket::ReviewRequested,
        Ok(CapabilityOutcome::Available(page(vec![inbox_item(23, 3, 3, true)]))),
    );
    let accounts = vec![
        InboxAccount { id: account_id("first", &first_id), source: Ok(first) },
        InboxAccount { id: account_id("second", &second_id), source: Ok(second) },
        InboxAccount {
            id: account_id("offline", &offline_id),
            source: Err(Error::Transport {
                host: GITHUB_HOST.into(),
                username: None,
                cause: shared_errors::TransportCause::Other,
            }),
        },
        InboxAccount {
            id: account_id("unauthenticated", &unauthenticated_id),
            source: Err(Error::Authentication { host: GITHUB_HOST.into(), username: None }),
        },
    ];
    let reconnect_id_text = reconnect_id.as_str().to_string();
    let reconnect = vec![
        ReconnectAccount {
            connection_id: "reconnect".into(),
            provider_account_id: Some(reconnect_id),
            credential_pending: true,
        },
        ReconnectAccount {
            connection_id: "unregistered".into(),
            provider_account_id: None,
            credential_pending: false,
        },
    ];

    let summary =
        sweep_pull_request_inbox_with(&store, &gate, &accounts, &reconnect, &clock).await.unwrap();

    assert!(summary.changed);
    let expected_statuses = accounts.len() * BUCKET_COUNT + reconnect.len();
    assert_eq!(summary.accounts.len(), expected_statuses);
    let offline_memberships: Vec<_> =
        summary.accounts.iter().filter(|status| status.connection_id == "offline").collect();
    assert_eq!(offline_memberships.len(), BUCKET_COUNT);
    assert!(offline_memberships.iter().all(|status| matches!(
        &status.team_membership,
        Some(PrTeamMembershipStatus::RefreshFailed { .. })
    )));
    for status in &summary.accounts {
        let expected = match status.connection_id.as_str() {
            "first" | "second" => PrInboxAccountState::Complete,
            "offline" => PrInboxAccountState::Failed { reason: PrInboxStaleReason::Offline },
            "unauthenticated" => {
                PrInboxAccountState::Failed { reason: PrInboxStaleReason::Authentication }
            }
            "reconnect" => PrInboxAccountState::CredentialPending,
            "unregistered" => PrInboxAccountState::ReconnectRequired,
            other => panic!("unexpected account {other}"),
        };
        assert_eq!(status.state, expected, "{}", status.connection_id);
    }
    let reconnect_statuses: Vec<_> = summary
        .accounts
        .iter()
        .filter(|status| status.state == PrInboxAccountState::ReconnectRequired)
        .collect();
    assert_eq!(
        reconnect_statuses.len(),
        reconnect.iter().filter(|account| !account.credential_pending).count()
    );
    assert!(!reconnect_statuses.is_empty());
    assert!(reconnect_statuses.iter().all(|status| status.bucket.is_none()));
    let unregistered =
        reconnect_statuses.iter().find(|status| status.connection_id == "unregistered").unwrap();
    assert!(unregistered.provider_account_id.is_none());
    let registered =
        summary.accounts.iter().find(|status| status.connection_id == "reconnect").unwrap();
    assert_eq!(registered.state, PrInboxAccountState::CredentialPending);
    assert!(registered.bucket.is_none());
    assert_eq!(registered.provider_account_id.as_deref(), Some(reconnect_id_text.as_str()));

    let connected: Vec<InboxAccountId> =
        accounts.iter().map(|account| account.id.clone()).collect();
    let authored = list_pull_request_inbox_with(
        &store,
        &connected,
        &reconnect,
        PrInboxListRequest {
            bucket: PrInboxBucket::Authored,
            filter: every_row(),
            limit: 50,
            provider_account_id: None,
            connection_id: None,
        },
        &clock,
    )
    .await
    .unwrap();
    let expected_authored = 2;
    assert_eq!(authored.items.len(), expected_authored);
    assert_eq!(authored.authored_count, 2);
    assert_eq!(authored.review_requested_count, 1);
    let owners: HashSet<&str> =
        authored.items.iter().map(|row| row.connection_id.as_str()).collect();
    assert_eq!(owners, HashSet::from(["first", "second"]));
    assert_eq!(authored.accounts.len(), expected_statuses);

    let cached_population =
        authored.items.iter().filter(|row| row.connection_id == "first").count();
    assert!(cached_population >= 1);
    let cached = list_pull_request_inbox_with(
        &store,
        &[account_id("first", &first_id)],
        &[ReconnectAccount {
            connection_id: "first".into(),
            provider_account_id: Some(first_id),
            credential_pending: true,
        }],
        PrInboxListRequest {
            bucket: PrInboxBucket::Authored,
            filter: every_row(),
            limit: 50,
            provider_account_id: None,
            connection_id: None,
        },
        &clock,
    )
    .await
    .unwrap();
    assert_eq!(cached.items.len(), cached_population);
    assert_eq!(cached.accounts.len(), 1);
    assert_eq!(cached.accounts[0].state, PrInboxAccountState::CredentialPending);
}

#[tokio::test]
async fn inbox_sweep_reports_current_failed_and_unavailable_team_membership() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let current_id = register_account(&store, "team-current").await;
    let failed_id = register_account(&store, "team-failed").await;
    let unavailable_id = register_account(&store, "team-unavailable").await;
    store
        .replace_provider_account_teams(current_id.clone(), ViewerTeams::none(), BASE_TIMESTAMP)
        .await
        .unwrap();
    let current = FakeSource::new("team-current");
    let failed = FakeSource::new("team-failed");
    failed.script_teams(Err(Error::Transport {
        host: GITHUB_HOST.into(),
        username: None,
        cause: shared_errors::TransportCause::Other,
    }));
    let unavailable = FakeSource::new("team-unavailable");
    unavailable.script_teams(Ok(ViewerTeamsOutcome::Unavailable(
        PrTeamMembershipUnavailableReason::CredentialNotAuthorized,
    )));
    let accounts = vec![
        InboxAccount { id: account_id("current", &current_id), source: Ok(current) },
        InboxAccount { id: account_id("failed", &failed_id), source: Ok(failed) },
        InboxAccount { id: account_id("unavailable", &unavailable_id), source: Ok(unavailable) },
    ];
    let summary =
        sweep_pull_request_inbox_with(&store, &gate, &accounts, &[], &clock).await.unwrap();
    const EXPECTED_STATUSES: usize = 6;
    assert_eq!(summary.accounts.len(), EXPECTED_STATUSES);
    let membership = |id: &str| {
        summary
            .accounts
            .iter()
            .find(|status| status.connection_id == id)
            .and_then(|status| status.team_membership.as_ref())
    };
    assert!(matches!(
        membership("current"),
        Some(PrTeamMembershipStatus::Current { teams: 0, .. })
    ));
    assert!(matches!(membership("failed"), Some(PrTeamMembershipStatus::RefreshFailed { .. })));
    assert!(matches!(
        membership("unavailable"),
        Some(PrTeamMembershipStatus::Unavailable {
            reason: PrTeamMembershipUnavailableReason::CredentialNotAuthorized,
        })
    ));
}

#[tokio::test]
async fn inbox_sweep_marks_gitlab_team_membership_unavailable_without_a_provider_call() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let gitlab_id = register_account(&store, "gitlab-account").await;
    let gitlab = FakeSource::new_gitlab("gitlab-account");
    gitlab.script_teams(Ok(ViewerTeamsOutcome::Available(ViewerTeams::none())));
    let accounts = vec![InboxAccount { id: account_id("gitlab", &gitlab_id), source: Ok(gitlab) }];

    let summary =
        sweep_pull_request_inbox_with(&store, &gate, &accounts, &[], &clock).await.unwrap();

    let membership = summary
        .accounts
        .iter()
        .find(|status| status.connection_id == "gitlab")
        .and_then(|status| status.team_membership.as_ref());
    assert!(matches!(
        membership,
        Some(PrTeamMembershipStatus::Unavailable {
            reason: PrTeamMembershipUnavailableReason::UnsupportedProvider,
        })
    ));
    let stored = store.find_provider_account_team_refresh(gitlab_id).await.unwrap();
    assert!(stored.is_none());
}

#[tokio::test]
async fn an_account_that_was_never_swept_is_reported_as_never_synced() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_account_id = register_account(&store, "1501").await;
    let connected = vec![account_id("unswept", &provider_account_id)];

    let listing = list_pull_request_inbox_with(
        &store,
        &connected,
        &[],
        PrInboxListRequest {
            bucket: PrInboxBucket::Authored,
            filter: every_row(),
            limit: 50,
            provider_account_id: None,
            connection_id: None,
        },
        &clock,
    )
    .await
    .unwrap();

    assert!(listing.items.is_empty());
    let expected_statuses = BUCKET_COUNT;
    assert_eq!(listing.accounts.len(), expected_statuses);
    assert!(listing.accounts.iter().all(|status| status.state == PrInboxAccountState::NeverSynced
        && status.last_complete_at.is_none()
        && status.bucket.is_some()));
}

#[tokio::test]
async fn listing_honours_the_draft_filter() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let provider_account_id = register_gitlab_account(&store, "2001").await;
    let source = FakeSource::new_gitlab("2001");
    source.script_page(
        PrInboxBucket::ReviewRequested,
        Ok(CapabilityOutcome::Available(page(vec![
            inbox_item(31, 10, 10, true),
            inbox_item(31, 11, 11, false),
        ]))),
    );
    let accounts =
        vec![InboxAccount { id: account_id("drafts", &provider_account_id), source: Ok(source) }];
    sweep_pull_request_inbox_with(&store, &gate, &accounts, &[], &clock).await.unwrap();
    let cached = store
        .list_pull_request_inbox(
            vec![provider_account_id],
            PrInboxBucket::ReviewRequested.into(),
            every_row(),
            50,
        )
        .await
        .unwrap();
    assert_eq!(cached.rows.len(), 2);
    let mut oversized =
        cached.rows.into_iter().find(|row| row.pull_request.number == 10).unwrap().pull_request;
    oversized.facts.change_size_status =
        Some(shared_types::pull_request_change_size::ChangeSizeStatus::TooLarge);
    oversized.facts.change_size_head_oid = Some(oversized.head_oid.clone());
    oversized.facts.change_size_base_oid = oversized.base_oid.clone();
    store.upsert_pull_request(oversized).await.unwrap();
    let connected = vec![accounts[0].id.clone()];

    let with_drafts = list_pull_request_inbox_with(
        &store,
        &connected,
        &[],
        PrInboxListRequest {
            bucket: PrInboxBucket::ReviewRequested,
            filter: every_row(),
            limit: 50,
            provider_account_id: None,
            connection_id: None,
        },
        &clock,
    )
    .await
    .unwrap();
    let expected_with_drafts = 2;
    assert_eq!(with_drafts.items.len(), expected_with_drafts);
    assert_eq!(with_drafts.items.iter().filter(|row| row.is_draft).count(), 1);
    assert!(
        with_drafts
            .items
            .iter()
            .find(|row| row.pull_request.number == 10)
            .unwrap()
            .change_size_too_large
    );

    let without_drafts = list_pull_request_inbox_with(
        &store,
        &connected,
        &[],
        PrInboxListRequest {
            bucket: PrInboxBucket::ReviewRequested,
            filter: PrInboxFilter { query: None, include_drafts: false },
            limit: 50,
            provider_account_id: None,
            connection_id: None,
        },
        &clock,
    )
    .await
    .unwrap();
    let expected_without_drafts = 1;
    assert_eq!(without_drafts.items.len(), expected_without_drafts);
    assert!(without_drafts.items.iter().all(|row| !row.is_draft));
    assert_eq!(without_drafts.items[0].pull_request.number, 11);
}

#[tokio::test]
async fn failed_sweep_keeps_the_signal_validators_uncommitted() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let sink = RecordingSink::default();
    let provider_account_id = register_account(&store, "3001").await;
    for bucket in [PrInboxBucket::Authored, PrInboxBucket::ReviewRequested] {
        let sweep = store
            .begin_pull_request_inbox_sweep(
                provider_account_id.clone(),
                bucket.into(),
                BASE_TIMESTAMP,
            )
            .await
            .unwrap();
        let prior_outcome = if bucket == PrInboxBucket::Authored {
            store::PullRequestInboxSweepOutcome::Failed(
                store::PullRequestSyncFailure::RateLimited {
                    reset_at: Some(INBOX_RATE_LIMIT_RESET_AT),
                },
            )
        } else {
            store::PullRequestInboxSweepOutcome::Complete
        };
        store.finish_pull_request_inbox_sweep(sweep, prior_outcome, BASE_TIMESTAMP).await.unwrap();
    }
    let source = FakeSource::new("3001");
    let scope_id = source.scope.id();
    source.script_signal(Ok(changed_signal(&source.scope)));
    source.script_page(
        PrInboxBucket::Authored,
        Err(Error::RateLimited {
            provider: "github".into(),
            detail: "secondary".into(),
            reset_at: Some(INBOX_RATE_LIMIT_RESET_AT),
        }),
    );
    let accounts =
        vec![InboxAccount { id: account_id("limited", &provider_account_id), source: Ok(source) }];

    let outcome =
        poll_pull_request_inbox_with(&store, &gate, &accounts, &sink, &clock).await.unwrap();

    assert!(!outcome.changed);
    assert!(sink.events().is_empty());
    assert!(outcome.next_poll_after_seconds >= INBOX_RATE_LIMIT_WAIT_SECONDS);
    assert!(!outcome.account_poll_intervals.is_empty());
    assert!(
        outcome
            .account_poll_intervals
            .iter()
            .all(|interval| interval.seconds >= INBOX_RATE_LIMIT_WAIT_SECONDS)
    );
    let fake = accounts[0].source.as_ref().unwrap();
    assert_eq!(fake.fetches.load(Ordering::SeqCst), BUCKET_COUNT);
    assert!(fake.commits.lock().unwrap().is_empty());
    assert!(store.load_conditional_validators(scope_id).await.unwrap().is_empty());
    let listing = list_pull_request_inbox_with(
        &store,
        &[accounts[0].id.clone()],
        &[],
        PrInboxListRequest {
            bucket: PrInboxBucket::Authored,
            filter: every_row(),
            limit: 1,
            provider_account_id: None,
            connection_id: None,
        },
        &clock,
    )
    .await
    .unwrap();
    let authored = listing
        .accounts
        .iter()
        .find(|status| status.bucket == Some(PrInboxBucket::Authored))
        .unwrap();
    assert_eq!(
        authored.state,
        PrInboxAccountState::Failed {
            reason: PrInboxStaleReason::RateLimited { reset_at: Some(INBOX_RATE_LIMIT_RESET_AT) }
        }
    );
}

#[tokio::test]
async fn rate_limited_poll_never_schedules_below_a_longer_provider_interval() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let sink = RecordingSink::default();
    let provider_account_id = register_account(&store, "3002").await;
    let source = FakeSource::new("3002");
    source.script_signal(Ok(changed_signal_without_validator(Duration::from_secs(
        SLOW_PROVIDER_POLL_SECONDS,
    ))));
    source.script_page(
        PrInboxBucket::Authored,
        Err(Error::RateLimited {
            provider: "github".into(),
            detail: "secondary".into(),
            reset_at: Some(INBOX_RATE_LIMIT_RESET_AT),
        }),
    );
    let accounts =
        vec![InboxAccount { id: account_id("slow", &provider_account_id), source: Ok(source) }];

    let outcome =
        poll_pull_request_inbox_with(&store, &gate, &accounts, &sink, &clock).await.unwrap();

    assert_eq!(outcome.account_poll_intervals.len(), accounts.len());
    assert!(INBOX_RATE_LIMIT_WAIT_SECONDS < SLOW_PROVIDER_POLL_SECONDS as u32);
    assert!(
        outcome
            .account_poll_intervals
            .iter()
            .all(|interval| interval.seconds == SLOW_PROVIDER_POLL_SECONDS as u32)
    );
    assert!(outcome.next_poll_after_seconds >= SLOW_PROVIDER_POLL_SECONDS as u32);
}

#[tokio::test]
async fn provider_failure_cause_round_trips_verbatim_and_bounded() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let provider_account_id = register_account(&store, "3501").await;
    let source = FakeSource::new("3501");
    let detail = format!("{PROVIDER_FAILURE_DETAIL}\u{0007} {}", "x".repeat(400));
    source.script_page(
        PrInboxBucket::Authored,
        Err(Error::ProviderResponse {
            provider: "github".into(),
            status_code: PROVIDER_FAILURE_STATUS,
            detail,
        }),
    );
    let accounts =
        vec![InboxAccount { id: account_id("provider", &provider_account_id), source: Ok(source) }];

    let summary =
        sweep_pull_request_inbox_with(&store, &gate, &accounts, &[], &clock).await.unwrap();
    let failures: Vec<_> = summary
        .accounts
        .iter()
        .filter(|status| matches!(&status.state, PrInboxAccountState::Failed { .. }))
        .collect();
    const EXPECTED_FAILURE_COUNT: usize = 1;
    assert_eq!(failures.len(), EXPECTED_FAILURE_COUNT);

    let encoded = serde_json::to_string(&failures[0].state).unwrap();
    let decoded: PrInboxAccountState = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, failures[0].state);
    let PrInboxAccountState::Failed {
        reason: PrInboxStaleReason::Provider(PrInboxProviderFailure { code, status_code, message }),
    } = decoded
    else {
        panic!("provider failure DTO expected");
    };
    assert_eq!(code, PROVIDER_FAILURE_CODE);
    assert_eq!(status_code, Some(PROVIDER_FAILURE_STATUS));
    assert!(message.starts_with(PROVIDER_FAILURE_MESSAGE));
    assert!(!message.contains('\u{0007}'));
    assert_eq!(message.len(), MAX_PULL_REQUEST_SYNC_FAILURE_MESSAGE_BYTES);
    assert!(message.is_char_boundary(message.len()));
}

#[tokio::test]
async fn successful_sweep_commits_and_persists_validators_and_emits_once() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let sink = RecordingSink::default();
    let provider_account_id = register_account(&store, "4001").await;
    let source = FakeSource::new("4001");
    let scope_id = source.scope.id();
    source.script_signal(Ok(changed_signal(&source.scope)));
    source.script_signal(Ok(InboxSignalPoll {
        signal: InboxSignal::Unchanged { poll_interval: None },
        pending: Vec::new(),
    }));
    source.script_page(
        PrInboxBucket::Authored,
        Ok(CapabilityOutcome::Available(page(vec![inbox_item(41, 40, 40, false)]))),
    );
    let accounts =
        vec![InboxAccount { id: account_id("healthy", &provider_account_id), source: Ok(source) }];

    let outcome =
        poll_pull_request_inbox_with(&store, &gate, &accounts, &sink, &clock).await.unwrap();

    assert!(outcome.changed);
    assert_eq!(outcome.next_poll_after_seconds, 120);
    let expected_events = vec![PrInboxChangedEvent {
        connection_ids: vec!["healthy".into()],
        repositories: vec![PrInboxChangedRepository {
            connection_id: "healthy".into(),
            remote_id: "41".into(),
        }],
    }];
    assert_eq!(sink.events(), expected_events);
    assert_eq!(outcome.changed_connection_ids, expected_events[0].connection_ids);
    assert_eq!(outcome.changed_repositories, expected_events[0].repositories);
    let fake = accounts[0].source.as_ref().unwrap();
    let commits = fake.commits.lock().unwrap().clone();
    let expected_commits = 1;
    assert_eq!(commits.len(), expected_commits);
    assert_eq!(commits[0].len(), 1);
    let persisted = store.load_conditional_validators(scope_id).await.unwrap();
    let expected_persisted = 1;
    assert_eq!(persisted.len(), expected_persisted);
    assert_eq!(persisted[0].etag(), Some(SIGNAL_ETAG));

    let fetches_before = fake.fetches.load(Ordering::SeqCst);
    clock.advance_by(i64::from(MIN_PR_INBOX_POLL_SECONDS));
    let unchanged =
        poll_pull_request_inbox_with(&store, &gate, &accounts, &sink, &clock).await.unwrap();
    assert!(!unchanged.changed);
    assert!(unchanged.changed_connection_ids.is_empty());
    assert_eq!(unchanged.next_poll_after_seconds, MIN_PR_INBOX_POLL_SECONDS);
    assert_eq!(fake.fetches.load(Ordering::SeqCst), fetches_before);
    assert_eq!(sink.events(), expected_events);
    assert_eq!(fake.commits.lock().unwrap().len(), expected_commits);
}

#[tokio::test]
async fn changed_signal_without_validator_sweeps_before_the_fallback_interval() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let sink = RecordingSink::default();
    let provider_account_id = register_account(&store, "4101").await;
    let source = FakeSource::new("4101");
    source.script_signal(Ok(changed_signal(&source.scope)));
    source.script_signal(Ok(changed_signal_without_validator(Duration::from_secs(u64::from(
        PROVIDER_POLL_SECONDS,
    )))));
    source.script_page(
        PrInboxBucket::Authored,
        Ok(CapabilityOutcome::Available(page(vec![inbox_item(42, 42, 42, false)]))),
    );
    source.script_page(
        PrInboxBucket::Authored,
        Ok(CapabilityOutcome::Available(page(vec![inbox_item(42, 43, 43, false)]))),
    );
    let accounts = vec![InboxAccount {
        id: account_id("changed-without-validator", &provider_account_id),
        source: Ok(source),
    }];

    let initial =
        poll_pull_request_inbox_with(&store, &gate, &accounts, &sink, &clock).await.unwrap();
    assert!(initial.changed);
    let fake = accounts[0].source.as_ref().unwrap();
    let fetches_before = fake.fetches.load(Ordering::SeqCst);
    clock.advance_by(i64::from(PROVIDER_POLL_SECONDS));

    let changed =
        poll_pull_request_inbox_with(&store, &gate, &accounts, &sink, &clock).await.unwrap();

    assert!(changed.changed);
    assert_eq!(fake.fetches.load(Ordering::SeqCst), fetches_before + BUCKET_COUNT);
}

#[tokio::test]
async fn inbox_poll_delay_uses_the_earliest_account_interval() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);
    let gate = PullRequestInboxGate::default();
    let sink = RecordingSink::default();
    let first_id = register_account(&store, "4201").await;
    let second_id = register_account(&store, "4202").await;
    let first = FakeSource::new("4201");
    let second = FakeSource::new("4202");
    first.script_signal(Ok(changed_signal_without_validator(Duration::from_secs(u64::from(
        MIN_PR_INBOX_POLL_SECONDS,
    )))));
    first.script_signal(Ok(changed_signal_without_validator(Duration::from_secs(u64::from(
        PROVIDER_POLL_SECONDS,
    )))));
    second.script_signal(Ok(changed_signal_without_validator(Duration::from_secs(
        SLOW_PROVIDER_POLL_SECONDS,
    ))));
    let accounts = vec![
        InboxAccount { id: account_id("short-interval", &first_id), source: Ok(first) },
        InboxAccount { id: account_id("long-interval", &second_id), source: Ok(second) },
    ];
    assert!(accounts.len() >= 2);

    let outcome =
        poll_pull_request_inbox_with(&store, &gate, &accounts, &sink, &clock).await.unwrap();

    assert_eq!(outcome.next_poll_after_seconds, MIN_PR_INBOX_POLL_SECONDS);
    assert_eq!(
        outcome.account_poll_intervals,
        vec![
            PrInboxAccountPollInterval {
                connection_id: "short-interval".into(),
                seconds: MIN_PR_INBOX_POLL_SECONDS
            },
            PrInboxAccountPollInterval {
                connection_id: "long-interval".into(),
                seconds: SLOW_PROVIDER_POLL_SECONDS as u32
            },
        ]
    );
    let first_source = accounts[0].source.as_ref().unwrap();
    let second_source = accounts[1].source.as_ref().unwrap();
    let first_fetches = first_source.fetches.load(Ordering::SeqCst);
    let second_fetches = second_source.fetches.load(Ordering::SeqCst);
    clock.advance_by(i64::from(MIN_PR_INBOX_POLL_SECONDS));

    let next = poll_pull_request_inbox_with(&store, &gate, &accounts, &sink, &clock).await.unwrap();
    assert_eq!(next.account_poll_intervals.len(), accounts.len());
    assert_eq!(next.account_poll_intervals[1].seconds, SLOW_PROVIDER_POLL_SECONDS as u32);

    assert_eq!(first_source.fetches.load(Ordering::SeqCst), first_fetches + BUCKET_COUNT);
    assert_eq!(second_source.fetches.load(Ordering::SeqCst), second_fetches);
    assert!(next.next_poll_after_seconds > MIN_PR_INBOX_POLL_SECONDS);
}

#[tokio::test]
async fn saved_filters_round_trip_and_last_used_filter_is_restored() {
    let directory = TempDir::new().unwrap();
    let store = sql_store(&directory);
    let clock = TestClock::new(BASE_TIMESTAMP);

    assert!(get_pr_inbox_last_used_filter_impl(&store).await.unwrap().is_none());
    let mine = upsert_saved_pr_inbox_filter_impl(
        &store,
        SavedPrInboxFilterInput {
            id: None,
            name: "mine".into(),
            filter: PrInboxFilter { query: None, include_drafts: false },
            sort_order: 0,
        },
        &clock,
    )
    .await
    .unwrap();
    let drafts = upsert_saved_pr_inbox_filter_impl(
        &store,
        SavedPrInboxFilterInput {
            id: None,
            name: "drafts".into(),
            filter: every_row(),
            sort_order: 1,
        },
        &clock,
    )
    .await
    .unwrap();
    assert_eq!(mine.origin, SavedPrViewOrigin::Custom);

    let listed = list_saved_pr_inbox_filters_impl(&store).await.unwrap();
    let expected_filters = 2;
    assert_eq!(listed.filters.len(), expected_filters);
    assert!(listed.rejected.is_empty());
    assert_eq!(i64::from(listed.limit), store::SAVED_PR_INBOX_FILTER_LIST_LIMIT);

    delete_saved_pr_inbox_filter_impl(&store, mine.id.clone()).await.unwrap();
    let remaining = list_saved_pr_inbox_filters_impl(&store).await.unwrap();
    let expected_remaining = 1;
    assert_eq!(remaining.filters.len(), expected_remaining);
    assert_eq!(remaining.filters[0].id, drafts.id);

    let stored = set_pr_inbox_last_used_filter_impl(
        &store,
        PrInboxLastUsedFilter {
            bucket: PrInboxBucket::ReviewRequested,
            filter: every_row(),
            saved_filter_id: Some(drafts.id.clone()),
            updated_at: 0,
        },
        &clock,
    )
    .await
    .unwrap();
    let restored = get_pr_inbox_last_used_filter_impl(&store).await.unwrap().unwrap();
    assert_eq!(restored, stored);
    assert_eq!(restored.bucket, PrInboxBucket::ReviewRequested);
    assert_eq!(restored.saved_filter_id, Some(drafts.id));
}

#[tokio::test]
async fn restored_account_without_credentials_is_reported_as_reconnect_required() -> Result<()> {
    let directory = TempDir::new().unwrap();
    let database = sql_store(&directory);
    for id in [7, 8, 9] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    store::validate_provider_profile(&deep_path_profile(10)).unwrap();
    assert!(InstanceOrigin::parse(DEEP_PATH_ORIGIN).is_err());
    store::put_provider_profile(&database, &deep_path_profile(10)).unwrap();
    let sql = sql_store(&directory);
    let registered = register_account(&sql, "7").await;
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(9).account.connection_id);
    credentials.pending.lock().unwrap().insert(profile(8).account.connection_id);
    let service =
        ProviderService::with_credentials(Arc::clone(&database), Arc::clone(&sql), credentials)
            .unwrap();
    let listing = service.accounts().await.unwrap();
    let expected_unavailable = 3;
    assert_eq!(listing.unavailable.len(), expected_unavailable);

    let mut reconnect = service.reconnect_required().await.unwrap();
    reconnect.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));

    let expected_reconnect = vec![
        ReconnectAccount {
            connection_id: profile(7).account.connection_id,
            provider_account_id: Some(registered),
            credential_pending: false,
        },
        ReconnectAccount {
            connection_id: profile(8).account.connection_id,
            provider_account_id: None,
            credential_pending: true,
        },
        ReconnectAccount {
            connection_id: deep_path_profile(10).account.connection_id,
            provider_account_id: None,
            credential_pending: false,
        },
    ];
    assert_eq!(reconnect.len(), expected_reconnect.len());
    assert_eq!(reconnect, expected_reconnect);

    let target = profile(8).account.connection_id;
    let page = list_pull_request_inbox_service_scoped(
        &service,
        &sql,
        None,
        PrInboxListRequest {
            bucket: PrInboxBucket::Authored,
            filter: every_row(),
            limit: 50,
            provider_account_id: None,
            connection_id: Some(target.clone()),
        },
        &TestClock::new(BASE_TIMESTAMP),
    )
    .await?;
    assert_eq!(page.accounts.len(), 1);
    assert_eq!(page.accounts[0].connection_id, target);
    assert_eq!(page.accounts[0].provider_account_id, None);
    Ok(())
}

#[tokio::test]
async fn disconnecting_an_account_deletes_only_its_validators() {
    let directory = TempDir::new().unwrap();
    let database = sql_store(&directory);
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    let sql = sql_store(&directory);
    let credentials = Arc::new(Credentials::default());
    for id in [1, 2] {
        credentials.present.lock().unwrap().insert(profile(id).account.connection_id);
    }
    let service =
        ProviderService::with_credentials(Arc::clone(&database), Arc::clone(&sql), credentials)
            .unwrap();
    let removed = profile(1).account.connection_id;
    let kept = profile(2).account.connection_id;
    for scope in [&removed, &kept] {
        sql.upsert_conditional_validator(
            ConditionalValidatorRecord::new(
                scope.clone(),
                SIGNAL_REQUEST_KEY.to_owned(),
                Some(SIGNAL_ETAG.to_owned()),
                None,
                BASE_TIMESTAMP,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    }
    assert_eq!(sql.load_conditional_validators(removed.clone()).await.unwrap().len(), 1);
    assert_eq!(sql.load_conditional_validators(kept.clone()).await.unwrap().len(), 1);

    service.disconnect(&removed).await.unwrap();

    assert!(sql.load_conditional_validators(removed).await.unwrap().is_empty());
    assert_eq!(sql.load_conditional_validators(kept).await.unwrap().len(), 1);
}
