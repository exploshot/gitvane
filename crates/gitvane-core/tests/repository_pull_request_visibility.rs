use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_service::ProviderService;
use gitvane_core::repository_pull_requests::{
    NotLinkedReason, RepositoryPullRequests, RepositorySource, candidate_not_visible,
    load_repository_pull_requests,
};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::{OAuthCredentialEnvelope, OAuthCredentialStore};
use providers::transport::backoff::RetryStop;
use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::{
    HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportFault,
};
use reqwest::Request;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, RecordId, StoredDeployment,
    StoredProviderKind,
};

const NULL_DEVICE: &str = "/dev/null";
const REMOTE_ENDPOINT: &str = "remote://host/srv/widgets";
const REMOTE_NAME: &str = "origin";
const REMOTE_URL: &str = "https://github.com/octo/widgets.git";
const API_ORIGIN: &str = "https://api.github.com";
const WEB_ORIGIN: &str = "https://github.com";
const CANONICAL_WEB_ORIGIN: &str = "https://github.com:443";
const REPOSITORY_PATH: &str = "/repos/octo/widgets";
const USER_PATH: &str = "/user";
const FULL_PATH: &str = "octo/widgets";
const REPOSITORY_ID: u64 = 42;
const VIEWER_ID: u64 = 1;
const LOGIN: &str = "octo";
const TOKEN: &str = "visibility-token";
const FORBIDDEN: u16 = 403;
const NOT_FOUND: u16 = 404;
const SERVER_ERROR: u16 = 500;
const BAD_GATEWAY: u16 = 502;

enum RepositoryAnswer {
    Status(StatusCode),
    TransportFault,
}

struct Provider {
    answer: Mutex<RepositoryAnswer>,
    repository_calls: AtomicUsize,
}

impl Provider {
    fn answering(answer: RepositoryAnswer) -> Arc<Self> {
        Arc::new(Self { answer: Mutex::new(answer), repository_calls: AtomicUsize::new(0) })
    }

    fn json(status: StatusCode, body: &Value) -> HttpResponse {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        HttpResponse { status, headers, body: body.to_string().into_bytes() }
    }
}

impl HttpTransport for Provider {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let path = request.url().path().to_owned();
        let result = if path == USER_PATH {
            Ok(Self::json(StatusCode::OK, &json!({ "id": VIEWER_ID, "login": LOGIN })))
        } else if path == REPOSITORY_PATH {
            self.repository_calls.fetch_add(1, Ordering::SeqCst);
            match &*self.answer.lock().expect("answer") {
                RepositoryAnswer::Status(status) if status.is_success() => Ok(Self::json(
                    *status,
                    &json!({
                        "id": REPOSITORY_ID,
                        "full_name": FULL_PATH,
                        "default_branch": "main",
                        "fork": false,
                        "html_url": format!("{WEB_ORIGIN}/{FULL_PATH}"),
                    }),
                )),
                RepositoryAnswer::Status(status) => {
                    Ok(Self::json(*status, &json!({ "message": "refused" })))
                }
                RepositoryAnswer::TransportFault => {
                    Err(TransportFault::new(ConnectionFailure::Dns))
                }
            }
        } else {
            Ok(Self::json(StatusCode::NOT_FOUND, &json!({ "message": "Not Found" })))
        };
        Box::pin(async move { result })
    }
}

struct Factory(Arc<Provider>);

impl ProviderTransportFactory for Factory {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::clone(&self.0) as Arc<dyn HttpTransport>)
    }
}

#[derive(Default)]
struct MemoryCredentials(Mutex<HashMap<String, String>>);

impl ApiCredentialStore for MemoryCredentials {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken> {
        let stored = self.0.lock().expect("credentials").get(&scope.id()).cloned();
        stored
            .map(|token| ApiToken::new(&token))
            .transpose()?
            .ok_or_else(|| Error::MissingCredential { host: scope.id(), username: None })
    }

    fn save(&self, scope: &AccountScope, _: &ApiToken) -> Result<()> {
        self.0.lock().expect("credentials").insert(scope.id(), TOKEN.to_owned());
        Ok(())
    }

    fn disconnect(&self, scope: &AccountScope) -> Result<()> {
        self.0.lock().expect("credentials").remove(&scope.id());
        Ok(())
    }
}

struct NoOAuthCredentials;

impl OAuthCredentialStore for NoOAuthCredentials {
    fn load(&self, scope: &AccountScope) -> Result<OAuthCredentialEnvelope> {
        Err(Error::MissingCredential { host: scope.id(), username: None })
    }

    fn save(&self, _: &AccountScope, _: &OAuthCredentialEnvelope) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

fn git(directory: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
        .current_dir(directory)
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

struct Fixture {
    _data: tempfile::TempDir,
    repository: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    provider: Arc<ProviderService>,
    transport: Arc<Provider>,
    environment: ProviderEnvironment,
}

fn fixture(answer: RepositoryAnswer) -> Fixture {
    let data = tempfile::tempdir().expect("data");
    let repository = tempfile::tempdir().expect("repository");
    git(repository.path(), &["init", "--quiet"]);
    git(repository.path(), &["remote", "add", "origin", REMOTE_URL]);
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("store"));
    let transport = Provider::answering(answer);
    let provider = Arc::new(
        ProviderService::with_dependencies(
            Arc::clone(&store),
            Arc::clone(&store),
            Arc::new(MemoryCredentials::default()),
            Arc::new(NoOAuthCredentials),
            Arc::new(Factory(Arc::clone(&transport))),
            SpendCaller::ManualRefresh,
        )
        .expect("provider"),
    );
    let environment = ProviderEnvironment::with_provider(Arc::clone(&store), Arc::clone(&provider));
    Fixture { _data: data, repository, store, provider, transport, environment }
}

async fn sign_in(fixture: &Fixture) -> RecordId {
    let account = fixture
        .provider
        .connect_with_transport(
            ProviderConnectRequest {
                kind: ProviderKind::GitHub,
                deployment: ProviderDeployment::Cloud,
                api_origin: API_ORIGIN.to_owned(),
                web_origin: WEB_ORIGIN.to_owned(),
                token: TOKEN.to_owned(),
                token_kind: ProviderTokenKind::PersonalAccess,
                proxy: None,
                trusted_root_pem: None,
            },
            Arc::clone(&fixture.transport) as Arc<dyn HttpTransport>,
        )
        .await
        .expect("connect");
    let listing = fixture.provider.accounts().await.expect("accounts");
    let view = listing
        .accounts
        .iter()
        .find(|view| view.connection_id == account.connection_id)
        .expect("connected account");
    RecordId::parse(&view.provider_account_id).expect("account id")
}

async fn cached_count(fixture: &Fixture, account: &RecordId) -> usize {
    fixture
        .store
        .find_provider_repositories_by_accounts_and_full_path(
            vec![account.clone()],
            FULL_PATH.to_owned(),
        )
        .await
        .expect("cache lookup")
        .len()
}

async fn refused_with(status: u16) {
    let fixture = fixture(RepositoryAnswer::Status(StatusCode::from_u16(status).expect("status")));
    let account = sign_in(&fixture).await;

    let loaded = load_repository_pull_requests(
        &fixture.environment,
        fixture.repository.path().to_path_buf(),
        None,
    )
    .await
    .expect("not visible is not an error");

    assert!(matches!(
        loaded,
        RepositoryPullRequests::NotLinked(NotLinkedReason::UnverifiedCandidate)
    ));
    assert!(fixture.transport.repository_calls.load(Ordering::SeqCst) >= 1);
    assert_eq!(cached_count(&fixture, &account).await, 0);
}

async fn failed_with(answer: RepositoryAnswer) -> Error {
    let fixture = fixture(answer);
    let account = sign_in(&fixture).await;

    let error = load_repository_pull_requests(
        &fixture.environment,
        fixture.repository.path().to_path_buf(),
        None,
    )
    .await
    .expect_err("a provider failure propagates");

    assert!(!candidate_not_visible(&error));
    assert_eq!(cached_count(&fixture, &account).await, 0);
    error
}

#[tokio::test]
async fn a_forbidden_candidate_is_not_visible_and_caches_nothing() {
    refused_with(FORBIDDEN).await;
}

#[tokio::test]
async fn a_missing_candidate_is_not_visible_and_caches_nothing() {
    refused_with(NOT_FOUND).await;
}

#[test]
fn a_permission_denied_result_classifies_as_not_visible() {
    let denied = Error::ProviderPermissionDenied { provider: LOGIN.to_owned() };
    assert!(candidate_not_visible(&denied));
}

async fn assert_retries_exhaust_for(status: u16) {
    let error =
        failed_with(RepositoryAnswer::Status(StatusCode::from_u16(status).expect("status"))).await;
    assert!(
        matches!(&error, Error::Provider { detail, .. }
            if detail.contains(RetryStop::AttemptsExhausted.detail())),
        "{error:?}"
    );
}

#[tokio::test]
async fn an_internal_server_error_propagates_for_the_message_centre() {
    assert_retries_exhaust_for(SERVER_ERROR).await;
}

#[tokio::test]
async fn a_bad_gateway_propagates_for_the_message_centre() {
    assert_retries_exhaust_for(BAD_GATEWAY).await;
}

#[tokio::test]
async fn a_transport_error_propagates_for_the_message_centre() {
    failed_with(RepositoryAnswer::TransportFault).await;
}

#[tokio::test]
async fn an_account_outside_the_session_is_not_asked_about_the_candidate() {
    let fixture = fixture(RepositoryAnswer::Status(StatusCode::OK));
    let account = ProviderAccountRecord {
        id: RecordId::generate().expect("account id"),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse("github.com").expect("host"),
        origin: CANONICAL_WEB_ORIGIN.to_owned(),
        remote_account_id: VIEWER_ID.to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/octo")
            .expect("credential"),
        login: Some(LOGIN.to_owned()),
    };
    let account_id = account.id.clone();
    fixture.store.upsert_provider_account(account).await.expect("account stored");

    let loaded = load_repository_pull_requests(
        &fixture.environment,
        fixture.repository.path().to_path_buf(),
        None,
    )
    .await
    .expect("load");

    assert!(matches!(loaded, RepositoryPullRequests::NotLinked(NotLinkedReason::SignInRequired)));
    assert_eq!(fixture.transport.repository_calls.load(Ordering::SeqCst), 0);
    assert_eq!(cached_count(&fixture, &account_id).await, 0);
}

#[tokio::test]
async fn a_remote_endpoint_resolves_its_provider_repository_from_the_daemon_remotes() {
    let fixture = fixture(RepositoryAnswer::Status(StatusCode::NOT_FOUND));
    sign_in(&fixture).await;

    let loaded = load_repository_pull_requests(
        &fixture.environment,
        RepositorySource::Remote {
            endpoint: REMOTE_ENDPOINT.into(),
            remotes: vec![shared_types::RemoteEntry {
                name: REMOTE_NAME.to_owned(),
                sanitized_url: REMOTE_URL.to_owned(),
            }],
        },
        None,
    )
    .await
    .expect("load");

    assert!(matches!(
        loaded,
        RepositoryPullRequests::NotLinked(NotLinkedReason::UnverifiedCandidate)
    ));
    assert!(fixture.transport.repository_calls.load(Ordering::SeqCst) >= 1);
}
