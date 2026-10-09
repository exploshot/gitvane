use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::MAX_INBOX_CURSOR_BYTES,
    time::{Clock, SleepFuture, Sleeper, Timestamp},
};
use providers::transport::{
    ApiClient, GitHubGraphQlRequest, GitHubInboxRequest, HttpResponse, HttpTransport,
    ResponseFuture, TransportResult,
    conditional::{ConditionalOutcome, MAX_CACHED_VALIDATORS, ValidatorCapture},
    diagnostics::{ConnectionFailure, classify_response, classify_status},
    headers::{
        MAX_POLL_INTERVAL_SECONDS, MIN_POLL_INTERVAL_SECONDS, clamp_poll_interval, is_valid_etag,
        poll_interval,
    },
    jitter::Jitter,
    origin::InstanceOrigin,
    rate_limit::{MIN_RATE_LIMIT_COOLOFF_SECONDS, RateLimitLedger, RateLimitStatus},
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::pull_request_inbox::{ConditionalValidatorRecord, PrInboxBucket};

const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const NOW_SECONDS: i64 = 1_700_000_000;
const ETAG: &str = "\"abc123\"";
const WEAK_ETAG: &str = "W/\"abc123\"";
const LAST_MODIFIED: &str = "Wed, 16 Sep 2026 10:00:00 GMT";
const IF_NONE_MATCH: &str = "if-none-match";
const IF_MODIFIED_SINCE: &str = "if-modified-since";
const OVERSIZED_ETAG_BYTES: usize = 300;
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

    fn body(&self, index: usize) -> Value {
        let requests = self.requests.lock().unwrap();
        let bytes = requests[index].body().unwrap().as_bytes().unwrap();
        serde_json::from_slice(bytes).unwrap()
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

fn client(scope: &AccountScope, transport: Arc<ScriptedTransport>) -> ApiClient {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport).unwrap().with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        Arc::new(TestClock(AtomicI64::new(NOW_SECONDS))),
        Arc::new(TestSleeper),
        Arc::new(TestJitter),
    )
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

async fn fetch_and_commit(client: &ApiClient) -> ConditionalOutcome {
    let outcome = fetch(client).await.unwrap();
    commit(client, &outcome);
    outcome
}

#[tokio::test]
async fn a_first_200_captures_one_validator_without_sending_one() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![ok_list(&[("etag", ETAG)])]);
    let client = client(&scope, transport.clone());

    let outcome = fetch(&client).await.unwrap();

    let ConditionalOutcome::Modified { value, validator, poll_interval, .. } = outcome else {
        panic!("expected a modified outcome");
    };
    assert_eq!(value, json!([]));
    assert_eq!(poll_interval, None);
    let record = validator.stored().unwrap();
    assert_eq!(record.etag(), Some(ETAG));
    assert_eq!(record.account_scope(), scope.id());
    assert_eq!(record.stored_at(), NOW_SECONDS);
    assert_eq!(client.validator_records().unwrap().len(), 0);
    client.commit_validators(std::slice::from_ref(&validator)).unwrap();
    assert_eq!(client.validator_records().unwrap().len(), 1);
    assert_eq!(transport.header_count(0, IF_NONE_MATCH), 0);
    transport.assert_exhausted(1);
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
async fn a_weak_etag_is_captured_and_replayed_verbatim() {
    let scope = github_scope("1");
    let transport =
        ScriptedTransport::new(vec![ok_list(&[("etag", WEAK_ETAG)]), not_modified(&[])]);
    let client = client(&scope, transport.clone());

    fetch_and_commit(&client).await;
    let outcome = fetch(&client).await.unwrap();

    assert_eq!(outcome, ConditionalOutcome::NotModified { poll_interval: None });
    assert_eq!(transport.header(1, IF_NONE_MATCH).as_deref(), Some(WEAK_ETAG));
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
async fn malformed_validator_headers_are_rejected() {
    let unquoted = vec![("etag", "abc123")];
    let inner_quote = vec![("etag", "\"ab\"c\"")];
    let inner_space = vec![("etag", "\"ab c\"")];
    let duplicated = vec![("etag", ETAG), ("etag", "\"other\"")];
    let bad_last_modified = vec![("etag", ETAG), ("last-modified", " leading space")];
    let cases = [unquoted, inner_quote, inner_space, duplicated, bad_last_modified];
    assert_eq!(cases.len(), 5);
    let mut rejected = 0;
    for headers in cases {
        let scope = github_scope("1");
        let transport = ScriptedTransport::new(vec![ok_list(&headers)]);
        let client = client(&scope, transport.clone());
        let outcome = fetch_and_commit(&client).await;
        assert!(matches!(
            outcome,
            ConditionalOutcome::Modified { validator: ValidatorCapture::Rejected(_), .. }
        ));
        assert_eq!(client.validator_records().unwrap().len(), 0);
        transport.assert_exhausted(1);
        rejected += 1;
    }
    assert_eq!(rejected, 5);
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
async fn last_modified_is_replayed_as_if_modified_since() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![
        ok_list(&[("last-modified", LAST_MODIFIED)]),
        not_modified(&[]),
    ]);
    let client = client(&scope, transport.clone());

    fetch_and_commit(&client).await;
    let outcome = fetch(&client).await.unwrap();

    assert_eq!(outcome, ConditionalOutcome::NotModified { poll_interval: None });
    assert_eq!(transport.header_count(1, IF_MODIFIED_SINCE), 1);
    assert_eq!(transport.header(1, IF_MODIFIED_SINCE).as_deref(), Some(LAST_MODIFIED));
    assert_eq!(transport.header_count(1, IF_NONE_MATCH), 0);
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
async fn the_request_key_ignores_query_parameter_order() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![ok_list(&[("etag", ETAG)]), not_modified(&[])]);
    let client = client(&scope, transport.clone());

    let first = client
        .conditional_get(&["notifications"], &[("a", "1".to_owned()), ("b", "2".to_owned())])
        .await
        .unwrap();
    commit(&client, &first);
    let outcome = client
        .conditional_get(&["notifications"], &[("b", "2".to_owned()), ("a", "1".to_owned())])
        .await
        .unwrap();

    assert_eq!(outcome, ConditionalOutcome::NotModified { poll_interval: None });
    assert_eq!(client.validator_records().unwrap().len(), 1);
    transport.assert_exhausted(2);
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
async fn an_uncommitted_absent_capture_keeps_the_committed_validator() {
    let scope = github_scope("1");
    let transport =
        ScriptedTransport::new(vec![ok_list(&[("etag", ETAG)]), ok_list(&[]), not_modified(&[])]);
    let client = client(&scope, transport.clone());

    fetch_and_commit(&client).await;
    let cleared = fetch(&client).await.unwrap();
    let outcome = fetch(&client).await.unwrap();

    assert!(matches!(
        cleared,
        ConditionalOutcome::Modified { validator: ValidatorCapture::Absent(_), .. }
    ));
    assert_eq!(outcome, ConditionalOutcome::NotModified { poll_interval: None });
    assert_eq!(transport.header(2, IF_NONE_MATCH).as_deref(), Some(ETAG));
    assert_eq!(client.validator_records().unwrap().len(), 1);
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
fn seeding_keeps_the_newest_validators_within_the_bound() {
    let scope = github_scope("1");
    let seeded = MAX_CACHED_VALIDATORS + 1;
    let records: Vec<ConditionalValidatorRecord> = (0..seeded)
        .rev()
        .map(|index| {
            ConditionalValidatorRecord::new(
                scope.id(),
                format!("https://api.github.com/notifications?page={index}"),
                Some(ETAG.to_owned()),
                None,
                NOW_SECONDS + index as i64,
            )
            .unwrap()
        })
        .collect();
    assert_eq!(records.len(), 65);
    let transport = ScriptedTransport::new(Vec::new());

    let client = client(&scope, transport).with_validators(&records).unwrap();

    let kept = client.validator_records().unwrap();
    assert_eq!(kept.len(), MAX_CACHED_VALIDATORS);
    assert_eq!(kept.len(), 64);
    assert!(kept.iter().all(|record| record.stored_at() > NOW_SECONDS));
}

#[tokio::test]
async fn sixty_five_urls_leave_sixty_four_cached_validators() {
    let scope = github_scope("1");
    let urls = MAX_CACHED_VALIDATORS + 1;
    let replies = (0..urls).map(|_| ok_list(&[("etag", ETAG)])).collect();
    let transport = ScriptedTransport::new(replies);
    let client = client(&scope, transport.clone());

    for index in 0..urls {
        let outcome = client
            .conditional_get(&["notifications"], &[("page", index.to_string())])
            .await
            .unwrap();
        commit(&client, &outcome);
    }

    let kept = client.validator_records().unwrap();
    assert_eq!(kept.len(), 64);
    assert!(kept.iter().all(|record| !record.request_key().ends_with("page=0")));
    transport.assert_exhausted(65);
}

#[test]
fn poll_interval_is_clamped_between_floor_and_ceiling() {
    let cases = [
        ("5", Duration::from_secs(MIN_POLL_INTERVAL_SECONDS)),
        ("0", Duration::from_secs(MIN_POLL_INTERVAL_SECONDS)),
        ("60", Duration::from_secs(60)),
        ("300", Duration::from_secs(300)),
        ("99999", Duration::from_secs(MAX_POLL_INTERVAL_SECONDS)),
    ];
    assert_eq!(cases.len(), 5);
    for (raw, expected) in cases {
        let headers = header_map(&[("x-poll-interval", raw)]);
        assert_eq!(poll_interval(&headers).unwrap(), Some(expected), "{raw}");
    }
    assert_eq!(MIN_POLL_INTERVAL_SECONDS, 60);
    assert_eq!(MAX_POLL_INTERVAL_SECONDS, 3_600);
    assert_eq!(clamp_poll_interval(u64::MAX), Duration::from_secs(3_600));
    assert_eq!(poll_interval(&HeaderMap::new()).unwrap(), None);
}

#[test]
fn malformed_poll_interval_headers_are_validation_errors() {
    let many_digits = "9".repeat(19);
    let malformed = [
        vec![("x-poll-interval", "abc")],
        vec![("x-poll-interval", "-5")],
        vec![("x-poll-interval", many_digits.as_str())],
        vec![("x-poll-interval", "60"), ("x-poll-interval", "90")],
    ];
    assert_eq!(malformed.len(), 4);
    for headers in malformed {
        let result = poll_interval(&header_map(&headers));
        assert!(matches!(result, Err(Error::Validation { .. })), "{headers:?}");
    }
}

#[tokio::test]
async fn a_malformed_poll_interval_fails_the_conditional_get() {
    let scope = github_scope("1");
    let transport =
        ScriptedTransport::new(vec![ok_list(&[("etag", ETAG), ("x-poll-interval", "soon")])]);
    let client = client(&scope, transport.clone());

    let result = fetch(&client).await;

    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(client.validator_records().unwrap().len(), 0);
    transport.assert_exhausted(1);
}

#[test]
fn etag_grammar_accepts_strong_and_weak_tags_only() {
    let accepted: [&[u8]; 3] = [b"\"abc\"", b"W/\"abc\"", b"\"\""];
    let refused: [&[u8]; 5] = [b"abc", b"\"abc", b"w/\"abc\"", b"\"a\tb\"", b"W/abc"];
    assert_eq!(accepted.len() + refused.len(), 8);
    assert!(accepted.iter().all(|raw| is_valid_etag(raw)));
    assert!(refused.iter().all(|raw| !is_valid_etag(raw)));
}

#[test]
fn github_secondary_rate_limits_classify_as_rate_limited() {
    let with_retry_after = header_map(&[("retry-after", "30"), ("x-ratelimit-remaining", "4000")]);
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
async fn a_secondary_rate_limit_403_is_a_rate_limited_error_not_unavailable() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::FORBIDDEN,
        SECONDARY_LIMIT_BODY,
        &[("retry-after", "30"), ("x-ratelimit-remaining", "4000")],
    )]);
    let client = client(&scope, transport.clone());

    let result = fetch(&client).await;

    assert!(matches!(result, Err(Error::RateLimited { .. })), "{result:?}");
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_body_only_secondary_limit_cools_the_ledger_off_for_a_minute() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::FORBIDDEN,
        SECONDARY_LIMIT_BODY,
        &[("x-ratelimit-remaining", "4000")],
    )]);
    let ledger = Arc::new(RateLimitLedger::new().unwrap());
    let client = client(&scope, transport.clone()).with_retry_environment(
        ledger.clone(),
        Arc::new(TestClock(AtomicI64::new(NOW_SECONDS))),
        Arc::new(TestSleeper),
        Arc::new(TestJitter),
    );

    let result = fetch(&client).await;

    assert!(matches!(result, Err(Error::RateLimited { .. })), "{result:?}");
    let now = Timestamp::from_epoch_seconds(NOW_SECONDS).unwrap();
    let verdict = ledger.verdict(&scope, &now).unwrap();
    let RateLimitStatus::Limited { retry_in_seconds, .. } = verdict.status else {
        panic!("expected a limited verdict, got {verdict:?}");
    };
    assert!(retry_in_seconds >= MIN_RATE_LIMIT_COOLOFF_SECONDS);
    assert_eq!(MIN_RATE_LIMIT_COOLOFF_SECONDS, 60);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_plain_403_is_unavailable() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::FORBIDDEN,
        "{\"message\":\"Resource not accessible by personal access token\"}",
        &[("x-ratelimit-remaining", "4000")],
    )]);
    let client = client(&scope, transport.clone());

    let outcome = fetch(&client).await.unwrap();

    assert_eq!(outcome, ConditionalOutcome::Unavailable);
    transport.assert_exhausted(1);
}

fn graphql_ok(headers: &[(&str, &str)]) -> TransportResult {
    reply(StatusCode::OK, "{\"data\":{\"search\":{\"nodes\":[]}}}", headers)
}

#[tokio::test]
async fn inbox_graphql_requests_send_only_fixed_search_text() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![
        graphql_ok(&[("x-ratelimit-remaining", "4999")]),
        graphql_ok(&[]),
    ]);
    let client = client(&scope, transport.clone());
    let authored = GitHubInboxRequest::new(PrInboxBucket::Authored, None).unwrap();
    let review =
        GitHubInboxRequest::new(PrInboxBucket::ReviewRequested, Some("Y3Vyc29yOjE=")).unwrap();

    let first =
        client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(authored)).await.unwrap();
    client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(review)).await.unwrap();

    assert_eq!(first.rate_limit.remaining, Some(4999));
    assert_eq!(first.headers.get("x-ratelimit-remaining").unwrap(), "4999");
    let authored_body = transport.body(0);
    let review_body = transport.body(1);
    assert_eq!(
        authored_body["variables"]["search"],
        "is:pr is:open archived:false author:@me sort:created-desc"
    );
    assert_eq!(authored_body["variables"]["cursor"], Value::Null);
    assert_eq!(
        review_body["variables"]["search"],
        "is:pr is:open archived:false review-requested:@me sort:created-desc"
    );
    assert_eq!(review_body["variables"]["cursor"], "Y3Vyc29yOjE=");
    let query = authored_body["query"].as_str().unwrap();
    let required = [
        "search(query: $search",
        "isDraft",
        "isArchived",
        "nameWithOwner",
        "fullDatabaseId",
        "endCursor",
    ];
    assert_eq!(required.len(), 6);
    assert!(required.iter().all(|field| query.contains(field)));
    transport.assert_exhausted(2);
}

#[test]
fn inbox_cursors_outside_their_bound_are_refused() {
    let oversized = "a".repeat(MAX_INBOX_CURSOR_BYTES + 1);
    let refused = ["", "has space", "tab\t", oversized.as_str()];
    assert_eq!(refused.len(), 4);
    for cursor in refused {
        let result = GitHubInboxRequest::new(PrInboxBucket::Authored, Some(cursor));
        assert!(matches!(result, Err(Error::Validation { .. })));
    }
    let bounded = "a".repeat(MAX_INBOX_CURSOR_BYTES);
    assert!(GitHubInboxRequest::new(PrInboxBucket::Authored, Some(&bounded)).is_ok());
}

#[tokio::test]
async fn inbox_graphql_reads_retry_a_503_like_get() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::SERVICE_UNAVAILABLE, "{}", &[]),
        graphql_ok(&[]),
    ]);
    let client = client(&scope, transport.clone());
    let request = GitHubInboxRequest::new(PrInboxBucket::Authored, None).unwrap();

    let response = client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await;

    assert!(response.is_ok(), "{:?}", response.err());
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn inbox_graphql_errors_are_provider_errors() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        "{\"data\":{\"search\":null},\"errors\":[{\"message\":\"token=never-report\",\"type\":\"FORBIDDEN\",\"path\":[\"search\",\"nodes\",0,\"repository\"]}]}",
        &[],
    )]);
    let client = client(&scope, transport.clone());
    let request = GitHubInboxRequest::new(PrInboxBucket::ReviewRequested, None).unwrap();

    let result = client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await;

    let Err(Error::Provider { detail, .. }) = result else {
        panic!("expected GraphQL provider failure");
    };
    assert_eq!(
        detail,
        "the provider returned GraphQL errors for the query; operation=PullRequestInboxPage; errors=1; categories=forbidden; paths=search.nodes.repository; signals=none"
    );
    assert!(!detail.contains("token=never-report"));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn inbox_graphql_error_diagnostics_are_bounded_and_allowlisted() {
    let scope = github_scope("1");
    let body = json!({
        "data": { "search": Value::Null },
        "errors": [
            { "type": "FORBIDDEN", "path": ["search"] },
            { "extensions": { "code": "NOT_FOUND" }, "path": ["untrusted"] },
            { "type": "INVALID", "path": ["search", "nodes", 0, "labels"] },
            { "type": "FORBIDDEN", "path": ["search"] }
        ]
    });
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        &serde_json::to_string(&body).unwrap(),
        &[],
    )]);
    let client = client(&scope, transport.clone());
    let request = GitHubInboxRequest::new(PrInboxBucket::ReviewRequested, None).unwrap();

    let result = client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await;

    let Err(Error::Provider { detail, .. }) = result else {
        panic!("expected GraphQL provider failure");
    };
    assert_eq!(
        detail,
        "the provider returned GraphQL errors for the query; operation=PullRequestInboxPage; errors=3+; categories=forbidden|not_found|invalid; paths=search|unknown|search.nodes.labels; signals=type:absent;code:present;path:present;message:absent"
    );
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn inbox_graphql_path_inspection_bounds_untrusted_segments() {
    let scope = github_scope("1");
    let body = json!({
        "data": { "search": Value::Null },
        "errors": [{
            "type": "FORBIDDEN",
            "path": [0, 1, 2, 3, 4, "search"]
        }]
    });
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        &serde_json::to_string(&body).unwrap(),
        &[],
    )]);
    let client = client(&scope, transport.clone());
    let request = GitHubInboxRequest::new(PrInboxBucket::ReviewRequested, None).unwrap();

    let result = client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await;

    let Err(Error::Provider { detail, .. }) = result else {
        panic!("expected GraphQL provider failure");
    };
    assert_eq!(
        detail,
        "the provider returned GraphQL errors for the query; operation=PullRequestInboxPage; errors=1; categories=forbidden; paths=unknown; signals=type:present;code:absent;path:present;message:absent"
    );
    transport.assert_exhausted(1);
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
    let request = GitHubInboxRequest::new(PrInboxBucket::ReviewRequested, None).unwrap();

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

#[tokio::test]
async fn inbox_graphql_error_message_classes_remain_bounded_and_private() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        r#"{"data":{"search":null},"errors":[{"message":"Cannot query field `hiddenToken` on type `PullRequest`: https://example.invalid/validation","path":["search","nodes",0,"labels",0,"name"]},{"message":"Query complexity limit exceeded: token=complexity-secret","path":["search","nodes",0,"latestReviews",0,"author"]},{"message":"Internal server error request=https://example.invalid/internal"}]}"#,
        &[],
    )]);
    let client = client(&scope, transport.clone());
    let request = GitHubInboxRequest::new(PrInboxBucket::ReviewRequested, None).unwrap();

    let result = client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await;

    let Err(Error::Provider { detail, .. }) = result else {
        panic!("expected GraphQL provider failure");
    };
    assert_eq!(
        detail,
        "the provider returned GraphQL errors for the query; operation=PullRequestInboxPage; errors=3; categories=invalid|complexity|internal; paths=search.nodes.labels|search.nodes.latestReviews|unknown; signals=type:absent;code:absent;path:absent;message:present"
    );
    assert!(!detail.contains("hiddenToken"));
    assert!(!detail.contains("https://example.invalid"));
    assert!(!detail.contains("token="));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn inbox_graphql_auth_and_rate_messages_are_classified_without_echoing_them() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        r#"{"data":{"search":null},"errors":[{"message":"Requires authentication token=auth-secret","path":["search"]},{"message":"Rate limit exceeded: https://example.invalid/rate","path":["search","nodes",0,"reviewRequests","nodes",0]}]}"#,
        &[],
    )]);
    let client = client(&scope, transport.clone());
    let request = GitHubInboxRequest::new(PrInboxBucket::ReviewRequested, None).unwrap();

    let result = client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await;

    let Err(Error::Provider { detail, .. }) = result else {
        panic!("expected GraphQL provider failure");
    };
    assert_eq!(
        detail,
        "the provider returned GraphQL errors for the query; operation=PullRequestInboxPage; errors=2; categories=forbidden|rate_limited; paths=search|search.nodes.reviewRequests; signals=none"
    );
    assert!(!detail.contains("auth-secret"));
    assert!(!detail.contains("https://example.invalid"));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn inbox_graphql_required_scopes_message_is_classified_without_echoing_it() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        r#"{"data":{"search":null},"errors":[{"message":"The token has not been granted required scopes: repo, read:org; token=scope-secret https://example.invalid/scopes","path":["search","nodes",0,"reviewRequests"]}]}"#,
        &[],
    )]);
    let client = client(&scope, transport.clone());
    let request = GitHubInboxRequest::new(PrInboxBucket::ReviewRequested, None).unwrap();

    let result = client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await;

    let Err(Error::Provider { detail, .. }) = result else {
        panic!("expected GraphQL provider failure");
    };
    assert_eq!(
        detail,
        "the provider returned GraphQL errors for the query; operation=PullRequestInboxPage; errors=1; categories=insufficient_scopes; paths=search.nodes.reviewRequests; signals=none"
    );
    assert!(!detail.contains("repo, read:org"));
    assert!(!detail.contains("scope-secret"));
    assert!(!detail.contains("https://example.invalid"));
    transport.assert_exhausted(1);
}
