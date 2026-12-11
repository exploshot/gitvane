use providers::transport::SpendCaller;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc as blocking_mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc};
use tracing::field::{Field, Visit};
use tracing::instrument::WithSubscriber;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::MAX_INBOX_CURSOR_BYTES,
    time::{Clock, SleepFuture, Sleeper, Timestamp},
};
use providers::transport::{
    ApiClient, GitHubGraphQlRequest, GitHubInboxRequest, HttpResponse, HttpTransport,
    MAX_CACHED_GITHUB_FILE_PAGES, MAX_GITHUB_CONCURRENT_REQUESTS, ResponseFuture, TransportResult,
    conditional::{ConditionalOutcome, MAX_CACHED_VALIDATORS, ValidatorCapture},
    diagnostics::{ConnectionFailure, classify_response, classify_status},
    headers::{
        MAX_POLL_INTERVAL_SECONDS, MIN_POLL_INTERVAL_SECONDS, clamp_poll_interval, is_valid_etag,
        poll_interval,
    },
    jitter::Jitter,
    origin::InstanceOrigin,
    pagination::PageCursor,
    rate_limit::{MIN_RATE_LIMIT_COOLOFF_SECONDS, RateLimitLedger, RateLimitStatus},
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::pull_request_inbox::{
    ConditionalValidatorRecord, PrInboxBucket, PrInboxStateScope,
};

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
const EXTRA_PARALLEL_PAGE_LOADS: usize = 4;
const PARALLEL_PAGE_WAIT: Duration = Duration::from_secs(5);
const UPDATED_RESET_SECONDS: u64 = NOW_SECONDS as u64 + 60;
const QUEUED_PREFLIGHT_CLOCK_READS: usize = 2;
const ROUTE_WORD_REPOSITORIES: [(&str, &str); 4] =
    [("search", "files"), ("files", "search"), ("comments", "reviews"), ("repos", "repositories")];
const PULL_FILES_ENDPOINT: &str = "/repos/{value}/{value}/pulls/{value}/files";
const PREFIXED_GHES_API_ORIGIN: &str = "https://ghes.internal/prefix/api/v3";
const PREFIXED_GHES_WEB_ORIGIN: &str = "https://ghes.internal/prefix";
const SEARCH_ENDPOINT: &str = "/search/{value}";
const REPOSITORY_ENDPOINT: &str = "/repos/{value}/{value}";
static OBSERVATION_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static OBSERVATION_DISPATCHES: OnceLock<(tracing::Dispatch, tracing::Dispatch)> = OnceLock::new();
static OBSERVATION_SENDER: Mutex<Option<mpsc::UnboundedSender<ObservationCapture>>> =
    Mutex::new(None);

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

struct BlockingTransport {
    active: AtomicUsize,
    maximum: AtomicUsize,
    started: AtomicUsize,
    release: Semaphore,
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

impl BlockingTransport {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            active: AtomicUsize::new(0),
            maximum: AtomicUsize::new(0),
            started: AtomicUsize::new(0),
            release: Semaphore::new(0),
        })
    }
}

impl HttpTransport for BlockingTransport {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.maximum.fetch_max(active, Ordering::SeqCst);
            self.started.fetch_add(1, Ordering::SeqCst);
            let permit = self.release.acquire().await.expect("test release semaphore");
            permit.forget();
            self.active.fetch_sub(1, Ordering::SeqCst);
            reply(StatusCode::OK, "[]", &[])
        })
    }
}

const OBSERVATION_MESSAGE: &str = "provider_rate_limit_observation";

struct ObservationVisitor<'a>(&'a mut Vec<String>);

impl Visit for ObservationVisitor<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.push(format!("{}={value:?}", field.name()));
    }
}

type ObservationCapture = (Vec<String>, blocking_mpsc::Sender<()>);

struct ObservationSubscriber;
struct ObservationSenderReset;

impl Drop for ObservationSenderReset {
    fn drop(&mut self) {
        OBSERVATION_SENDER.lock().unwrap().take();
    }
}

fn observation_channel() -> (tracing::Dispatch, mpsc::UnboundedReceiver<ObservationCapture>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let dispatches = OBSERVATION_DISPATCHES.get_or_init(|| {
        (
            tracing::Dispatch::new(ObservationSubscriber),
            tracing::Dispatch::new(ObservationSubscriber),
        )
    });
    let previous = OBSERVATION_SENDER.lock().unwrap().replace(sender);
    assert!(previous.is_none());
    (dispatches.0.clone(), receiver)
}

async fn captured_observations<T: std::fmt::Debug>(
    mut receiver: mpsc::UnboundedReceiver<ObservationCapture>,
    expected: usize,
    mut call: tokio::task::JoinHandle<T>,
) -> (Vec<String>, T) {
    let _reset = ObservationSenderReset;
    let mut captured = Vec::new();
    for _ in 0..expected {
        let (fields, release) = tokio::select! {
            observed = receiver.recv() => observed.expect("expected provider observation"),
            completed = &mut call => panic!("provider call completed before observation: {completed:?}"),
        };
        assert!(!fields.is_empty());
        assert!(!call.is_finished());
        captured.extend(fields);
        release.send(()).expect("provider observation remains active");
    }
    assert!(!captured.is_empty());
    let result = tokio::select! {
        _ = receiver.recv() => panic!("unexpected provider observation before call completion"),
        completed = &mut call => completed.expect("provider call task"),
    };
    let sender = OBSERVATION_SENDER.lock().unwrap().take();
    assert!(sender.is_some());
    drop(sender);
    assert!(receiver.recv().await.is_none());
    (captured, result)
}

impl Subscriber for ObservationSubscriber {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _attributes: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = Vec::new();
        event.record(&mut ObservationVisitor(&mut fields));
        if !fields.iter().any(|field| field.contains(OBSERVATION_MESSAGE)) {
            return;
        }
        let (release, wait) = blocking_mpsc::channel();
        OBSERVATION_SENDER
            .lock()
            .unwrap()
            .as_ref()
            .expect("observation sender remains active")
            .send((fields, release))
            .expect("observation receiver remains open");
        wait.recv().expect("provider observation was captured");
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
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
async fn a_revalidated_file_page_uses_current_rate_limit_headers() {
    let scope = github_scope("fresh-file-page-rate-limit");
    let transport = ScriptedTransport::new(vec![
        ok_list(&[
            ("etag", ETAG),
            ("x-ratelimit-limit", "5000"),
            ("x-ratelimit-remaining", "4999"),
            ("x-ratelimit-reset", "1700000030"),
            ("retry-after", "1"),
        ]),
        not_modified(&[
            ("x-ratelimit-limit", "6000"),
            ("x-ratelimit-remaining", "5998"),
            ("x-ratelimit-reset", "1700000060"),
            ("retry-after", "3"),
        ]),
    ]);
    let api = client(&scope, transport.clone());
    api.page(&["repos", "owner", "repository", "pulls", "59", "files"], &[], PageCursor::First)
        .await
        .unwrap();
    let reopened = api
        .page(&["repos", "owner", "repository", "pulls", "59", "files"], &[], PageCursor::First)
        .await
        .unwrap();
    assert_eq!(reopened.rate_limit.limit, Some(6000));
    assert_eq!(reopened.rate_limit.remaining, Some(5998));
    assert_eq!(reopened.rate_limit.reset_epoch_seconds, Some(UPDATED_RESET_SECONDS));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn invalid_file_pages_do_not_seed_conditional_cache() {
    let invalid = ["{", "{}"];
    assert_eq!(invalid.len(), 2);
    for (index, body) in invalid.into_iter().enumerate() {
        let scope = github_scope(&format!("invalid-file-page-{index}"));
        let transport = ScriptedTransport::new(vec![
            reply(StatusCode::OK, body, &[("etag", ETAG)]),
            ok_list(&[]),
        ]);
        let api = client(&scope, transport.clone());
        let segments = ["repos", "owner", "repository", "pulls", "59", "files"];
        assert!(api.page(&segments, &[], PageCursor::First).await.is_err());
        assert!(api.page(&segments, &[], PageCursor::First).await.is_ok());
        assert_eq!(transport.header_count(1, IF_NONE_MATCH), 0);
        transport.assert_exhausted(2);
    }
}

#[tokio::test]
async fn invalid_file_page_pagination_does_not_seed_conditional_cache() {
    let scope = github_scope("invalid-file-page-pagination");
    let transport = ScriptedTransport::new(vec![
        ok_list(&[
            ("etag", ETAG),
            (
                "link",
                "<https://other.example/repos/owner/repository/pulls/59/files?page=2>; rel=\"next\"",
            ),
        ]),
        ok_list(&[]),
    ]);
    let api = client(&scope, transport.clone());
    let segments = ["repos", "owner", "repository", "pulls", "59", "files"];
    assert!(api.page(&segments, &[], PageCursor::First).await.is_err());
    assert!(api.page(&segments, &[], PageCursor::First).await.is_ok());
    assert_eq!(transport.header_count(1, IF_NONE_MATCH), 0);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn malformed_changed_file_entries_do_not_seed_conditional_cache() {
    let scope = github_scope("invalid-file-entry");
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, "[{\"filename\":\"first.rs\"}]", &[("etag", ETAG)]),
        ok_list(&[]),
    ]);
    let api = client(&scope, transport.clone());
    let segments = ["repos", "owner", "repository", "pulls", "59", "files"];
    assert!(api.page(&segments, &[], PageCursor::First).await.is_err());
    assert!(api.page(&segments, &[], PageCursor::First).await.is_ok());
    assert_eq!(transport.header_count(1, IF_NONE_MATCH), 0);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn three_supported_pull_windows_retain_the_first_pulls_file_validators() {
    let scope = github_scope("three-file-windows");
    let pulls = [59, 60, 61];
    let page_size = providers::transport::pagination::DEFAULT_PAGE_SIZE;
    let query = [("per_page", page_size.to_string())];
    let pages_per_pull =
        providers::review_capture::GITHUB_REVIEW_FILES_PAGE_CEILING / page_size as usize;
    let expected_pages = pulls.len() * pages_per_pull;
    assert_eq!(pulls.len(), 3);
    assert_eq!(pages_per_pull, 30);
    assert_eq!(expected_pages, MAX_CACHED_GITHUB_FILE_PAGES);
    let mut replies = Vec::with_capacity(expected_pages + pages_per_pull);
    for _ in 0..expected_pages {
        replies.push(ok_list(&[("etag", ETAG)]));
    }
    for _ in 0..pages_per_pull {
        replies.push(not_modified(&[]));
    }
    let transport = ScriptedTransport::new(replies);
    let api = client(&scope, transport.clone());
    for pull in pulls {
        for page in 1..=pages_per_pull {
            let number = pull.to_string();
            let segments = ["repos", "owner", "repository", "pulls", number.as_str(), "files"];
            let cursor = if page == 1 {
                PageCursor::First
            } else {
                PageCursor::from_next(&format!(
                    "https://api.github.com/repos/owner/repository/pulls/{pull}/files?per_page={page_size}&page={page}"
                ))
                .unwrap()
            };
            assert!(api.page(&segments, &query, cursor).await.is_ok());
        }
    }
    for page in 1..=pages_per_pull {
        let cursor = if page == 1 {
            PageCursor::First
        } else {
            PageCursor::from_next(&format!(
                "https://api.github.com/repos/owner/repository/pulls/59/files?per_page={page_size}&page={page}"
            ))
            .unwrap()
        };
        assert!(
            api.page(&["repos", "owner", "repository", "pulls", "59", "files"], &query, cursor)
                .await
                .is_ok()
        );
    }
    assert_eq!(transport.request_count(), expected_pages + pages_per_pull);
    for index in expected_pages..expected_pages + pages_per_pull {
        assert_eq!(transport.header(index, IF_NONE_MATCH).as_deref(), Some(ETAG));
    }
    transport.assert_exhausted(expected_pages + pages_per_pull);
}

#[tokio::test]
async fn github_page_sends_stay_within_the_account_bound() {
    let scope = github_scope("bounded-pages");
    let transport = BlockingTransport::new();
    let clients =
        [Arc::new(client(&scope, transport.clone())), Arc::new(client(&scope, transport.clone()))];
    let page_loads = MAX_GITHUB_CONCURRENT_REQUESTS + EXTRA_PARALLEL_PAGE_LOADS;
    let mut tasks = Vec::with_capacity(page_loads);
    for index in 0..page_loads {
        let api = clients[index % clients.len()].clone();
        tasks.push(tokio::spawn(async move {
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
    .expect("parallel page sends reached the bound");
    assert_eq!(transport.active.load(Ordering::SeqCst), MAX_GITHUB_CONCURRENT_REQUESTS);
    transport.release.add_permits(page_loads);
    for task in tasks {
        assert!(task.await.expect("page task").is_ok());
    }
    assert_eq!(transport.started.load(Ordering::SeqCst), page_loads);
    assert_eq!(transport.maximum.load(Ordering::SeqCst), MAX_GITHUB_CONCURRENT_REQUESTS);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rate_limit_observation_records_the_resource_and_endpoint_template() {
    let _observation_lock = OBSERVATION_TEST_LOCK.lock().await;
    let scope = github_scope("observation");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        "{}",
        &[
            ("x-ratelimit-resource", "search"),
            ("x-ratelimit-remaining", "29"),
            ("x-ratelimit-reset", "1700000060"),
            ("retry-after", "3"),
        ],
    )]);
    let api = client(&scope, transport);
    let (subscriber, observations) = observation_channel();
    let call = tokio::spawn(async move {
        api.get(&["repos", "owner", "repository", "pulls", "59", "files"])
            .with_subscriber(subscriber)
            .await
    });
    let (captured, result) = captured_observations(observations, 1, call).await;
    result.unwrap();
    assert!(captured.len() >= 6);
    assert!(captured.iter().any(|field| field == "resource=\"search\""));
    assert!(captured.iter().any(|field| field == "status=200"));
    assert!(captured.iter().any(|field| field == "remaining=Value(29)"));
    assert!(captured.iter().any(|field| field == "reset=Value(1700000060)"));
    assert!(captured.iter().any(|field| field.contains("retry_after=Ok(Wait { seconds: 3")));
    assert!(
        captured.iter().any(|field| field.contains("/repos/{value}/{value}/pulls/{value}/files"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prefixed_enterprise_search_cool_off_refuses_repeat_search_and_permits_core() {
    let _observation_lock = OBSERVATION_TEST_LOCK.lock().await;
    let scope = AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            Deployment::SelfHosted,
            InstanceOrigin::parse(PREFIXED_GHES_API_ORIGIN).unwrap(),
            InstanceOrigin::parse(PREFIXED_GHES_WEB_ORIGIN).unwrap(),
        ),
        AccountId::new("prefixed-search").unwrap(),
    );
    let transport = ScriptedTransport::new(vec![
        reply(
            StatusCode::FORBIDDEN,
            "rate limit exceeded",
            &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "1700000060")],
        ),
        ok_list(&[]),
    ]);
    let api = client(&scope, transport.clone());
    let (subscriber, observations) = observation_channel();

    let call = tokio::spawn(async move {
        assert!(matches!(
            api.get(&["search", "issues"]).with_subscriber(subscriber.clone()).await,
            Err(Error::RateLimited { .. })
        ));
        assert!(matches!(
            api.get(&["search", "issues"]).with_subscriber(subscriber.clone()).await,
            Err(Error::RateLimited { .. })
        ));
        assert!(
            api.get(&["repos", "owner", "repository"]).with_subscriber(subscriber).await.is_ok()
        );
    });
    let (captured, ()) = captured_observations(observations, 2, call).await;
    let endpoints: Vec<_> =
        captured.iter().filter(|field| field.starts_with("endpoint=")).collect();
    assert_eq!(endpoints.len(), 2);
    assert!(captured.iter().any(|field| field == "resource=\"search\""));
    assert!(captured.iter().any(|field| field == "resource=\"core\""));
    assert!(endpoints.iter().any(|field| field.strip_prefix("endpoint=") == Some(SEARCH_ENDPOINT)));
    assert!(
        endpoints.iter().any(|field| field.strip_prefix("endpoint=") == Some(REPOSITORY_ENDPOINT))
    );
    transport.assert_exhausted(2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn graphql_cool_off_refuses_repeat_graphql_and_permits_core() {
    let _observation_lock = OBSERVATION_TEST_LOCK.lock().await;
    let scope = github_scope("graphql-cooloff");
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::FORBIDDEN, "rate limit exceeded", &[("x-ratelimit-remaining", "0")]),
        ok_list(&[]),
        ok_list(&[]),
    ]);
    let api = client(&scope, transport.clone());
    let (subscriber, observations) = observation_channel();
    let request = GitHubGraphQlRequest::Inbox(
        GitHubInboxRequest::new(
            PrInboxBucket::Authored,
            PrInboxStateScope::Open,
            String::new(),
            None,
        )
        .unwrap(),
    );

    let call = tokio::spawn(async move {
        assert!(matches!(
            api.execute_github_graphql(&request).with_subscriber(subscriber.clone()).await,
            Err(Error::RateLimited { .. })
        ));
        assert!(matches!(
            api.execute_github_graphql(&request).with_subscriber(subscriber.clone()).await,
            Err(Error::RateLimited { .. })
        ));
        assert!(api.get(&["search", "issues"]).with_subscriber(subscriber.clone()).await.is_ok());
        assert!(
            api.get(&["repos", "owner", "repository"]).with_subscriber(subscriber).await.is_ok()
        );
    });
    let (captured, ()) = captured_observations(observations, 3, call).await;
    assert!(captured.iter().any(|field| field == "resource=\"graphql\""));
    transport.assert_exhausted(3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_search_cool_off_refuses_repeat_code_search_and_permits_core() {
    let _observation_lock = OBSERVATION_TEST_LOCK.lock().await;
    let scope = github_scope("code-search-cooloff");
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::FORBIDDEN, "rate limit exceeded", &[("x-ratelimit-remaining", "0")]),
        ok_list(&[]),
        ok_list(&[]),
    ]);
    let api = client(&scope, transport.clone());
    let (subscriber, observations) = observation_channel();

    let call = tokio::spawn(async move {
        assert!(matches!(
            api.get(&["search", "code"]).with_subscriber(subscriber.clone()).await,
            Err(Error::RateLimited { .. })
        ));
        assert!(matches!(
            api.get(&["search", "code"]).with_subscriber(subscriber.clone()).await,
            Err(Error::RateLimited { .. })
        ));
        assert!(api.get(&["search", "issues"]).with_subscriber(subscriber.clone()).await.is_ok());
        assert!(
            api.get(&["repos", "owner", "repository"]).with_subscriber(subscriber).await.is_ok()
        );
    });
    let (captured, ()) = captured_observations(observations, 3, call).await;
    assert!(captured.iter().any(|field| field == "resource=\"code_search\""));
    transport.assert_exhausted(3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn route_word_owner_and_repository_names_are_redacted_in_observation_endpoint() {
    let _observation_lock = OBSERVATION_TEST_LOCK.lock().await;
    let scope = github_scope("route-word-observation");
    let replies =
        ROUTE_WORD_REPOSITORIES.iter().map(|_| reply(StatusCode::OK, "{}", &[])).collect();
    let transport = ScriptedTransport::new(replies);
    let api = client(&scope, transport.clone());
    let (subscriber, observations) = observation_channel();
    let call = tokio::spawn(async move {
        for (owner, repository) in ROUTE_WORD_REPOSITORIES {
            api.get(&["repos", owner, repository, "pulls", "59", "files"])
                .with_subscriber(subscriber.clone())
                .await
                .unwrap();
        }
    });
    let (captured, ()) =
        captured_observations(observations, ROUTE_WORD_REPOSITORIES.len(), call).await;
    let endpoints: Vec<_> =
        captured.iter().filter(|field| field.starts_with("endpoint=")).collect();
    assert_eq!(endpoints.len(), ROUTE_WORD_REPOSITORIES.len());
    assert!(
        endpoints.iter().all(|field| field.strip_prefix("endpoint=") == Some(PULL_FILES_ENDPOINT))
    );
    transport.assert_exhausted(ROUTE_WORD_REPOSITORIES.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn canonical_repository_route_is_preserved_in_observation_endpoint() {
    let _observation_lock = OBSERVATION_TEST_LOCK.lock().await;
    let scope = github_scope("canonical-observation");
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, "{}", &[]),
        reply(StatusCode::OK, "{}", &[]),
    ]);
    let api = client(&scope, transport.clone());
    let route = ["repositories", "42", "pulls", "59", "files"];
    let (subscriber, observations) = observation_channel();
    api.get(&route).with_subscriber(tracing::Dispatch::none()).await.unwrap();
    assert_eq!(transport.request_count(), 1);
    tracing::callsite::rebuild_interest_cache();
    let call = tokio::spawn(async move { api.get(&route).with_subscriber(subscriber).await });
    let (captured, result) = captured_observations(observations, 1, call).await;
    result.unwrap();
    assert!(
        captured.iter().any(|field| field.contains("/repositories/{value}/pulls/{value}/files"))
    );
    transport.assert_exhausted(2);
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
async fn unrelated_forbidden_with_retry_after_does_not_start_a_cooloff() {
    let scope = github_scope("unrelated-forbidden");
    let headers = [("retry-after", "30"), ("x-ratelimit-remaining", "4000")];
    assert_eq!(
        classify_response(StatusCode::FORBIDDEN, &header_map(&headers), b"access denied"),
        Some(ConnectionFailure::Authorization)
    );
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::FORBIDDEN, "access denied", &headers),
        ok_list(&[]),
    ]);
    let api = client(&scope, transport.clone());
    assert!(matches!(fetch(&api).await, Ok(ConditionalOutcome::Unavailable)));
    assert!(fetch(&api).await.is_ok());
    transport.assert_exhausted(2);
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
    let authored = GitHubInboxRequest::new(
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
        String::new(),
        None,
    )
    .unwrap();
    let review = GitHubInboxRequest::new(
        PrInboxBucket::ReviewRequested,
        PrInboxStateScope::Open,
        String::new(),
        Some("Y3Vyc29yOjE="),
    )
    .unwrap();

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
        let result = GitHubInboxRequest::new(
            PrInboxBucket::Authored,
            PrInboxStateScope::Open,
            String::new(),
            Some(cursor),
        );
        assert!(matches!(result, Err(Error::Validation { .. })));
    }
    let bounded = "a".repeat(MAX_INBOX_CURSOR_BYTES);
    assert!(
        GitHubInboxRequest::new(
            PrInboxBucket::Authored,
            PrInboxStateScope::Open,
            String::new(),
            Some(&bounded)
        )
        .is_ok()
    );
}

#[tokio::test]
async fn inbox_graphql_reads_retry_a_503_like_get() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::SERVICE_UNAVAILABLE, "{}", &[]),
        graphql_ok(&[]),
    ]);
    let client = client(&scope, transport.clone());
    let request = GitHubInboxRequest::new(
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
        String::new(),
        None,
    )
    .unwrap();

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

#[tokio::test]
async fn inbox_graphql_error_message_classes_remain_bounded_and_private() {
    let scope = github_scope("1");
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        r#"{"data":{"search":null},"errors":[{"message":"Cannot query field `hiddenToken` on type `PullRequest`: https://example.invalid/validation","path":["search","nodes",0,"labels",0,"name"]},{"message":"Query complexity limit exceeded: token=complexity-secret","path":["search","nodes",0,"latestReviews",0,"author"]},{"message":"Internal server error request=https://example.invalid/internal"}]}"#,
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
    let request = GitHubInboxRequest::new(
        PrInboxBucket::ReviewRequested,
        PrInboxStateScope::Open,
        String::new(),
        None,
    )
    .unwrap();

    let result = client.execute_github_graphql(&GitHubGraphQlRequest::Inbox(request)).await;

    let Err(Error::RateLimited { detail, .. }) = result else {
        panic!("expected GraphQL rate limit failure");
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
        "the provider returned GraphQL errors for the query; operation=PullRequestInboxPage; errors=1; categories=insufficient_scopes; paths=search.nodes.reviewRequests; signals=none"
    );
    assert!(!detail.contains("repo, read:org"));
    assert!(!detail.contains("scope-secret"));
    assert!(!detail.contains("https://example.invalid"));
    transport.assert_exhausted(1);
}
