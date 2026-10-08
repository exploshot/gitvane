use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use gitvane_core::provider_adapter::Adapter;
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::identity;
use providers::contract::time::{SleepFuture, Sleeper, SystemClock};
use providers::github::GithubAdapter;
use providers::oauth::attempt::{
    BrowserOpener, ConnectFuture, SignInCompletion, SignInRegistry, SignInSink,
};
use providers::oauth::secret::OAuthCredentialEnvelope;
use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::{
    ApiClient, HttpResponse, ResponseFuture, TransportFault, origin::InstanceOrigin,
};
use reqwest::{StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_types::provider::{ProviderScopeProfile, ProviderSignInState};
use shared_types::pull_request_inbox::ConditionalValidatorRecord;

use super::*;

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const NOTIFICATIONS_KEY: &str = "https://api.github.com/notifications";
const SEARCH_KEY: &str = "https://api.github.com/search/issues";
const LATE_KEY: &str = "https://api.github.com/user";
const QUOTED_ETAG: &str = "\"inbox-etag\"";
const SECOND_ETAG: &str = "\"search-etag\"";
const UNQUOTED_ETAG: &str = "inbox-etag";
const OLDER_STORED_AT: i64 = 1_700_000_000;
const NEWER_STORED_AT: i64 = 1_700_000_100;
const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const DEVICE_CODE: &str = "fixture-device-code-never-live";
const USER_CODE: &str = "ABCD-1234";
const DEVICE_VERIFICATION_URL: &str = "https://github.com/login/device";
const MAX_STATUS_POLLS: usize = 500;
const STATUS_POLL_DELAY: Duration = Duration::from_millis(10);
const EXPECTED_PROVIDER_REQUESTS: usize = 2;
const EXPECTED_SIGN_IN_REQUESTS: usize = 2;
const EXPECTED_VALIDATORS: usize = 1;

struct Credentials;

impl ApiCredentialStore for Credentials {
    fn load(&self, _: &identity::AccountScope) -> Result<ApiToken, Error> {
        ApiToken::new(FIXTURE_TOKEN)
    }
    fn save(&self, _: &identity::AccountScope, _: &ApiToken) -> Result<(), Error> {
        Ok(())
    }
    fn disconnect(&self, _: &identity::AccountScope) -> Result<(), Error> {
        Ok(())
    }
}

struct RefusingTransport;

impl HttpTransport for RefusingTransport {
    fn send(&self, _: reqwest::Request) -> ResponseFuture<'_> {
        Box::pin(async { Err(TransportFault::new(ConnectionFailure::Trust)) })
    }
}

struct ScriptedTransport {
    replies: Mutex<VecDeque<Value>>,
    requests: Mutex<Vec<String>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<Value>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn assert_requests(&self, expected: usize) {
        let requests = self.requests.lock().unwrap();
        assert_eq!(requests.len(), expected);
        assert!(requests.iter().all(|url| url.starts_with("https://")));
        assert!(self.replies.lock().unwrap().is_empty());
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: reqwest::Request) -> ResponseFuture<'_> {
        self.requests.lock().unwrap().push(request.url().to_string());
        Box::pin(async move {
            let value = self.replies.lock().unwrap().pop_front().unwrap();
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: serde_json::to_vec(&value).unwrap(),
            })
        })
    }
}

struct OAuthCredentials(Mutex<Vec<OAuthCredentialEnvelope>>);

impl OAuthCredentialStore for OAuthCredentials {
    fn load(&self, _: &identity::AccountScope) -> Result<OAuthCredentialEnvelope, Error> {
        panic!("OAuth credential load is unexpected")
    }

    fn save(
        &self,
        _: &identity::AccountScope,
        envelope: &OAuthCredentialEnvelope,
    ) -> Result<(), Error> {
        self.0.lock().unwrap().push(envelope.clone());
        Ok(())
    }

    fn disconnect(&self, _: &identity::AccountScope) -> Result<(), Error> {
        Ok(())
    }
}

struct IgnoredBrowser;

impl BrowserOpener for IgnoredBrowser {
    fn open(&self, _: &str) -> Result<providers::oauth::attempt::BrowserExit, Error> {
        Ok(Box::pin(std::future::ready(Ok(()))))
    }
}

struct ImmediatePollSleeper;

impl Sleeper for ImmediatePollSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        Box::pin(async move {
            if duration.as_secs() >= providers::oauth::attempt::MAX_ATTEMPT_LIFETIME_SECONDS {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(STATUS_POLL_DELAY).await;
        })
    }
}

struct ConnectingSink {
    service: Arc<ProviderService>,
    transport: Arc<dyn HttpTransport>,
}

impl SignInSink for ConnectingSink {
    fn connect(&self, completion: SignInCompletion) -> ConnectFuture<'_> {
        Box::pin(async move {
            self.service.connect_oauth_with_transport(completion, Arc::clone(&self.transport)).await
        })
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    database: Arc<store::SqlStore>,
    sql: Arc<store::SqlStore>,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let database =
        Arc::new(store::open_app_sql_store(&directory.path().join("profiles-app")).unwrap());
    let sql = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    Fixture { _directory: directory, database, sql }
}

fn service(fixture: &Fixture) -> ProviderService {
    ProviderService::deferred_with_credentials(
        Arc::clone(&fixture.database),
        Arc::clone(&fixture.sql),
        Arc::new(Credentials),
    )
    .unwrap()
}

fn account() -> ProviderAccount {
    ProviderAccount {
        connection_id: CONNECTION_ID.to_owned(),
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::Cloud,
        account_id: "1".to_owned(),
        login: "fixture-user".to_owned(),
        api_origin: "https://api.github.com:443".to_owned(),
        web_origin: "https://github.com:443".to_owned(),
        server_version: None,
    }
}

fn profile() -> ProviderProfile {
    ProviderProfile {
        account: account(),
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

fn github_scope() -> identity::AccountScope {
    identity::AccountScope::new(
        identity::ProviderInstance::new(
            identity::ProviderKind::GitHub,
            identity::Deployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        ),
        identity::AccountId::new("1").unwrap(),
    )
}

fn fixture_connection() -> Arc<Connection> {
    let scope = github_scope();
    assert_eq!(scope.id(), CONNECTION_ID);
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(scope.instance().kind()),
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    let client = ApiClient::new(credential, Arc::new(RefusingTransport)).unwrap();
    let adapter = Adapter::GitHub(GithubAdapter::new(client).unwrap());
    Arc::new(Connection::new(account(), adapter, true))
}

fn record(request_key: &str, etag: &str, stored_at: i64) -> ConditionalValidatorRecord {
    ConditionalValidatorRecord::new(
        CONNECTION_ID.to_owned(),
        request_key.to_owned(),
        Some(etag.to_owned()),
        None,
        stored_at,
    )
    .unwrap()
}

fn seeded(connection: &Connection) -> Vec<ConditionalValidatorRecord> {
    match &connection.adapter {
        Adapter::GitHub(adapter) => adapter.conditional_validators().unwrap(),
        Adapter::GitLab(adapter) => adapter.conditional_validators().unwrap(),
    }
}

fn connect_request() -> ProviderConnectRequest {
    ProviderConnectRequest {
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::Cloud,
        api_origin: "https://api.github.com".to_owned(),
        web_origin: "https://github.com".to_owned(),
        token: FIXTURE_TOKEN.to_owned(),
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
    }
}

fn user_transport() -> Arc<ScriptedTransport> {
    ScriptedTransport::new(vec![
        json!({ "id": 1, "login": "fixture-user" }),
        json!({ "id": 1, "login": "fixture-user" }),
    ])
}

async fn oauth_attempt(
    service: Arc<ProviderService>,
    provider_transport: Arc<ScriptedTransport>,
) -> (ProviderSignInState, Arc<ScriptedTransport>) {
    let sign_in_transport = ScriptedTransport::new(vec![
        json!({
            "device_code": DEVICE_CODE,
            "user_code": USER_CODE,
            "verification_uri": DEVICE_VERIFICATION_URL,
            "expires_in": providers::oauth::attempt::MAX_ATTEMPT_LIFETIME_SECONDS,
            "interval": providers::oauth::device::MIN_POLL_INTERVAL_SECONDS
        }),
        json!({ "access_token": FIXTURE_TOKEN, "scope": "repo,read:user,read:org" }),
    ]);
    let registry = Arc::new(SignInRegistry::new(
        Arc::clone(&sign_in_transport) as Arc<dyn HttpTransport>,
        Arc::new(IgnoredBrowser),
        Arc::new(ImmediatePollSleeper),
        Arc::new(SystemClock),
        Arc::new(ConnectingSink {
            service,
            transport: provider_transport as Arc<dyn HttpTransport>,
        }),
    ));
    let started =
        registry.begin(identity::ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    for _ in 0..MAX_STATUS_POLLS {
        let status = registry.status(&started.attempt_id).await.unwrap();
        if matches!(status.state, ProviderSignInState::Connected | ProviderSignInState::Failed) {
            return (status.state, sign_in_transport);
        }
        tokio::time::sleep(STATUS_POLL_DELAY).await;
    }
    panic!("OAuth sign-in did not settle")
}

#[tokio::test]
async fn connect_loads_saved_validators_before_publishing_a_pat_account() {
    let fixture = fixture();
    fixture
        .sql
        .upsert_conditional_validator(record(NOTIFICATIONS_KEY, QUOTED_ETAG, OLDER_STORED_AT))
        .await
        .unwrap();
    let service = service(&fixture);
    let transport = user_transport();

    let view = service
        .connect_with_transport(connect_request(), Arc::clone(&transport) as Arc<dyn HttpTransport>)
        .await
        .unwrap();

    assert_eq!(view.connection_id, CONNECTION_ID);
    let connection = service.state.lock().await.connections.get(CONNECTION_ID).cloned().unwrap();
    let validators = seeded(&connection);
    assert_eq!(validators.len(), EXPECTED_VALIDATORS);
    assert_eq!(validators[0].etag(), Some(QUOTED_ETAG));
    transport.assert_requests(EXPECTED_PROVIDER_REQUESTS);
}

#[tokio::test]
async fn connect_refuses_a_pat_account_with_invalid_saved_validators() {
    let fixture = fixture();
    fixture
        .sql
        .upsert_conditional_validator(record(NOTIFICATIONS_KEY, UNQUOTED_ETAG, OLDER_STORED_AT))
        .await
        .unwrap();
    let service = service(&fixture);
    let transport = user_transport();

    let result = service
        .connect_with_transport(connect_request(), Arc::clone(&transport) as Arc<dyn HttpTransport>)
        .await;

    assert!(matches!(result, Err(Error::Validation { .. })));
    assert!(!service.state.lock().await.connections.contains_key(CONNECTION_ID));
    assert!(store::get_provider_profile(&fixture.database, CONNECTION_ID).unwrap().is_none());
    transport.assert_requests(EXPECTED_PROVIDER_REQUESTS);
}

#[tokio::test]
async fn connect_oauth_loads_saved_validators_before_publishing_the_account() {
    let fixture = fixture();
    fixture
        .sql
        .upsert_conditional_validator(record(NOTIFICATIONS_KEY, QUOTED_ETAG, OLDER_STORED_AT))
        .await
        .unwrap();
    let credentials = Arc::new(OAuthCredentials(Mutex::new(Vec::new())));
    let service = Arc::new(
        ProviderService::with_stores(
            Arc::clone(&fixture.database),
            Arc::clone(&fixture.sql),
            Arc::new(Credentials),
            Arc::clone(&credentials) as Arc<dyn OAuthCredentialStore>,
        )
        .unwrap(),
    );
    let transport = user_transport();

    let (state, sign_in_transport) =
        oauth_attempt(Arc::clone(&service), Arc::clone(&transport)).await;

    assert_eq!(state, ProviderSignInState::Connected);
    let connection = service.state.lock().await.connections.get(CONNECTION_ID).cloned().unwrap();
    let validators = seeded(&connection);
    assert_eq!(validators.len(), EXPECTED_VALIDATORS);
    assert_eq!(validators[0].etag(), Some(QUOTED_ETAG));
    assert_eq!(credentials.0.lock().unwrap().len(), EXPECTED_VALIDATORS);
    transport.assert_requests(EXPECTED_PROVIDER_REQUESTS);
    sign_in_transport.assert_requests(EXPECTED_SIGN_IN_REQUESTS);
}

#[tokio::test]
async fn connect_oauth_refuses_invalid_saved_validators_before_saving() {
    let fixture = fixture();
    fixture
        .sql
        .upsert_conditional_validator(record(NOTIFICATIONS_KEY, UNQUOTED_ETAG, OLDER_STORED_AT))
        .await
        .unwrap();
    let credentials = Arc::new(OAuthCredentials(Mutex::new(Vec::new())));
    let service = Arc::new(
        ProviderService::with_stores(
            Arc::clone(&fixture.database),
            Arc::clone(&fixture.sql),
            Arc::new(Credentials),
            Arc::clone(&credentials) as Arc<dyn OAuthCredentialStore>,
        )
        .unwrap(),
    );
    let transport = user_transport();

    let (state, sign_in_transport) =
        oauth_attempt(Arc::clone(&service), Arc::clone(&transport)).await;

    assert_eq!(state, ProviderSignInState::Failed);
    assert!(!service.state.lock().await.connections.contains_key(CONNECTION_ID));
    assert!(credentials.0.lock().unwrap().is_empty());
    assert!(store::get_provider_profile(&fixture.database, CONNECTION_ID).unwrap().is_none());
    transport.assert_requests(EXPECTED_PROVIDER_REQUESTS);
    sign_in_transport.assert_requests(EXPECTED_SIGN_IN_REQUESTS);
}

#[tokio::test]
async fn restore_loads_the_persisted_validators_of_each_restored_account() {
    let fixture = fixture();
    store::put_provider_profile(&fixture.database, &profile()).unwrap();
    fixture
        .sql
        .upsert_conditional_validator(record(SEARCH_KEY, SECOND_ETAG, NEWER_STORED_AT))
        .await
        .unwrap();
    fixture
        .sql
        .upsert_conditional_validator(record(NOTIFICATIONS_KEY, QUOTED_ETAG, OLDER_STORED_AT))
        .await
        .unwrap();
    let service = service(&fixture);

    let listing = service.restore().await.unwrap();

    let expected_accounts = 1;
    assert_eq!(listing.accounts.len(), expected_accounts);
    assert!(listing.unavailable.is_empty());
    let connection = service.state.lock().await.connections.get(CONNECTION_ID).cloned().unwrap();
    let validators = seeded(&connection);
    let expected_validators = 2;
    assert_eq!(validators.len(), expected_validators);
    assert_eq!(validators[0].request_key(), NOTIFICATIONS_KEY);
    assert_eq!(validators[0].etag(), Some(QUOTED_ETAG));
    assert_eq!(validators[1].request_key(), SEARCH_KEY);
    assert_eq!(validators[1].stored_at(), NEWER_STORED_AT);
}

#[tokio::test]
async fn restore_marks_an_account_unavailable_when_its_persisted_validators_are_rejected() {
    let fixture = fixture();
    store::put_provider_profile(&fixture.database, &profile()).unwrap();
    fixture
        .sql
        .upsert_conditional_validator(record(NOTIFICATIONS_KEY, UNQUOTED_ETAG, OLDER_STORED_AT))
        .await
        .unwrap();
    let service = service(&fixture);

    let listing = service.restore().await.unwrap();

    assert!(listing.accounts.is_empty());
    let expected_unavailable = 1;
    assert_eq!(listing.unavailable.len(), expected_unavailable);
    assert_eq!(listing.unavailable[0].connection_id, CONNECTION_ID);
    assert!(listing.unavailable[0].can_disconnect);
    assert!(!service.state.lock().await.connections.contains_key(CONNECTION_ID));
}

#[tokio::test]
async fn connection_loads_persisted_validators_once_for_an_unseeded_account() {
    let fixture = fixture();
    fixture
        .sql
        .upsert_conditional_validator(record(NOTIFICATIONS_KEY, QUOTED_ETAG, OLDER_STORED_AT))
        .await
        .unwrap();
    let service = service(&fixture);
    let installed = fixture_connection();
    assert!(seeded(&installed).is_empty());
    service.state.lock().await.connections.insert(CONNECTION_ID.to_owned(), installed);

    let connection = (*service).connection(CONNECTION_ID).await.unwrap();

    let validators = seeded(&connection);
    let expected_validators = 1;
    assert_eq!(validators.len(), expected_validators);
    assert_eq!(validators[0].etag(), Some(QUOTED_ETAG));

    fixture
        .sql
        .upsert_conditional_validator(record(LATE_KEY, SECOND_ETAG, NEWER_STORED_AT))
        .await
        .unwrap();
    let again = (*service).connection(CONNECTION_ID).await.unwrap();
    assert_eq!(seeded(&again).len(), expected_validators);
}
