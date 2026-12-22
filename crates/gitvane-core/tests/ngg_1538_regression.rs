use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitvane_core::provider_accounts::{
    admit_provider_issue_repository, disconnect_profile, persist_oauth_profile_with_credential,
    persist_pat_profile_with_credential, session_dependencies,
};
use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_commands::profile_scope;
use gitvane_core::provider_service::ProviderService;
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
const ACCESS: &str = "ngg-1538-access";
const REFRESH: &str = "ngg-1538-refresh";
const NOW: i64 = 100;
const FUTURE: i64 = NOW + 3600;
const PAST: i64 = NOW - 1;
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
                serde_json::json!({"data": {
                    "repository": {"databaseId": 42, "hasIssuesEnabled": true, "issues": {
                        "nodes": [{
                            "number": number, "state": state, "title": title, "body": "",
                            "url": format!("https://github.com/team/repo/issues/{number}"),
                            "updatedAt": "2026-10-07T09:30:00Z",
                            "author": {"__typename": "User", "login": "author"},
                            "assignedActors": {"nodes": [], "pageInfo": {"hasNextPage": false}},
                            "labels": {"nodes": [], "pageInfo": {"hasNextPage": false}},
                            "comments": {"totalCount": 0}
                        }],
                        "pageInfo": {"hasNextPage": false, "endCursor": null}
                    }},
                    "rateLimit": {"cost": 1}
                }})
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
fn provider_issue_admission_requires_the_granted_repository_to_resolve_unambiguously() {
    let allowed = RemoteEntry {
        name: "origin".to_owned(),
        sanitized_url: "git@github.com:team/allowed.git".to_owned(),
    };
    let other = RemoteEntry {
        name: "other".to_owned(),
        sanitized_url: "https://github.com/team/other.git".to_owned(),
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

#[tokio::test]
async fn cli_oauth_profile_maps_and_reads_issues_without_a_supplied_token() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    store::put_provider_profile(&database, &profile(true)).unwrap();
    let saved = Arc::new(saved_oauth(FUTURE));
    let session = gitvane_core::provider_accounts::Session::open_with_dependencies(
        database,
        CONNECTION_ID,
        None,
        &NoApiCredentials,
        saved.clone(),
        Arc::new(FixedClock),
        &OAuthHttpFactory,
    )
    .await
    .unwrap();
    let repository = session.map("team/repo").await.unwrap();
    assert_eq!(repository.full_path, "team/repo");
    let page = gitvane_core::provider_commands::list_provider_issues_impl(
        &session,
        repository.clone(),
        None,
        shared_types::provider::ProviderIssueState::Open,
    )
    .await
    .unwrap();
    assert_eq!(page.items.len(), 1);
    let closed = gitvane_core::provider_commands::list_provider_issues_impl(
        &session,
        repository.clone(),
        None,
        shared_types::provider::ProviderIssueState::Closed,
    )
    .await
    .unwrap();
    assert_eq!(closed.items.len(), 1);
    assert_eq!(closed.items[0].number, 6);
    assert_eq!(session.issue(repository, 7).await.unwrap().title, "Signed-in issue");
    assert_eq!(saved.reads.load(Ordering::SeqCst), 1);
    assert_eq!(saved.writes.load(Ordering::SeqCst), 0);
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
async fn deferred_disconnect_holds_refresh_lock_through_credential_and_profile_removal() {
    disconnect_waits_for_refresh_lock(false).await;
}

#[tokio::test]
async fn live_disconnect_holds_refresh_lock_through_credential_and_profile_removal() {
    disconnect_waits_for_refresh_lock(true).await;
}

#[tokio::test]
async fn oauth_to_token_replacement_waits_for_refresh_lock() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    store::put_provider_profile(&database, &profile(true)).unwrap();
    let oauth = Arc::new(saved_oauth(FUTURE));
    let saves = Arc::new(AtomicUsize::new(0));
    let held = database.provider_refresh_lock().acquire(CONNECTION_ID).unwrap();
    let (started, ready) = tokio::sync::oneshot::channel();
    let saved = Arc::clone(&saves);
    let stored = Arc::clone(&database);
    let oauth_store = Arc::clone(&oauth);
    let mut replacing = tokio::task::spawn_blocking(move || {
        started.send(()).unwrap();
        persist_pat_profile_with_credential(&stored, &profile(false), oauth_store.as_ref(), || {
            saved.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    });
    ready.await.unwrap();
    assert!(tokio::time::timeout(LOCK_WAIT, &mut replacing).await.is_err());
    assert_eq!(saves.load(Ordering::SeqCst), 0);
    assert_eq!(oauth.writes.load(Ordering::SeqCst), 0);
    assert!(
        store::get_provider_profile(&database, CONNECTION_ID).unwrap().unwrap().oauth.is_some()
    );
    drop(held);
    replacing.await.unwrap().unwrap();
    assert_eq!(saves.load(Ordering::SeqCst), 1);
    assert_eq!(oauth.writes.load(Ordering::SeqCst), 1);
    assert!(
        store::get_provider_profile(&database, CONNECTION_ID).unwrap().unwrap().oauth.is_none()
    );
}

#[tokio::test]
async fn oauth_metadata_repair_waits_for_disconnect_or_replacement_across_store_instances() {
    for replace in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let disconnect_store = store::open_app_sql_store(directory.path()).unwrap();
        let repair_store = Arc::new(store::open_peer_sql_store(directory.path()).unwrap());
        let account = profile(true);
        let scope = profile_scope(&account).unwrap();
        let record = account.oauth.clone().unwrap();
        store::put_provider_profile(&disconnect_store, &account).unwrap();
        let dependencies =
            session_dependencies(repair_store, Arc::new(saved_oauth(FUTURE))).unwrap();
        let held = disconnect_store.provider_refresh_lock().acquire(CONNECTION_ID).unwrap();
        let (started, ready) = tokio::sync::oneshot::channel();
        let mut repair = tokio::spawn(async move {
            started.send(()).unwrap();
            dependencies.metadata.record(scope, record).await
        });
        ready.await.unwrap();
        assert!(tokio::time::timeout(LOCK_WAIT, &mut repair).await.is_err());
        if replace {
            store::put_provider_profile(&disconnect_store, &profile(false)).unwrap();
        } else {
            store::remove_provider_profile(&disconnect_store, CONNECTION_ID).unwrap();
        }
        drop(held);
        assert!(repair.await.unwrap().is_err());
        let current = store::get_provider_profile(&disconnect_store, CONNECTION_ID).unwrap();
        assert_eq!(current.is_some(), replace);
        assert!(current.is_none_or(|profile| profile.oauth.is_none()));
    }
}
