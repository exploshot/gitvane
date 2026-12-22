use providers::transport::SpendCaller;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    time::{Clock, SleepFuture, Sleeper},
};
use providers::provider_issues::issue_rows;
use providers::transport::{
    ApiClient, GitHubGraphQlRequest, GitHubInboxRequest, HttpResponse, HttpTransport,
    MAX_GITHUB_CONCURRENT_REQUESTS, ResponseFuture, TransportResult,
    conditional::{ConditionalOutcome, ValidatorCapture},
    diagnostics::{ConnectionFailure, classify_response, classify_status},
    jitter::Jitter,
    origin::InstanceOrigin,
    pagination::PageCursor,
    rate_limit::RateLimitLedger,
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use shared_errors::{Error, Result};
use shared_types::pull_request_inbox::{
    ConditionalValidatorRecord, PrInboxBucket, PrInboxStateScope,
};

const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const NOW_SECONDS: i64 = 1_700_000_000;
const ETAG: &str = "\"abc123\"";
const IF_NONE_MATCH: &str = "if-none-match";
const OVERSIZED_ETAG_BYTES: usize = 300;
const SECONDARY_LIMIT_BODY: &str =
    "{\"message\":\"You have exceeded a secondary rate limit. Please wait a few minutes.\"}";
const PARALLEL_PAGE_WAIT: Duration = Duration::from_secs(5);
const QUEUED_PREFLIGHT_CLOCK_READS: usize = 2;
struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn header_count(&self, index: usize, name: &str) -> usize {
        self.requests.lock().unwrap()[index].headers().get_all(name).iter().count()
    }

    fn header(&self, index: usize, name: &str) -> Option<String> {
        self.requests.lock().unwrap()[index]
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_owned())
    }

    fn assert_exhausted(&self, expected_requests: usize) {
        assert!(expected_requests >= 1);
        assert_eq!(self.request_count(), expected_requests);
        assert!(self.replies.lock().unwrap().is_empty());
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

struct CountingClock {
    calls: AtomicUsize,
}

impl Clock for CountingClock {
    fn unix_seconds(&self) -> Result<i64> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(NOW_SECONDS)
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

fn github_scope(account: &str) -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    );
    AccountScope::new(instance, AccountId::new(account).unwrap())
}

fn client(scope: &AccountScope, transport: Arc<dyn HttpTransport>) -> ApiClient {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh)
        .unwrap()
        .with_retry_environment(
            Arc::new(RateLimitLedger::new().unwrap()),
            Arc::new(TestClock(AtomicI64::new(NOW_SECONDS))),
            Arc::new(TestSleeper),
            Arc::new(TestJitter),
        )
}

struct CooloffTransport {
    started: AtomicUsize,
    completed: AtomicUsize,
    release: Semaphore,
}

impl CooloffTransport {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            started: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            release: Semaphore::new(0),
        })
    }
}

impl HttpTransport for CooloffTransport {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.started.fetch_add(1, Ordering::SeqCst);
            let permit = self.release.acquire().await.expect("cooloff release semaphore");
            permit.forget();
            if self.completed.fetch_add(1, Ordering::SeqCst) == 0 {
                reply(
                    StatusCode::FORBIDDEN,
                    SECONDARY_LIMIT_BODY,
                    &[
                        ("x-ratelimit-resource", "core"),
                        ("x-ratelimit-remaining", "0"),
                        ("x-ratelimit-reset", "1700000060"),
                    ],
                )
            } else {
                ok_list(&[])
            }
        })
    }
}

fn header_map(headers: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    map
}

fn reply(status: StatusCode, body: &str, headers: &[(&str, &str)]) -> TransportResult {
    Ok(HttpResponse { status, headers: header_map(headers), body: body.as_bytes().to_vec() })
}

fn ok_list(headers: &[(&str, &str)]) -> TransportResult {
    reply(StatusCode::OK, "[]", headers)
}

fn not_modified(headers: &[(&str, &str)]) -> TransportResult {
    reply(StatusCode::NOT_MODIFIED, "", headers)
}

async fn fetch(client: &ApiClient) -> Result<ConditionalOutcome> {
    client.conditional_get(&["notifications"], &[("per_page", "1".to_owned())]).await
}

fn commit(client: &ApiClient, outcome: &ConditionalOutcome) {
    let ConditionalOutcome::Modified { validator, .. } = outcome else {
        panic!("expected a modified outcome to commit, got {outcome:?}");
    };
    client.commit_validators(std::slice::from_ref(validator)).unwrap();
}

#[tokio::test]
async fn a_reopened_github_file_page_reuses_its_conditional_response() {
    let scope = github_scope("cached-file-page");
    let transport = ScriptedTransport::new(vec![ok_list(&[("etag", ETAG)]), not_modified(&[])]);
    let api = client(&scope, transport.clone());
    let segments = ["repos", "owner", "repository", "pulls", "59", "files"];
    let first = api.page(&segments, &[], PageCursor::First).await.unwrap();
    let reopened = api.page(&segments, &[], PageCursor::First).await.unwrap();

    assert_eq!(first.items, reopened.items);
    assert_eq!(transport.header_count(0, IF_NONE_MATCH), 0);
    assert_eq!(transport.header(1, IF_NONE_MATCH).as_deref(), Some(ETAG));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn reopened_issue_comments_reuse_their_conditional_response() {
    let scope = github_scope("cached-issue-rows");
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, "[{\"id\":1}]", &[("etag", ETAG)]),
        not_modified(&[]),
    ]);
    let api = client(&scope, transport.clone());
    let segments = ["repos", "owner", "repository", "issues", "59", "comments"];
    let first = issue_rows(&api, &segments).await.unwrap();
    let reopened = issue_rows(&api, &segments).await.unwrap();

    assert!(!first.items.is_empty());
    assert_eq!(first.items, reopened.items);
    assert!(reopened.complete);
    assert_eq!(transport.header(1, IF_NONE_MATCH).as_deref(), Some(ETAG));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn queued_github_page_is_refused_after_account_cooloff_begins() {
    let scope = github_scope("queued-cooloff");
    let transport = CooloffTransport::new();
    let ledger = Arc::new(RateLimitLedger::new().unwrap());
    let clock = Arc::new(CountingClock { calls: AtomicUsize::new(0) });
    let api = Arc::new(client(&scope, transport.clone()).with_retry_environment(
        ledger,
        clock.clone(),
        Arc::new(TestSleeper),
        Arc::new(TestJitter),
    ));
    let mut active = Vec::new();
    for _ in 0..MAX_GITHUB_CONCURRENT_REQUESTS {
        let api = api.clone();
        active.push(tokio::spawn(async move {
            api.page(
                &["repos", "owner", "repository", "pulls", "59", "files"],
                &[],
                PageCursor::First,
            )
            .await
        }));
    }
    tokio::time::timeout(PARALLEL_PAGE_WAIT, async {
        while transport.started.load(Ordering::SeqCst) < MAX_GITHUB_CONCURRENT_REQUESTS {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("initial pages started");
    let prior_clock_calls = clock.calls.load(Ordering::SeqCst);
    let queued = tokio::spawn(async move {
        api.page(&["repos", "owner", "repository", "pulls", "59", "files"], &[], PageCursor::First)
            .await
    });
    tokio::time::timeout(PARALLEL_PAGE_WAIT, async {
        while clock.calls.load(Ordering::SeqCst) < prior_clock_calls + QUEUED_PREFLIGHT_CLOCK_READS
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("queued page passed preflight");
    tokio::task::yield_now().await;
    transport.release.add_permits(1);
    let queued_result = tokio::time::timeout(PARALLEL_PAGE_WAIT, queued).await;
    transport.release.add_permits(MAX_GITHUB_CONCURRENT_REQUESTS);
    assert!(matches!(
        queued_result.expect("queued page completed").expect("queued page task"),
        Err(Error::RateLimited { .. })
    ));
    for task in active {
        let _ = task.await.expect("active page task");
    }
    assert_eq!(transport.started.load(Ordering::SeqCst), MAX_GITHUB_CONCURRENT_REQUESTS);
}

async fn fetch_and_commit(client: &ApiClient) -> ConditionalOutcome {
    let outcome = fetch(client).await.unwrap();
    commit(client, &outcome);
    outcome
}

#[tokio::test]
async fn a_second_get_replays_the_etag_and_a_304_is_not_modified() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![
        ok_list(&[("etag", ETAG)]),
        not_modified(&[("x-poll-interval", "120")]),
    ]);
    let client = client(&scope, transport.clone());

    fetch_and_commit(&client).await;
    let outcome = fetch(&client).await.unwrap();

    assert_eq!(
        outcome,
        ConditionalOutcome::NotModified { poll_interval: Some(Duration::from_secs(120)) }
    );
    assert_eq!(transport.header_count(1, IF_NONE_MATCH), 1);
    assert_eq!(transport.header(1, IF_NONE_MATCH).as_deref(), Some(ETAG));
    assert_eq!(client.validator_records().unwrap().len(), 1);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_304_to_an_unconditional_request_is_a_redirect_error() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![not_modified(&[])]);
    let client = client(&scope, transport.clone());

    let result = fetch(&client).await;

    let Err(Error::ProviderResponse { provider, status_code, detail }) = result else {
        panic!("expected a provider error, got {result:?}");
    };
    assert_eq!(provider, "github");
    assert_eq!(status_code, StatusCode::NOT_MODIFIED.as_u16());
    assert_eq!(detail, ConnectionFailure::Redirect.detail());
    assert_eq!(client.validator_records().unwrap().len(), 0);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn an_oversized_etag_is_rejected_and_never_replayed() {
    let scope = github_scope("1");
    let oversized = format!("\"{}\"", "a".repeat(OVERSIZED_ETAG_BYTES));
    assert!(oversized.len() > 256);
    let transport = ScriptedTransport::new(vec![ok_list(&[("etag", &oversized)]), ok_list(&[])]);
    let client = client(&scope, transport.clone());

    let first = fetch_and_commit(&client).await;
    fetch(&client).await.unwrap();

    assert!(matches!(
        first,
        ConditionalOutcome::Modified { validator: ValidatorCapture::Rejected(_), .. }
    ));
    assert_eq!(client.validator_records().unwrap().len(), 0);
    assert_eq!(transport.header_count(1, IF_NONE_MATCH), 0);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_200_without_a_validator_clears_the_cached_one() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![ok_list(&[("etag", ETAG)]), ok_list(&[])]);
    let client = client(&scope, transport.clone());

    fetch_and_commit(&client).await;
    assert_eq!(client.validator_records().unwrap().len(), 1);
    let second = fetch_and_commit(&client).await;

    assert!(matches!(
        second,
        ConditionalOutcome::Modified { validator: ValidatorCapture::Absent(_), .. }
    ));
    assert_eq!(client.validator_records().unwrap().len(), 0);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn validators_export_and_seed_a_fresh_client() {
    let scope = github_scope("1");
    let first_transport = ScriptedTransport::new(vec![ok_list(&[("etag", ETAG)])]);
    let first = client(&scope, first_transport.clone());
    fetch_and_commit(&first).await;
    let exported = first.validator_records().unwrap();
    assert_eq!(exported.len(), 1);
    assert!(exported[0].request_key().contains("/notifications"));

    let second_transport = ScriptedTransport::new(vec![not_modified(&[])]);
    let second = client(&scope, second_transport.clone()).with_validators(&exported).unwrap();
    let outcome = fetch(&second).await.unwrap();

    assert_eq!(outcome, ConditionalOutcome::NotModified { poll_interval: None });
    assert_eq!(second_transport.header(0, IF_NONE_MATCH).as_deref(), Some(ETAG));
    assert_eq!(second.validator_records().unwrap(), exported);
    first_transport.assert_exhausted(1);
    second_transport.assert_exhausted(1);
}

#[tokio::test]
async fn an_uncommitted_validator_is_never_replayed() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![
        ok_list(&[("etag", ETAG)]),
        ok_list(&[("etag", "\"next\"")]),
        not_modified(&[]),
    ]);
    let client = client(&scope, transport.clone());

    let unused = fetch(&client).await.unwrap();
    let retried = fetch_and_commit(&client).await;
    let settled = fetch(&client).await.unwrap();

    assert!(matches!(unused, ConditionalOutcome::Modified { .. }));
    assert!(matches!(retried, ConditionalOutcome::Modified { .. }));
    assert_eq!(settled, ConditionalOutcome::NotModified { poll_interval: None });
    assert_eq!(transport.header_count(1, IF_NONE_MATCH), 0);
    assert_eq!(transport.header(2, IF_NONE_MATCH).as_deref(), Some("\"next\""));
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn committing_another_accounts_capture_is_refused() {
    let foreign_transport = ScriptedTransport::new(vec![ok_list(&[("etag", ETAG)])]);
    let foreign = client(&github_scope("2"), foreign_transport.clone());
    let transport = ScriptedTransport::new(Vec::new());
    let local = client(&github_scope("1"), transport.clone());

    let ConditionalOutcome::Modified { validator, .. } = fetch(&foreign).await.unwrap() else {
        panic!("expected a modified outcome");
    };
    let result = local.commit_validators(std::slice::from_ref(&validator));

    assert!(matches!(result, Err(Error::Validation { .. })), "{result:?}");
    assert_eq!(local.validator_records().unwrap().len(), 0);
    assert_eq!(transport.request_count(), 0);
    foreign_transport.assert_exhausted(1);
}

#[test]
fn seeding_refuses_a_foreign_account_or_a_malformed_etag() {
    let scope = github_scope("1");
    let key = "https://api.github.com/notifications?per_page=1";
    let foreign = ConditionalValidatorRecord::new(
        github_scope("2").id(),
        key.to_owned(),
        Some(ETAG.to_owned()),
        None,
        NOW_SECONDS,
    )
    .unwrap();
    let unquoted = ConditionalValidatorRecord::new(
        scope.id(),
        key.to_owned(),
        Some("abc123".to_owned()),
        None,
        NOW_SECONDS,
    )
    .unwrap();
    let cases = [foreign, unquoted];
    assert_eq!(cases.len(), 2);
    for record in cases {
        let transport = ScriptedTransport::new(Vec::new());
        let result = client(&scope, transport.clone()).with_validators(&[record]);
        assert!(matches!(result, Err(Error::Validation { .. })));
        assert_eq!(transport.request_count(), 0);
    }
}

#[test]
fn github_secondary_rate_limits_classify_as_rate_limited() {
    let with_retry_after = header_map(&[("retry-after", "30"), ("x-ratelimit-remaining", "0")]);
    let with_budget = header_map(&[("x-ratelimit-remaining", "4000")]);
    assert_eq!(
        classify_status(StatusCode::FORBIDDEN, &with_retry_after),
        Some(ConnectionFailure::RateLimited)
    );
    assert_eq!(
        classify_response(StatusCode::FORBIDDEN, &with_budget, SECONDARY_LIMIT_BODY.as_bytes()),
        Some(ConnectionFailure::RateLimited)
    );
    assert_eq!(
        classify_response(
            StatusCode::FORBIDDEN,
            &with_budget,
            b"{\"message\":\"Resource not accessible\"}"
        ),
        Some(ConnectionFailure::Authorization)
    );
    assert_eq!(
        classify_response(StatusCode::NOT_FOUND, &with_budget, SECONDARY_LIMIT_BODY.as_bytes()),
        Some(ConnectionFailure::NotFound)
    );
}

#[tokio::test]
async fn inbox_graphql_error_messages_and_nested_paths_are_classified_without_echoing_them() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        r#"{"data":{"search":null},"errors":[{"message":"Resource not accessible by integration token=https://example.invalid/secret","path":["search","nodes",0,"reviewRequests","nodes",0,"requestedReviewer"]}]}"#,
        &[],
    )]);
    let client = client(&scope, transport.clone());
    let request = GitHubInboxRequest::new(
        PrInboxBucket::ReviewRequested,
        PrInboxStateScope::Open,
        String::new(),
        None,
    )
    .unwrap();

    let result = client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await;

    let Err(Error::Provider { detail, .. }) = result else {
        panic!("expected GraphQL provider failure");
    };
    assert_eq!(
        detail,
        "the provider returned GraphQL errors for the query; operation=PullRequestInboxPage; errors=1; categories=resource_access; paths=search.nodes.reviewRequests; signals=none"
    );
    assert!(!detail.contains("https://example.invalid"));
    assert!(!detail.contains("token="));
    transport.assert_exhausted(1);
}
