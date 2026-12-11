use providers::transport::SpendCaller;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    capability::CapabilityOutcome,
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::{PullRequestInboxCursor, PullRequestInboxPage},
    time::{Clock, SleepFuture, Sleeper, Timestamp},
};
use providers::github::GithubAdapter;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult,
    jitter::Jitter,
    origin::InstanceOrigin,
    rate_limit::{RateLimitLedger, reset_at},
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::{PrInboxBucket, PrInboxStateScope};

const NOW_SECONDS: i64 = 1_700_000_000;
const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const ACCOUNT: &str = "12345";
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

    fn assert_exhausted(&self, expected_requests: usize) {
        let population = self.requests.lock().unwrap().len();
        assert!(population >= 1);
        assert_eq!(population, expected_requests);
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

const GRAPHQL_RESET_AT: &str = "2023-11-14T22:43:20Z";
const GRAPHQL_RESET_EPOCH: i64 = 1_700_001_800;
const HEADER_RESET_OFFSET_SECONDS: i64 = 1_200;
const RETRY_AFTER_SECONDS: i64 = 120;
const MALFORMED_RETRY_AFTER: &str = "not-a-retry-after";
const VIEWER_LOGIN: &str = "octocat";
const MALFORMED_RESET_AT: &str = "not-a-timestamp";
const MALFORMED_RESET_AT_NUMBER: u64 = 1_700_001_800;
const RESET_AT_MALFORMED_DIAGNOSTIC: &str = "resetAt malformed";
const FAR_FUTURE_RESET_AT: &str = "2099-01-01T00:00:00Z";
const PAST_RESET_AT: &str = "2001-01-01T00:00:00Z";
const RESET_HORIZON_SECONDS: i64 = 3_600;

fn graphql_rate_limited_reply(
    rate_limit: Option<Value>,
    headers: &[(&str, &str)],
) -> TransportResult {
    let mut body = json!({
        "errors": [{ "type": "RATE_LIMITED", "message": "API rate limit exceeded" }],
    });
    if let Some(rate_limit) = rate_limit {
        body["data"] = json!({ "rateLimit": rate_limit });
    }
    raw_reply(StatusCode::OK, serde_json::to_vec(&body).unwrap(), headers)
}

fn expect_reset_at(result: Result<PullRequestInboxPage>) -> Option<i64> {
    match result {
        Err(Error::RateLimited { reset_at, .. }) => reset_at,
        other => panic!("expected RateLimited: {other:?}"),
    }
}

fn header_map(headers: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    map
}

fn now() -> Timestamp {
    Timestamp::from_epoch_seconds(NOW_SECONDS).unwrap()
}

#[tokio::test]
async fn graphql_rate_limited_error_carries_the_selected_reset_at() {
    let transport = ScriptedTransport::new(vec![graphql_rate_limited_reply(
        Some(json!({ "resetAt": GRAPHQL_RESET_AT })),
        &[],
    )]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let reset = expect_reset_at(fetch_first(&adapter, PrInboxBucket::Authored).await);

    assert_eq!(reset, Some(GRAPHQL_RESET_EPOCH));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn graphql_reset_at_wins_over_the_reset_header() {
    let header_reset = (NOW_SECONDS + HEADER_RESET_OFFSET_SECONDS).to_string();
    let transport = ScriptedTransport::new(vec![graphql_rate_limited_reply(
        Some(json!({ "resetAt": GRAPHQL_RESET_AT })),
        &[("x-ratelimit-reset", header_reset.as_str())],
    )]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let reset = expect_reset_at(fetch_first(&adapter, PrInboxBucket::Authored).await);

    assert_eq!(reset, Some(GRAPHQL_RESET_EPOCH));
    assert_ne!(reset, Some(NOW_SECONDS + HEADER_RESET_OFFSET_SECONDS));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn graphql_rate_limited_error_falls_back_to_the_reset_header() {
    let header_reset = (NOW_SECONDS + HEADER_RESET_OFFSET_SECONDS).to_string();
    let transport = ScriptedTransport::new(vec![graphql_rate_limited_reply(
        None,
        &[("x-ratelimit-reset", header_reset.as_str())],
    )]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let reset = expect_reset_at(fetch_first(&adapter, PrInboxBucket::Authored).await);

    assert_eq!(reset, Some(NOW_SECONDS + HEADER_RESET_OFFSET_SECONDS));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn graphql_rate_limited_error_without_any_reset_signal_has_no_reset_at() {
    let transport = ScriptedTransport::new(vec![graphql_rate_limited_reply(None, &[])]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let reset = expect_reset_at(fetch_first(&adapter, PrInboxBucket::Authored).await);

    assert_eq!(reset, None);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn rest_style_429_with_retry_after_carries_a_reset_at() {
    let limited = || {
        raw_reply(
            StatusCode::TOO_MANY_REQUESTS,
            SECONDARY_LIMIT_BODY.as_bytes().to_vec(),
            &[("retry-after", "120")],
        )
    };
    let transport = ScriptedTransport::new(vec![limited(), limited()]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let reset = expect_reset_at(fetch_first(&adapter, PrInboxBucket::Authored).await);

    assert!(reset.is_some_and(|value| value >= NOW_SECONDS + RETRY_AFTER_SECONDS), "{reset:?}");
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn forbidden_with_exhausted_remaining_carries_the_header_reset() {
    let header_reset = (NOW_SECONDS + HEADER_RESET_OFFSET_SECONDS).to_string();
    let limited = || {
        raw_reply(
            StatusCode::FORBIDDEN,
            SECONDARY_LIMIT_BODY.as_bytes().to_vec(),
            &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", header_reset.as_str())],
        )
    };
    let transport = ScriptedTransport::new(vec![limited()]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let reset = expect_reset_at(fetch_first(&adapter, PrInboxBucket::Authored).await);

    assert_eq!(reset, Some(NOW_SECONDS + HEADER_RESET_OFFSET_SECONDS));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn graphql_malformed_reset_at_stays_rate_limited_without_a_reset() {
    let malformed = [json!(MALFORMED_RESET_AT), json!(MALFORMED_RESET_AT_NUMBER)];
    assert!(malformed.len() >= 2);
    for value in malformed {
        let transport = ScriptedTransport::new(vec![graphql_rate_limited_reply(
            Some(json!({ "resetAt": value })),
            &[],
        )]);
        let adapter = adapter(&cloud_scope(), transport.clone());

        let result = fetch_first(&adapter, PrInboxBucket::Authored).await;

        match result {
            Err(Error::RateLimited { reset_at, detail, .. }) => {
                assert_eq!(reset_at, None);
                assert!(detail.contains(RESET_AT_MALFORMED_DIAGNOSTIC), "{detail}");
            }
            other => panic!("expected RateLimited: {other:?}"),
        }
        transport.assert_exhausted(1);
    }
}

#[tokio::test]
async fn graphql_malformed_reset_at_falls_back_to_the_reset_header() {
    let header_reset = (NOW_SECONDS + HEADER_RESET_OFFSET_SECONDS).to_string();
    let transport = ScriptedTransport::new(vec![graphql_rate_limited_reply(
        Some(json!({ "resetAt": MALFORMED_RESET_AT })),
        &[("x-ratelimit-reset", header_reset.as_str())],
    )]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let reset = expect_reset_at(fetch_first(&adapter, PrInboxBucket::Authored).await);

    assert_eq!(reset, Some(NOW_SECONDS + HEADER_RESET_OFFSET_SECONDS));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn graphql_far_future_reset_at_is_bounded_to_the_horizon() {
    let transport = ScriptedTransport::new(vec![graphql_rate_limited_reply(
        Some(json!({ "resetAt": FAR_FUTURE_RESET_AT })),
        &[],
    )]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let reset = expect_reset_at(fetch_first(&adapter, PrInboxBucket::Authored).await);

    assert_eq!(reset, Some(NOW_SECONDS + RESET_HORIZON_SECONDS));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn graphql_past_reset_at_is_bounded_to_now() {
    let transport = ScriptedTransport::new(vec![graphql_rate_limited_reply(
        Some(json!({ "resetAt": PAST_RESET_AT })),
        &[],
    )]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let reset = expect_reset_at(fetch_first(&adapter, PrInboxBucket::Authored).await);

    assert_eq!(reset, Some(NOW_SECONDS));
    transport.assert_exhausted(1);
}

#[test]
fn reset_at_prefers_retry_after_over_the_reset_header() {
    let headers = header_map(&[("retry-after", "90"), ("x-ratelimit-reset", "1700001000")]);

    assert_eq!(reset_at(&headers, &now()).unwrap(), Some(NOW_SECONDS + 90));
}

#[test]
fn reset_at_reads_the_reset_header_when_retry_after_is_absent() {
    let headers = header_map(&[("x-ratelimit-reset", "1700000600")]);

    assert_eq!(reset_at(&headers, &now()).unwrap(), Some(NOW_SECONDS + 600));
}

#[test]
fn reset_at_clamps_a_reset_header_in_the_past_to_now() {
    let headers = header_map(&[("x-ratelimit-reset", "1600000000")]);

    assert_eq!(reset_at(&headers, &now()).unwrap(), Some(NOW_SECONDS));
}

#[test]
fn reset_at_clamps_a_far_future_reset_header_to_the_horizon() {
    let headers = header_map(&[("x-ratelimit-reset", "9999999999")]);

    assert_eq!(reset_at(&headers, &now()).unwrap(), Some(NOW_SECONDS + RESET_HORIZON_SECONDS));
}

#[test]
fn reset_at_is_absent_without_retry_or_reset_headers() {
    let headers = header_map(&[("x-ratelimit-remaining", "0")]);

    assert_eq!(reset_at(&headers, &now()).unwrap(), None);
}

fn empty_search_reply(headers: &[(&str, &str)]) -> TransportResult {
    let body = json!({
        "data": {
            "viewer": { "databaseId": ACCOUNT.parse::<u64>().unwrap(), "login": VIEWER_LOGIN },
            "search": { "nodes": [], "pageInfo": { "hasNextPage": false, "endCursor": null } }
        }
    });
    raw_reply(StatusCode::OK, serde_json::to_vec(&body).unwrap(), headers)
}

#[tokio::test]
async fn successful_response_with_a_malformed_retry_after_still_succeeds() {
    let transport =
        ScriptedTransport::new(vec![empty_search_reply(&[("retry-after", MALFORMED_RETRY_AFTER)])]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::Authored).await;

    assert!(page.is_ok(), "{page:?}");
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn not_found_response_with_a_malformed_retry_after_keeps_its_provider_error() {
    let transport = ScriptedTransport::new(vec![raw_reply(
        StatusCode::NOT_FOUND,
        Vec::new(),
        &[("retry-after", MALFORMED_RETRY_AFTER)],
    )]);
    let adapter = adapter(&cloud_scope(), transport.clone());

    let result = fetch_first(&adapter, PrInboxBucket::Authored).await;

    assert!(matches!(result, Err(Error::ProviderResponse { .. })), "{result:?}");
    transport.assert_exhausted(1);
}
