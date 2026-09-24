use shared_types::pull_request_inbox::ConditionalValidatorRecord;

use providers::github::GithubAdapter;
use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::{ResponseFuture, TransportFault};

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

    let connection = service.connection(CONNECTION_ID).await.unwrap();

    let validators = seeded(&connection);
    let expected_validators = 1;
    assert_eq!(validators.len(), expected_validators);
    assert_eq!(validators[0].etag(), Some(QUOTED_ETAG));

    fixture
        .sql
        .upsert_conditional_validator(record(LATE_KEY, SECOND_ETAG, NEWER_STORED_AT))
        .await
        .unwrap();
    let again = service.connection(CONNECTION_ID).await.unwrap();
    assert_eq!(seeded(&again).len(), expected_validators);
}
