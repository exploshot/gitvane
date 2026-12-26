#[path = "../../providers/tests/fixtures/repository_issues_page.rs"]
mod repository_issues_page;
use repository_issues_page::{repository_issue_node, repository_issues_page};

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, RemoteIntent,
    SecretBytes, SshTransport,
};
use gitvane_core::cli_provider::HeadlessConnection;
use gitvane_core::provider_accounts::{
    admit_provider_issue_repository, disconnect_profile, persist_oauth_profile_with_credential,
    session_dependencies,
};
use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_commands::profile_scope;
use gitvane_core::provider_service::ProviderService;
use gitvane_core::stack_submission_session::{
    git_config_source, linked_repository_source, provider_first_credentials,
};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::contract::time::Clock;
use providers::oauth::secret::{
    OAuthCredentialBinding, OAuthCredentialEnvelope, OAuthCredentialStore, OAuthSecret,
};
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, SpendCaller};
use reqwest::{Request, StatusCode, header::HeaderMap};
use shared_errors::{Error, Result};
use shared_types::RemoteEntry;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderOAuthGrant,
    ProviderOAuthGrantRecord, ProviderProfile, ProviderTokenKind,
};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1538";
const ACCESS: &str = "proj-1538-access";
const REFRESH: &str = "proj-1538-refresh";
const NOW: i64 = 100;
const FUTURE: i64 = NOW + 3600;
const PAST: i64 = NOW - 1;
const HELPER_USER: &str = "helper-user";
const LOCK_WAIT: Duration = Duration::from_millis(100);
const LOCK_READY_WAIT: Duration = Duration::from_secs(1);

fn profile(oauth: bool) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1538".to_owned(),
            login: "reviewer".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: if oauth {
            ProviderTokenKind::OAuth
        } else {
            ProviderTokenKind::PersonalAccess
        },
        proxy: None,
        trusted_root_pem: None,
        oauth: oauth.then(|| ProviderOAuthGrantRecord {
            grant: ProviderOAuthGrant::DeviceCode,
            client_id: "test-client".to_owned(),
            scopes: vec!["repo".to_owned()],
            expires_at: Some(FUTURE),
            refreshable: true,
        }),
    }
}

struct NoApiCredentials;

impl ApiCredentialStore for NoApiCredentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        Err(Error::Validation { reason: "API credential must not be read".to_owned() })
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        Err(Error::Validation { reason: "API credential must not be saved".to_owned() })
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Err(Error::Validation { reason: "API credential must not be removed".to_owned() })
    }
}

#[derive(Default)]
struct CountingApiCredentials {
    removals: AtomicUsize,
    lock_probe: Option<store::ProviderRefreshLock>,
    probe_worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl ApiCredentialStore for CountingApiCredentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        Err(Error::Validation { reason: "API credential must not be read".to_owned() })
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        if let Some(lock) = &self.lock_probe {
            let lock = lock.clone();
            let (acquired, receipt) = std::sync::mpsc::channel();
            let (started, ready) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                started.send(()).unwrap();
                let _held = lock.acquire(CONNECTION_ID).unwrap();
                let _ = acquired.send(());
            });
            ready.recv_timeout(LOCK_READY_WAIT).unwrap();
            assert!(receipt.recv_timeout(LOCK_WAIT).is_err());
            *self.probe_worker.lock().unwrap() = Some(worker);
        }
        self.removals.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct SavedOAuth {
    envelope: OAuthCredentialEnvelope,
    reads: AtomicUsize,
    writes: AtomicUsize,
}

impl OAuthCredentialStore for SavedOAuth {
    fn load(&self, _: &AccountScope) -> Result<OAuthCredentialEnvelope> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.envelope.clone())
    }

    fn save(&self, _: &AccountScope, _: &OAuthCredentialEnvelope) -> Result<()> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct FixedClock;

impl Clock for FixedClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(NOW)
    }
}

struct OAuthHttp;

impl HttpTransport for OAuthHttp {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            assert_eq!(
                request.headers().get("authorization").unwrap().to_str().unwrap(),
                format!("Bearer {ACCESS}")
            );
            let path = request.url().path();
            let body = if path == "/user" {
                serde_json::json!({"id": 1538, "login": "reviewer"})
            } else if path == "/repos/team/repo" {
                serde_json::json!({
                    "id": 42, "full_name": "team/repo", "fork": false,
                    "default_branch": "main", "html_url": "https://github.com/team/repo"
                })
            } else if path == "/graphql" {
                let query: serde_json::Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                let (number, state, title) = if query["variables"]["states"][0] == "CLOSED" {
                    (6, "CLOSED", "Closed issue")
                } else {
                    (7, "OPEN", "Signed-in issue")
                };
                repository_issues_page(
                    &[repository_issue_node("https://github.com/team/repo", number, state, title)],
                    None,
                )
            } else if path == "/repositories/42/issues/7/comments"
                || path == "/repositories/42/issues/7/timeline"
            {
                serde_json::json!([])
            } else if path == "/repositories/42/issues/7" {
                serde_json::json!({
                    "number": 7, "state": "open", "title": "Signed-in issue",
                    "user": {"login": "author"},
                    "html_url": "https://github.com/team/repo/issues/7"
                })
            } else {
                panic!("unexpected OAuth API path: {path}");
            };
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: body.to_string().into_bytes(),
            })
        })
    }
}

struct OAuthHttpFactory;

impl ProviderTransportFactory for OAuthHttpFactory {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::new(OAuthHttp))
    }
}

fn saved_oauth(expiry: i64) -> SavedOAuth {
    let scope = profile_scope(&profile(true)).unwrap();
    SavedOAuth {
        envelope: OAuthCredentialEnvelope::new(
            OAuthSecret::new(ACCESS).unwrap(),
            Some(OAuthSecret::new(REFRESH).unwrap()),
            PAST,
            Some(expiry),
            OAuthCredentialBinding {
                scope_id: scope.id(),
                client_id: "test-client".to_owned(),
                grant: ProviderOAuthGrant::DeviceCode,
            },
        ),
        reads: AtomicUsize::new(0),
        writes: AtomicUsize::new(0),
    }
}

#[test]
fn a_signed_in_account_submits_from_an_ssh_origin_without_a_credential_helper() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    store::put_provider_profile(&database, &profile(true)).unwrap();
    let sessions =
        session_dependencies(Arc::clone(&database), Arc::new(saved_oauth(FUTURE))).unwrap();
    HeadlessConnection::open(&profile(true), None, SpendCaller::Cli, &sessions).unwrap();

    let source = linked_repository_source(
        Box::new(move || Ok(Arc::clone(&database))),
        directory.path().to_path_buf(),
        git_config_source(directory.path()),
    );
    let request = CredentialRequest::for_remote_url(
        "git@github.com:team/repo.git",
        Some("git"),
        AllowedCredentialKinds {
            default_helper: false,
            username: true,
            ssh_agent: true,
            user_pass_plaintext: false,
        },
        RemoteIntent::Push,
    )
    .unwrap();
    assert!(matches!(source.ssh_transport(&request), Ok(SshTransport::UserConfig)));
}

struct HelperCredentials;

impl CredentialSource for HelperCredentials {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential> {
        Ok(GitCredential::UserPassPlaintext {
            username: HELPER_USER.to_owned(),
            secret: SecretBytes::from(ACCESS.as_bytes().to_vec()),
        })
    }
}

fn https_request(
    url: &str,
    username: bool,
    user_pass_plaintext: bool,
    intent: RemoteIntent,
) -> CredentialRequest {
    let allowed = AllowedCredentialKinds {
        default_helper: false,
        username,
        ssh_agent: false,
        user_pass_plaintext,
    };
    CredentialRequest::for_remote_url(url, None, allowed, intent).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_asks_the_credential_helper_before_the_account_token() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    store::put_provider_profile(&database, &profile(true)).unwrap();
    let source = linked_repository_source(
        Box::new(move || Ok(Arc::clone(&database))),
        directory.path().to_path_buf(),
        Arc::new(HelperCredentials),
    );
    let request =
        https_request("https://github.com/team/repo.git", false, true, RemoteIntent::Push);
    assert!(matches!(
        source.credential(&request),
        Ok(GitCredential::UserPassPlaintext { username, .. }) if username == HELPER_USER
    ));
}

struct SilentProgress;

impl providers::lfs::LfsProgress for SilentProgress {
    fn received(&self, _: u64) {}

    fn cancelled(&self) -> bool {
        false
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ssh_lfs_download_without_an_account_never_asks_the_git_helper() {
    let (directory, repo) = test_support::repository();
    let asked = directory.path().join("helper-was-asked");
    let mut config = repo.config().unwrap();
    let helper = format!("!f() {{ touch '{}'; }}; f", asked.display());
    config.set_str("credential.helper", &helper).unwrap();
    repo.remote("origin", "git@forge.example.test:owner/name.git").unwrap();
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 12\n",
        "a".repeat(64)
    );
    let blob_oid = repo.blob(pointer.as_bytes()).unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(store_directory.path()).unwrap());
    let error = gitvane_core::lfs_download::download_lfs_object(
        &gitvane_core::lfs_download::LfsDownloads::new(),
        Box::new(move || Ok(Arc::clone(&database))),
        repo.commondir().to_path_buf(),
        repo.workdir().unwrap().to_str().unwrap(),
        &shared_types::LfsDownloadRequest {
            allow_server: None,
            allow_storage: None,
            instead_of: None,
            blob_oid,
            remote_name: None,
            preview: Some(shared_types::LfsPreviewUse::Image),
        },
        &SilentProgress,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            &error,
            Error::LfsDownload {
                host: Some(host),
                reason: shared_errors::LfsDownloadRefusal::SshNeedsAccount
            } if host == "forge.example.test"
        ),
        "{error:?}"
    );
    assert!(!asked.exists(), "the Git credential helper was asked");
}

fn gitlab_profile(account_id: &str, login: &str) -> ProviderProfile {
    let mut saved = profile(false);
    saved.account.connection_id = format!("gitlab|https://gitlab.com:443|{account_id}");
    saved.account.kind = ProviderKind::GitLab;
    saved.account.account_id = account_id.to_owned();
    saved.account.login = login.to_owned();
    saved.account.api_origin = "https://gitlab.com:443".to_owned();
    saved.account.web_origin = "https://gitlab.com:443".to_owned();
    saved
}

#[test]
fn the_linked_account_authenticates_when_the_host_has_two_accounts() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let linked = gitlab_profile("2", "linked");
    store::put_provider_profile(&database, &gitlab_profile("1", "other")).unwrap();
    store::put_provider_profile(&database, &linked).unwrap();
    let source = provider_first_credentials(&database, directory.path(), &linked)
        .unwrap()
        .for_repository(directory.path(), Arc::default());
    let request =
        https_request("https://gitlab.com/team/repo.git", true, false, RemoteIntent::Fetch);
    assert!(matches!(
        source.credential(&request),
        Ok(GitCredential::Username { username }) if username == "linked"
    ));
}

#[test]
fn provider_issue_admission_requires_the_granted_repository_to_resolve_unambiguously() {
    let allowed = RemoteEntry {
        name: "origin".to_owned(),
        sanitized_url: "git@github.com:team/allowed.git".to_owned(),
        for_pull_request: false,
    };
    let other = RemoteEntry {
        name: "other".to_owned(),
        sanitized_url: "https://github.com/team/other.git".to_owned(),
        for_pull_request: false,
    };
    assert!(
        admit_provider_issue_repository(
            &profile(false),
            "team/allowed",
            std::slice::from_ref(&allowed)
        )
        .is_ok()
    );
    assert!(matches!(
        admit_provider_issue_repository(
            &profile(false),
            "team/other",
            std::slice::from_ref(&allowed)
        ),
        Err(Error::ProviderRepositoryNotAdmitted { .. })
    ));
    assert!(matches!(
        admit_provider_issue_repository(&profile(false), "team/allowed", &[allowed, other]),
        Err(Error::ProviderRepositoryNotAdmitted { .. })
    ));
    assert!(matches!(
        admit_provider_issue_repository(&profile(false), "team/allowed", &[]),
        Err(Error::ProviderRepositoryNotAdmitted { .. })
    ));
}

#[test]
fn cli_oauth_publication_refuses_an_existing_gui_credential() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_app_sql_store(directory.path()).unwrap();
    store::put_provider_profile(&database, &profile(true)).unwrap();
    let refusal = persist_oauth_profile_with_credential(&database, &profile(true), true, || {
        panic!("existing credential must not be replaced")
    })
    .unwrap_err();
    assert!(
        matches!(refusal, Error::ProviderAccountInUse { connection_id } if connection_id == CONNECTION_ID)
    );
    assert!(
        store::get_provider_profile(&database, CONNECTION_ID).unwrap().unwrap().oauth.is_some()
    );
}

#[tokio::test]
async fn oauth_sign_in_racing_disconnect_leaves_no_account() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let oauth = Arc::new(saved_oauth(FUTURE));
    let (saving, started) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let publishing_database = Arc::clone(&database);
    let publishing = tokio::task::spawn_blocking(move || {
        persist_oauth_profile_with_credential(&publishing_database, &profile(true), false, || {
            saving.send(()).unwrap();
            released.recv().unwrap();
            Ok(())
        })
    });
    started.await.unwrap();
    let disconnecting_database = Arc::clone(&database);
    let disconnecting_oauth = Arc::clone(&oauth);
    let mut disconnecting = tokio::task::spawn_blocking(move || {
        disconnect_profile(
            &disconnecting_database,
            CONNECTION_ID,
            &CountingApiCredentials::default(),
            disconnecting_oauth.as_ref(),
        )
    });
    let blocked = tokio::time::timeout(LOCK_WAIT, &mut disconnecting).await.is_err();
    release.send(()).unwrap();
    publishing.await.unwrap().unwrap();
    disconnecting.await.unwrap().unwrap();
    assert!(blocked);
    assert!(store::get_provider_profile(&database, CONNECTION_ID).unwrap().is_none());
    assert_eq!(oauth.writes.load(Ordering::SeqCst), 1);
}

struct RotatingOAuth {
    envelope: Mutex<OAuthCredentialEnvelope>,
    writes: AtomicUsize,
}

impl OAuthCredentialStore for RotatingOAuth {
    fn load(&self, _: &AccountScope) -> Result<OAuthCredentialEnvelope> {
        Ok(self.envelope.lock().unwrap().clone())
    }

    fn save(&self, _: &AccountScope, envelope: &OAuthCredentialEnvelope) -> Result<()> {
        *self.envelope.lock().unwrap() = envelope.clone();
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Err(Error::Validation { reason: "unexpected disconnect".to_owned() })
    }
}

struct RefreshHttp {
    refreshes: Arc<AtomicUsize>,
}

impl HttpTransport for RefreshHttp {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let refreshes = Arc::clone(&self.refreshes);
        Box::pin(async move {
            let body = if request.url().path() == "/login/oauth/access_token" {
                refreshes.fetch_add(1, Ordering::SeqCst);
                serde_json::json!({
                    "access_token": "rotated-access",
                    "refresh_token": "rotated-refresh",
                    "expires_in": 3600,
                    "scope": "repo"
                })
            } else {
                assert_eq!(
                    request.headers().get("authorization").unwrap().to_str().unwrap(),
                    "Bearer rotated-access"
                );
                serde_json::json!({"id": 1538, "login": "reviewer"})
            };
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: body.to_string().into_bytes(),
            })
        })
    }
}

struct RefreshHttpFactory {
    refreshes: Arc<AtomicUsize>,
}

impl ProviderTransportFactory for RefreshHttpFactory {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::new(RefreshHttp { refreshes: Arc::clone(&self.refreshes) }))
    }
}

#[tokio::test]
async fn expired_cli_oauth_sessions_share_the_gui_account_refresh_lock() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    store::put_provider_profile(&database, &profile(true)).unwrap();
    let saved = Arc::new(RotatingOAuth {
        envelope: Mutex::new(saved_oauth(NOW).envelope),
        writes: AtomicUsize::new(0),
    });
    let refreshes = Arc::new(AtomicUsize::new(0));
    let factory = RefreshHttpFactory { refreshes: Arc::clone(&refreshes) };
    let first = gitvane_core::provider_accounts::Session::open_with_dependencies(
        Arc::clone(&database),
        CONNECTION_ID,
        None,
        &NoApiCredentials,
        saved.clone(),
        Arc::new(FixedClock),
        &factory,
    );
    let second = gitvane_core::provider_accounts::Session::open_with_dependencies(
        Arc::clone(&database),
        CONNECTION_ID,
        None,
        &NoApiCredentials,
        saved.clone(),
        Arc::new(FixedClock),
        &factory,
    );
    let (first, second) = tokio::join!(first, second);
    assert!(first.is_ok());
    assert!(second.is_ok());
    assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    assert_eq!(saved.writes.load(Ordering::SeqCst), 1);
}

async fn disconnect_waits_for_refresh_lock(live: bool) {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    store::put_provider_profile(&database, &profile(true)).unwrap();
    let credentials = Arc::new(CountingApiCredentials {
        lock_probe: live.then(|| database.provider_refresh_lock()),
        ..Default::default()
    });
    let oauth = Arc::new(saved_oauth(FUTURE));
    let service = if live {
        ProviderService::with_dependencies(
            Arc::clone(&database),
            Arc::clone(&database),
            credentials.clone(),
            oauth.clone(),
            Arc::new(OAuthHttpFactory),
            SpendCaller::ManualRefresh,
        )
        .unwrap()
    } else {
        ProviderService::deferred_with_dependencies(
            Arc::clone(&database),
            Arc::clone(&database),
            credentials.clone(),
            oauth.clone(),
            Arc::new(OAuthHttpFactory),
            SpendCaller::ManualRefresh,
        )
        .unwrap()
    };
    let held = database.provider_refresh_lock().acquire(CONNECTION_ID).unwrap();
    let (started, ready) = tokio::sync::oneshot::channel();
    let mut removing = tokio::spawn(async move {
        started.send(()).unwrap();
        service.disconnect(CONNECTION_ID).await
    });
    ready.await.unwrap();
    assert!(tokio::time::timeout(LOCK_WAIT, &mut removing).await.is_err());
    assert_eq!(credentials.removals.load(Ordering::SeqCst), 0);
    assert_eq!(oauth.writes.load(Ordering::SeqCst), 0);
    assert!(store::get_provider_profile(&database, CONNECTION_ID).unwrap().is_some());
    drop(held);
    removing.await.unwrap().unwrap();
    if live {
        credentials.probe_worker.lock().unwrap().take().unwrap().join().unwrap();
    }
    assert_eq!(credentials.removals.load(Ordering::SeqCst), 1);
    assert_eq!(oauth.writes.load(Ordering::SeqCst), 1);
    assert!(store::get_provider_profile(&database, CONNECTION_ID).unwrap().is_none());
}

#[tokio::test]
async fn live_disconnect_holds_refresh_lock_through_credential_and_profile_removal() {
    disconnect_waits_for_refresh_lock(true).await;
}
