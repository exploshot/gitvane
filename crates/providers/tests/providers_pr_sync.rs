use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    },
    sync::{
        MAX_TITLE_BYTES, PullRequestLabel, PullRequestReviewer, PullRequestReviewerKind,
        PullRequestReviewerState, PullRequestSyncCursor, PullRequestSyncPage, PullRequestSyncState,
        SkipReason, SkippedPullRequest,
    },
    time::{Clock, SleepFuture, Sleeper, Timestamp},
};
use providers::github::GithubAdapter;
use providers::gitlab::{GitlabAdapter, GitlabCachedChangeSize, GitlabChangeSize};
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
    jitter::Jitter, origin::InstanceOrigin, rate_limit::RateLimitLedger,
};
use reqwest::{
    Method, Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::Result;
use shared_types::pull_request_change_size::ChangeSizeStatus;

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

struct TestSleeper(Mutex<Vec<Duration>>);
impl TestSleeper {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Vec::new())))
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

fn test_adapter(scope: AccountScope, transport: Arc<ScriptedTransport>) -> GithubAdapter {
    let token = ApiToken::new(FIXTURE_TOKEN).unwrap();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        token,
    )
    .unwrap();
    let client = ApiClient::new(credential, transport, SpendCaller::ManualRefresh)
        .unwrap()
        .with_retry_environment(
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
    let client = ApiClient::new(credential, transport, SpendCaller::ManualRefresh)
        .unwrap()
        .with_retry_environment(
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
    let author_val = author.map(|login| json!({ "__typename": "User", "login": login }));
    let label_nodes: Vec<Value> =
        labels.iter().map(|name| json!({ "name": name, "color": "ededed" })).collect();
    json!({
        "fullDatabaseId": id.to_string(),
        "number": number,
        "title": title,
        "state": state,
        "isDraft": false,
        "body": "",
        "changedFiles": 0,
        "totalCommentsCount": null,
        "headRefOid": OID_A,
        "baseRefOid": OID_B,
        "headRefName": "head",
        "isCrossRepository": false,
        "baseRefName": "base",
        "author": author_val,
        "reviewDecision": decision,
        "updatedAt": "2026-09-12T12:00:00Z",
        "createdAt": "2026-09-12T12:00:00Z",
        "closedAt": null,
        "mergedAt": null,
        "reviews": { "totalCount": 0, "nodes": [] },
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
async fn test_cloud_github_sync_two_pages_120_items() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);

    let mut page1_nodes = Vec::new();
    for i in 1..=100 {
        let id = 5_000_000_000 + i as i64;
        let mut node = make_pr_node(
            id,
            i,
            &format!("Pull Request #{i}"),
            "OPEN",
            Some("octocat"),
            Some("APPROVED"),
            &["bug"],
        );
        if i == 1 {
            node["createdAt"] = json!("2026-09-10T12:00:00Z");
            node["reviews"] = json!({ "totalCount": 0, "nodes": [] });
            node["assignees"]["nodes"] =
                json!([{ "login": "octocat", "avatarUrl": "https://example.com/o.png" }]);
            node["statusCheckRollup"] = json!({
                "state": "FAILURE",
                "contexts": {
                    "checkRunCountsByState": null,
                    "statusContextCountsByState": null
                }
            });
            node["mergeable"] = json!("CONFLICTING");
            node["stackEntry"] = json!({ "position": 1, "stack": { "number": 1, "size": 3 } });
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
        graphql_ok_response(page1_graphql, &[("x-ratelimit-remaining", "4999")]),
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
    assert!(page2.items[0].facts.presence.ci_status);
    assert_eq!(page2.items[0].facts.ci_status, None);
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
    assert_eq!(requests.len(), 2);

    let req_page1_gql = &requests[0];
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
    assert_eq!(body1["variables"]["states"], serde_json::json!(["OPEN", "MERGED", "CLOSED"]));
    assert_eq!(body1["variables"]["owner"], "octocat");
    assert_eq!(body1["variables"]["name"], "hello-world");
    assert_eq!(body1["variables"]["pageSize"], 100);
    assert_eq!(body1["variables"]["labelSize"], 100);
    assert_eq!(body1["variables"]["reviewerSize"], 100);
    assert!(body1["variables"]["cursor"].is_null());

    let req_page2_gql = &requests[1];
    let body2: Value =
        serde_json::from_slice(req_page2_gql.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(body2["variables"]["cursor"], "cursor_page_1");

    drop(requests);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn an_empty_200_answer_is_retried_then_reported_as_transient() {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let empty =
        || Ok(HttpResponse { status: StatusCode::OK, headers: HeaderMap::new(), body: Vec::new() });
    let mut replies = Vec::new();
    let attempts = providers::transport::backoff::MAX_RETRY_ATTEMPTS as usize;
    assert!(attempts >= 2);
    replies.extend((0..attempts).map(|_| empty()));
    let transport = ScriptedTransport::new(replies);
    let adapter = test_adapter(scope, transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let message = adapter.sync_pull_requests(&repo, cursor).await.unwrap_err().to_string();
    assert!(message.contains("empty response"), "{message}");
    assert!(!message.contains("validation"), "{message}");
    transport.assert_exhausted(attempts);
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
            "https://gitlab.com/api/v4/projects/42/merge_requests?per_page=100&state=all&with_merge_status_recheck=true&order_by=created_at&sort=asc&with_labels_details=true&page=2"
        )
    );

    let page2 = adapter.sync_pull_requests(&repo, cursor2).await.unwrap().into_available().unwrap();
    let pop2 = page2.items.len();
    assert_eq!(pop2, 1);
    assert!(page2.next.is_none());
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

fn requested_user(type_name: &str, login: &str) -> Value {
    json!({ "requestedReviewer": {
        "__typename": type_name, "login": login, "avatarUrl": "https://example.com/a.png"
    } })
}

fn requested_team(slug: &str) -> Value {
    json!({ "requestedReviewer": { "__typename": "Team", "slug": slug } })
}

fn submitted_review(login: Option<&str>, state: &str) -> Value {
    json!({ "state": state, "author": login.map(|name| json!({
        "__typename": "User", "login": name, "avatarUrl": "https://example.com/a.png"
    })) })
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

async fn github_page_for(node: Value) -> Result<PullRequestSyncPage> {
    let scope = test_cloud_scope("12345");
    let repo = test_repository(&scope, 42);
    let transport =
        ScriptedTransport::new(vec![graphql_ok_response(github_single_node_payload(node), &[])]);
    let adapter = test_adapter(scope.clone(), transport.clone());
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repo.remote_id());
    let outcome = adapter.sync_pull_requests(&repo, cursor).await;
    transport.assert_exhausted(1);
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

async fn gitlab_reviewers_for(
    node: Value,
    graphql_data: Option<Value>,
) -> Result<Option<Vec<PullRequestReviewer>>> {
    let page = gitlab_page_for(node, graphql_data).await?;
    assert_eq!(page.items.len(), 1);
    assert!(page.skipped.is_empty());
    Ok(page.items[0].reviewers.clone())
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
    let transport = ScriptedTransport::new(vec![graphql_ok_response(data, &[])]);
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
        github_node_with(
            |node| node["labels"]["nodes"] = json!([{ "name": "", "color": "ededed" }]),
            2,
            2,
        ),
        github_node_with(
            |node| {
                node["reviewRequests"]["nodes"] = json!([
                    { "requestedReviewer": {
                        "__typename": "User", "login": "a/b",
                        "avatarUrl": "https://example.com/a.png"
                    } }
                ])
            },
            3,
            3,
        ),
        github_node_with(|node| node["number"] = json!(0), 4, 4),
        github_node_with(|node| node["fullDatabaseId"] = json!("0"), 5, 5),
        github_node_with(
            |node| node["author"] = json!({ "__typename": "User", "login": "" }),
            6,
            6,
        ),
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
    let transport = ScriptedTransport::new(vec![graphql_ok_response(data, &[])]);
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
