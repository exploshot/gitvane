use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    capability::CapabilityOutcome,
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::{MAX_INBOX_CURSOR_BYTES, PullRequestInboxCursor, PullRequestInboxPage},
    time::{Clock, SleepFuture, Sleeper},
};
use providers::github::GithubAdapter;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
    jitter::Jitter, origin::InstanceOrigin, rate_limit::RateLimitLedger,
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::{PrInboxBucket, PrInboxStateScope};

const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NOW_SECONDS: i64 = 1_700_000_000;
const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const ACCOUNT: &str = "12345";
const VIEWER_LOGIN: &str = "octocat";
const GRAPHQL_URL: &str = "https://api.github.com/graphql";
const AUTHORED_SEARCH: &str = "is:pr is:open archived:false author:@me sort:created-desc";
const REVIEW_REQUESTED_SEARCH: &str =
    "is:pr is:open archived:false review-requested:@me sort:created-desc";
const BUCKET_MISMATCH_REASON: &str = "pull request inbox item does not match the requested bucket";
const VIEWER_MISMATCH_REASON: &str =
    "pull request inbox viewer does not match the authenticated account";
const MAX_GITHUB_GRAPHQL_NODES: u64 = 500_000;
const SECONDARY_LIMIT_BODY: &str =
    "{\"message\":\"You have exceeded a secondary rate limit. Please wait a few minutes.\"}";

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn bodies(&self) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| {
                let bytes = request.body().and_then(|body| body.as_bytes()).unwrap();
                serde_json::from_slice(bytes).unwrap()
            })
            .collect()
    }

    fn urls(&self) -> Vec<String> {
        self.requests.lock().unwrap().iter().map(|request| request.url().to_string()).collect()
    }

    fn assert_exhausted(&self, expected_requests: usize) {
        let population = self.requests.lock().unwrap().len();
        assert!(population >= 1);
        assert_eq!(population, expected_requests);
        assert!(self.replies.lock().unwrap().is_empty());
    }

    fn assert_zero_requests(&self) {
        assert_eq!(self.requests.lock().unwrap().len(), 0);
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

impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

struct AdvancingSleeper {
    clock: Arc<TestClock>,
}

impl Sleeper for AdvancingSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        self.clock.0.fetch_add(duration.as_secs() as i64, Ordering::SeqCst);
        Box::pin(async {})
    }
}

struct TestJitter;

impl Jitter for TestJitter {
    fn millis_upto(&self, _ceiling_millis: u64) -> Result<u64> {
        Ok(0)
    }
}

fn scope_at(api: &str, web: &str, deployment: Deployment) -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        deployment,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    );
    AccountScope::new(instance, AccountId::new(ACCOUNT).unwrap())
}

fn cloud_scope() -> AccountScope {
    scope_at("https://api.github.com", "https://github.com", Deployment::Cloud)
}

fn adapter(scope: &AccountScope, transport: Arc<ScriptedTransport>) -> GithubAdapter {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    let clock = Arc::new(TestClock(AtomicI64::new(NOW_SECONDS)));
    let sleeper = Arc::new(AdvancingSleeper { clock: clock.clone() });
    let client = ApiClient::new(credential, transport, SpendCaller::ManualRefresh)
        .unwrap()
        .with_retry_environment(
            Arc::new(RateLimitLedger::new().unwrap()),
            clock,
            sleeper,
            Arc::new(TestJitter),
        );
    GithubAdapter::new(client).unwrap()
}

fn raw_reply(status: StatusCode, body: Vec<u8>, headers: &[(&str, &str)]) -> TransportResult {
    let mut header_map = HeaderMap::new();
    for (name, value) in headers {
        header_map.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    Ok(HttpResponse { status, headers: header_map, body })
}

fn search_reply(nodes: Vec<Value>, end_cursor: Option<&str>) -> TransportResult {
    let body = json!({
        "data": {
            "viewer": { "databaseId": ACCOUNT.parse::<u64>().unwrap(), "login": VIEWER_LOGIN },
            "search": {
                "nodes": nodes,
                "pageInfo": { "hasNextPage": end_cursor.is_some(), "endCursor": end_cursor }
            }
        }
    });
    raw_reply(
        StatusCode::OK,
        serde_json::to_vec(&body).unwrap(),
        &[("x-ratelimit-remaining", "4999"), ("x-ratelimit-limit", "5000")],
    )
}

struct Node {
    id: i64,
    number: u32,
    state: &'static str,
    draft: bool,
    repository_id: u64,
    full_path: &'static str,
    archived: bool,
}

impl Node {
    fn open(id: i64, number: u32, repository_id: u64, full_path: &'static str) -> Self {
        Self { id, number, state: "OPEN", draft: false, repository_id, full_path, archived: false }
    }

    fn json(&self) -> Value {
        json!({
            "__typename": "PullRequest",
            "fullDatabaseId": self.id.to_string(),
            "number": self.number,
            "title": format!("PR {}", self.number),
            "body": "",
            "state": self.state,
            "isDraft": self.draft,
            "headRefOid": OID_A,
            "baseRefOid": OID_B,
            "headRefName": "head",
            "isCrossRepository": false,
            "baseRefName": "base",
            "author": { "__typename": "User", "login": VIEWER_LOGIN },
            "assignees": { "nodes": [], "pageInfo": { "hasNextPage": false } },
            "additions": 0,
            "deletions": 0,
            "mergeable": "UNKNOWN",
            "statusCheckRollup": Value::Null,
            "stackEntry": Value::Null,
            "reviewDecision": Value::Null,
            "updatedAt": "2026-09-12T12:00:00Z",
            "repository": {
                "databaseId": self.repository_id,
                "nameWithOwner": self.full_path,
                "isArchived": self.archived,
            },
            "labels": { "nodes": [], "pageInfo": { "hasNextPage": false } },
            "reviewRequests": { "nodes": [], "pageInfo": { "hasNextPage": false } },
            "latestReviews": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        })
    }
}

async fn fetch(
    adapter: &GithubAdapter,
    bucket: PrInboxBucket,
    cursor: PullRequestInboxCursor,
) -> Result<PullRequestInboxPage> {
    match adapter.list_pull_request_inbox_page(bucket, cursor).await? {
        CapabilityOutcome::Available(page) => Ok(page),
        CapabilityOutcome::Unavailable { .. } => panic!("inbox unexpectedly unavailable"),
    }
}

async fn fetch_first(
    adapter: &GithubAdapter,
    bucket: PrInboxBucket,
) -> Result<PullRequestInboxPage> {
    fetch(
        adapter,
        bucket,
        PullRequestInboxCursor::first(adapter.scope(), bucket, PrInboxStateScope::Open),
    )
    .await
}

fn assert_validation(result: Result<PullRequestInboxPage>) {
    assert!(matches!(result, Err(Error::Validation { .. })), "{result:?}");
}

fn assert_validation_reason(result: Result<PullRequestInboxPage>, expected: &str) {
    match result {
        Err(Error::Validation { reason }) => assert_eq!(reason, expected),
        other => panic!("expected {expected}: {other:?}"),
    }
}

#[tokio::test]
async fn eighty_one_pr_inbox_uses_three_batched_provider_requests() {
    const INBOX_ITEMS: usize = 81;
    const PAGE_ITEMS: usize = 40;
    const EXPECTED_REQUESTS: usize = 3;
    const REPOSITORY_ID: u64 = 42;
    const REPOSITORY_PATH: &str = "octocat/hello-world";
    const FIRST_CURSOR: &str = "first-page";
    const SECOND_CURSOR: &str = "second-page";
    let scope = cloud_scope();
    let nodes: Vec<Value> = (1..=INBOX_ITEMS)
        .map(|number| {
            Node::open(number as i64, number as u32, REPOSITORY_ID, REPOSITORY_PATH).json()
        })
        .collect();
    assert_eq!(nodes.len(), INBOX_ITEMS);
    let transport = ScriptedTransport::new(vec![
        search_reply(nodes[..PAGE_ITEMS].to_vec(), Some(FIRST_CURSOR)),
        search_reply(nodes[PAGE_ITEMS..PAGE_ITEMS * 2].to_vec(), Some(SECOND_CURSOR)),
        search_reply(nodes[PAGE_ITEMS * 2..].to_vec(), None),
    ]);
    let adapter = adapter(&scope, transport.clone());
    let mut cursor = PullRequestInboxCursor::first(
        adapter.scope(),
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
    );
    let mut observed = 0;
    loop {
        let page = fetch(&adapter, PrInboxBucket::Authored, cursor).await.unwrap();
        observed += page.items().len();
        match page.next() {
            Some(next) => cursor = next.clone(),
            None => break,
        }
    }
    assert_eq!(observed, INBOX_ITEMS);
    transport.assert_exhausted(EXPECTED_REQUESTS);
}

#[tokio::test]
async fn an_authored_page_spans_repositories_and_sends_the_authored_search() {
    let scope = cloud_scope();
    let nodes = vec![
        Node::open(5001, 1, 42, "octocat/hello-world").json(),
        Node::open(5002, 2, 42, "octocat/hello-world").json(),
        Node::open(5003, 7, 43, "octo-org/api").json(),
    ];
    let transport = ScriptedTransport::new(vec![search_reply(nodes, None)]);
    let adapter = adapter(&scope, transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();

    const EXPECTED_ITEMS: usize = 3;
    const EXPECTED_REPOSITORIES: usize = 2;
    assert_eq!(page.items().len(), EXPECTED_ITEMS);
    let repositories: HashSet<_> =
        page.items().iter().map(|item| item.repository.remote_id().clone()).collect();
    assert_eq!(repositories.len(), EXPECTED_REPOSITORIES);
    assert_eq!(page.items()[2].repository.locator().name(), "api");
    assert!(page.next().is_none());
    assert_eq!(page.rate_limit().remaining, Some(4999));
    let bodies = transport.bodies();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["variables"]["search"], AUTHORED_SEARCH);
    assert_eq!(bodies[0]["variables"]["cursor"], Value::Null);
    assert_eq!(transport.urls(), vec![GRAPHQL_URL.to_owned()]);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_review_requested_page_sends_the_team_inclusive_search() {
    let scope = cloud_scope();
    let mut direct = Node::open(6001, 3, 42, "octocat/hello-world").json();
    direct["reviewRequests"]["nodes"] = json!([{
        "requestedReviewer": { "__typename": "User", "login": VIEWER_LOGIN }
    }]);
    let mut team = Node::open(6003, 5, 42, "octocat/hello-world").json();
    team["reviewRequests"]["nodes"] = json!([{
        "requestedReviewer": {
            "__typename": "Team",
            "slug": "reviewers"
        }
    }]);
    let transport = ScriptedTransport::new(vec![search_reply(vec![direct, team], None)]);
    let adapter = adapter(&scope, transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::ReviewRequested).await.unwrap();

    const EXPECTED_ITEMS: usize = 2;
    assert_eq!(page.items().len(), EXPECTED_ITEMS);
    let bodies = transport.bodies();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["variables"]["search"], REVIEW_REQUESTED_SEARCH);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn inbox_rejects_items_outside_the_authenticated_viewers_bucket() {
    let scope = cloud_scope();
    let mut other_author = Node::open(6004, 6, 42, "octocat/hello-world").json();
    other_author["author"]["login"] = json!("someone-else");
    let mut other_reviewer = Node::open(6005, 7, 42, "octocat/hello-world").json();
    other_reviewer["reviewRequests"]["nodes"] = json!([{
        "requestedReviewer": { "__typename": "User", "login": "someone-else" }
    }]);
    let transport = ScriptedTransport::new(vec![
        search_reply(vec![other_author], None),
        search_reply(vec![other_reviewer], None),
        raw_reply(
            StatusCode::OK,
            serde_json::to_vec(&json!({
                "data": {
                    "viewer": { "databaseId": 99999, "login": VIEWER_LOGIN },
                    "search": {
                        "nodes": [Node::open(6007, 9, 42, "octocat/hello-world").json()],
                        "pageInfo": { "hasNextPage": false, "endCursor": Value::Null }
                    }
                }
            }))
            .unwrap(),
            &[],
        ),
    ]);
    let adapter = adapter(&scope, transport.clone());

    assert_validation_reason(
        fetch_first(&adapter, PrInboxBucket::Authored).await,
        BUCKET_MISMATCH_REASON,
    );
    assert_validation_reason(
        fetch_first(&adapter, PrInboxBucket::ReviewRequested).await,
        BUCKET_MISMATCH_REASON,
    );
    assert_validation_reason(
        fetch_first(&adapter, PrInboxBucket::Authored).await,
        VIEWER_MISMATCH_REASON,
    );
    const EXPECTED_REQUESTS: usize = 3;
    transport.assert_exhausted(EXPECTED_REQUESTS);
}

#[tokio::test]
async fn inbox_query_requests_view_and_row_facts() {
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![search_reply(
        vec![Node::open(6002, 4, 42, "octocat/hello-world").json()],
        None,
    )]);
    let adapter = adapter(&scope, transport.clone());
    let page = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();
    assert!(!page.items().is_empty());
    let bodies = transport.bodies();
    assert!(!bodies.is_empty());
    let variables = &bodies[0]["variables"];
    let page_size = variables["pageSize"].as_u64().expect("page size");
    let label_size = variables["labelSize"].as_u64().expect("label size");
    let reviewer_size = variables["reviewerSize"].as_u64().expect("reviewer size");
    assert!(page_size >= 1);
    assert!(
        page_size * (1 + label_size + reviewer_size * 3 + reviewer_size * reviewer_size)
            < MAX_GITHUB_GRAPHQL_NODES
    );
    let query = bodies[0]["query"].as_str().expect("query");
    assert!(query.contains("viewer { databaseId login }"));
    assert!(query.contains("assignees("));
    assert!(!query.contains("members("));
    assert!(query.contains("statusCheckRollup"));
    assert!(query.contains("mergeable"));
    assert!(query.contains("stackEntry"));
    assert!(query.contains("additions"));
    assert!(query.contains("deletions"));
    assert!(query.contains("headRefName"));
    assert!(query.contains("baseRefName"));
}

#[tokio::test]
async fn drafts_are_listed_and_flagged() {
    let scope = cloud_scope();
    let mut draft = Node::open(7001, 1, 42, "octocat/hello-world");
    draft.draft = true;
    let ready = Node::open(7002, 2, 42, "octocat/hello-world");
    let transport =
        ScriptedTransport::new(vec![search_reply(vec![draft.json(), ready.json()], None)]);
    let adapter = adapter(&scope, transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();

    const EXPECTED_ITEMS: usize = 2;
    const EXPECTED_DRAFTS: usize = 1;
    assert_eq!(page.items().len(), EXPECTED_ITEMS);
    let drafts = page.items().iter().filter(|item| item.is_draft).count();
    assert_eq!(drafts, EXPECTED_DRAFTS);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn ngg_4163_inbox_rows_carry_the_pull_request_description() {
    const DESCRIPTION: &str = "Fixes the flaky sync";
    let scope = cloud_scope();
    let mut node = Node::open(7101, 3, 42, "octocat/hello-world").json();
    node["body"] = json!(DESCRIPTION);
    let transport = ScriptedTransport::new(vec![search_reply(vec![node], None)]);
    let adapter = adapter(&scope, transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();

    assert_eq!(page.items().len(), 1);
    assert_eq!(page.items()[0].item.display.description.as_deref(), Some(DESCRIPTION));
    let query = transport.bodies()[0]["query"].as_str().expect("query").to_owned();
    assert!(query.contains("body"));
}

#[tokio::test]
async fn archived_repositories_and_closed_pull_requests_are_excluded() {
    let scope = cloud_scope();
    let mut archived = Node::open(8001, 1, 44, "octocat/old");
    archived.archived = true;
    let mut merged = Node::open(8002, 2, 42, "octocat/hello-world");
    merged.state = "MERGED";
    let listed = Node::open(8003, 3, 42, "octocat/hello-world");
    let nodes = vec![archived.json(), merged.json(), listed.json()];
    const EXPECTED_RETURNED: usize = 3;
    assert_eq!(nodes.len(), EXPECTED_RETURNED);
    let transport = ScriptedTransport::new(vec![search_reply(nodes, None)]);
    let adapter = adapter(&scope, transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();

    const EXPECTED_LISTED: usize = 1;
    assert_eq!(page.items().len(), EXPECTED_LISTED);
    assert_eq!(page.items()[0].item.full_database_id.as_i64(), 8003);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_next_page_advances_the_cursor_and_the_last_page_ends_the_walk() {
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![
        search_reply(
            vec![Node::open(9001, 1, 42, "octocat/hello-world").json()],
            Some("Y3Vyc29yOjE="),
        ),
        search_reply(vec![Node::open(9002, 2, 42, "octocat/hello-world").json()], None),
    ]);
    let adapter = adapter(&scope, transport.clone());

    let first = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();
    let next = first.next().cloned().unwrap();
    assert_eq!(next.checkpoint(), Some("Y3Vyc29yOjE="));
    assert_eq!(next.bucket(), PrInboxBucket::Authored);
    let last = fetch(&adapter, PrInboxBucket::Authored, next).await.unwrap();

    assert!(last.next().is_none());
    let bodies = transport.bodies();
    const EXPECTED_PAGES: usize = 2;
    assert_eq!(bodies.len(), EXPECTED_PAGES);
    assert_eq!(bodies[1]["variables"]["cursor"], "Y3Vyc29yOjE=");
    transport.assert_exhausted(EXPECTED_PAGES);
}

#[tokio::test]
async fn a_repeated_cursor_is_rejected() {
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![search_reply(
        vec![Node::open(9101, 1, 42, "octocat/hello-world").json()],
        Some("c2FtZQ=="),
    )]);
    let adapter = adapter(&scope, transport.clone());
    let cursor = PullRequestInboxCursor::next(
        adapter.scope(),
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
        "c2FtZQ==",
    )
    .unwrap();

    assert_validation(fetch(&adapter, PrInboxBucket::Authored, cursor).await);
    transport.assert_exhausted(1);

    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![
        search_reply(vec![], Some("cursor_cycle_a")),
        search_reply(vec![], Some("cursor_cycle_b")),
        search_reply(vec![], Some("cursor_cycle_a")),
    ]);
    let cycle_adapter = self::adapter(&scope, transport.clone());
    let first = fetch_first(&cycle_adapter, PrInboxBucket::Authored).await.unwrap();
    let second = fetch(&cycle_adapter, PrInboxBucket::Authored, first.next().cloned().unwrap())
        .await
        .unwrap();
    let cycle_error =
        fetch(&cycle_adapter, PrInboxBucket::Authored, second.next().cloned().unwrap()).await;

    assert_validation(cycle_error);
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn a_cursor_for_another_bucket_or_account_sends_no_request() {
    let scope = cloud_scope();
    let other = scope_at("https://api.github.com", "https://github.com", Deployment::Cloud);
    let other_account = AccountScope::new(other.instance().clone(), AccountId::new("999").unwrap());
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = adapter(&scope, transport.clone());

    let cases = [
        (
            PrInboxBucket::Authored,
            PullRequestInboxCursor::first(
                adapter.scope(),
                PrInboxBucket::ReviewRequested,
                PrInboxStateScope::Open,
            ),
        ),
        (
            PrInboxBucket::Authored,
            PullRequestInboxCursor::first(
                &other_account,
                PrInboxBucket::Authored,
                PrInboxStateScope::Open,
            ),
        ),
    ];
    const EXPECTED_CASES: usize = 2;
    assert_eq!(cases.len(), EXPECTED_CASES);
    for (bucket, cursor) in cases {
        assert_validation(fetch(&adapter, bucket, cursor).await);
    }
    transport.assert_zero_requests();
}

#[tokio::test]
async fn an_oversized_cursor_is_rejected() {
    let scope = cloud_scope();
    let oversized = "a".repeat(MAX_INBOX_CURSOR_BYTES + 1);
    assert!(
        PullRequestInboxCursor::next(
            &scope,
            PrInboxBucket::Authored,
            PrInboxStateScope::Open,
            &oversized
        )
        .is_err()
    );

    let transport = ScriptedTransport::new(vec![search_reply(
        vec![Node::open(9201, 1, 42, "octocat/hello-world").json()],
        Some(&oversized),
    )]);
    let adapter = adapter(&scope, transport.clone());

    assert_validation(fetch_first(&adapter, PrInboxBucket::Authored).await);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn malformed_search_payloads_are_rejected() {
    let scope = cloud_scope();
    let mut wrong_type = Node::open(1, 1, 42, "octocat/hello-world").json();
    wrong_type["__typename"] = json!("Issue");
    let traversal = Node::open(2, 1, 42, "octocat/..").json();
    let nested = Node::open(3, 1, 42, "group/sub/project").json();
    let zero_repository = Node::open(4, 1, 0, "octocat/hello-world").json();
    let mut missing_draft = Node::open(5, 1, 42, "octocat/hello-world").json();
    missing_draft.as_object_mut().unwrap().remove("isDraft");
    let mut null_repository = Node::open(6, 1, 42, "octocat/hello-world").json();
    null_repository["repository"] = Value::Null;
    let duplicate = vec![
        Node::open(7, 1, 42, "octocat/hello-world").json(),
        Node::open(7, 2, 42, "octocat/hello-world").json(),
    ];
    let oversized: Vec<Value> = (1..=101)
        .map(|n| Node::open(1_000 + i64::from(n), n, 42, "octocat/hello-world").json())
        .collect();
    let pages: Vec<Vec<Value>> = vec![
        vec![wrong_type],
        vec![traversal],
        vec![nested],
        vec![zero_repository],
        vec![missing_draft],
        vec![null_repository],
        vec![Value::Null],
        duplicate,
        oversized,
    ];
    const EXPECTED_CASES: usize = 9;
    assert_eq!(pages.len(), EXPECTED_CASES);
    let mut replies: Vec<TransportResult> =
        pages.into_iter().map(|nodes| search_reply(nodes, None)).collect();
    replies.push(raw_reply(
        StatusCode::OK,
        serde_json::to_vec(&json!({ "data": { "search": Value::Null } })).unwrap(),
        &[],
    ));
    replies.push(raw_reply(
        StatusCode::OK,
        serde_json::to_vec(&json!({
            "data": { "search": { "nodes": [], "pageInfo": { "hasNextPage": true, "endCursor": Value::Null } } }
        }))
        .unwrap(),
        &[],
    ));
    const EXPECTED_REQUESTS: usize = EXPECTED_CASES + 2;
    assert_eq!(replies.len(), EXPECTED_REQUESTS);
    let transport = ScriptedTransport::new(replies);
    let adapter = adapter(&scope, transport.clone());

    for _ in 0..EXPECTED_REQUESTS {
        assert_validation(fetch_first(&adapter, PrInboxBucket::Authored).await);
    }
    transport.assert_exhausted(EXPECTED_REQUESTS);
}

#[tokio::test]
async fn graphql_errors_with_data_are_a_provider_error() {
    let scope = cloud_scope();
    let body = json!({
        "errors": [{ "message": "search failed" }],
        "data": { "search": { "nodes": [], "pageInfo": { "hasNextPage": false, "endCursor": Value::Null } } }
    });
    let transport = ScriptedTransport::new(vec![raw_reply(
        StatusCode::OK,
        serde_json::to_vec(&body).unwrap(),
        &[],
    )]);
    let adapter = adapter(&scope, transport.clone());

    let result = fetch_first(&adapter, PrInboxBucket::Authored).await;

    let Err(Error::Provider { detail, .. }) = result else {
        panic!("expected GraphQL provider failure: {result:?}");
    };
    assert_eq!(
        detail,
        "the provider returned GraphQL errors for the query; operation=PullRequestInboxPage; errors=1; categories=unknown; paths=unknown; signals=type:absent;code:absent;path:absent;message:present"
    );
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_self_hosted_instance_is_unavailable_without_a_request() {
    let scope =
        scope_at("https://ghes.internal/api/v3", "https://ghes.internal", Deployment::SelfHosted);
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = adapter(&scope, transport.clone());
    let cursor = PullRequestInboxCursor::first(
        adapter.scope(),
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
    );

    let outcome =
        adapter.list_pull_request_inbox_page(PrInboxBucket::Authored, cursor).await.unwrap();

    assert!(matches!(outcome, CapabilityOutcome::Unavailable { .. }));
    transport.assert_zero_requests();
}

#[tokio::test]
async fn a_custom_cloud_origin_is_rejected_without_a_request() {
    let scope = scope_at("https://custom.github.com", "https://github.com", Deployment::Cloud);
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = adapter(&scope, transport.clone());
    let cursor = PullRequestInboxCursor::first(
        adapter.scope(),
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
    );

    let result = adapter.list_pull_request_inbox_page(PrInboxBucket::Authored, cursor).await;

    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "custom GitHub origin is not supported for the inbox"
    ));
    transport.assert_zero_requests();
}

#[tokio::test]
async fn a_transient_503_is_retried_as_a_read() {
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![
        raw_reply(StatusCode::SERVICE_UNAVAILABLE, b"unavailable".to_vec(), &[]),
        search_reply(vec![Node::open(9301, 1, 42, "octocat/hello-world").json()], None),
    ]);
    let adapter = adapter(&scope, transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();

    assert_eq!(page.items().len(), 1);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_primary_rate_limit_is_rate_limited() {
    let scope = cloud_scope();
    let limited = || {
        raw_reply(
            StatusCode::TOO_MANY_REQUESTS,
            b"{\"message\":\"rate limited\"}".to_vec(),
            &[("retry-after", "60")],
        )
    };
    let transport = ScriptedTransport::new(vec![limited(), limited(), limited()]);
    let adapter = adapter(&scope, transport.clone());

    let result = fetch_first(&adapter, PrInboxBucket::Authored).await;

    assert!(matches!(result, Err(Error::RateLimited { .. })), "{result:?}");
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn a_secondary_rate_limit_403_with_retry_after_is_rate_limited() {
    let scope = cloud_scope();
    let limited = || {
        raw_reply(
            StatusCode::FORBIDDEN,
            SECONDARY_LIMIT_BODY.as_bytes().to_vec(),
            &[("retry-after", "60"), ("x-ratelimit-remaining", "4000")],
        )
    };
    let transport = ScriptedTransport::new(vec![limited(), limited(), limited()]);
    let adapter = adapter(&scope, transport.clone());

    let result = fetch_first(&adapter, PrInboxBucket::ReviewRequested).await;

    assert!(matches!(result, Err(Error::RateLimited { .. })), "{result:?}");
    transport.assert_exhausted(3);
}
