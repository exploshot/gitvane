use std::sync::Mutex;
use std::time::Duration;

use providers::transport::{HttpResponse, ResponseFuture};
use reqwest::{header::HeaderMap, StatusCode};
use serde_json::json;

use super::*;

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const ACCOUNT_ID: &str = "1";
const REPOSITORY_ID: &str = "42";
const REPOSITORY_PATH: &str = "team/repo";
const PULL_REQUEST_ID: &str = "7";
const HEAD_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

#[test]
fn incomplete_or_unsupported_sync_is_not_reported_as_a_successful_fact_refresh() {
    let summary = |status| PrSyncSummary::Synced {
        pages_walked: 1,
        status,
        provider_account_id: ACCOUNT_ID.to_owned(),
        team_membership: shared_types::PrTeamMembershipStatus::Refreshed { teams: 0 },
    };
    assert_eq!(
        PrFactRefreshOutcome::from_sync_summary(&summary(PrSyncStatus::Complete)),
        PrFactRefreshOutcome::Succeeded
    );
    for status in [PrSyncStatus::Partial, PrSyncStatus::Failed] {
        assert_eq!(
            PrFactRefreshOutcome::from_sync_summary(&summary(status)),
            PrFactRefreshOutcome::SyncFailed
        );
    }
    assert_eq!(
        PrFactRefreshOutcome::from_sync_summary(&PrSyncSummary::Unsupported),
        PrFactRefreshOutcome::SyncFailed
    );
}

struct ReconnectCredentials;

impl ApiCredentialStore for ReconnectCredentials {
    fn load(&self, _: &identity::AccountScope) -> Result<ApiToken, Error> {
        Err(invalid("credential disconnected"))
    }

    fn save(&self, _: &identity::AccountScope, _: &ApiToken) -> Result<(), Error> {
        Ok(())
    }

    fn disconnect(&self, _: &identity::AccountScope) -> Result<(), Error> {
        Ok(())
    }
}

struct RefreshTransport {
    paths: Mutex<Vec<String>>,
}

impl RefreshTransport {
    fn new() -> Arc<Self> {
        Arc::new(Self { paths: Mutex::new(Vec::new()) })
    }
}

impl HttpTransport for RefreshTransport {
    fn send(&self, request: reqwest::Request) -> ResponseFuture<'_> {
        let path = request.url().path().to_owned();
        self.paths.lock().unwrap().push(path.clone());
        Box::pin(async move {
            let body = match path.as_str() {
                "/user" => json!({ "id": 1, "login": "fixture-user" }),
                "/user/teams" => json!([]),
                "/repos/team/repo" => json!({
                    "id": 42,
                    "full_name": REPOSITORY_PATH,
                    "default_branch": "main",
                    "fork": false,
                    "html_url": "https://github.com/team/repo"
                }),
                "/graphql" => json!({ "data": { "repository": {
                    "databaseId": 42,
                    "pullRequests": {
                        "nodes": [{
                            "fullDatabaseId": 7,
                            "number": 7,
                            "title": "Fact refresh",
                            "state": "OPEN",
                            "headRefOid": HEAD_OID,
                            "baseRefOid": BASE_OID,
                            "author": { "login": "fixture-user" },
                            "reviewDecision": null,
                            "updatedAt": "2026-09-30T09:00:00Z",
                            "reviewRequests": { "nodes": [], "pageInfo": { "hasNextPage": false } },
                            "latestReviews": { "nodes": [], "pageInfo": { "hasNextPage": false } },
                            "assignees": { "nodes": [{ "login": "fixture-user" }], "pageInfo": { "hasNextPage": false } },
                            "statusCheckRollup": { "state": "FAILURE" },
                            "mergeable": "MERGEABLE",
                            "stackEntry": null,
                            "additions": 12,
                            "deletions": 3,
                            "labels": { "nodes": [], "pageInfo": { "hasNextPage": false } }
                        }],
                        "pageInfo": { "hasNextPage": false, "endCursor": null }
                    }
                } } }),
                _ => panic!("unexpected provider request: {path}"),
            };
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: serde_json::to_vec(&body).unwrap(),
            })
        })
    }
}

fn account() -> ProviderAccount {
    ProviderAccount {
        connection_id: CONNECTION_ID.to_owned(),
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::Cloud,
        account_id: ACCOUNT_ID.to_owned(),
        login: "fixture-user".to_owned(),
        api_origin: "https://api.github.com:443".to_owned(),
        web_origin: "https://github.com:443".to_owned(),
        server_version: None,
    }
}

fn request() -> ProviderConnectRequest {
    ProviderConnectRequest {
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::Cloud,
        api_origin: "https://api.github.com".to_owned(),
        web_origin: "https://github.com".to_owned(),
        token: "fixture-token".to_owned(),
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
    }
}

fn emitter() -> (FactRefreshEmitter, tokio::sync::mpsc::UnboundedReceiver<PrFactRefreshEvent>) {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let emit: FactRefreshEmitter = Arc::new(move |event| {
        sender.send(event).map_err(|_| invalid("fact refresh receiver closed"))
    });
    (emit, receiver)
}

fn fixture() -> (tempfile::TempDir, Arc<store::SqlStore>, Arc<store::SqlStore>) {
    let directory = tempfile::tempdir().unwrap();
    let profiles = Arc::new(store::open_app_sql_store(&directory.path().join("profiles")).unwrap());
    let sql = Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap());
    (directory, profiles, sql)
}

async fn pending_pull_request(
    directory: &tempfile::TempDir,
    sql: &store::SqlStore,
) -> store::RecordId {
    let scope = identity::AccountScope::new(
        identity::ProviderInstance::new(
            identity::ProviderKind::GitHub,
            identity::Deployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        ),
        identity::AccountId::new(ACCOUNT_ID).unwrap(),
    );
    let registration = account_registration(&scope, &account()).unwrap();
    let cache = sql
        .register_pull_request_cache(store::PullRequestCacheRegistration {
            provider_kind: registration.provider_kind,
            deployment: registration.deployment,
            host: registration.host,
            remote_account_id: registration.remote_account_id,
            credential_reference: registration.credential_reference,
            login: registration.login,
            remote_repository_id: REPOSITORY_ID.to_owned(),
            display_name: REPOSITORY_PATH.to_owned(),
            full_path: REPOSITORY_PATH.to_owned(),
        })
        .await
        .unwrap();
    let id = store::RecordId::generate().unwrap();
    rusqlite::Connection::open(directory.path().join("app").join("state.sqlite3"))
        .unwrap()
        .execute(
            "INSERT INTO pull_request (id, provider_repository_id, remote_pull_request_id, number, title, state, head_oid, fetched_at) VALUES (?1, ?2, ?3, 7, 'Fact refresh', 'open', ?4, 1700000000)",
            rusqlite::params![id.as_str(), cache.repository.id.as_str(), PULL_REQUEST_ID, HEAD_OID],
        )
        .unwrap();
    id
}

#[tokio::test]
async fn disconnected_upgrade_backfill_runs_after_reconnect_and_updates_cached_facts() {
    let (directory, profiles, sql) = fixture();
    store::put_provider_profile(
        &profiles,
        &ProviderProfile {
            account: account(),
            token_kind: ProviderTokenKind::PersonalAccess,
            proxy: None,
            trusted_root_pem: None,
            oauth: None,
        },
    )
    .unwrap();
    let pull_request_id = pending_pull_request(&directory, &sql).await;
    let service = Arc::new(
        ProviderService::with_credentials(
            profiles,
            Arc::clone(&sql),
            Arc::new(ReconnectCredentials),
        )
        .unwrap(),
    );
    let first_launch = service.restore().await.unwrap();
    assert_eq!(first_launch.accounts.len(), 0);
    assert_eq!(first_launch.unavailable.len(), 1);
    let pending = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert!(pending.targets.len() >= 1);
    assert_eq!(pending.targets.iter().filter(|target| target.needs_fact_refresh).count(), 1);

    let transport = RefreshTransport::new();
    let (emit, mut events) = emitter();
    let connected = connect_provider_with_transport(
        &service,
        request(),
        Arc::clone(&transport) as Arc<dyn HttpTransport>,
        emit,
    )
    .await
    .unwrap();
    let completion = tokio::time::timeout(EVENT_TIMEOUT, events.recv()).await.unwrap().unwrap();

    assert_eq!(completion.provider_account_id, connected.provider_account_id);
    assert_eq!(completion.outcome, PrFactRefreshOutcome::Succeeded);
    let paths = transport.paths.lock().unwrap();
    assert!(paths.len() >= 4);
    assert!(paths.iter().any(|path| path == "/graphql"));
    let connection =
        rusqlite::Connection::open(directory.path().join("app").join("state.sqlite3")).unwrap();
    let refreshed_at: Option<i64> = connection
        .query_row(
            "SELECT facts_refreshed_at FROM pull_request WHERE id = ?1",
            [pull_request_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(refreshed_at.is_some());
}

#[tokio::test]
async fn target_listing_failure_emits_a_typed_completion_for_the_account() {
    let (directory, profiles, sql) = fixture();
    let service = Arc::new(
        ProviderService::deferred_with_credentials(
            profiles,
            Arc::clone(&sql),
            Arc::new(ReconnectCredentials),
        )
        .unwrap(),
    );
    let transport = RefreshTransport::new();
    let connected = service.connect_with_transport(request(), transport).await.unwrap();
    rusqlite::Connection::open(directory.path().join("app").join("state.sqlite3"))
        .unwrap()
        .execute("DROP TABLE provider_repository", [])
        .unwrap();
    let (emit, mut events) = emitter();

    service.enqueue_fact_refresh_for_account(connected.provider_account_id.clone(), emit).await;
    let completion = tokio::time::timeout(EVENT_TIMEOUT, events.recv()).await.unwrap().unwrap();

    assert_eq!(completion.provider_account_id, connected.provider_account_id);
    assert_eq!(completion.outcome, PrFactRefreshOutcome::TargetListingFailed);
}
