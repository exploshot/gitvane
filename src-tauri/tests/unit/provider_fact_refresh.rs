use std::sync::Mutex;
use std::time::Duration;

use gitvane_core::provider_adapter::account_registration;
use providers::contract::auth::ApiToken;
use providers::contract::identity;
use providers::transport::{HttpResponse, ResponseFuture, origin::InstanceOrigin};
use reqwest::{StatusCode, header::HeaderMap};
use serde_json::json;

use super::*;

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const ACCOUNT_ID: &str = "1";
const REPOSITORY_ID: &str = "42";
const REPOSITORY_PATH: &str = "team/repo";
const PULL_REQUEST_ID: &str = "7";
const PULL_REQUEST_NUMBER: i32 = 7;
const HEAD_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CACHED_AT: i64 = 1_700_000_000;
const CACHED_TITLE: &str = "Fact refresh";
const EVENT_TIMEOUT: Duration = Duration::from_secs(5);
const INBOX_GRAPHQL_QUERY_NAME: &str = "PullRequestInboxPage";
const GRAPHQL_PATH: &str = "/graphql";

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
        let inbox_query = path == GRAPHQL_PATH
            && serde_json::from_slice::<serde_json::Value>(
                request.body().unwrap().as_bytes().unwrap(),
            )
            .unwrap()["query"]
                .as_str()
                .unwrap()
                .contains(INBOX_GRAPHQL_QUERY_NAME);
        Box::pin(async move {
            let body = match path.as_str() {
                "/user" => json!({ "id": 1, "login": "fixture-user" }),
                "/user/teams" => json!([]),
                "/notifications" => json!([]),
                "/repos/team/repo" => json!({
                    "id": 42,
                    "full_name": REPOSITORY_PATH,
                    "default_branch": "main",
                    "fork": false,
                    "html_url": "https://github.com/team/repo"
                }),
                GRAPHQL_PATH if inbox_query => json!({ "data": {
                    "viewer": { "databaseId": ACCOUNT_ID.parse::<u64>().unwrap(), "login": "fixture-user" },
                    "search": {
                        "nodes": [],
                        "pageInfo": { "hasNextPage": false, "endCursor": null }
                    }
                } }),
                GRAPHQL_PATH => json!({ "data": { "repository": {
                    "databaseId": 42,
                    "pullRequests": {
                        "nodes": [{
                            "fullDatabaseId": "7",
                            "number": 7,
                            "title": "Fact refresh",
                            "state": "OPEN",
                            "isDraft": false,
                            "body": "Refreshes cached facts.",
                            "changedFiles": 1,
                            "headRefOid": HEAD_OID,
                            "baseRefOid": BASE_OID,
                            "headRefName": "feature",
                            "baseRefName": "main",
                            "author": { "__typename": "User", "login": "fixture-user" },
                            "reviewDecision": null,
                            "createdAt": "2026-09-30T08:00:00Z",
                            "updatedAt": "2026-09-30T09:00:00Z",
                            "reviewRequests": { "nodes": [], "pageInfo": { "hasNextPage": false } },
                            "latestReviews": { "nodes": [], "pageInfo": { "hasNextPage": false } },
                            "assignees": { "nodes": [{ "login": "fixture-user", "avatarUrl": "https://avatars.githubusercontent.com/u/1" }], "pageInfo": { "hasNextPage": false } },
                            "statusCheckRollup": { "state": "FAILURE", "contexts": { "checkRunCountsByState": [{ "state": "FAILURE", "count": 1 }], "statusContextCountsByState": [{ "state": "FAILURE", "count": 1 }] } },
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

async fn pending_pull_request(sql: &store::SqlStore) -> store::RecordId {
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
            origin: registration.origin,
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
    sql.upsert_pull_request(store::PullRequestRecord {
        id: id.clone(),
        provider_repository_id: cache.repository.id,
        remote_pull_request_id: PULL_REQUEST_ID.to_owned(),
        number: PULL_REQUEST_NUMBER,
        title: CACHED_TITLE.to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(HEAD_OID).unwrap(),
        fetched_at: CACHED_AT,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: store::PullRequestFacts::default(),
        display: Default::default(),
    })
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn disconnected_upgrade_backfill_runs_after_reconnect_and_updates_cached_facts() {
    let (_directory, profiles, sql) = fixture();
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
    pending_pull_request(&sql).await;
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
    assert!(!pending.targets.is_empty());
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
    assert_eq!(completion.outcome, PrFactRefreshOutcome::Succeeded { skipped: 0 });
    {
        let paths = transport.paths.lock().unwrap();
        assert!(paths.len() >= 4);
        assert!(paths.iter().any(|path| path == "/graphql"));
    }
    let refreshed = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(refreshed.targets.len(), 1);
    assert!(!refreshed.targets[0].needs_fact_refresh);
}
