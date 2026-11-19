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
        MAX_LABELS_SERIALIZED_BYTES, MAX_SYNC_CURSOR_BYTES, MAX_SYNC_LABELS, MAX_SYNC_REVIEWERS,
        MAX_TITLE_BYTES, PullRequestLabel, PullRequestReviewDecision, PullRequestReviewer,
        PullRequestReviewerKind, PullRequestReviewerState, PullRequestSyncCursor,
        PullRequestSyncPage, PullRequestSyncState, SkipReason, SkippedPullRequest, checked_labels,
    },
    time::{Clock, SleepFuture, Sleeper, Timestamp},
};
use providers::github::GithubAdapter;
use providers::gitlab::{
    GitlabAdapter, GitlabCachedChangeSize, GitlabChangeSize, MAX_GITLAB_DIFF_BYTES,
    MAX_GITLAB_DIFF_PAGES, MAX_GITLAB_DIFF_READINESS_RETRIES,
};
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, MAX_RESPONSE_BYTES, ResponseFuture, TransportFault,
    TransportResult, jitter::Jitter, origin::InstanceOrigin, pagination::DEFAULT_PAGE_SIZE,
    rate_limit::RateLimitLedger,
};
use reqwest::{
    Method, Request, StatusCode, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::PullRequestReviewerDisplayKind;
use shared_types::pull_request_change_size::ChangeSizeStatus;

const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OID_C: &str = "cccccccccccccccccccccccccccccccccccccccc";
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

struct GitlabOrderServer {
    items: Value,
    requests: Mutex<Vec<Request>>,
}

impl GitlabOrderServer {
    fn new(items: Value) -> Arc<Self> {
        Arc::new(Self { items, requests: Mutex::new(Vec::new()) })
    }
}

impl HttpTransport for GitlabOrderServer {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let order_by: Vec<_> = request
                .url()
                .query_pairs()
                .filter(|(key, _)| key == "order_by")
                .map(|(_, value)| value.into_owned())
                .collect();
            let sort = request
                .url()
                .query_pairs()
                .find(|(key, _)| key == "sort")
                .map(|(_, value)| value.into_owned());
            self.requests.lock().unwrap().push(request);
            if order_by.as_slice() == ["created_at"] && sort.as_deref() == Some("asc") {
                gitlab_ok_response(self.items.clone(), None, &[])
            } else {
                Ok(HttpResponse {
                    status: StatusCode::BAD_REQUEST,
                    headers: HeaderMap::new(),
                    body: serde_json::to_vec(&json!({
                        "error": "order_by does not have a valid value"
                    }))
                    .unwrap(),
                })
            }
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

struct TestSleeper(Mutex<Vec<Duration>>);
impl TestSleeper {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Vec::new())))
    }

    fn sleeps(&self) -> Vec<Duration> {
        self.0.lock().unwrap().clone()
    }
}
impl Sleeper for TestSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        self.0.lock().unwrap().push(duration);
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
        TestSleeper::new(),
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

fn gitlab_ok_response(
    items: Value,
    link_header: Option<&str>,
    headers: &[(&str, &str)],
) -> TransportResult {
    let mut header_map = HeaderMap::new();
    if let Some(link) = link_header {
        header_map.insert(HeaderName::from_static("link"), HeaderValue::from_str(link).unwrap());
    }
    for (name, val) in headers {
        header_map.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(val).unwrap(),
        );
    }
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: header_map,
        body: serde_json::to_vec(&items).unwrap(),
    })
}

fn test_gitlab_scope(account_id: &str) -> AccountScope {
    let api_origin = InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap();
    let web_origin = InstanceOrigin::parse("https://gitlab.com").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitLab, Deployment::Cloud, api_origin, web_origin);
    let account = AccountId::new(account_id).unwrap();
    AccountScope::new(instance, account)
}

fn test_gitlab_adapter<T: HttpTransport + 'static>(
    scope: AccountScope,
    transport: Arc<T>,
    clock: Arc<dyn Clock>,
    sleeper: Arc<dyn Sleeper>,
) -> GitlabAdapter {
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
        clock,
        sleeper,
        Arc::new(TestJitter),
    );
    GitlabAdapter::new(client).unwrap()
}

fn make_gitlab_mr_node(
    id: i64,
    iid: u32,
    project_id: u64,
    title: &str,
    state: &str,
    author: Option<&str>,
    labels: &[&str],
) -> Value {
    json!({
        "id": id,
        "iid": iid,
        "title": title,
        "state": state,
        "target_project_id": project_id,
        "source_project_id": project_id,
        "sha": OID_A,
        "diff_refs": {
            "head_sha": OID_A,
            "base_sha": OID_B,
            "start_sha": OID_B,
        },
        "author": author.map(|u| json!({ "username": u })),
        "labels": labels,
        "created_at": "2026-09-06T12:00:00Z",
        "updated_at": "2026-09-06T12:00:00Z",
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
        "reviewRequests": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "latestReviews": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "assignees": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "statusCheckRollup": null,
        "mergeable": "UNKNOWN",
        "stackEntry": null,
        "additions": 0,
        "deletions": 0,
        "labels": {
            "nodes": label_nodes,
            "pageInfo": { "hasNextPage": false }
        }
    })
}

#[tokio::test]
async fn github_null_stack_entry_does_not_claim_unstacked_membership() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut node = make_pr_node(1, 1, "Branch child", "OPEN", Some("octocat"), None, &[]);
    node["headRefName"] = json!("feature-child");
    node["baseRefName"] = json!("feature-parent");
    let response = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [node],
                "pageInfo": { "hasNextPage": false, "endCursor": null }
            }
        }
    });
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(response, &[]),
    ]);
    let adapter = test_adapter(scope, transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    assert!(!page.items.is_empty());
    assert_eq!(page.items.len(), 1);
    assert!(page.items[0].facts.presence.is_stacked);
    assert_eq!(page.items[0].facts.is_stacked, None);
    assert_eq!(page.items[0].facts.base_ref_name.as_deref(), Some("feature-parent"));
    assert_eq!(page.items[0].display.stack_position, None);
    assert_eq!(page.items[0].display.draft, None);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_sync_populates_cached_display_fields() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut node = make_pr_node(901, 9, "Display", "OPEN", Some("author"), None, &["ready"]);
    node["isDraft"] = json!(true);
    node["body"] = json!("Review this change");
    node["headRefName"] = json!("feature/cache");
    node["baseRefName"] = json!("main");
    node["changedFiles"] = json!(2);
    node["totalCommentsCount"] = json!(4);
    node["additions"] = json!(12);
    node["deletions"] = json!(3);
    node["labels"]["nodes"][0]["color"] = json!("abcdef");
    node["stackEntry"] = json!({ "position": 2 });
    node["statusCheckRollup"] = json!({
        "state": "PENDING",
        "contexts": {
            "checkRunCountsByState": [
                { "state": "SUCCESS", "count": 2 },
                { "state": "FAILURE", "count": 1 }
            ],
            "statusContextCountsByState": [{ "state": "PENDING", "count": 1 }]
        }
    });
    node["reviewRequests"]["nodes"] = json!([{
        "requestedReviewer": {
            "__typename": "User", "login": "reviewer",
            "avatarUrl": "https://example.com/reviewer.png"
        }
    }]);
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(github_single_node_payload(node), &[]),
    ]);
    let adapter = test_adapter(scope, transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    assert!(!page.items.is_empty());
    let display = &page.items[0].display;
    assert_eq!(display.draft, Some(true));
    assert_eq!(display.head_branch.as_deref(), Some("feature/cache"));
    assert_eq!(display.base_branch.as_deref(), Some("main"));
    assert_eq!(display.ci_rollup.as_deref(), Some("pending"));
    assert_eq!(
        (display.ci_success_count, display.ci_failure_count, display.ci_pending_count),
        (Some(2), Some(1), Some(1))
    );
    let reviewers = display.reviewers.as_ref().expect("reviewers");
    assert!(!reviewers.is_empty());
    assert_eq!(reviewers[0].login, "reviewer");
    assert_eq!(reviewers[0].avatar_url.as_deref(), Some("https://example.com/reviewer.png"));
    assert_eq!(display.comment_count, Some(4));
    assert_eq!(display.additions, Some(12));
    assert_eq!(display.deletions, Some(3));
    assert_eq!(display.changed_file_count, Some(2));
    let labels = display.labels.as_ref().expect("labels");
    assert!(!labels.is_empty());
    assert_eq!(labels[0].color.as_deref(), Some("#abcdef"));
    assert_eq!(display.description.as_deref(), Some("Review this change"));
    assert_eq!(display.stack_position, Some(2));
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().expect("requests");
    assert!(requests.len() >= 2);
    let query = requests[1].body().and_then(reqwest::Body::as_bytes).expect("graphql body");
    let query = String::from_utf8_lossy(query);
    assert!(query.contains("isDraft"));
    assert!(query.contains("changedFiles"));
    assert!(query.contains("totalCommentsCount"));
    assert!(query.contains("checkRunCountsByState"));
    assert!(query.contains("statusContextCountsByState"));
    assert!(query.contains("avatarUrl"));
    assert!(query.contains("color"));
    assert!(query.contains("position"));
}

#[tokio::test]
async fn github_sync_rejects_ci_count_overflow() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut node = make_pr_node(902, 10, "Overflow", "OPEN", Some("author"), None, &[]);
    node["statusCheckRollup"] = json!({
        "state": "SUCCESS",
        "contexts": {
            "checkRunCountsByState": [
                { "state": "SUCCESS", "count": i64::MAX },
                { "state": "SUCCESS", "count": 1 }
            ],
            "statusContextCountsByState": []
        }
    });
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(github_single_node_payload(node), &[]),
    ]);
    let adapter = test_adapter(scope, transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let error = adapter.sync_pull_requests(&repo, cursor).await.expect_err("overflowing CI count");
    assert!(matches!(&error, Error::Validation { .. }));
    assert!(error.to_string().contains("count"), "{error}");
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_sync_preserves_user_and_team_with_the_same_reviewer_name() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let user = requested_user("User", "platform");
    let team = requested_team("platform");
    let node = with_reviewer_connections(
        make_pr_node(903, 11, "Reviewers", "OPEN", Some("author"), None, &[]),
        vec![user, team],
        Vec::new(),
    );
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(github_single_node_payload(node), &[]),
    ]);
    let adapter = test_adapter(scope, transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    assert!(!page.items.is_empty());
    assert_eq!(page.items.len(), 1);
    let item = &page.items[0];
    let reviewers = item.reviewers.as_ref().expect("reviewer facts");
    let reviewer_population = reviewers.len();
    assert!(reviewer_population >= 2);
    assert_eq!(reviewer_population, 2);
    assert_eq!(reviewers[0].kind, PullRequestReviewerKind::User);
    assert_eq!(reviewers[1].kind, PullRequestReviewerKind::Team);
    let display = item.display.reviewers.as_ref().expect("reviewer display");
    let display_population = display.len();
    assert!(display_population >= 2);
    assert_eq!(display_population, 2);
    assert_eq!(display[0].login, "platform");
    assert_eq!(display[0].kind, Some(PullRequestReviewerDisplayKind::User));
    assert_eq!(display[0].avatar_url, None);
    assert_eq!(display[1].login, "platform");
    assert_eq!(display[1].kind, Some(PullRequestReviewerDisplayKind::Team));
    assert_eq!(display[1].avatar_url, None);
    transport.assert_exhausted(2);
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
        if i == 1 {
            node["createdAt"] = json!("2026-09-10T12:00:00Z");
            node["reviews"] = json!({ "totalCount": 0, "nodes": [] });
            node["assignees"]["nodes"] = json!([{ "login": "octocat" }]);
            node["statusCheckRollup"] = json!({ "state": "FAILURE" });
            node["mergeable"] = json!("CONFLICTING");
            node["stackEntry"] = json!({ "__typename": "PullRequestStackEntry" });
            node["additions"] = json!(12);
            node["deletions"] = json!(3);
        }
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
        if i == 101 {
            node["createdAt"] = json!("2026-09-10T12:00:00Z");
            node["mergedAt"] = json!("2026-09-12T12:00:00Z");
            node["reviews"] = json!({
                "totalCount": 2,
                "nodes": [{ "submittedAt": "2026-09-11T12:00:00Z" }]
            });
            node.as_object_mut().expect("pull request fixture").remove("statusCheckRollup");
        }
        if i == 102 {
            node["state"] = json!("CLOSED");
            node["createdAt"] = json!("2026-09-10T12:00:00Z");
            node["closedAt"] = json!("2026-09-11T12:00:00Z");
            node["reviews"] = json!({ "totalCount": 0, "nodes": [] });
        }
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
    assert_eq!(page1.items[0].base_oid.as_deref(), Some(OID_B));
    assert_eq!(page1.items[0].author.as_deref(), Some("octocat"));
    assert_eq!(page1.items[0].labels.len(), 1);
    assert_eq!(page1.items[0].labels[0].as_str(), "bug");
    assert_eq!(page1.items[0].facts.assignees, Some(vec!["octocat".to_string()]));
    assert_eq!(page1.items[0].facts.ci_status.as_deref(), Some("failure"));
    assert!(page1.items[0].facts.presence.ci_status);
    assert_eq!(page1.items[1].facts.ci_status, None);
    assert!(page1.items[1].facts.presence.ci_status);
    assert!(!page2.items[0].facts.presence.ci_status);
    assert_eq!(page1.items[0].facts.has_conflict, Some(true));
    assert_eq!(page1.items[0].facts.is_stacked, Some(true));
    assert_eq!(page1.items[0].facts.additions, Some(12));
    assert_eq!(page1.items[0].facts.deletions, Some(3));
    assert_eq!(page1.items[0].facts.closed_at, None);
    assert_eq!(page1.items[0].facts.review_rounds, Some(0));
    assert_eq!(page2.items[0].full_database_id.as_i64(), 9_223_372_036_854_775_101);
    assert_eq!(page2.items[0].state, PullRequestSyncState::Merged);
    assert_eq!(page2.items[0].number, 101);
    assert_eq!(page2.items[0].labels.len(), 2);
    assert_eq!(page2.items[0].labels[1].as_str(), "frontend");
    assert_eq!(page2.items[0].facts.review_rounds, Some(2));
    assert_eq!(
        page2.items[0].facts.first_review_at,
        Some(Timestamp::parse("2026-09-11T12:00:00Z", "fixture").unwrap().epoch_seconds())
    );
    assert_eq!(
        page2.items[0].facts.closed_at,
        Some(Timestamp::parse("2026-09-12T12:00:00Z", "fixture").unwrap().epoch_seconds())
    );
    assert_eq!(page2.items[1].state, PullRequestSyncState::Closed);
    assert_eq!(page2.items[1].facts.review_rounds, Some(0));
    assert_eq!(
        page2.items[1].facts.closed_at,
        Some(Timestamp::parse("2026-09-11T12:00:00Z", "fixture").unwrap().epoch_seconds())
    );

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
    assert_eq!(body1["variables"]["reviewerSize"], 100);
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
    assert!(matches!(
        err_origin,
        Error::Validation { reason }
            if reason == "custom GitHub origin is not supported for cloud sync"
    ));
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
    let page_err =
        adapter_err.sync_pull_requests(&repo, cursor_err).await.unwrap().into_available().unwrap();
    assert!(page_err.items.is_empty());
    assert_eq!(
        page_err.skipped,
        vec![SkippedPullRequest { number: Some(2), reason: SkipReason::Text }]
    );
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
async fn malformed_item_table_skips_unusable_identity_and_rejects_the_rest() {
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
    assert_eq!(population, 18);
    assert!(population >= 15);

    let skipped_cases = [
        ("zero databaseId", Some(1), SkipReason::DatabaseId),
        ("negative databaseId", Some(1), SkipReason::DatabaseId),
        ("float databaseId", Some(1), SkipReason::DatabaseId),
        ("string non-numeric databaseId", Some(1), SkipReason::DatabaseId),
        ("leading zero databaseId", Some(1), SkipReason::DatabaseId),
        ("empty string databaseId", Some(1), SkipReason::DatabaseId),
        ("overflow databaseId", Some(1), SkipReason::DatabaseId),
        ("zero pr number", None, SkipReason::Number),
        ("pr number overflow", None, SkipReason::Number),
    ];
    let mut skipped_seen = 0;
    let mut rejected_seen = 0;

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
            "reviewRequests": { "nodes": [], "pageInfo": { "hasNextPage": false } },
            "latestReviews": { "nodes": [], "pageInfo": { "hasNextPage": false } },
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
        match skipped_cases.iter().find(|(skipped_label, _, _)| *skipped_label == label) {
            Some((_, number, reason)) => {
                let page = result.unwrap().into_available().unwrap();
                assert!(page.items.is_empty(), "test case '{label}' should have been skipped");
                assert_eq!(
                    page.skipped,
                    vec![SkippedPullRequest { number: *number, reason: *reason }],
                    "test case '{label}'"
                );
                skipped_seen += 1;
            }
            None => {
                assert!(result.is_err(), "test case '{label}' should have failed validation");
                rejected_seen += 1;
            }
        }
        transport.assert_exhausted(2);
    }
    assert_eq!(skipped_seen, skipped_cases.len());
    assert_eq!(skipped_seen, 9);
    assert_eq!(rejected_seen, 9);
    assert_eq!(skipped_seen + rejected_seen, population);
}

#[tokio::test]
async fn label_validation_skips_a_record_with_truncated_labels() {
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
                    "reviewRequests": { "nodes": [], "pageInfo": { "hasNextPage": false } },
                    "latestReviews": { "nodes": [], "pageInfo": { "hasNextPage": false } },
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
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    assert!(page.items.is_empty());
    assert_eq!(
        page.skipped,
        vec![SkippedPullRequest { number: Some(1), reason: SkipReason::Label }]
    );
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn malformed_graphql_and_errors_with_data_reject_and_a_duplicate_id_skips() {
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
    let page3 =
        adapter3.sync_pull_requests(&repo, cursor3).await.unwrap().into_available().unwrap();
    assert_eq!(page3.items.len(), 1);
    assert_eq!(page3.items[0].number, 1);
    assert_eq!(
        page3.skipped,
        vec![SkippedPullRequest { number: Some(2), reason: SkipReason::DuplicateId }]
    );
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

    let cycle_page_a = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [],
                "pageInfo": { "hasNextPage": true, "endCursor": "cursor_cycle_a" }
            }
        }
    });
    let cycle_page_b = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [],
                "pageInfo": { "hasNextPage": true, "endCursor": "cursor_cycle_b" }
            }
        }
    });
    let t_cycle = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(cycle_page_a.clone(), &[]),
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(cycle_page_b, &[]),
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(cycle_page_a, &[]),
    ]);
    let a_cycle = test_adapter(scope.clone(), t_cycle.clone());
    let first_cycle = PullRequestSyncCursor::first(a_cycle.scope(), repo.remote_id());
    let page_cycle_a =
        a_cycle.sync_pull_requests(&repo, first_cycle).await.unwrap().into_available().unwrap();
    let page_cycle_b = a_cycle
        .sync_pull_requests(&repo, page_cycle_a.next.unwrap())
        .await
        .unwrap()
        .into_available()
        .unwrap();
    let cycle_err =
        a_cycle.sync_pull_requests(&repo, page_cycle_b.next.unwrap()).await.unwrap_err();
    assert!(cycle_err.to_string().contains("repeated"));
    t_cycle.assert_exhausted(6);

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
    let message = err.to_string();
    assert!(message.contains("size limit"));
    assert!(message.contains(&format!("cap={MAX_RESPONSE_BYTES} bytes")));
    assert!(message.contains(&format!("read={} bytes", MAX_RESPONSE_BYTES + 1)));
    transport.assert_exhausted(2);
}

const BODY_MARKER: &str = "secret-body-marker";

async fn invalid_body_message(body: Vec<u8>) -> String {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let reply = HttpResponse { status: StatusCode::OK, headers: HeaderMap::new(), body };
    let transport =
        ScriptedTransport::new(vec![repo_rest_response(42, "octocat/hello-world"), Ok(reply)]);
    let adapter = test_adapter(scope, transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let message = adapter.sync_pull_requests(&repo, cursor).await.unwrap_err().to_string();
    transport.assert_exhausted(2);
    message
}

#[tokio::test]
async fn invalid_json_reports_category_position_and_length_without_body_content() {
    let truncated = format!("{{\"data\":{{\"{BODY_MARKER}").into_bytes();
    let syntax = format!("<html>{BODY_MARKER}</html>").into_bytes();
    let cases = [(truncated, "category=eof"), (syntax, "category=syntax")];
    assert!(!cases.is_empty());
    for (body, category) in cases {
        let length = body.len();
        let message = invalid_body_message(body).await;
        assert!(message.contains("not valid JSON"));
        assert!(message.contains(category), "{message}");
        assert!(message.contains("line="));
        assert!(message.contains("column="));
        assert!(message.contains(&format!("body_bytes={length}")), "{message}");
        assert!(!message.contains(BODY_MARKER));
    }
}

#[tokio::test]
async fn an_empty_200_answer_is_retried_then_reported_as_transient() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let empty =
        || Ok(HttpResponse { status: StatusCode::OK, headers: HeaderMap::new(), body: Vec::new() });
    let mut replies = vec![repo_rest_response(42, "octocat/hello-world")];
    let attempts = providers::transport::backoff::MAX_RETRY_ATTEMPTS as usize;
    assert!(attempts >= 2);
    replies.extend((0..attempts).map(|_| empty()));
    let transport = ScriptedTransport::new(replies);
    let adapter = test_adapter(scope, transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let message = adapter.sync_pull_requests(&repo, cursor).await.unwrap_err().to_string();
    assert!(message.contains("empty response"), "{message}");
    assert!(!message.contains("validation"), "{message}");
    transport.assert_exhausted(1 + attempts);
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
        repo_rest_response(42, "octocat/hello-world"),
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
    mutation_transport.assert_exhausted(4);
}

#[tokio::test]
async fn a_gitlab_merge_request_page_maps_to_a_sync_page() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut mr = make_gitlab_mr_node(900, 7, 42, "MR Title", "opened", Some("author1"), &["bug"]);
    mr["assignees"] = json!([{ "username": "octocat" }]);
    mr["head_pipeline"] = json!({ "status": "failed" });
    mr["merge_status"] = json!("cannot_be_merged");
    mr["detailed_merge_status"] = json!("conflict");
    mr["changes_count"] = json!("7");
    let mut capped_mr = make_gitlab_mr_node(901, 8, 42, "Large MR", "opened", None, &[]);
    capped_mr["state"] = json!("closed");
    capped_mr["closed_at"] = json!("2026-09-08T12:00:00Z");
    capped_mr["changes_count"] = json!("1000+");
    let items = json!([mr, capped_mr]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(items, None, &[])]);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let outcome = adapter.sync_pull_requests(&repo, cursor).await.unwrap();
    let page = outcome.into_available().unwrap();

    let population = page.items.len();
    assert_eq!(population, 2);
    let item = &page.items[0];
    assert_eq!(item.full_database_id.as_i64(), 900);
    assert_eq!(item.number, 7);
    assert_eq!(item.title, "MR Title");
    assert_eq!(item.state, PullRequestSyncState::Open);
    assert_eq!(item.facts.closed_at, None);
    assert_eq!(item.facts.review_rounds, None);
    assert_eq!(item.head_oid, OID_A);
    assert_eq!(item.base_oid.as_deref(), Some(OID_B));
    assert_eq!(item.author.as_deref(), Some("author1"));
    assert_eq!(item.labels, vec![PullRequestLabel::new("bug").unwrap()]);
    assert_eq!(item.facts.assignees, Some(vec!["octocat".to_string()]));
    assert_eq!(item.facts.ci_status.as_deref(), Some("failure"));
    assert_eq!(item.facts.has_conflict, Some(true));
    assert!(item.facts.is_stacked.is_none());
    assert!(item.facts.additions.is_none());
    assert!(item.facts.deletions.is_none());
    assert_eq!(item.facts.changes_count, Some(7));
    assert!(!item.facts.changes_count_capped);
    assert_eq!(page.items[1].facts.changes_count, None);
    assert!(page.items[1].facts.changes_count_capped);
    assert_eq!(page.items[1].state, PullRequestSyncState::Closed);
    assert_eq!(
        page.items[1].facts.closed_at,
        Some(Timestamp::parse("2026-09-08T12:00:00Z", "fixture").unwrap().epoch_seconds())
    );
    assert!(page.next.is_none());
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn gitlab_sync_populates_cached_display_and_preserves_unavailable_counts() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut mr = make_gitlab_mr_node(902, 10, 42, "Display", "opened", Some("author"), &[]);
    mr["draft"] = json!(false);
    mr["description"] = json!("Review this change");
    mr["source_branch"] = json!("feature/cache");
    mr["target_branch"] = json!("main");
    mr["user_notes_count"] = json!(4);
    mr["changes_count"] = json!("2");
    mr["head_pipeline"] = json!({ "status": "success" });
    mr["labels"] = json!([{ "name": "ready", "color": "#abcdef" }]);
    mr["reviewers"] =
        json!([{ "username": "reviewer", "avatar_url": "https://example.com/reviewer.png" }]);
    let reviewer_states = json!({
        "project": {
            "fullPath": "octocat/hello-world",
            "mergeRequests": {
                "nodes": [{
                    "iid": "10",
                    "reviewers": {
                        "nodes": [{ "username": "reviewer", "mergeRequestInteraction": { "reviewState": "UNREVIEWED" } }],
                        "pageInfo": { "hasNextPage": false }
                    }
                }],
                "pageInfo": { "hasNextPage": false }
            }
        }
    });
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([mr]), None, &[]),
        graphql_ok_response(reviewer_states, &[]),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    assert!(!page.items.is_empty());
    let display = &page.items[0].display;
    assert_eq!(display.draft, Some(false));
    assert_eq!(display.head_branch.as_deref(), Some("feature/cache"));
    assert_eq!(display.base_branch.as_deref(), Some("main"));
    assert_eq!(display.ci_rollup.as_deref(), Some("success"));
    assert_eq!(
        (display.ci_success_count, display.ci_failure_count, display.ci_pending_count),
        (None, None, None)
    );
    let reviewers = display.reviewers.as_ref().expect("reviewers");
    assert!(!reviewers.is_empty());
    assert_eq!(reviewers[0].kind, Some(PullRequestReviewerDisplayKind::User));
    assert_eq!(reviewers[0].login, "reviewer");
    assert_eq!(reviewers[0].avatar_url.as_deref(), Some("https://example.com/reviewer.png"));
    assert_eq!(display.comment_count, Some(4));
    assert_eq!(display.changed_file_count, Some(2));
    let labels = display.labels.as_ref().expect("labels");
    assert!(!labels.is_empty());
    assert_eq!(labels[0].color.as_deref(), Some("#abcdef"));
    assert_eq!(display.description.as_deref(), Some("Review this change"));
    assert_eq!(display.stack_position, None);
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().expect("requests");
    assert!(!requests.is_empty());
    let labels_flag = requests[0]
        .url()
        .query_pairs()
        .filter(|(key, value)| key == "with_labels_details" && value == "true")
        .count();
    assert_eq!(labels_flag, 1);
}

#[tokio::test]
async fn gitlab_merge_blocks_are_not_reported_as_conflicts() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let statuses = [
        ("not_approved", None, None),
        ("commits_status", None, None),
        ("conflict", None, Some(true)),
        ("future_status", None, None),
        ("not_approved", Some(true), Some(true)),
        ("conflict", Some(false), Some(true)),
    ];
    let mut nodes = Vec::new();
    for (index, (status, has_conflicts, _)) in statuses.iter().enumerate() {
        let mut node = make_gitlab_mr_node(
            900 + index as i64,
            7 + index as u32,
            42,
            "MR",
            "opened",
            None,
            &[],
        );
        node["merge_status"] = json!("cannot_be_merged");
        node["detailed_merge_status"] = json!(status);
        if let Some(has_conflicts) = has_conflicts {
            node["has_conflicts"] = json!(has_conflicts);
        }
        nodes.push(node);
    }
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(json!(nodes), None, &[])]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    let population = page.items.len();
    assert_eq!(population, statuses.len());
    for (item, (_, _, expected)) in page.items.iter().zip(statuses) {
        assert_eq!(item.facts.has_conflict, expected);
    }
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn gitlab_conflict_requires_a_completed_merge_check() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let statuses = [
        (Some("checking"), Some("can_be_merged"), false, None),
        (Some("unchecked"), Some("can_be_merged"), false, None),
        (Some("cannot_be_merged_recheck"), None, false, None),
        (Some("preparing"), None, false, None),
        (Some("approvals_syncing"), None, false, None),
        (Some("future_status"), None, false, None),
        (Some("mergeable"), Some("checking"), false, None),
        (Some("conflict"), Some("checking"), false, None),
        (Some("checking"), None, true, None),
        (None, Some("can_be_merged"), false, Some(false)),
        (None, Some("cannot_be_merged"), false, Some(false)),
        (None, Some("checking"), false, None),
        (Some("not_approved"), Some("can_be_merged"), false, Some(false)),
        (Some("ci_must_pass"), Some("cannot_be_merged"), false, Some(false)),
    ];
    let mut nodes = Vec::new();
    for (index, (detailed, legacy, has_conflicts, _)) in statuses.iter().enumerate() {
        let mut node = make_gitlab_mr_node(
            900 + index as i64,
            7 + index as u32,
            42,
            "MR",
            "opened",
            None,
            &[],
        );
        if let Some(detailed) = detailed {
            node["detailed_merge_status"] = json!(detailed);
        }
        if let Some(legacy) = legacy {
            node["merge_status"] = json!(legacy);
        }
        node["has_conflicts"] = json!(has_conflicts);
        nodes.push(node);
    }
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(json!(nodes), None, &[])]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    let population = page.items.len();
    assert_eq!(population, statuses.len());
    assert!(population >= 1);
    for (item, (_, _, _, expected)) in page.items.iter().zip(statuses) {
        assert_eq!(item.facts.has_conflict, expected);
        assert!(item.facts.presence.has_conflict);
    }
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn unknown_gitlab_merge_status_remains_pending_on_list_and_detail() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut mr = make_gitlab_mr_node(900, 7, 42, "MR", "opened", None, &[]);
    mr["merge_status"] = json!("future_status");
    mr["detailed_merge_status"] = json!("future_status");
    mr["has_conflicts"] = json!(true);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([mr.clone()]), None, &[]),
        gitlab_ok_response(mr, None, &[]),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    assert_eq!(page.items.len(), 1);
    let item = &page.items[0];
    assert_eq!(item.facts.has_conflict, None);
    assert_eq!(
        adapter
            .pull_request_conflict(
                &repo,
                item.number,
                item.full_database_id,
                &item.head_oid,
                item.facts.conflict_target_oid.as_deref(),
                item.facts.base_ref_name.as_deref(),
            )
            .await
            .unwrap(),
        None
    );
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_pending_gitlab_conflict_is_settled_by_a_single_merge_request_fetch() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut pending = make_gitlab_mr_node(900, 7, 42, "MR", "opened", None, &[]);
    pending["merge_status"] = json!("checking");
    pending["detailed_merge_status"] = json!("checking");
    pending["has_conflicts"] = json!(false);
    let mut settled = pending.clone();
    settled["merge_status"] = json!("cannot_be_merged");
    settled["detailed_merge_status"] = json!("conflict");
    settled["has_conflicts"] = json!(true);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([pending]), None, &[]),
        gitlab_ok_response(settled, None, &[]),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    let population = page.items.len();
    assert_eq!(population, 1);
    let item = &page.items[0];
    assert_eq!(item.facts.has_conflict, None);
    assert!(item.facts.presence.has_conflict);
    let conflict = adapter
        .pull_request_conflict(
            &repo,
            item.number,
            item.full_database_id,
            &item.head_oid,
            item.facts.conflict_target_oid.as_deref(),
            item.facts.base_ref_name.as_deref(),
        )
        .await
        .unwrap();
    assert_eq!(conflict, Some(true));
    let requests = transport.requests.lock().unwrap();
    let request_population = requests.len();
    assert_eq!(request_population, 2);
    assert_eq!(requests[1].url().path(), "/api/v4/projects/42/merge_requests/7");
    drop(requests);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_detail_for_a_new_target_does_not_settle_the_list_target() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut pending = make_gitlab_mr_node(900, 7, 42, "MR", "opened", None, &[]);
    pending["detailed_merge_status"] = json!("checking");
    pending["has_conflicts"] = json!(false);
    let mut retargeted = pending.clone();
    retargeted["diff_refs"]["start_sha"] = json!(OID_C);
    retargeted["detailed_merge_status"] = json!("conflict");
    retargeted["has_conflicts"] = json!(true);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([pending]), None, &[]),
        gitlab_ok_response(retargeted, None, &[]),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    assert_eq!(page.items.len(), 1);
    let item = &page.items[0];
    assert_eq!(item.facts.conflict_target_oid.as_deref(), Some(OID_B));
    let conflict = adapter
        .pull_request_conflict(
            &repo,
            item.number,
            item.full_database_id,
            &item.head_oid,
            item.facts.conflict_target_oid.as_deref(),
            item.facts.base_ref_name.as_deref(),
        )
        .await
        .unwrap();
    assert_eq!(conflict, None);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_legacy_unmergeable_without_conflicts_is_not_a_conflict() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut mr = make_gitlab_mr_node(900, 7, 42, "Blocked", "opened", None, &[]);
    mr["merge_status"] = json!("cannot_be_merged");
    mr["has_conflicts"] = json!(false);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(json!([mr]), None, &[])]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    let population = page.items.len();
    assert_eq!(population, 1);
    assert_eq!(page.items[0].facts.has_conflict, Some(false));
    transport.assert_exhausted(1);
}

fn gitlab_changes_coverage(files: usize, overflow: bool) -> TransportResult {
    gitlab_ok_response(
        json!({
            "changes_count": files.to_string(),
            "changes": vec![json!({}); files],
            "overflow": overflow,
            "sha": OID_A,
            "diff_refs": { "base_sha": OID_B },
        }),
        None,
        &[],
    )
}

fn gitlab_changes_coverage_for(
    files: usize,
    overflow: bool,
    head_oid: &str,
    base_oid: &str,
) -> TransportResult {
    gitlab_ok_response(
        json!({
            "changes_count": files.to_string(),
            "changes": vec![json!({}); files],
            "overflow": overflow,
            "sha": head_oid,
            "diff_refs": { "base_sha": base_oid },
        }),
        None,
        &[],
    )
}

#[tokio::test]
async fn gitlab_change_size_counts_unified_diff_lines() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let files = json!([{
        "diff": "--- a/file\n+++ b/file\n@@ -1 +1,2 @@\n-old\n+new\n+more\n",
        "too_large": false,
        "collapsed": false
    }]);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(files, None, &[]),
        gitlab_changes_coverage(1, false),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::Counted { additions: 2, deletions: 1 });
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[0].url().path(), "/api/v4/projects/42/merge_requests/7/diffs");
}

#[tokio::test]
async fn gitlab_empty_merge_request_diff_with_matching_zero_count_is_complete() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([]), None, &[]),
        gitlab_changes_coverage(0, false),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());

    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();

    assert_eq!(size, GitlabChangeSize::Counted { additions: 0, deletions: 0 });
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_stale_change_coverage_cannot_confirm_counts_for_a_new_head() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut replies = Vec::new();
    for _ in 0..=MAX_GITLAB_DIFF_READINESS_RETRIES {
        replies.push(gitlab_ok_response(
            json!([{ "diff": "@@ -1 +1,2 @@\n-old\n+new\n+more\n" }]),
            None,
            &[],
        ));
        replies.push(gitlab_changes_coverage_for(1, false, OID_A, OID_B));
    }
    let transport = ScriptedTransport::new(replies);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());

    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_C,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();

    assert_eq!(size, GitlabChangeSize::Pending);
    transport.assert_exhausted(2 * (MAX_GITLAB_DIFF_READINESS_RETRIES as usize + 1));
}

#[tokio::test]
async fn gitlab_change_size_counts_all_pages_with_explicit_page_size() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let first_page = vec![json!({ "diff": "@@ -0,0 +1 @@\n+new\n" }); DEFAULT_PAGE_SIZE as usize];
    let second_page = json!([{ "diff": "@@ -1 +0,0 @@\n-old\n" }]);
    let next = format!(
        "<https://gitlab.com/api/v4/projects/42/merge_requests/7/diffs?page=2&per_page={DEFAULT_PAGE_SIZE}>; rel=\"next\""
    );
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!(first_page), Some(&next), &[]),
        gitlab_ok_response(second_page, None, &[]),
        gitlab_changes_coverage(DEFAULT_PAGE_SIZE as usize + 1, false),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        size,
        GitlabChangeSize::Counted { additions: i64::from(DEFAULT_PAGE_SIZE), deletions: 1 }
    );
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    let request_population = requests.len();
    assert_eq!(request_population, 3);
    for request in requests.iter().take(2) {
        assert_eq!(
            request.url().query_pairs().find(|(key, _)| key == "per_page").map(|(_, value)| value),
            Some(DEFAULT_PAGE_SIZE.to_string().into())
        );
    }
    assert_eq!(
        requests[1].url().query_pairs().find(|(key, _)| key == "page").map(|(_, value)| value),
        Some("2".into())
    );
}

#[tokio::test]
async fn gitlab_change_size_cap_discards_the_whole_count() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let oversized = format!("@@ -0,0 +1 @@\n+{}", "x".repeat(MAX_GITLAB_DIFF_BYTES));
    let files = json!([{ "diff": oversized, "too_large": false, "collapsed": false }]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(files, None, &[])]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::TooLarge);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn gitlab_change_size_rejects_incomplete_file_diffs() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let files = json!([{ "diff": "@@ -1 +1 @@\n-old\n+new\n", "too_large": true }]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(files, None, &[])]);
    let adapter =
        test_gitlab_adapter(scope.clone(), transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::TooLarge);
    transport.assert_exhausted(1);

    let empty_responses = (0..=MAX_GITLAB_DIFF_READINESS_RETRIES)
        .flat_map(|_| {
            [
                gitlab_ok_response(json!([]), None, &[]),
                gitlab_ok_response(
                    json!({ "changes_count": "1", "changes": [], "overflow": false }),
                    None,
                    &[],
                ),
            ]
        })
        .collect::<Vec<_>>();
    assert_eq!(empty_responses.len(), (MAX_GITLAB_DIFF_READINESS_RETRIES as usize + 1) * 2);
    let transport = ScriptedTransport::new(empty_responses);
    let sleeper = TestSleeper::new();
    let adapter =
        test_gitlab_adapter(scope.clone(), transport.clone(), TestClock::new(), sleeper.clone());
    let pending = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(pending, GitlabChangeSize::Pending);
    transport.assert_exhausted((MAX_GITLAB_DIFF_READINESS_RETRIES as usize + 1) * 2);
    assert_eq!(sleeper.sleeps().len(), MAX_GITLAB_DIFF_READINESS_RETRIES as usize);

    let transport = ScriptedTransport::new(vec![]);
    let adapter =
        test_gitlab_adapter(scope.clone(), transport.clone(), TestClock::new(), TestSleeper::new());
    let too_large = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            true,
        )
        .await
        .unwrap();
    assert_eq!(too_large, GitlabChangeSize::TooLarge);
    transport.assert_zero_requests();

    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([]), None, &[]),
        gitlab_ok_response(
            json!({ "changes_count": "1", "changes": [], "overflow": false }),
            None,
            &[],
        ),
        gitlab_ok_response(json!([{ "diff": "@@ -1 +1 @@\n-old\n+new\n" }]), None, &[]),
        gitlab_changes_coverage(1, false),
    ]);
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope, transport.clone(), TestClock::new(), sleeper.clone());
    let retried = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(retried, GitlabChangeSize::Counted { additions: 1, deletions: 1 });
    transport.assert_exhausted(4);
    assert_eq!(sleeper.sleeps().len(), 1);
}

#[tokio::test]
async fn gitlab_empty_diffs_with_changes_overflow_settle_as_too_large() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([]), None, &[]),
        gitlab_ok_response(
            json!({ "changes_count": "1", "changes": [], "overflow": true }),
            None,
            &[],
        ),
    ]);
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope, transport.clone(), TestClock::new(), sleeper.clone());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::TooLarge);
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].url().path(), "/api/v4/projects/42/merge_requests/7/changes");
    assert!(sleeper.sleeps().is_empty());
}

#[tokio::test]
async fn gitlab_partial_final_diffs_page_with_changes_overflow_is_too_large() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([{ "diff": "@@ -1 +1 @@\n-old\n+new\n" }]), None, &[]),
        gitlab_changes_coverage(2, true),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::TooLarge);
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].url().path(), "/api/v4/projects/42/merge_requests/7/changes");
}

#[tokio::test]
async fn gitlab_legacy_absent_change_size_is_refetched_for_matching_oids() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([{ "diff": "@@ -1 +1 @@\n-old\n+new\n" }]), None, &[]),
        gitlab_changes_coverage(1, false),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize { head_oid: Some(OID_A), base_oid: Some(OID_B), status: None },
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::Counted { additions: 1, deletions: 1 });
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_collapsed_diff_with_patch_counts_normally() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let files = json!([{
        "diff": "@@ -1 +1 @@\n-old\n+new\n",
        "collapsed": true,
        "too_large": false
    }]);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(files, None, &[]),
        gitlab_changes_coverage(1, false),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::Counted { additions: 1, deletions: 1 });
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_collapsed_diff_without_patch_fetches_raw_changes() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(
            json!([{ "diff": "", "collapsed": true, "too_large": false }]),
            None,
            &[],
        ),
        gitlab_ok_response(
            json!({
                "changes_count": "2",
                "overflow": false,
                "sha": OID_A,
                "diff_refs": { "base_sha": OID_B },
                "changes": [
                    { "diff": "@@ -1 +1 @@\n-old\n+new\n" },
                    { "diff": "" }
                ]
            }),
            None,
            &[],
        ),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::Counted { additions: 1, deletions: 1 });
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].url().path(), "/api/v4/projects/42/merge_requests/7/changes");
    assert_eq!(requests[1].url().query(), Some("access_raw_diffs=true"));
}

#[tokio::test]
async fn gitlab_empty_file_patch_with_complete_coverage_counts_zero_lines() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let files = json!([{ "diff": "", "collapsed": false, "too_large": false }]);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(files, None, &[]),
        gitlab_ok_response(
            json!({
                "changes_count": "1",
                "changes": [{ "diff": "" }],
                "overflow": false,
                "sha": OID_A,
                "diff_refs": { "base_sha": OID_B }
            }),
            None,
            &[],
        ),
    ]);
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope, transport.clone(), TestClock::new(), sleeper.clone());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::Counted { additions: 0, deletions: 0 });
    transport.assert_exhausted(2);
    assert!(sleeper.sleeps().is_empty());
}

#[tokio::test]
async fn gitlab_change_size_uses_the_cached_head_without_refetching() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let transport = ScriptedTransport::new(vec![]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize {
                head_oid: Some(OID_A),
                base_oid: Some(OID_B),
                status: Some(ChangeSizeStatus::Counted),
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::Unchanged);
    transport.assert_zero_requests();
}

#[tokio::test]
async fn gitlab_change_size_refetches_when_the_base_changes_or_diff_refs_are_absent() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let files = json!([{ "diff": "@@ -1 +1 @@\n-old\n+new\n" }]);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(files.clone(), None, &[]),
        gitlab_changes_coverage_for(1, false, OID_A, OID_C),
        gitlab_ok_response(files, None, &[]),
        gitlab_changes_coverage_for(1, false, OID_A, OID_C),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let retargeted = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_C),
            GitlabCachedChangeSize {
                head_oid: Some(OID_A),
                base_oid: Some(OID_B),
                status: Some(ChangeSizeStatus::Counted),
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(retargeted, GitlabChangeSize::Counted { additions: 1, deletions: 1 });
    let missing_refs = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            None,
            GitlabCachedChangeSize {
                head_oid: Some(OID_A),
                base_oid: Some(OID_C),
                status: Some(ChangeSizeStatus::Counted),
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(missing_refs, GitlabChangeSize::Counted { additions: 1, deletions: 1 });
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn capped_gitlab_diffs_are_cached_until_head_or_base_changes() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let files = json!([{ "diff": "@@ -1 +1 @@\n-old\n+new\n" }]);
    let mut replies = Vec::new();
    for page in 1..=MAX_GITLAB_DIFF_PAGES {
        let next = format!(
            "<https://gitlab.com/api/v4/projects/42/merge_requests/7/diffs?page={}&per_page={DEFAULT_PAGE_SIZE}>; rel=\"next\"",
            page + 1
        );
        replies.push(gitlab_ok_response(files.clone(), Some(&next), &[]));
    }
    replies.push(gitlab_ok_response(files.clone(), None, &[]));
    replies.push(gitlab_changes_coverage_for(1, false, OID_A, OID_C));
    replies.push(gitlab_ok_response(files, None, &[]));
    replies.push(gitlab_changes_coverage_for(1, false, OID_C, OID_B));
    let transport = ScriptedTransport::new(replies);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let capped = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(capped, GitlabChangeSize::TooLarge);
    let unchanged_capped = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize {
                head_oid: Some(OID_A),
                base_oid: Some(OID_B),
                status: Some(ChangeSizeStatus::TooLarge),
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(unchanged_capped, GitlabChangeSize::Unchanged);
    let unchanged_without_base = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            None,
            GitlabCachedChangeSize {
                head_oid: Some(OID_A),
                base_oid: None,
                status: Some(ChangeSizeStatus::TooLarge),
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(unchanged_without_base, GitlabChangeSize::Unchanged);
    let unchanged = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize {
                head_oid: Some(OID_A),
                base_oid: Some(OID_B),
                status: Some(ChangeSizeStatus::Counted),
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(unchanged, GitlabChangeSize::Unchanged);
    let newly_capped = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize {
                head_oid: Some(OID_A),
                base_oid: Some(OID_B),
                status: Some(ChangeSizeStatus::Counted),
            },
            true,
        )
        .await
        .unwrap();
    assert_eq!(newly_capped, GitlabChangeSize::TooLarge);
    let new_base = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_C),
            GitlabCachedChangeSize {
                head_oid: Some(OID_A),
                base_oid: Some(OID_B),
                status: Some(ChangeSizeStatus::Counted),
            },
            false,
        )
        .await
        .unwrap();
    assert!(matches!(new_base, GitlabChangeSize::Counted { .. }));
    let new_head = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_C,
            Some(OID_B),
            GitlabCachedChangeSize {
                head_oid: Some(OID_A),
                base_oid: Some(OID_B),
                status: Some(ChangeSizeStatus::Counted),
            },
            false,
        )
        .await
        .unwrap();
    assert!(matches!(new_head, GitlabChangeSize::Counted { .. }));
    transport.assert_exhausted(MAX_GITLAB_DIFF_PAGES + 4);
}

#[tokio::test]
async fn gitlab_change_size_refetches_when_a_cached_count_is_missing() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let files = json!([{ "diff": "@@ -1 +1 @@\n-old\n+new\n" }]);
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(files, None, &[]),
        gitlab_changes_coverage(1, false),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let size = adapter
        .pull_request_change_size(
            &repo,
            7,
            OID_A,
            Some(OID_B),
            GitlabCachedChangeSize { head_oid: Some(OID_A), base_oid: Some(OID_B), status: None },
            false,
        )
        .await
        .unwrap();
    assert_eq!(size, GitlabChangeSize::Counted { additions: 1, deletions: 1 });
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_fork_source_branch_is_not_a_same_project_stack_parent() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut fork = make_gitlab_mr_node(900, 7, 42, "Fork", "opened", None, &[]);
    fork["source_project_id"] = json!(99);
    fork["source_branch"] = json!("feature-parent");
    fork["target_branch"] = json!("main");
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(json!([fork]), None, &[])]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    let population = page.items.len();
    assert_eq!(population, 1);
    assert_eq!(page.items[0].facts.head_ref_name, None);
    assert_eq!(page.items[0].facts.base_ref_name.as_deref(), Some("main"));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_gitlab_page_with_a_locked_merge_request_syncs_all_items() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let items = json!([
        make_gitlab_mr_node(900, 7, 42, "Open MR", "opened", None, &[]),
        make_gitlab_mr_node(901, 8, 42, "Locked MR", "locked", None, &[]),
    ]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(items, None, &[])]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();

    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].number, 7);
    assert_eq!(page.items[0].state, PullRequestSyncState::Open);
    assert_eq!(page.items[1].number, 8);
    assert_eq!(page.items[1].state, PullRequestSyncState::Locked);
    assert!(page.next.is_none());
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_gitlab_merge_request_list_page_without_diff_refs_takes_base_oid_from_graphql() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut node = make_gitlab_mr_node(900, 7, 42, "MR Title", "opened", Some("author1"), &["bug"]);
    node.as_object_mut().unwrap().remove("diff_refs");
    let items = json!([node]);
    let base_refs = json!({
        "project": {
            "fullPath": "octocat/hello-world",
            "mergeRequests": {
                "nodes": [{ "iid": "7", "diffRefs": { "baseSha": OID_B } }],
                "pageInfo": { "hasNextPage": false },
            },
        },
    });
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(items, None, &[]),
        graphql_ok_response(base_refs, &[]),
    ]);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let outcome = adapter.sync_pull_requests(&repo, cursor).await.unwrap();
    let page = outcome.into_available().unwrap();

    let population = page.items.len();
    assert_eq!(population, 1);
    let item = &page.items[0];
    assert_eq!(item.head_oid, OID_A);
    assert_eq!(item.base_oid.as_deref(), Some(OID_B));
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].url().path(), "/api/graphql");
    let body = requests[1].body().and_then(reqwest::Body::as_bytes).unwrap();
    let body = String::from_utf8_lossy(body);
    assert!(body.contains("GitLabMergeRequestBaseRefs"));
    assert!(body.contains("diffRefs"));
}

#[tokio::test]
async fn a_gitlab_merge_request_with_no_diff_refs_in_either_response_has_no_base_oid() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut node = make_gitlab_mr_node(900, 7, 42, "MR Title", "opened", Some("author1"), &[]);
    node.as_object_mut().unwrap().remove("diff_refs");
    let base_refs = json!({
        "project": {
            "fullPath": "octocat/hello-world",
            "mergeRequests": {
                "nodes": [{ "iid": "7", "diffRefs": null }],
                "pageInfo": { "hasNextPage": false },
            },
        },
    });
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([node]), None, &[]),
        graphql_ok_response(base_refs, &[]),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();

    let population = page.items.len();
    assert_eq!(population, 1);
    assert_eq!(page.items[0].base_oid, None);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_gitlab_base_refs_response_for_another_project_is_refused() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut node = make_gitlab_mr_node(900, 7, 42, "MR Title", "opened", Some("author1"), &[]);
    node.as_object_mut().unwrap().remove("diff_refs");
    let base_refs = json!({
        "project": {
            "fullPath": "someone/else",
            "mergeRequests": {
                "nodes": [{ "iid": "7", "diffRefs": { "baseSha": OID_B } }],
                "pageInfo": { "hasNextPage": false },
            },
        },
    });
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([node]), None, &[]),
        graphql_ok_response(base_refs, &[]),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let outcome = adapter.sync_pull_requests(&repo, cursor).await;

    let Err(Error::Validation { reason }) = &outcome else {
        panic!("expected an identity validation error, got {outcome:?}");
    };
    assert!(reason.contains("repository identity changed"), "{reason}");
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_gitlab_link_header_advances_to_the_next_page() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let page1_items =
        json!([make_gitlab_mr_node(901, 1, 42, "MR 1", "opened", Some("author1"), &[])]);
    let page2_items =
        json!([make_gitlab_mr_node(902, 2, 42, "MR 2", "opened", Some("author2"), &[])]);
    let next_link = "<https://gitlab.com/api/v4/projects/42/merge_requests?page=2&per_page=100&state=all&order_by=created_at&sort=asc&with_merge_status_recheck=true&with_labels_details=true>; rel=\"next\"";
    let replies = vec![
        gitlab_ok_response(page1_items, Some(next_link), &[]),
        gitlab_ok_response(page2_items, None, &[]),
    ];
    let transport = ScriptedTransport::new(replies);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor1 = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page1 = adapter.sync_pull_requests(&repo, cursor1).await.unwrap().into_available().unwrap();
    let pop1 = page1.items.len();
    assert_eq!(pop1, 1);
    assert!(page1.next.is_some());
    let cursor2 = page1.next.unwrap();
    assert_eq!(
        cursor2.checkpoint(),
        Some(
            "https://gitlab.com/api/v4/projects/42/merge_requests?page=2&per_page=100&state=all&order_by=created_at&sort=asc&with_merge_status_recheck=true&with_labels_details=true"
        )
    );

    let page2 = adapter.sync_pull_requests(&repo, cursor2).await.unwrap().into_available().unwrap();
    let pop2 = page2.items.len();
    assert_eq!(pop2, 1);
    assert!(page2.next.is_none());
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_gitlab_next_page_link_preserves_the_merge_status_recheck_query() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let first = json!([make_gitlab_mr_node(901, 1, 42, "MR 1", "opened", None, &[])]);
    let second = json!([make_gitlab_mr_node(902, 2, 42, "MR 2", "opened", None, &[])]);
    let link = "<https://gitlab.com/api/v4/projects/42/merge_requests?page=2&per_page=100&state=all&order_by=created_at&sort=asc&with_merge_status_recheck=true&with_labels_details=true>; rel=\"next\"";
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(first, Some(link), &[]),
        gitlab_ok_response(second, None, &[]),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    let population = page.items.len();
    assert_eq!(population, 1);
    let next = page.next.unwrap();
    let next_url = Url::parse(next.checkpoint().unwrap()).unwrap();
    let recheck_pairs = next_url
        .query_pairs()
        .filter(|(key, value)| key == "with_merge_status_recheck" && value == "true")
        .count();
    assert_eq!(recheck_pairs, 1);
    let second_page =
        adapter.sync_pull_requests(&repo, next).await.unwrap().into_available().unwrap();
    assert_eq!(second_page.items.len(), 1);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_gitlab_merge_request_query_pins_a_stable_sort_order() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let items = json!([make_gitlab_mr_node(900, 7, 42, "MR Title", "opened", None, &[])]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(items, None, &[])]);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    adapter.sync_pull_requests(&repo, cursor).await.unwrap();

    let requests = transport.requests.lock().unwrap();
    let population = requests.len();
    assert_eq!(population, 1);
    let sent_pairs: Vec<(String, String)> = requests[0].url().query_pairs().into_owned().collect();
    let pair_population = sent_pairs.len();
    assert!(pair_population >= 5);
    let order_by_population = sent_pairs.iter().filter(|(key, _)| key == "order_by").count();
    assert_eq!(order_by_population, 1);
    assert!(
        sent_pairs.iter().any(|(key, value)| key == "order_by" && value == "created_at"),
        "merge_requests query must pin order_by=created_at: {sent_pairs:?}"
    );
    assert!(
        sent_pairs.iter().any(|(key, value)| key == "sort" && value == "asc"),
        "merge_requests query must pin sort=asc: {sent_pairs:?}"
    );
    assert_eq!(
        sent_pairs
            .iter()
            .filter(|(key, value)| key == "with_merge_status_recheck" && value == "true")
            .count(),
        1
    );
}

#[tokio::test]
async fn a_gitlab_server_rejects_id_order_and_accepts_sync_order() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let items = json!([make_gitlab_mr_node(900, 7, 42, "MR Title", "opened", None, &[])]);
    let server = GitlabOrderServer::new(items);
    let adapter = test_gitlab_adapter(scope, server.clone(), TestClock::new(), TestSleeper::new());

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    let population = page.items.len();
    assert_eq!(population, 1);
    assert_eq!(page.items[0].full_database_id.as_i64(), 900);

    let invalid_url = Url::parse(
        "https://gitlab.com/api/v4/projects/42/merge_requests?per_page=100&state=all&order_by=id&sort=asc",
    )
    .unwrap();
    let response = server.send(Request::new(Method::GET, invalid_url)).await.unwrap();
    assert_eq!(response.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_slice::<Value>(&response.body).unwrap(),
        json!({"error": "order_by does not have a valid value"})
    );
    let request_population = server.requests.lock().unwrap().len();
    assert_eq!(request_population, 2);
}

#[tokio::test]
async fn a_resumed_gitlab_walk_observes_a_stable_non_duplicating_order() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);

    let page1_items = json!([
        make_gitlab_mr_node(20, 2, 42, "MR 20", "opened", None, &[]),
        make_gitlab_mr_node(10, 1, 42, "MR 10", "opened", None, &[]),
    ]);
    let next_link = "<https://gitlab.com/api/v4/projects/42/merge_requests?page=2&per_page=100&state=all&order_by=created_at&sort=asc&with_merge_status_recheck=true&with_labels_details=true>; rel=\"next\"";
    let transport1 =
        ScriptedTransport::new(vec![gitlab_ok_response(page1_items, Some(next_link), &[])]);
    let clock1 = TestClock::new();
    let sleeper1 = TestSleeper::new();
    let adapter1 = test_gitlab_adapter(scope.clone(), transport1.clone(), clock1, sleeper1);

    let cursor1 = PullRequestSyncCursor::first(adapter1.scope(), repo.remote_id());
    let page1 =
        adapter1.sync_pull_requests(&repo, cursor1).await.unwrap().into_available().unwrap();
    let mut ids: Vec<i64> = page1.items.iter().map(|item| item.full_database_id.as_i64()).collect();
    let checkpoint = page1.next.clone().unwrap();
    transport1.assert_exhausted(1);

    let page2_items = json!([
        make_gitlab_mr_node(40, 4, 42, "MR 40", "opened", None, &[]),
        make_gitlab_mr_node(30, 3, 42, "MR 30", "opened", None, &[]),
    ]);
    let transport2 = ScriptedTransport::new(vec![gitlab_ok_response(page2_items, None, &[])]);
    let clock2 = TestClock::new();
    let sleeper2 = TestSleeper::new();
    let adapter2 = test_gitlab_adapter(scope.clone(), transport2.clone(), clock2, sleeper2);

    let page2 =
        adapter2.sync_pull_requests(&repo, checkpoint).await.unwrap().into_available().unwrap();
    ids.extend(page2.items.iter().map(|item| item.full_database_id.as_i64()));
    transport2.assert_exhausted(1);
    assert!(page2.next.is_none());

    let population = ids.len();
    assert_eq!(population, 4);
    let unique: BTreeSet<_> = ids.iter().copied().collect();
    assert_eq!(unique.len(), population, "resumed walk duplicated an item");
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted, "resumed walk observed a non-monotonic order");
}

#[tokio::test]
async fn a_gitlab_page_without_a_next_link_ends_the_walk() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let items = json!([make_gitlab_mr_node(901, 1, 42, "MR 1", "opened", None, &[])]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(items, None, &[])]);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    let population = page.items.len();
    assert_eq!(population, 1);
    assert!(page.next.is_none());
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_gitlab_response_for_another_repository_is_rejected() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let items = json!([make_gitlab_mr_node(901, 1, 999, "Foreign MR", "opened", None, &[])]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(items, None, &[])]);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let result = adapter.sync_pull_requests(&repo, cursor).await;
    assert!(result.is_err());
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_gitlab_page_over_the_size_bound_is_rejected() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut nodes = Vec::new();
    for i in 1..=101 {
        nodes.push(make_gitlab_mr_node(900 + i as i64, i, 42, "MR", "opened", None, &[]));
    }
    let population = nodes.len();
    assert_eq!(population, 101);
    let transport =
        ScriptedTransport::new(vec![gitlab_ok_response(Value::Array(nodes), None, &[])]);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let result = adapter.sync_pull_requests(&repo, cursor).await;
    assert!(result.is_err());
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_duplicate_gitlab_merge_request_in_one_page_skips_the_repeat() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let items = json!([
        make_gitlab_mr_node(900, 1, 42, "MR 1", "opened", None, &[]),
        make_gitlab_mr_node(900, 2, 42, "MR 2", "opened", None, &[])
    ]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(items, None, &[])]);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].number, 1);
    assert_eq!(
        page.skipped,
        vec![SkippedPullRequest { number: Some(2), reason: SkipReason::DuplicateId }]
    );
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_gitlab_link_header_repeating_a_fetched_page_is_rejected() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let items = json!([make_gitlab_mr_node(901, 1, 42, "MR 1", "opened", None, &[])]);
    let repeated_link = "<https://gitlab.com/api/v4/projects/42/merge_requests?page=1&per_page=100&state=all&order_by=created_at&sort=asc&with_merge_status_recheck=true&with_labels_details=true>; rel=\"next\"";
    let transport =
        ScriptedTransport::new(vec![gitlab_ok_response(items, Some(repeated_link), &[])]);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let result = adapter.sync_pull_requests(&repo, cursor).await;
    let err = result.unwrap_err();
    assert!(matches!(
        err,
        Error::Validation { reason } if reason == "pagination cursor repeated the provider page"
    ));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_gitlab_link_header_changing_query_filters_is_rejected() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let items = json!([make_gitlab_mr_node(901, 1, 42, "MR 1", "opened", None, &[])]);
    let modified_link = "<https://gitlab.com/api/v4/projects/42/merge_requests?page=2&per_page=100&state=opened&order_by=created_at&sort=asc&with_merge_status_recheck=true&with_labels_details=true>; rel=\"next\"";
    let transport =
        ScriptedTransport::new(vec![gitlab_ok_response(items, Some(modified_link), &[])]);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let result = adapter.sync_pull_requests(&repo, cursor).await;
    let err = result.unwrap_err();
    assert!(matches!(
        err,
        Error::Validation { reason } if reason == "pagination cursor changed the provider query filters"
    ));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_gitlab_retry_after_header_is_honoured_as_a_floor() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut rate_headers = HeaderMap::new();
    rate_headers.insert(HeaderName::from_static("retry-after"), HeaderValue::from_static("30"));
    let replies = vec![Ok(HttpResponse {
        status: StatusCode::TOO_MANY_REQUESTS,
        headers: rate_headers,
        body: serde_json::to_vec(&json!({"message": "rate limited"})).unwrap(),
    })];
    let transport = ScriptedTransport::new(replies);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper.clone());

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let result = adapter.sync_pull_requests(&repo, cursor).await;
    assert!(result.is_err());

    let sleeps = sleeper.sleeps();
    let population = sleeps.len();
    assert_eq!(population, 1);
    assert!(sleeps[0] >= Duration::from_secs(60));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_gitlab_cool_off_refuses_the_next_page_without_a_request() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut rate_headers = HeaderMap::new();
    rate_headers.insert(HeaderName::from_static("retry-after"), HeaderValue::from_static("300"));
    let replies = vec![Ok(HttpResponse {
        status: StatusCode::TOO_MANY_REQUESTS,
        headers: rate_headers,
        body: serde_json::to_vec(&json!({"message": "rate limited"})).unwrap(),
    })];
    let transport = ScriptedTransport::new(replies);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor1 = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let res1 = adapter.sync_pull_requests(&repo, cursor1.clone()).await;
    assert!(res1.is_err());

    let res2 = adapter.sync_pull_requests(&repo, cursor1).await;
    assert!(res2.is_err());

    transport.assert_exhausted(1);
}

struct AdvancingTestSleeper {
    clock: Arc<TestClock>,
    sleeps: Mutex<Vec<Duration>>,
}

impl AdvancingTestSleeper {
    fn new(clock: Arc<TestClock>) -> Arc<Self> {
        Arc::new(Self { clock, sleeps: Mutex::new(Vec::new()) })
    }
}

impl Sleeper for AdvancingTestSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        self.clock.0.fetch_add(duration.as_secs() as i64, Ordering::SeqCst);
        self.sleeps.lock().unwrap().push(duration);
        Box::pin(async {})
    }
}

#[tokio::test]
async fn a_gitlab_rate_limit_reaching_deadline_is_rate_limited_refusal() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut rate_headers = HeaderMap::new();
    rate_headers.insert(HeaderName::from_static("retry-after"), HeaderValue::from_static("60"));
    let replies = vec![
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers.clone(),
            body: serde_json::to_vec(&json!({"message": "rate limited"})).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers.clone(),
            body: serde_json::to_vec(&json!({"message": "rate limited"})).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers,
            body: serde_json::to_vec(&json!({"message": "rate limited"})).unwrap(),
        }),
    ];
    let transport = ScriptedTransport::new(replies);
    let clock = TestClock::new();
    let sleeper = AdvancingTestSleeper::new(clock.clone());
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let result = adapter.sync_pull_requests(&repo, cursor).await;
    let err = result.unwrap_err();
    assert!(matches!(err, Error::RateLimited { .. }));
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn a_gitlab_terminal_503_after_429_exhausts_to_provider_error() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut rate_headers = HeaderMap::new();
    rate_headers.insert(HeaderName::from_static("retry-after"), HeaderValue::from_static("1"));
    let replies = vec![
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers,
            body: serde_json::to_vec(&json!({"message": "rate limited"})).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::SERVICE_UNAVAILABLE,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(&json!({"message": "service unavailable"})).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::SERVICE_UNAVAILABLE,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(&json!({"message": "service unavailable"})).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::SERVICE_UNAVAILABLE,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(&json!({"message": "service unavailable"})).unwrap(),
        }),
    ];
    let transport = ScriptedTransport::new(replies);
    let clock = TestClock::new();
    let sleeper = AdvancingTestSleeper::new(clock.clone());
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let result = adapter.sync_pull_requests(&repo, cursor).await;
    let err = result.unwrap_err();
    assert!(matches!(err, Error::Provider { .. }));
    assert!(!matches!(err, Error::RateLimited { .. }));
    transport.assert_exhausted(4);
}

fn requested_user(type_name: &str, login: &str) -> Value {
    json!({ "requestedReviewer": { "__typename": type_name, "login": login } })
}

fn requested_team(slug: &str) -> Value {
    json!({ "requestedReviewer": { "__typename": "Team", "slug": slug } })
}

fn submitted_review(login: Option<&str>, state: &str) -> Value {
    json!({ "state": state, "author": login.map(|name| json!({ "login": name })) })
}

fn with_reviewer_connections(mut node: Value, requests: Vec<Value>, latest: Vec<Value>) -> Value {
    node["reviewRequests"] = json!({ "nodes": requests, "pageInfo": { "hasNextPage": false } });
    node["latestReviews"] = json!({ "nodes": latest, "pageInfo": { "hasNextPage": false } });
    node
}

fn github_single_node_payload(node: Value) -> Value {
    json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [node],
                "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
            }
        }
    })
}

async fn github_reviewers_for(node: Value) -> Result<Option<Vec<PullRequestReviewer>>> {
    let page = github_page_for(node).await?;
    assert_eq!(page.items.len(), 1);
    assert!(page.skipped.is_empty());
    Ok(page.items[0].reviewers.clone())
}

async fn github_skipped_for(node: Value) -> Vec<SkippedPullRequest> {
    let page = github_page_for(node).await.expect("github page");
    assert!(page.items.is_empty());
    page.skipped
}

async fn github_page_for(node: Value) -> Result<PullRequestSyncPage> {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let transport = ScriptedTransport::new(vec![
        repo_rest_response(42, "octocat/hello-world"),
        graphql_ok_response(github_single_node_payload(node), &[]),
    ]);
    let adapter = test_adapter(scope.clone(), transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let outcome = adapter.sync_pull_requests(&repo, cursor).await;
    transport.assert_exhausted(2);
    outcome?.into_available()
}

// see NGG-339: an outstanding re-request must not read as the stale verdict of
// the review it supersedes.
#[tokio::test]
async fn a_github_page_merges_requested_reviewers_over_submitted_review_states() {
    let node = with_reviewer_connections(
        make_pr_node(2001, 11, "PR With Reviewers", "OPEN", Some("author1"), None, &[]),
        vec![
            requested_user("User", "octocat"),
            requested_user("Bot", "dependabot"),
            requested_team("platform"),
        ],
        vec![
            submitted_review(Some("hubot"), "APPROVED"),
            submitted_review(Some("octocat"), "CHANGES_REQUESTED"),
        ],
    );

    let reviewers = github_reviewers_for(node).await.expect("github reviewers").expect("a set");
    assert_eq!(reviewers.len(), 4);
    assert_eq!(
        reviewers,
        vec![
            PullRequestReviewer::new(
                PullRequestReviewerKind::User,
                "dependabot",
                PullRequestReviewerState::Requested
            )
            .unwrap(),
            PullRequestReviewer::new(
                PullRequestReviewerKind::User,
                "hubot",
                PullRequestReviewerState::Approved
            )
            .unwrap(),
            PullRequestReviewer::new(
                PullRequestReviewerKind::User,
                "octocat",
                PullRequestReviewerState::Requested
            )
            .unwrap(),
            PullRequestReviewer::new(
                PullRequestReviewerKind::Team,
                "platform",
                PullRequestReviewerState::Requested
            )
            .unwrap(),
        ]
    );
}

#[tokio::test]
async fn a_github_review_without_an_author_contributes_no_reviewer() {
    let node = with_reviewer_connections(
        make_pr_node(2002, 12, "PR With A Ghost Review", "OPEN", Some("author1"), None, &[]),
        Vec::new(),
        vec![submitted_review(None, "COMMENTED"), submitted_review(Some("hubot"), "COMMENTED")],
    );

    let reviewers = github_reviewers_for(node).await.expect("github reviewers").expect("a set");
    assert_eq!(reviewers.len(), 1, "only the authored review survives: {reviewers:?}");
    assert_eq!(reviewers[0].login, "hubot");
    assert_eq!(reviewers[0].state, PullRequestReviewerState::Commented);
}

#[tokio::test]
async fn a_github_reviewer_of_an_unknown_type_skips_the_pull_request() {
    let node = with_reviewer_connections(
        make_pr_node(2003, 13, "PR With An Unknown Reviewer", "OPEN", Some("author1"), None, &[]),
        vec![json!({
            "requestedReviewer": { "__typename": "Enterprise", "login": "acme" }
        })],
        Vec::new(),
    );

    assert_eq!(
        github_skipped_for(node).await,
        vec![SkippedPullRequest { number: Some(13), reason: SkipReason::Reviewer }]
    );
}

#[tokio::test]
async fn a_github_reviewer_state_outside_the_closed_set_skips_the_pull_request() {
    let node = with_reviewer_connections(
        make_pr_node(2004, 14, "PR With An Unknown State", "OPEN", Some("author1"), None, &[]),
        Vec::new(),
        vec![submitted_review(Some("hubot"), "ESCALATED")],
    );

    assert_eq!(
        github_skipped_for(node).await,
        vec![SkippedPullRequest { number: Some(14), reason: SkipReason::Reviewer }]
    );
}

#[tokio::test]
async fn duplicate_github_latest_reviews_for_one_author_skip_the_pull_request() {
    let node = with_reviewer_connections(
        make_pr_node(2006, 16, "PR With Conflicting Reviews", "OPEN", Some("author1"), None, &[]),
        Vec::new(),
        vec![
            submitted_review(Some("octocat"), "APPROVED"),
            submitted_review(Some("octocat"), "CHANGES_REQUESTED"),
        ],
    );

    assert_eq!(
        github_skipped_for(node).await,
        vec![SkippedPullRequest { number: Some(16), reason: SkipReason::Reviewer }]
    );
}

#[tokio::test]
async fn a_truncated_github_reviewer_connection_skips_the_pull_request() {
    let mut node =
        make_pr_node(2005, 15, "PR With More Reviewers", "OPEN", Some("author1"), None, &[]);
    node["reviewRequests"] = json!({
        "nodes": [requested_user("User", "octocat")],
        "pageInfo": { "hasNextPage": true }
    });

    assert_eq!(
        github_skipped_for(node).await,
        vec![SkippedPullRequest { number: Some(15), reason: SkipReason::Reviewer }]
    );
}

async fn gitlab_reviewers_for(
    node: Value,
    graphql_data: Option<Value>,
) -> Result<Option<Vec<PullRequestReviewer>>> {
    let page = gitlab_page_for(node, graphql_data).await?;
    assert_eq!(page.items.len(), 1);
    assert!(page.skipped.is_empty());
    Ok(page.items[0].reviewers.clone())
}

async fn gitlab_skipped_for(node: Value) -> Vec<SkippedPullRequest> {
    let page = gitlab_page_for(node, None).await.expect("gitlab page");
    assert!(page.items.is_empty());
    page.skipped
}

async fn gitlab_page_for(node: Value, graphql_data: Option<Value>) -> Result<PullRequestSyncPage> {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let expected_requests = if graphql_data.is_some() { 2 } else { 1 };
    let mut replies = vec![gitlab_ok_response(json!([node]), None, &[])];
    if let Some(data) = graphql_data {
        replies.push(graphql_ok_response(data, &[]));
    }
    let transport = ScriptedTransport::new(replies);
    let clock = TestClock::new();
    let sleeper = TestSleeper::new();
    let adapter = test_gitlab_adapter(scope.clone(), transport.clone(), clock, sleeper);
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let outcome = adapter.sync_pull_requests(&repo, cursor).await;
    transport.assert_exhausted(expected_requests);
    outcome?.into_available()
}

// see NGG-339, NGG-387
#[tokio::test]
async fn a_gitlab_merge_request_maps_all_documented_reviewer_verdicts() {
    let mut node = make_gitlab_mr_node(910, 21, 42, "MR With Reviewers", "opened", None, &[]);
    let expected = [
        ("unreviewed", PullRequestReviewerState::Requested),
        ("started", PullRequestReviewerState::Pending),
        ("reviewed", PullRequestReviewerState::Commented),
        ("approved", PullRequestReviewerState::Approved),
        ("changes", PullRequestReviewerState::ChangesRequested),
        ("unapproved", PullRequestReviewerState::Requested),
        ("no-interaction", PullRequestReviewerState::Requested),
    ];
    node["reviewers"] =
        Value::Array(expected.iter().map(|(login, _)| json!({ "username": login })).collect());
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/gitlab/reviewer_verdicts.json")).unwrap();

    let reviewers =
        gitlab_reviewers_for(node, Some(fixture)).await.expect("gitlab reviewers").expect("a set");
    let population = reviewers.len();
    assert!(population > 0);
    assert_eq!(population, expected.len());
    for (reviewer, (login, state)) in reviewers.iter().zip(expected) {
        assert_eq!(reviewer.kind, PullRequestReviewerKind::User);
        assert_eq!(reviewer.login, login);
        assert_eq!(reviewer.state, state);
    }
}

#[tokio::test]
async fn a_gitlab_page_fetches_two_merge_request_verdict_sets_in_one_graphql_request() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let mut first = make_gitlab_mr_node(910, 21, 42, "First MR", "opened", None, &[]);
    first["reviewers"] = json!([{ "username": "octocat" }]);
    let mut second = make_gitlab_mr_node(911, 22, 42, "Second MR", "opened", None, &[]);
    second["reviewers"] = json!([{ "username": "hubot" }]);
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/gitlab/reviewer_page.json")).unwrap();
    let transport = ScriptedTransport::new(vec![
        gitlab_ok_response(json!([first, second]), None, &[]),
        graphql_ok_response(fixture, &[]),
    ]);
    let adapter =
        test_gitlab_adapter(scope, transport.clone(), TestClock::new(), TestSleeper::new());

    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();
    let population = page.items.len();
    assert_eq!(population, 2);
    assert_eq!(
        page.items[0].reviewers.as_ref().unwrap()[0].state,
        PullRequestReviewerState::Approved
    );
    assert_eq!(
        page.items[1].reviewers.as_ref().unwrap()[0].state,
        PullRequestReviewerState::ChangesRequested
    );
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].method(), Method::POST);
    assert_eq!(requests[1].url().as_str(), "https://gitlab.com/api/graphql");
    let payload: Value =
        serde_json::from_slice(requests[1].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["variables"]["projectPath"], "octocat/hello-world");
    assert_eq!(payload["variables"]["iids"], json!(["21", "22"]));
    assert!(payload["query"].as_str().unwrap().contains("mergeRequestInteraction { reviewState }"));
}

#[test]
fn a_gitlab_credential_accepts_only_the_exact_graphql_sibling() {
    let scope = test_gitlab_scope("12345");
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::GitLabPrivateToken,
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    let graphql = reqwest::Url::parse("https://gitlab.com/api/graphql").unwrap();
    let foreign = reqwest::Url::parse("https://gitlab.com/api/other").unwrap();

    assert!(credential.authorize(&graphql).is_ok());
    assert!(credential.authorize(&foreign).is_err());
}

#[tokio::test]
async fn a_gitlab_unknown_review_state_is_rejected() {
    let mut node = make_gitlab_mr_node(910, 21, 42, "MR", "opened", None, &[]);
    node["reviewers"] = json!([{ "username": "approved" }]);
    let mut fixture: Value =
        serde_json::from_str(include_str!("fixtures/gitlab/reviewer_verdicts.json")).unwrap();
    fixture["project"]["mergeRequests"]["nodes"][0]["reviewers"]["nodes"] = json!([{ "username": "approved", "mergeRequestInteraction": { "reviewState": "FUTURE_STATE" } }]);

    let error = gitlab_reviewers_for(node, Some(fixture)).await.expect_err("unknown state");
    assert!(error.to_string().contains("reviewState"), "{error}");
}

#[tokio::test]
async fn a_gitlab_truncated_reviewer_connection_is_rejected() {
    let mut node = make_gitlab_mr_node(910, 21, 42, "MR", "opened", None, &[]);
    node["reviewers"] = json!([{ "username": "approved" }]);
    let mut fixture: Value =
        serde_json::from_str(include_str!("fixtures/gitlab/reviewer_verdicts.json")).unwrap();
    fixture["project"]["mergeRequests"]["nodes"][0]["reviewers"]["pageInfo"]["hasNextPage"] =
        json!(true);

    let error = gitlab_reviewers_for(node, Some(fixture)).await.expect_err("truncated reviewers");
    assert!(error.to_string().contains("pageInfo"), "{error}");
}

#[tokio::test]
async fn a_gitlab_graphql_project_mismatch_is_rejected() {
    let mut node = make_gitlab_mr_node(910, 21, 42, "MR", "opened", None, &[]);
    node["reviewers"] = json!([{ "username": "approved" }]);
    let mut fixture: Value =
        serde_json::from_str(include_str!("fixtures/gitlab/reviewer_verdicts.json")).unwrap();
    fixture["project"]["fullPath"] = json!("another/project");

    let error = gitlab_reviewers_for(node, Some(fixture)).await.expect_err("foreign project");
    assert!(error.to_string().contains("identity changed"), "{error}");
}

#[tokio::test]
async fn a_gitlab_graphql_merge_request_mismatch_is_rejected() {
    let mut node = make_gitlab_mr_node(910, 21, 42, "MR", "opened", None, &[]);
    node["reviewers"] = json!([{ "username": "approved" }]);
    let mut fixture: Value =
        serde_json::from_str(include_str!("fixtures/gitlab/reviewer_verdicts.json")).unwrap();
    fixture["project"]["mergeRequests"]["nodes"][0]["iid"] = json!("99");

    let error = gitlab_reviewers_for(node, Some(fixture)).await.expect_err("foreign MR");
    assert!(error.to_string().contains("iid"), "{error}");
}

#[tokio::test]
async fn a_gitlab_graphql_reviewer_set_mismatch_is_rejected() {
    let mut node = make_gitlab_mr_node(910, 21, 42, "MR", "opened", None, &[]);
    node["reviewers"] = json!([{ "username": "octocat" }]);
    let mut fixture: Value =
        serde_json::from_str(include_str!("fixtures/gitlab/reviewer_verdicts.json")).unwrap();
    fixture["project"]["mergeRequests"]["nodes"][0]["reviewers"]["nodes"] =
        json!([{ "username": "hubot", "mergeRequestInteraction": { "reviewState": "APPROVED" } }]);

    let error = gitlab_reviewers_for(node, Some(fixture)).await.expect_err("reviewer drift");
    assert!(error.to_string().contains("reviewers.nodes"), "{error}");
}

#[tokio::test]
async fn a_gitlab_merge_request_without_a_reviewers_field_reports_no_reviewer_set() {
    let node = make_gitlab_mr_node(911, 22, 42, "MR Without Reviewers", "opened", None, &[]);
    assert!(node.get("reviewers").is_none(), "the fixture must omit the field");

    let reviewers = gitlab_reviewers_for(node, None).await.expect("gitlab reviewers");
    assert_eq!(reviewers, None);
}

#[tokio::test]
async fn a_gitlab_null_reviewers_field_reports_an_empty_set() {
    let mut node = make_gitlab_mr_node(912, 23, 42, "MR With Null Reviewers", "opened", None, &[]);
    node["reviewers"] = Value::Null;

    let reviewers =
        gitlab_reviewers_for(node, None).await.expect("gitlab reviewers").expect("a set");
    assert!(reviewers.is_empty(), "an explicit null must clear the set: {reviewers:?}");
}

#[tokio::test]
async fn a_gitlab_reviewers_field_over_the_cap_skips_the_merge_request() {
    let mut node = make_gitlab_mr_node(913, 24, 42, "MR With Too Many", "opened", None, &[]);
    let oversized: Vec<Value> = (0..=MAX_SYNC_REVIEWERS)
        .map(|index| json!({ "username": format!("reviewer-{index}") }))
        .collect();
    assert_eq!(oversized.len(), MAX_SYNC_REVIEWERS + 1);
    node["reviewers"] = Value::Array(oversized);

    assert_eq!(
        gitlab_skipped_for(node).await,
        vec![SkippedPullRequest { number: Some(24), reason: SkipReason::Reviewer }]
    );
}

#[tokio::test]
async fn an_unusable_title_skips_one_pull_request_and_normalises_control_characters() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let oversized = "x".repeat(MAX_TITLE_BYTES + 1);
    let nodes = vec![
        make_pr_node(1, 1, "tab\ttitle\u{0}", "OPEN", Some("octocat"), None, &[]),
        make_pr_node(2, 2, " \t ", "OPEN", Some("octocat"), None, &[]),
        make_pr_node(3, 3, "normal", "OPEN", Some("octocat"), None, &[]),
        make_pr_node(4, 4, &oversized, "OPEN", Some("octocat"), None, &[]),
    ];
    let data = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": nodes,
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

    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();

    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].title, "tab title");
    assert_eq!(page.items[1].title, "normal");
    assert_eq!(
        page.skipped,
        vec![
            SkippedPullRequest { number: Some(2), reason: SkipReason::EmptyTitle },
            SkippedPullRequest { number: Some(4), reason: SkipReason::OversizedTitle },
        ]
    );
}

#[tokio::test]
async fn a_gitlab_unusable_title_skips_one_merge_request() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let items = json!([
        make_gitlab_mr_node(900, 7, 42, "tab\ttitle", "opened", Some("author1"), &[]),
        make_gitlab_mr_node(901, 8, 42, "", "opened", Some("author1"), &[]),
    ]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(items, None, &[])]);
    let adapter =
        test_gitlab_adapter(scope.clone(), transport.clone(), TestClock::new(), TestSleeper::new());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());

    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();

    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].title, "tab title");
    assert_eq!(
        page.skipped,
        vec![SkippedPullRequest { number: Some(8), reason: SkipReason::EmptyTitle }]
    );
}

fn github_node_with(mutate: impl FnOnce(&mut Value), id: i64, number: u32) -> Value {
    let mut node = make_pr_node(id, number, "title", "OPEN", Some("octocat"), None, &[]);
    mutate(&mut node);
    node
}

#[tokio::test]
async fn each_unusable_record_field_skips_exactly_that_github_pull_request() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let nodes = vec![
        github_node_with(|_| {}, 1, 1),
        github_node_with(|node| node["labels"]["nodes"] = json!([{ "name": "" }]), 2, 2),
        github_node_with(
            |node| {
                node["reviewRequests"]["nodes"] = json!([
                    { "requestedReviewer": { "__typename": "User", "login": "a/b" } }
                ])
            },
            3,
            3,
        ),
        github_node_with(|node| node["number"] = json!(0), 4, 4),
        github_node_with(|node| node["fullDatabaseId"] = json!({}), 5, 5),
        github_node_with(|node| node["author"] = json!({ "login": "" }), 6, 6),
        github_node_with(|node| node["headRefName"] = json!("bad\u{0}ref"), 7, 7),
        github_node_with(|_| {}, 1, 8),
    ];
    let data = json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": nodes,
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

    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();

    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].number, 1);
    assert_eq!(
        page.skipped,
        vec![
            SkippedPullRequest { number: Some(2), reason: SkipReason::Label },
            SkippedPullRequest { number: Some(3), reason: SkipReason::Reviewer },
            SkippedPullRequest { number: None, reason: SkipReason::Number },
            SkippedPullRequest { number: Some(5), reason: SkipReason::DatabaseId },
            SkippedPullRequest { number: Some(6), reason: SkipReason::Text },
            SkippedPullRequest { number: Some(7), reason: SkipReason::Text },
            SkippedPullRequest { number: Some(8), reason: SkipReason::DuplicateId },
        ]
    );
}

#[tokio::test]
async fn each_unusable_record_field_skips_exactly_that_gitlab_merge_request() {
    let scope = test_gitlab_scope("12345");
    let repo = test_repository(&scope, 42);
    let good = make_gitlab_mr_node(900, 7, 42, "title", "opened", Some("author1"), &[]);
    let mut bad_label = make_gitlab_mr_node(901, 8, 42, "title", "opened", Some("author1"), &[]);
    bad_label["labels"] = json!([""]);
    let mut bad_number = make_gitlab_mr_node(902, 9, 42, "title", "opened", Some("author1"), &[]);
    bad_number["iid"] = json!(0);
    let mut bad_id = make_gitlab_mr_node(903, 10, 42, "title", "opened", Some("author1"), &[]);
    bad_id["id"] = json!({});
    let bad_author = make_gitlab_mr_node(904, 11, 42, "title", "opened", Some(""), &[]);
    let mut bad_branch = make_gitlab_mr_node(905, 12, 42, "title", "opened", Some("author1"), &[]);
    bad_branch["target_branch"] = json!("bad\u{0}ref");
    let mut bad_reviewer = make_gitlab_mr_node(906, 13, 42, "title", "opened", Some("a"), &[]);
    bad_reviewer["reviewers"] = json!([{ "username": "a/b" }]);
    let duplicate = make_gitlab_mr_node(900, 14, 42, "title", "opened", Some("author1"), &[]);
    let items = json!([
        good,
        bad_label,
        bad_number,
        bad_id,
        bad_author,
        bad_branch,
        bad_reviewer,
        duplicate
    ]);
    let transport = ScriptedTransport::new(vec![gitlab_ok_response(items, None, &[])]);
    let adapter =
        test_gitlab_adapter(scope.clone(), transport.clone(), TestClock::new(), TestSleeper::new());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());

    let page = adapter.sync_pull_requests(&repo, cursor).await.unwrap().into_available().unwrap();

    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].number, 7);
    assert_eq!(
        page.skipped,
        vec![
            SkippedPullRequest { number: Some(8), reason: SkipReason::Label },
            SkippedPullRequest { number: None, reason: SkipReason::Number },
            SkippedPullRequest { number: Some(10), reason: SkipReason::DatabaseId },
            SkippedPullRequest { number: Some(11), reason: SkipReason::Text },
            SkippedPullRequest { number: Some(12), reason: SkipReason::Text },
            SkippedPullRequest { number: Some(13), reason: SkipReason::Reviewer },
            SkippedPullRequest { number: Some(14), reason: SkipReason::DuplicateId },
        ]
    );
}
