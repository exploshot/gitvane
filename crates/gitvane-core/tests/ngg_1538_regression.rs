use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitvane_core::provider_accounts::{admit_provider_issue_repository, refuse_oauth_replacement};
use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_commands::profile_scope;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::contract::time::Clock;
use providers::oauth::secret::{
    OAuthCredentialBinding, OAuthCredentialEnvelope, OAuthCredentialStore, OAuthSecret,
};
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture};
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
            } else if path == "/repos/team/repo/issues" {
                serde_json::json!([{
                    "number": 7, "state": "open", "title": "Signed-in issue",
                    "user": {"login": "author"},
                    "html_url": "https://github.com/team/repo/issues/7"
                }])
            } else if path == "/repos/team/repo/issues/7" {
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
        admit_provider_issue_repository(&profile(false), "team/allowed", &[allowed.clone()])
            .is_ok()
    );
    assert!(matches!(
        admit_provider_issue_repository(&profile(false), "team/other", &[allowed.clone()]),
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
fn cli_oauth_replacement_refuses_an_existing_gui_credential() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_app_sql_store(directory.path()).unwrap();
    store::put_provider_profile(&database, &profile(true)).unwrap();
    let refusal = refuse_oauth_replacement(&database, &profile(true)).unwrap_err();
    assert!(
        matches!(refusal, Error::ProviderAccountInUse { connection_id } if connection_id == CONNECTION_ID)
    );
    assert!(
        store::get_provider_profile(&database, CONNECTION_ID).unwrap().unwrap().oauth.is_some()
    );
}

#[test]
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
    let page = session.issues(repository.clone(), None).await.unwrap();
    assert_eq!(page.items.len(), 1);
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
