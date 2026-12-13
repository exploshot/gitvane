use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    },
    time::{Clock, SleepFuture, Sleeper, Timestamp},
};
use providers::gitlab::GitlabAdapter;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
    conditional::ConditionalFetch, jitter::Jitter, origin::InstanceOrigin, pagination::PageCursor,
    rate_limit::RateLimitLedger,
};
use reqwest::Url;
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::Value;
use shared_errors::{Error, Result};

const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const NOW_SECONDS: i64 = 1_700_000_000;
const ETAG: &str = "\"discussions-v1\"";
const IF_NONE_MATCH: &str = "if-none-match";
const MERGE_REQUEST_NUMBER: u64 = 7;
const SINCE: &str = "2026-12-05T00:00:00Z";
const ONE_COMMENT_SINCE: &str = "2026-12-09T00:00:00Z";
const CHANGED_ETAG: &str = "\"discussions-v2\"";
const FULL: &str = include_str!("fixtures/gitlab/discussions_full.json");
const MALFORMED: &str = include_str!("fixtures/gitlab/discussions_malformed.json");

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn request_header(&self, index: usize, name: &str) -> Option<String> {
        self.requests.lock().unwrap()[index]
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_owned())
    }

    fn request_query(&self, index: usize) -> String {
        self.requests.lock().unwrap()[index].url().query().unwrap_or_default().to_owned()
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

struct FixedClock;

impl Clock for FixedClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(NOW_SECONDS)
    }
}

struct NoSleep;

impl Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) -> SleepFuture<'_> {
        Box::pin(async {})
    }
}

struct NoJitter;

impl Jitter for NoJitter {
    fn millis_upto(&self, _ceiling_millis: u64) -> Result<u64> {
        Ok(0)
    }
}

fn scope() -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::Cloud,
        InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
        InstanceOrigin::parse("https://gitlab.com").unwrap(),
    );
    AccountScope::new(instance, AccountId::new("1").unwrap())
}

fn repository(scope: &AccountScope) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}

fn adapter(scope: &AccountScope, transport: Arc<ScriptedTransport>) -> GitlabAdapter {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    let client = ApiClient::new(credential, transport, SpendCaller::ManualRefresh)
        .unwrap()
        .with_retry_environment(
            Arc::new(RateLimitLedger::new().unwrap()),
            Arc::new(FixedClock),
            Arc::new(NoSleep),
            Arc::new(NoJitter),
        );
    GitlabAdapter::new(client).unwrap()
}

fn reply(status: StatusCode, body: &str, headers: &[(&str, &str)]) -> TransportResult {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    Ok(HttpResponse { status, headers: map, body: body.as_bytes().to_vec() })
}

fn thread_ids(
    fetched: ConditionalFetch<
        providers::transport::pagination::Page<providers::contract::dto::ReviewThread>,
    >,
) -> Vec<String> {
    let ConditionalFetch::Fresh { value, .. } = fetched else {
        panic!("expected a fresh page");
    };
    value.items.into_iter().map(|thread| thread.id).collect()
}

#[tokio::test]
async fn a_second_fetch_with_the_validator_is_not_modified() {
    let scope = scope();
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, FULL, &[("etag", ETAG)]),
        reply(StatusCode::NOT_MODIFIED, "", &[]),
    ]);
    let adapter = adapter(&scope, transport.clone());
    let repository = repository(&scope);

    let first = adapter
        .discussions_if_changed(&repository, MERGE_REQUEST_NUMBER, PageCursor::First, None, None)
        .await
        .unwrap();
    let ConditionalFetch::Fresh { value, validator } = first else {
        panic!("expected a fresh page");
    };
    assert_eq!(validator.as_deref(), Some(ETAG));
    assert_eq!(value.items.len(), 3);

    let second = adapter
        .discussions_if_changed(
            &repository,
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            None,
            validator.as_deref(),
        )
        .await
        .unwrap();

    assert!(matches!(second, ConditionalFetch::NotModified));
    assert_eq!(transport.request_header(0, IF_NONE_MATCH), None);
    assert_eq!(transport.request_header(1, IF_NONE_MATCH).as_deref(), Some(ETAG));
}

#[tokio::test]
async fn a_since_filter_keeps_edited_resolved_and_new_threads_client_side() {
    let scope = scope();
    let transport = ScriptedTransport::new(vec![reply(StatusCode::OK, FULL, &[])]);
    let adapter = adapter(&scope, transport.clone());
    let since = Timestamp::parse(SINCE, "since").unwrap();

    let fetched = adapter
        .discussions_if_changed(
            &repository(&scope),
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            Some(&since),
            None,
        )
        .await
        .unwrap();

    assert!(!transport.request_query(0).contains("updated_after"));
    assert_eq!(thread_ids(fetched), vec!["bbbb2222".to_owned(), "cccc3333".to_owned()]);
}

#[tokio::test]
async fn a_malformed_thread_body_fails_typed() {
    let scope = scope();
    let transport = ScriptedTransport::new(vec![reply(StatusCode::OK, MALFORMED, &[])]);
    let adapter = adapter(&scope, transport);

    let error = adapter
        .discussions_if_changed(
            &repository(&scope),
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            None,
            None,
        )
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Validation { .. }));
}

#[tokio::test]
async fn a_malformed_caller_validator_is_refused_before_any_request() {
    let scope = scope();
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = adapter(&scope, transport.clone());

    let error = adapter
        .discussions_if_changed(
            &repository(&scope),
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            None,
            Some("not an etag"),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Validation { .. }));
    assert!(transport.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_validator_on_a_continued_page_is_refused_before_any_request() {
    let scope = scope();
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = adapter(&scope, transport.clone());
    let next = PageCursor::Next(
        Url::parse("https://gitlab.com/api/v4/projects/42/merge_requests/7/discussions?page=2")
            .unwrap(),
    );

    let error = adapter
        .discussions_if_changed(&repository(&scope), MERGE_REQUEST_NUMBER, next, None, Some(ETAG))
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Validation { .. }));
    assert!(transport.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_malformed_response_etag_is_ignored_on_an_unconditional_fetch() {
    let scope = scope();
    let transport =
        ScriptedTransport::new(vec![reply(StatusCode::OK, FULL, &[("etag", "not an etag")])]);
    let adapter = adapter(&scope, transport);

    let fetched = adapter
        .discussions_if_changed(
            &repository(&scope),
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            None,
            None,
        )
        .await
        .unwrap();

    let ConditionalFetch::Fresh { validator, .. } = fetched else {
        panic!("expected a fresh page");
    };
    assert_eq!(validator, None);
}

#[test]
fn the_recorded_fixtures_are_populated_json_lists() {
    let populations: Vec<usize> = [FULL, MALFORMED]
        .iter()
        .map(|body| serde_json::from_str::<Value>(body).unwrap().as_array().unwrap().len())
        .collect();
    assert_eq!(populations, vec![3, 1]);
}

#[tokio::test]
async fn unchanged_pr_is_304s_then_one_comment_is_one_delta_page() {
    let scope = scope();
    let next_link = "<https://gitlab.com/api/v4/projects/42/merge_requests/7/discussions?per_page=100&page=2>; rel=\"next\"";
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, FULL, &[("etag", ETAG)]),
        reply(StatusCode::NOT_MODIFIED, "", &[]),
        reply(StatusCode::OK, FULL, &[("etag", CHANGED_ETAG)]),
        reply(StatusCode::OK, FULL, &[("etag", ETAG), ("link", next_link)]),
    ]);
    let adapter = adapter(&scope, transport.clone());
    let repository = repository(&scope);
    let since = Timestamp::parse(ONE_COMMENT_SINCE, "since").unwrap();

    let first = adapter
        .discussions_if_changed(&repository, MERGE_REQUEST_NUMBER, PageCursor::First, None, None)
        .await
        .unwrap();
    let ConditionalFetch::Fresh { validator, .. } = first else {
        panic!("expected a fresh page");
    };
    assert_eq!(validator.as_deref(), Some(ETAG));

    let unchanged = adapter
        .discussions_if_changed(
            &repository,
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            Some(&since),
            validator.as_deref(),
        )
        .await
        .unwrap();
    assert!(matches!(unchanged, ConditionalFetch::NotModified));

    let edited = adapter
        .discussions_if_changed(
            &repository,
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            Some(&since),
            Some(ETAG),
        )
        .await
        .unwrap();
    let ConditionalFetch::Fresh { value, validator } = edited else {
        panic!("expected a fresh page");
    };
    assert_eq!(validator.as_deref(), Some(CHANGED_ETAG));
    assert_eq!(value.items.len(), 1);
    assert_eq!(value.items[0].id, "bbbb2222");

    let continued = adapter
        .discussions_if_changed(&repository, MERGE_REQUEST_NUMBER, PageCursor::First, None, None)
        .await
        .unwrap();
    let ConditionalFetch::Fresh { value, validator } = continued else {
        panic!("expected a fresh page");
    };
    assert!(value.next.is_some());
    assert_eq!(validator, None);
    assert_eq!(transport.request_header(1, IF_NONE_MATCH).as_deref(), Some(ETAG));
}
