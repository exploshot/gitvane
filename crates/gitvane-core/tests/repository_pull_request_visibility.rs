use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_service::ProviderService;
use gitvane_core::repository_pull_requests::{
    NotLinkedReason, RepositoryPullRequests, candidate_not_visible, load_repository_pull_requests,
    stored_repository_pull_requests,
};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::{OAuthCredentialEnvelope, OAuthCredentialStore};
use providers::transport::backoff::RetryStop;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, SpendCaller};
use reqwest::Request;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use store::{
    CommitOid, CredentialReference, ProviderAccountRecord, ProviderHost, PullRequestFacts,
    PullRequestRecord, PullRequestState, RecordId, StoredDeployment, StoredProviderKind,
};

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
const SERVER_ERROR: u16 = 500;
const STORED_READ_LIMIT: Duration = Duration::from_secs(5);
const PULL_REQUEST_TITLE: &str = "Keep the widgets";
const HEAD_OID: &str = "0123456789012345678901234567890123456789";

struct Provider {
    answer: StatusCode,
    repository_calls: AtomicUsize,
    hanging: AtomicBool,
}

impl Provider {
    fn answering(answer: StatusCode) -> Arc<Self> {
        Arc::new(Self {
            answer,
            repository_calls: AtomicUsize::new(0),
            hanging: AtomicBool::new(false),
        })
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
        if self.hanging.load(Ordering::SeqCst) {
            return Box::pin(std::future::pending());
        }
        let result = if path == USER_PATH {
            Ok(Self::json(StatusCode::OK, &json!({ "id": VIEWER_ID, "login": LOGIN })))
        } else if path == REPOSITORY_PATH {
            self.repository_calls.fetch_add(1, Ordering::SeqCst);
            let body = if self.answer.is_success() {
                json!({
                    "id": REPOSITORY_ID,
                    "full_name": FULL_PATH,
                    "default_branch": "main",
                    "fork": false,
                    "html_url": format!("{WEB_ORIGIN}/{FULL_PATH}"),
                })
            } else {
                json!({ "message": "refused" })
            };
            Ok(Self::json(self.answer, &body))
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
    let output = test_support::isolated_git_command(directory).args(args).output().expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

struct Fixture {
    _data: tempfile::TempDir,
    repository: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    credentials: Arc<MemoryCredentials>,
    provider: Arc<ProviderService>,
    transport: Arc<Provider>,
    environment: ProviderEnvironment,
}

fn service(
    store: &Arc<store::SqlStore>,
    credentials: &Arc<MemoryCredentials>,
    transport: &Arc<Provider>,
) -> Arc<ProviderService> {
    Arc::new(
        ProviderService::with_dependencies(
            Arc::clone(store),
            Arc::clone(store),
            Arc::clone(credentials) as Arc<dyn ApiCredentialStore>,
            Arc::new(NoOAuthCredentials),
            Arc::new(Factory(Arc::clone(transport))),
            SpendCaller::ManualRefresh,
        )
        .expect("provider"),
    )
}

fn fixture(answer: StatusCode) -> Fixture {
    let data = tempfile::tempdir().expect("data");
    let repository = tempfile::tempdir().expect("repository");
    git(repository.path(), &["init", "--quiet"]);
    git(repository.path(), &["remote", "add", "origin", REMOTE_URL]);
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("store"));
    let transport = Provider::answering(answer);
    let credentials = Arc::new(MemoryCredentials::default());
    let provider = service(&store, &credentials, &transport);
    let environment = ProviderEnvironment::with_provider(Arc::clone(&store), Arc::clone(&provider));
    Fixture { _data: data, repository, store, credentials, provider, transport, environment }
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
                token: TOKEN.to_owned().into(),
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
    let fixture = fixture(StatusCode::from_u16(status).expect("status"));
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

async fn failed_with(answer: StatusCode) -> Error {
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
async fn a_stored_list_is_shown_while_the_provider_never_answers() {
    let fixture = fixture(StatusCode::OK);
    let account = sign_in(&fixture).await;
    let path = fixture.repository.path().to_path_buf();
    load_repository_pull_requests(&fixture.environment, path.clone(), None)
        .await
        .expect("online load");
    let stored = fixture
        .store
        .find_provider_repository_by_full_path(account, FULL_PATH.to_owned())
        .await
        .expect("cache lookup")
        .expect("cached repository");
    fixture
        .store
        .upsert_pull_request(PullRequestRecord {
            id: RecordId::generate().expect("pull request id"),
            provider_repository_id: stored.id,
            remote_pull_request_id: "7".to_owned(),
            number: 7,
            title: PULL_REQUEST_TITLE.to_owned(),
            state: PullRequestState::Open,
            head_oid: CommitOid::parse(HEAD_OID).expect("head"),
            fetched_at: 1,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: PullRequestFacts::default(),
            display: Default::default(),
        })
        .await
        .expect("stored pull request");

    fixture.transport.hanging.store(true, Ordering::SeqCst);
    let restarted = service(&fixture.store, &fixture.credentials, &fixture.transport);
    restarted.restore().await.expect("restore");
    let environment =
        ProviderEnvironment::with_provider(Arc::clone(&fixture.store), Arc::clone(&restarted));
    let read = || stored_repository_pull_requests(&environment, path.clone(), None);
    let loaded = tokio::time::timeout(STORED_READ_LIMIT, read())
        .await
        .expect("the stored list waits for no provider")
        .expect("stored list");

    let Some(RepositoryPullRequests::Linked(linked)) = loaded else {
        panic!("the repository stays linked: {loaded:?}");
    };
    assert_eq!(linked.page.items.len(), 1);
    assert_eq!(linked.page.items[0].title, PULL_REQUEST_TITLE);

    restarted.disconnect(&linked.repository.connection_id).await.expect("disconnect");
    assert!(read().await.expect("disconnected read").is_none());
}

#[tokio::test]
async fn a_forbidden_candidate_is_not_visible_and_caches_nothing() {
    refused_with(FORBIDDEN).await;
}

async fn assert_retries_exhaust_for(status: u16) {
    let error = failed_with(StatusCode::from_u16(status).expect("status")).await;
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
async fn an_account_outside_the_session_is_not_asked_about_the_candidate() {
    let fixture = fixture(StatusCode::OK);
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
