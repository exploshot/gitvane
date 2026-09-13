use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    capability::{Capability, CapabilityOutcome},
    dto::{ReviewDraft, ReviewVerdict, WriteOutcome},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    },
    sync::{
        checked_labels, PullRequestLabel, PullRequestReviewDecision, PullRequestSyncCursor,
        PullRequestSyncState, MAX_LABELS_SERIALIZED_BYTES, MAX_SYNC_CURSOR_BYTES, MAX_SYNC_LABELS,
    },
    time::{Clock, SleepFuture, Sleeper},
};
use providers::github::GithubAdapter;
use providers::transport::{
    jitter::Jitter, origin::InstanceOrigin, rate_limit::RateLimitLedger, ApiClient, HttpResponse,
    HttpTransport, ResponseFuture, TransportFault, TransportResult, MAX_RESPONSE_BYTES,
};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue},
    Method, Request, StatusCode,
};
use serde_json::{json, Value};
use shared_errors::Result;

const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const RETRY_NOW_SECONDS: i64 = 1_700_000_000;
const FIXTURE_TOKEN: &str = "fixture-token-never-live";

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn assert_exhausted(&self, expected_requests: usize) {
        let requests = self.requests.lock().unwrap();
        assert_eq!(requests.len(), expected_requests);
        let population = requests.len();
        assert!(population >= 1);
        assert!(self.replies.lock().unwrap().is_empty());
    }

    fn assert_zero_requests(&self) {
        let requests = self.requests.lock().unwrap();
        let population = requests.len();
        assert_eq!(population, 0);
        assert_eq!(requests.len(), 0);
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

struct TestClock(AtomicI64);
impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(RETRY_NOW_SECONDS)))
    }
}
impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

struct TestSleeper;
impl Sleeper for TestSleeper {
    fn sleep(&self, _duration: Duration) -> SleepFuture<'_> {
        Box::pin(async {})
    }
}

struct TestJitter;
impl Jitter for TestJitter {
    fn millis_upto(&self, _ceiling_millis: u64) -> Result<u64> {
        Ok(0)
    }
}

fn test_cloud_scope(account_id: &str) -> AccountScope {
    let api_origin = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web_origin = InstanceOrigin::parse("https://github.com").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api_origin, web_origin);
    let account = AccountId::new(account_id).unwrap();
    AccountScope::new(instance, account)
}

fn test_ghes_scope(account_id: &str) -> AccountScope {
    let api_origin = InstanceOrigin::parse("https://ghes.internal/api/v3").unwrap();
    let web_origin = InstanceOrigin::parse("https://ghes.internal").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitHub, Deployment::SelfHosted, api_origin, web_origin);
    let account = AccountId::new(account_id).unwrap();
    AccountScope::new(instance, account)
}

fn test_adapter(scope: AccountScope, transport: Arc<ScriptedTransport>) -> GithubAdapter {
    let token = ApiToken::new(FIXTURE_TOKEN).unwrap();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        token,
    )
    .unwrap();
    let client = ApiClient::new(credential, transport).unwrap().with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        TestClock::new(),
        Arc::new(TestSleeper),
        Arc::new(TestJitter),
    );
    GithubAdapter::new(client).unwrap()
}

fn test_repository(scope: &AccountScope, repo_id: u64) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(repo_id),
        RepositoryLocator::parse("octocat/hello-world").unwrap(),
    )
}

fn repo_rest_response(id: u64, full_name: &str) -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&json!({
            "id": id,
            "full_name": full_name,
            "default_branch": "main",
            "fork": false,
            "html_url": format!("https://github.com/{full_name}"),
        }))
        .unwrap(),
    })
}

fn graphql_ok_response(data: Value, headers: &[(&str, &str)]) -> TransportResult {
    let mut header_map = HeaderMap::new();
    for (name, val) in headers {
        header_map.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(val).unwrap(),
        );
    }
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: header_map,
        body: serde_json::to_vec(&json!({ "data": data })).unwrap(),
    })
}

fn make_pr_node(
    id: i64,
    number: u32,
    title: &str,
    state: &str,
    author: Option<&str>,
    decision: Option<&str>,
    labels: &[&str],
) -> Value {
    let author_val = author.map(|login| json!({ "login": login }));
    let label_nodes: Vec<Value> = labels.iter().map(|name| json!({ "name": name })).collect();
    json!({
        "fullDatabaseId": id,
        "number": number,
        "title": title,
        "state": state,
        "headRefOid": OID_A,
        "baseRefOid": OID_B,
        "author": author_val,
        "reviewDecision": decision,
        "updatedAt": "2026-09-12T12:00:00Z",
        "labels": {
            "nodes": label_nodes,
            "pageInfo": { "hasNextPage": false }
        }
    })
}

#[tokio::test]
async fn test_cloud_github_sync_two_pages_120_items() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    let mut page1_nodes = Vec::new();
    for i in 1..=100 {
        let id = 5_000_000_000 + i as i64;
        let id_val = if i % 2 == 0 { json!(id) } else { json!(id.to_string()) };
        let mut node = make_pr_node(
            id,
            i,
            &format!("Pull Request #{i}"),
            "OPEN",
            Some("octocat"),
            Some("APPROVED"),
            &["bug"],
        );
        node["fullDatabaseId"] = id_val;
        page1_nodes.push(node);
    }

    let mut page2_nodes = Vec::new();
    for i in 101..=120 {
        let id = 9_223_372_036_854_775_000 + i as i64;
        let mut node = make_pr_node(
            id,
            i,
            &format!("Pull Request #{i}"),
            "MERGED",
            None,
            None,
            &["feature", "frontend"],
        );
        node["fullDatabaseId"] = json!(id.to_string());
        page2_nodes.push(node);
    }

    let page1_graphql = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": page1_nodes,
                "pageInfo": {
                    "hasNextPage": true,
                    "endCursor": "cursor_page_1"
                }
            }
        }
    });

    let page2_graphql = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": page2_nodes,
                "pageInfo": {
                    "hasNextPage": false,
                    "endCursor": Value::Null
                }
            }
        }
    });

    let replies = vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(page1_graphql, &[("x-ratelimit-remaining", "4999")]),
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(page2_graphql, &[("x-ratelimit-remaining", "4998")]),
    ];
    let transport = ScriptedTransport::new(replies);
    let adapter = test_adapter(scope.clone(), transport.clone());

    let cursor1 = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    // see NGG-226: first cursor has no checkpoint before consumption.
    assert_eq!(cursor1.checkpoint(), None);
    let outcome1 = adapter.sync_pull_requests(&repo, cursor1).await.unwrap();
    let page1 = outcome1.into_available().unwrap();

    let page1_count = page1.items.len();
    assert_eq!(page1_count, 100);
    assert!(page1.next.is_some());
    let cursor2 = page1.next.unwrap();
    // see NGG-226: next cursor exposes checkpoint before consumption.
    assert_eq!(cursor2.checkpoint(), Some("cursor_page_1"));

    let outcome2 = adapter.sync_pull_requests(&repo, cursor2).await.unwrap();
    let page2 = outcome2.into_available().unwrap();

    let page2_count = page2.items.len();
    assert_eq!(page2_count, 20);
    assert!(page2.next.is_none());

    let total_population = page1_count + page2_count;
    assert_eq!(total_population, 120);

    let mut distinct_ids = BTreeSet::new();
    for item in page1.items.iter().chain(page2.items.iter()) {
        assert!(distinct_ids.insert(item.full_database_id.as_i64()));
    }
    assert_eq!(distinct_ids.len(), total_population);
    assert_eq!(page1.items[0].full_database_id.as_i64(), 5_000_000_001);
    assert_eq!(page1.items[1].full_database_id.as_i64(), 5_000_000_002);
    assert_eq!(page1.items[0].state, PullRequestSyncState::Open);
    assert_eq!(page1.items[0].title, "Pull Request #1");
    assert_eq!(page1.items[0].head_oid, OID_A);
    assert_eq!(page1.items[0].base_oid, OID_B);
    assert_eq!(page1.items[0].author.as_deref(), Some("octocat"));
    assert_eq!(page1.items[0].labels.len(), 1);
    assert_eq!(page1.items[0].labels[0].as_str(), "bug");
    assert_eq!(page2.items[0].full_database_id.as_i64(), 9_223_372_036_854_775_101);
    assert_eq!(page2.items[0].state, PullRequestSyncState::Merged);
    assert_eq!(page2.items[0].number, 101);
    assert_eq!(page2.items[0].labels.len(), 2);
    assert_eq!(page2.items[0].labels[1].as_str(), "frontend");

    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);

    let req_page1_gql = &requests[1];
    assert_eq!(req_page1_gql.method(), Method::POST);
    assert_eq!(req_page1_gql.url().as_str(), "https://api.github.com/graphql");
    assert_eq!(req_page1_gql.headers().get("user-agent").unwrap(), "GitVane/0.1");
    assert_eq!(req_page1_gql.headers().get("accept").unwrap(), "application/vnd.github+json");
    assert_eq!(req_page1_gql.headers().get("x-github-api-version").unwrap(), "2022-11-28");
    assert_eq!(req_page1_gql.headers().get("content-type").unwrap(), "application/json");
    assert_eq!(
        req_page1_gql.headers().get("authorization").unwrap().to_str().unwrap(),
        format!("Bearer {FIXTURE_TOKEN}")
    );

    let body1: Value =
        serde_json::from_slice(req_page1_gql.body().unwrap().as_bytes().unwrap()).unwrap();
    let query_str = body1["query"].as_str().unwrap();
    assert!(query_str.contains("PullRequestSyncPage"));
    assert!(query_str.contains("OPEN, MERGED, CLOSED"));
    assert_eq!(body1["variables"]["owner"], "octocat");
    assert_eq!(body1["variables"]["name"], "hello-world");
    assert_eq!(body1["variables"]["pageSize"], 100);
    assert_eq!(body1["variables"]["labelSize"], 100);
    assert!(body1["variables"]["cursor"].is_null());

    let req_page2_gql = &requests[3];
    let body2: Value =
        serde_json::from_slice(req_page2_gql.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(body2["variables"]["cursor"], "cursor_page_1");

    drop(requests);
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn test_zero_http_on_ghes_and_cursor_and_scope_mismatch() {
    let cloud_scope = test_cloud_scope("12345");
    let cloud_repo = test_repository(&cloud_scope, 42);

    let ghes_scope = test_ghes_scope("12345");
    let ghes_repo = test_repository(&ghes_scope, 42);
    let ghes_transport = ScriptedTransport::new(Vec::new());
    let ghes_adapter = test_adapter(ghes_scope.clone(), ghes_transport.clone());
    let cursor = PullRequestSyncCursor::first(ghes_adapter.scope(), ghes_repo.remote_id());
    let outcome = ghes_adapter.sync_pull_requests(&ghes_repo, cursor).await.unwrap();
    assert_eq!(
        outcome,
        CapabilityOutcome::Unavailable {
            capability: Capability::ChangeRequestSync,
            detail: providers::contract::capability::UNSUPPORTED_CAPABILITY.to_owned(),
        }
    );
    ghes_transport.assert_zero_requests();

    let foreign_web = InstanceOrigin::parse("https://evil.example.com").unwrap();
    let foreign_api = InstanceOrigin::parse("https://api.github.com").unwrap();
    let foreign_instance =
        ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, foreign_api, foreign_web);
    let foreign_scope = AccountScope::new(foreign_instance, AccountId::new("12345").unwrap());
    assert_eq!(foreign_scope.id(), cloud_scope.id());
    assert_ne!(foreign_scope, cloud_scope);

    let foreign_cursor = PullRequestSyncCursor::first(&foreign_scope, cloud_repo.remote_id());
    let cloud_transport = ScriptedTransport::new(Vec::new());
    let cloud_adapter = test_adapter(cloud_scope.clone(), cloud_transport.clone());
    let err = cloud_adapter.sync_pull_requests(&cloud_repo, foreign_cursor).await.unwrap_err();
    assert!(err.to_string().contains("account"));
    cloud_transport.assert_zero_requests();

    let foreign_repo_id = RemoteRepositoryId::from_number(999);
    let wrong_repo_cursor = PullRequestSyncCursor::first(cloud_adapter.scope(), &foreign_repo_id);
    let err_repo =
        cloud_adapter.sync_pull_requests(&cloud_repo, wrong_repo_cursor).await.unwrap_err();
    assert!(err_repo.to_string().contains("repository"));
    cloud_transport.assert_zero_requests();

    let custom_origin = InstanceOrigin::parse("https://custom.github.com").unwrap();
    let web_origin = InstanceOrigin::parse("https://github.com").unwrap();
    let custom_instance =
        ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, custom_origin, web_origin);
    let custom_scope = AccountScope::new(custom_instance, AccountId::new("12345").unwrap());
    let custom_repo = test_repository(&custom_scope, 42);
    let custom_transport = ScriptedTransport::new(Vec::new());
    let custom_adapter = test_adapter(custom_scope, custom_transport.clone());
    let custom_cursor =
        PullRequestSyncCursor::first(custom_adapter.scope(), custom_repo.remote_id());
    let err_origin =
        custom_adapter.sync_pull_requests(&custom_repo, custom_cursor).await.unwrap_err();
    assert!(err_origin.to_string().contains("origin"));
    custom_transport.assert_zero_requests();
}

#[tokio::test]
async fn test_missing_vs_null_fields() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    let valid_nulls = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [
                    make_pr_node(1001, 1, "PR Nullable", "CLOSED", None, None, &[])
                ],
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    });
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(valid_nulls, &[]),
    ]);
    let adapter = test_adapter(scope.clone(), transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].author, None);
    assert_eq!(page.items[0].review_decision, None);
    assert_eq!(page.items[0].state, PullRequestSyncState::Closed);
    transport.assert_exhausted(2);

    let mut missing_author = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [
                    make_pr_node(1002, 2, "PR Missing Author", "OPEN", None, None, &[])
                ],
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    });
    missing_author["repository"]["pullRequests"]["nodes"][0]
        .as_object_mut()
        .unwrap()
        .remove("author");

    let transport_err = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(missing_author, &[]),
    ]);
    let adapter_err = test_adapter(scope.clone(), transport_err.clone());
    let cursor_err = PullRequestSyncCursor::first(adapter_err.scope(), repo.remote_id());
    let err = adapter_err.sync_pull_requests(&repo, cursor_err).await.unwrap_err();
    assert!(err.to_string().contains("author"));
    transport_err.assert_exhausted(2);

    let mut missing_decision = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [
                    make_pr_node(1003, 3, "PR Missing Decision", "OPEN", Some("octocat"), None, &[])
                ],
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    });
    missing_decision["repository"]["pullRequests"]["nodes"][0]
        .as_object_mut()
        .unwrap()
        .remove("reviewDecision");

    let transport_err2 = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(missing_decision, &[]),
    ]);
    let adapter_err2 = test_adapter(scope.clone(), transport_err2.clone());
    let cursor_err2 = PullRequestSyncCursor::first(adapter_err2.scope(), repo.remote_id());
    let err2 = adapter_err2.sync_pull_requests(&repo, cursor_err2).await.unwrap_err();
    assert!(err2.to_string().contains("reviewDecision"));
    transport_err2.assert_exhausted(2);

    let decisions = [
        ("APPROVED", PullRequestReviewDecision::Approved),
        ("CHANGES_REQUESTED", PullRequestReviewDecision::ChangesRequested),
        ("REVIEW_REQUIRED", PullRequestReviewDecision::ReviewRequired),
    ];
    let population = decisions.len();
    assert_eq!(population, 3);
    for (name, expected) in decisions {
        let node = json!({
            "repository": {
                "databaseId": 42,
                "pullRequests": {
                    "nodes": [
                        make_pr_node(2000, 1, "PR Dec", "OPEN", Some("octocat"), Some(name), &[])
                    ],
                    "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
                }
            }
        });
        let t = ScriptedTransport::new(vec![
            repo_rest_response(42, "octocat/hello-world"),
            graphql_ok_response(node, &[]),
        ]);
        let a = test_adapter(scope.clone(), t.clone());
        let c = PullRequestSyncCursor::first(a.scope(), repo.remote_id());
        let res = a.sync_pull_requests(&repo, c).await.unwrap().into_available().unwrap();
        assert_eq!(res.items[0].review_decision, Some(expected));
        t.assert_exhausted(2);
    }
}

#[tokio::test]
async fn test_table_malformed_items() {
    let malformed_test_cases = vec![
        ("zero databaseId", json!(0), 1, "title", "OPEN", OID_A, OID_B, "2026-09-12T12:00:00Z"),
        (
            "negative databaseId",
            json!(-10),
            1,
            "title",
            "OPEN",
            OID_A,
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        (
            "float databaseId",
            json!(12.34),
            1,
            "title",
            "OPEN",
            OID_A,
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        (
            "string non-numeric databaseId",
            json!("abc"),
            1,
            "title",
            "OPEN",
            OID_A,
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        (
            "leading zero databaseId",
            json!("0123"),
            1,
            "title",
            "OPEN",
            OID_A,
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        (
            "empty string databaseId",
            json!(""),
            1,
            "title",
            "OPEN",
            OID_A,
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        (
            "overflow databaseId",
            json!("9223372036854775808"),
            1,
            "title",
            "OPEN",
            OID_A,
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        ("zero pr number", json!(100), 0, "title", "OPEN", OID_A, OID_B, "2026-09-12T12:00:00Z"),
        (
            "pr number overflow",
            json!(100),
            (i32::MAX as u64 + 1) as u32,
            "title",
            "OPEN",
            OID_A,
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        ("empty title", json!(100), 1, "", "OPEN", OID_A, OID_B, "2026-09-12T12:00:00Z"),
        (
            "control title",
            json!(100),
            1,
            "title\0null",
            "OPEN",
            OID_A,
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        ("invalid state", json!(100), 1, "title", "LOCKED", OID_A, OID_B, "2026-09-12T12:00:00Z"),
        ("lowercase state", json!(100), 1, "title", "open", OID_A, OID_B, "2026-09-12T12:00:00Z"),
        ("short headRefOid", json!(100), 1, "title", "OPEN", "aaaa", OID_B, "2026-09-12T12:00:00Z"),
        (
            "uppercase headRefOid",
            json!(100),
            1,
            "title",
            "OPEN",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        (
            "non-hex headRefOid",
            json!(100),
            1,
            "title",
            "OPEN",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
            OID_B,
            "2026-09-12T12:00:00Z",
        ),
        (
            "invalid baseRefOid",
            json!(100),
            1,
            "title",
            "OPEN",
            OID_A,
            "invalid-base-oid",
            "2026-09-12T12:00:00Z",
        ),
        ("malformed updatedAt", json!(100), 1, "title", "OPEN", OID_A, OID_B, "invalid-date"),
        (
            "pre-epoch updatedAt",
            json!(100),
            1,
            "title",
            "OPEN",
            OID_A,
            OID_B,
            "1969-12-31T23:59:59Z",
        ),
        (
            "negative epoch offset updatedAt",
            json!(100),
            1,
            "title",
            "OPEN",
            OID_A,
            OID_B,
            "1970-01-01T00:00:00+01:00",
        ),
    ];

    let population = malformed_test_cases.len();
    assert_eq!(population, 20);
    assert!(population >= 15);

    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    for (label, id, pr_num, title, state, head, base, time) in malformed_test_cases {
        let node = json!({
            "fullDatabaseId": id,
            "number": pr_num,
            "title": title,
            "state": state,
            "headRefOid": head,
            "baseRefOid": base,
            "author": { "login": "octocat" },
            "reviewDecision": "APPROVED",
            "updatedAt": time,
            "labels": { "nodes": [], "pageInfo": { "hasNextPage": false } }
        });
        let data = json!({
            "repository": {
                "databaseId": 42,
                "pullRequests": {
                    "nodes": [node],
                    "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
                }
            }
        });
        let transport = ScriptedTransport::new(vec![
            repo_rest_response(42, "octocat/hello-world"),
            graphql_ok_response(data, &[]),
        ]);
        let adapter = test_adapter(scope.clone(), transport.clone());
        let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
        let result = adapter.sync_pull_requests(&repo, cursor).await;
        assert!(result.is_err(), "test case '{label}' should have failed validation");
        transport.assert_exhausted(2);
    }
}

#[tokio::test]
async fn test_labels_validation() {
    let mut valid_labels = Vec::new();
    for i in 0..MAX_SYNC_LABELS {
        valid_labels.push(PullRequestLabel::new(&format!("label-{i:03}")).unwrap());
    }
    assert_eq!(valid_labels.len(), 100);
    let checked = checked_labels(valid_labels).unwrap();
    assert_eq!(checked.len(), 100);

    let mut overflow_labels = Vec::new();
    for i in 0..=MAX_SYNC_LABELS {
        overflow_labels.push(PullRequestLabel::new(&format!("label-{i:03}")).unwrap());
    }
    assert_eq!(overflow_labels.len(), 101);
    assert!(checked_labels(overflow_labels).is_err());

    let duplicate_labels =
        vec![PullRequestLabel::new("bug").unwrap(), PullRequestLabel::new("bug").unwrap()];
    assert!(checked_labels(duplicate_labels).is_err());

    let mut proof_labels = Vec::new();
    let pad158 = "y".repeat(158);
    for i in 0..100 {
        proof_labels.push(PullRequestLabel::new(&format!("p{i:02}-{pad158}")).unwrap());
    }
    let raw_sum_proof: usize = proof_labels.iter().map(|l| l.as_str().len()).sum();
    assert_eq!(raw_sum_proof, 16200);
    assert!(raw_sum_proof <= MAX_LABELS_SERIALIZED_BYTES);

    let label_strs: Vec<&str> = proof_labels.iter().map(|l| l.as_str()).collect();
    let encoded = serde_json::to_string(&label_strs).unwrap();
    assert_eq!(encoded.len(), 16501);
    assert!(encoded.len() > MAX_LABELS_SERIALIZED_BYTES);
    assert!(checked_labels(proof_labels).is_err());

    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    let data_has_next = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [{
                    "fullDatabaseId": 100,
                    "number": 1,
                    "title": "PR Labels HasNextPage",
                    "state": "OPEN",
                    "headRefOid": OID_A,
                    "baseRefOid": OID_B,
                    "author": { "login": "octocat" },
                    "reviewDecision": "APPROVED",
                    "updatedAt": "2026-09-12T12:00:00Z",
                    "labels": {
                        "nodes": [{ "name": "bug" }],
                        "pageInfo": { "hasNextPage": true }
                    }
                }],
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    });
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(data_has_next, &[]),
    ]);
    let adapter = test_adapter(scope.clone(), transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let err = adapter.sync_pull_requests(&repo, cursor).await.unwrap_err();
    assert!(err.to_string().contains("labels"));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn test_malformed_graphql_and_errors_with_data() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    let error_with_data_envelope = HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&json!({
            "errors": [{ "message": "Field 'xyz' does not exist on type 'Repository'" }],
            "data": {
                "repository": {
                    "databaseId": 42,
                    "pullRequests": {
                        "nodes": [],
                        "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
                    }
                }
            }
        }))
        .unwrap(),
    };
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        Ok(error_with_data_envelope),
    ]);
    let adapter = test_adapter(scope.clone(), transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let err = adapter.sync_pull_requests(&repo, cursor).await.unwrap_err();
    assert!(err.to_string().contains("GraphQL errors"));
    transport.assert_exhausted(2);

    let null_repo_envelope = json!({
        "repository": Value::Null
    });
    let transport2 = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(null_repo_envelope, &[]),
    ]);
    let adapter2 = test_adapter(scope.clone(), transport2.clone());
    let cursor2 = PullRequestSyncCursor::first(adapter2.scope(), repo.remote_id());
    let err2 = adapter2.sync_pull_requests(&repo, cursor2).await.unwrap_err();
    assert!(err2.to_string().contains("repository"));
    transport2.assert_exhausted(2);

    let duplicate_prs = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [
                    make_pr_node(5001, 1, "PR 1", "OPEN", None, None, &[]),
                    make_pr_node(5001, 2, "PR 2 Duplicate ID", "OPEN", None, None, &[]),
                ],
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    });
    let transport3 = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(duplicate_prs, &[]),
    ]);
    let adapter3 = test_adapter(scope.clone(), transport3.clone());
    let cursor3 = PullRequestSyncCursor::first(adapter3.scope(), repo.remote_id());
    let err3 = adapter3.sync_pull_requests(&repo, cursor3).await.unwrap_err();
    assert!(err3.to_string().contains("duplicate"));
    transport3.assert_exhausted(2);

    let repo_id_mismatch = json!({
        "repository": {
            "databaseId": 9999,
            "pullRequests": {
                "nodes": [],
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    });
    let transport4 = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(repo_id_mismatch, &[]),
    ]);
    let adapter4 = test_adapter(scope.clone(), transport4.clone());
    let cursor4 = PullRequestSyncCursor::first(adapter4.scope(), repo.remote_id());
    let err4 = adapter4.sync_pull_requests(&repo, cursor4).await.unwrap_err();
    assert!(err4.to_string().contains("identity changed"));
    transport4.assert_exhausted(2);

    let mut boundary_101_nodes = Vec::new();
    for i in 1..=101 {
        boundary_101_nodes.push(make_pr_node(1000 + i, i as u32, "PR", "OPEN", None, None, &[]));
    }
    let boundary_101 = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": boundary_101_nodes,
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    });
    let transport5 = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(boundary_101, &[]),
    ]);
    let adapter5 = test_adapter(scope.clone(), transport5.clone());
    let cursor5 = PullRequestSyncCursor::first(adapter5.scope(), repo.remote_id());
    let err5 = adapter5.sync_pull_requests(&repo, cursor5).await.unwrap_err();
    assert!(err5.to_string().contains("pullRequests.nodes"));
    transport5.assert_exhausted(2);
}

#[tokio::test]
async fn test_cursor_validation_boundaries_and_repeats() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    let boundary_exact = "c".repeat(MAX_SYNC_CURSOR_BYTES);
    let page_with_boundary_cursor = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [],
                "pageInfo": {
                    "hasNextPage": true,
                    "endCursor": boundary_exact
                }
            }
        }
    });
    let transport_bound = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(page_with_boundary_cursor, &[]),
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(
            json!({
                "repository": {
                    "databaseId": 42,
                    "pullRequests": {
                        "nodes": [],
                        "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
                    }
                }
            }),
            &[],
        ),
    ]);
    let adapter_bound = test_adapter(scope.clone(), transport_bound.clone());
    let c1 = PullRequestSyncCursor::first(adapter_bound.scope(), repo.remote_id());
    let outcome1 = adapter_bound.sync_pull_requests(&repo, c1).await.unwrap();
    let page1 = outcome1.into_available().unwrap();
    assert!(page1.next.is_some());
    let c2 = page1.next.unwrap();
    let outcome2 = adapter_bound.sync_pull_requests(&repo, c2).await.unwrap();
    let page2 = outcome2.into_available().unwrap();
    assert!(page2.next.is_none());
    transport_bound.assert_exhausted(4);

    let invalid_cursors = vec![
        (json!(""), "empty cursor"),
        (json!("cursor\0null"), "control character"),
        (json!("cursor\nnewline"), "newline"),
        (json!("cursor\u{1F600}"), "non-ascii"),
        (json!("c".repeat(MAX_SYNC_CURSOR_BYTES + 1)), "oversized"),
        (json!(42), "number"),
        (json!({}), "object"),
    ];
    let population = invalid_cursors.len();
    assert_eq!(population, 7);
    let mut rejected_pages = 0;
    for (cursor_value, label) in invalid_cursors {
        for has_next in [false, true] {
            let page_data = json!({
                "repository": {
                    "databaseId": 42,
                    "pullRequests": {
                        "nodes": [],
                        "pageInfo": {
                            "hasNextPage": has_next,
                            "endCursor": cursor_value
                        }
                    }
                }
            });
            let t = ScriptedTransport::new(vec![
                repo_rest_response(42, "octocat/hello-world"),
                graphql_ok_response(page_data, &[]),
            ]);
            let a = test_adapter(scope.clone(), t.clone());
            let c = PullRequestSyncCursor::first(a.scope(), repo.remote_id());
            let res = a.sync_pull_requests(&repo, c).await;
            assert!(res.is_err(), "cursor '{label}', hasNextPage={has_next}: {res:?}");
            t.assert_exhausted(2);
            rejected_pages += 1;
        }
    }
    assert_eq!(rejected_pages, 14);

    let repeated_cursor_token = "cursor_repeated_token_a";
    let page_initial = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [],
                "pageInfo": {
                    "hasNextPage": true,
                    "endCursor": repeated_cursor_token
                }
            }
        }
    });
    let page_repeated = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [],
                "pageInfo": {
                    "hasNextPage": true,
                    "endCursor": repeated_cursor_token
                }
            }
        }
    });
    let t_repeat = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(page_initial, &[]),
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(page_repeated, &[]),
    ]);
    let a_repeat = test_adapter(scope.clone(), t_repeat.clone());
    let c_start = PullRequestSyncCursor::first(a_repeat.scope(), repo.remote_id());
    let page_res1 =
        a_repeat.sync_pull_requests(&repo, c_start).await.unwrap().into_available().unwrap();
    let c_next = page_res1.next.unwrap();
    let repeat_err = a_repeat.sync_pull_requests(&repo, c_next).await.unwrap_err();
    assert!(repeat_err.to_string().contains("repeated"));
    t_repeat.assert_exhausted(4);

    let page_missing_end_cursor = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [],
                "pageInfo": {
                    "hasNextPage": false
                }
            }
        }
    });
    let t_missing = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(page_missing_end_cursor, &[]),
    ]);
    let a_missing = test_adapter(scope.clone(), t_missing.clone());
    let c_missing = PullRequestSyncCursor::first(a_missing.scope(), repo.remote_id());
    let err_missing = a_missing.sync_pull_requests(&repo, c_missing).await.unwrap_err();
    assert!(err_missing.to_string().contains("endCursor"));
    t_missing.assert_exhausted(2);
}

#[tokio::test]
async fn test_remaining_zero_retains_data_and_rate_limit() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    let data = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [
                    make_pr_node(777, 1, "PR At Remaining 0", "OPEN", Some("octocat"), Some("APPROVED"), &[])
                ],
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    });
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(
            data,
            &[
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-limit", "5000"),
                ("x-ratelimit-reset", "1700003600"),
            ],
        ),
    ]);
    let adapter = test_adapter(scope.clone(), transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let outcome = adapter.sync_pull_requests(&repo, cursor).await.unwrap();
    let page = outcome.into_available().unwrap();

    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].full_database_id.as_i64(), 777);
    assert!(page.rate_limit.exhausted());
    assert_eq!(page.rate_limit.remaining, Some(0));
    assert_eq!(page.rate_limit.limit, Some(5000));
    assert_eq!(page.rate_limit.reset_epoch_seconds, Some(1700003600));

    transport.assert_exhausted(2);
}

#[tokio::test]
async fn test_oversized_response_rejected() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    let oversized_body = vec![b' '; MAX_RESPONSE_BYTES + 1];
    let oversized_response =
        HttpResponse { status: StatusCode::OK, headers: HeaderMap::new(), body: oversized_body };
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        Ok(oversized_response),
    ]);
    let adapter = test_adapter(scope, transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let err = adapter.sync_pull_requests(&repo, cursor).await.unwrap_err();
    assert!(err.to_string().contains("size limit"));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn test_read_query_retry_on_503_vs_mutation_no_retry() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    let data = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [
                    make_pr_node(888, 1, "PR After Retry", "OPEN", None, None, &[])
                ],
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    });

    let transient_503 = HttpResponse {
        status: StatusCode::SERVICE_UNAVAILABLE,
        headers: HeaderMap::new(),
        body: b"service temporarily unavailable".to_vec(),
    };

    let read_transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        Ok(transient_503),
        graphql_ok_response(data, &[]),
    ]);
    let read_adapter = test_adapter(scope.clone(), read_transport.clone());
    let cursor = PullRequestSyncCursor::first(read_adapter.scope(), repo.remote_id());
    let outcome = read_adapter.sync_pull_requests(&repo, cursor).await.unwrap();
    let page = outcome.into_available().unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].full_database_id.as_i64(), 888);
    read_transport.assert_exhausted(3);

    let current_pr_rest = json!({
        "id": 1,
        "number": 1,
        "title": "PR Under Review",
        "body": "",
        "state": "open",
        "draft": false,
        "user": { "login": "octocat" },
        "head": {
            "repo": { "id": 42, "full_name": "octocat/hello-world" },
            "ref": "feature",
            "sha": OID_A,
        },
        "base": {
            "repo": { "id": 42, "full_name": "octocat/hello-world" },
            "ref": "main",
            "sha": OID_B,
        },
        "html_url": "https://github.com/octocat/hello-world/pull/1",
        "created_at": "2026-09-12T12:00:00Z",
        "updated_at": "2026-09-12T12:00:00Z",
    });

    let mutation_transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        Ok(HttpResponse {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(&current_pr_rest).unwrap(),
        }),
        Err(TransportFault::new(providers::transport::diagnostics::ConnectionFailure::Timeout)),
    ]);
    let mutation_adapter = test_adapter(scope.clone(), mutation_transport.clone());
    let draft = ReviewDraft {
        verdict: ReviewVerdict::Approved,
        body: "LGTM".to_owned(),
        commit_oid: Some(OID_A.to_owned()),
        comments: Vec::new(),
    };
    let outcome = mutation_adapter.submit_review(&repo, 1, OID_A, draft).await.unwrap();
    assert!(
        matches!(outcome, WriteOutcome::Uncertain { .. }),
        "mutation POST failure must not be transparently retried"
    );
    mutation_transport.assert_exhausted(3);
}
