use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::InboxSignal,
    time::{Clock, SleepFuture, Sleeper},
};
use providers::github::GithubAdapter;
use providers::gitlab::GitlabAdapter;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
    jitter::Jitter, origin::InstanceOrigin, rate_limit::RateLimitLedger,
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use shared_errors::{Error, Result};

const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const NOW_SECONDS: i64 = 1_700_000_000;
const GITHUB_ACCOUNT: &str = "583231";
const GITLAB_ACCOUNT: &str = "4242";
const NOTIFICATIONS_ETAG: &str = "\"notifications-v1\"";
const NEXT_NOTIFICATIONS_ETAG: &str = "\"notifications-v2\"";
const IF_NONE_MATCH: &str = "if-none-match";
const TOTAL_HEADER: &str = "x-total";
const OLDER_UPDATE: &str = "[{\"id\":11,\"updated_at\":\"2026-09-16T10:00:00.000Z\"}]";
const NEWER_UPDATE: &str = "[{\"id\":11,\"updated_at\":\"2026-09-16T11:30:00.000Z\"}]";
const OTHER_TOP: &str = "[{\"id\":12,\"updated_at\":\"2026-09-16T10:00:00.000Z\"}]";

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn path_and_query(&self, index: usize) -> String {
        let requests = self.requests.lock().unwrap();
        let url = requests[index].url();
        format!("{}?{}", url.path(), url.query().unwrap_or_default())
    }

    fn header(&self, index: usize, name: &str) -> Option<String> {
        self.requests.lock().unwrap()[index]
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_owned())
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

fn scope(kind: ProviderKind, api: &str, web: &str, account: &str) -> AccountScope {
    let instance = ProviderInstance::new(
        kind,
        Deployment::Cloud,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    );
    AccountScope::new(instance, AccountId::new(account).unwrap())
}

fn github_scope() -> AccountScope {
    scope(ProviderKind::GitHub, "https://api.github.com", "https://github.com", GITHUB_ACCOUNT)
}

fn gitlab_scope() -> AccountScope {
    scope(ProviderKind::GitLab, "https://gitlab.com/api/v4", "https://gitlab.com", GITLAB_ACCOUNT)
}

fn client(scope: &AccountScope, transport: Arc<ScriptedTransport>) -> ApiClient {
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

fn github(transport: Arc<ScriptedTransport>) -> GithubAdapter {
    GithubAdapter::new(client(&github_scope(), transport)).unwrap()
}

fn gitlab(transport: Arc<ScriptedTransport>) -> GitlabAdapter {
    GitlabAdapter::new(client(&gitlab_scope(), transport)).unwrap()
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

#[tokio::test]
async fn github_first_poll_is_changed_and_pending_until_committed() {
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::OK,
        "[{\"id\":\"1\"}]",
        &[("etag", NOTIFICATIONS_ETAG), ("x-poll-interval", "60")],
    )]);
    let adapter = github(transport.clone());

    let poll = adapter.poll_inbox_signal().await.unwrap();

    assert_eq!(poll.signal, InboxSignal::Changed { poll_interval: Some(Duration::from_secs(60)) });
    assert_eq!(poll.pending.len(), 1);
    let stored = poll.pending[0].stored().unwrap().clone();
    assert_eq!(stored.etag(), Some(NOTIFICATIONS_ETAG));
    assert_eq!(adapter.conditional_validators().unwrap().len(), 0);
    adapter.commit_inbox_signal(&poll.pending).unwrap();
    assert_eq!(adapter.conditional_validators().unwrap(), vec![stored]);
    assert_eq!(transport.path_and_query(0), "/notifications?participating=true&per_page=1");
    assert_eq!(transport.header(0, IF_NONE_MATCH), None);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn github_seeded_poll_answered_304_is_unchanged() {
    let first_transport =
        ScriptedTransport::new(vec![reply(StatusCode::OK, "[]", &[("etag", NOTIFICATIONS_ETAG)])]);
    let first = github(first_transport.clone());
    let pending = first.poll_inbox_signal().await.unwrap().pending;
    first.commit_inbox_signal(&pending).unwrap();
    let exported = first.conditional_validators().unwrap();
    assert_eq!(exported.len(), 1);
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::NOT_MODIFIED,
        "",
        &[("x-poll-interval", "5")],
    )]);
    let seeded = client(&github_scope(), transport.clone()).with_validators(&exported).unwrap();
    let adapter = GithubAdapter::new(seeded).unwrap();

    let poll = adapter.poll_inbox_signal().await.unwrap();

    assert_eq!(
        poll.signal,
        InboxSignal::Unchanged { poll_interval: Some(Duration::from_secs(60)) }
    );
    assert_eq!(poll.pending.len(), 0);
    assert_eq!(transport.header(0, IF_NONE_MATCH).as_deref(), Some(NOTIFICATIONS_ETAG));
    first_transport.assert_exhausted(1);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn github_change_survives_a_failed_sweep_until_committed() {
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, "[]", &[("etag", NOTIFICATIONS_ETAG)]),
        reply(StatusCode::OK, "[]", &[("etag", NEXT_NOTIFICATIONS_ETAG)]),
        reply(StatusCode::NOT_MODIFIED, "", &[]),
    ]);
    let adapter = github(transport.clone());

    let failed_sweep = adapter.poll_inbox_signal().await.unwrap();
    let retried = adapter.poll_inbox_signal().await.unwrap();
    adapter.commit_inbox_signal(&retried.pending).unwrap();
    let settled = adapter.poll_inbox_signal().await.unwrap();

    assert_eq!(failed_sweep.signal, InboxSignal::Changed { poll_interval: None });
    assert_eq!(retried.signal, InboxSignal::Changed { poll_interval: None });
    assert_eq!(transport.header(1, IF_NONE_MATCH), None);
    assert_eq!(settled.signal, InboxSignal::Unchanged { poll_interval: None });
    assert_eq!(transport.header(2, IF_NONE_MATCH).as_deref(), Some(NEXT_NOTIFICATIONS_ETAG));
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn github_rejected_credentials_are_an_error() {
    let transport = ScriptedTransport::new(vec![reply(
        StatusCode::UNAUTHORIZED,
        "{\"message\":\"Bad credentials\"}",
        &[],
    )]);
    let adapter = github(transport.clone());

    let result = adapter.poll_inbox_signal().await;

    let Err(Error::ProviderResponse { provider, status_code, detail }) = result else {
        panic!("expected a typed provider response error, got {result:?}");
    };
    assert_eq!(provider, "github");
    assert_eq!(status_code, StatusCode::UNAUTHORIZED.as_u16());
    assert_eq!(
        detail,
        providers::transport::diagnostics::ConnectionFailure::Authentication
            .detail_for(providers::transport::diagnostics::CredentialSource::Supplied, None)
    );
    transport.assert_exhausted(1);
}

fn listed(body: &str, total: &str) -> TransportResult {
    reply(StatusCode::OK, body, &[(TOTAL_HEADER, total)])
}

#[tokio::test]
async fn gitlab_matching_fingerprints_report_unchanged_across_buckets() {
    let transport = ScriptedTransport::new(vec![
        listed(OLDER_UPDATE, "3"),
        listed(OLDER_UPDATE, "2"),
        listed(OLDER_UPDATE, "3"),
        listed(OLDER_UPDATE, "2"),
        listed(OLDER_UPDATE, "3"),
        listed(NEWER_UPDATE, "2"),
        listed(OLDER_UPDATE, "3"),
        listed(NEWER_UPDATE, "2"),
        listed(OLDER_UPDATE, "4"),
        listed(NEWER_UPDATE, "2"),
        listed(OTHER_TOP, "4"),
        listed("[]", "0"),
    ]);
    let adapter = gitlab(transport.clone());

    let first = adapter.poll_inbox_signal().await.unwrap();
    adapter.commit_inbox_signal(&first.pending).unwrap();
    let unchanged = adapter.poll_inbox_signal().await.unwrap();
    let updated = adapter.poll_inbox_signal().await.unwrap();
    let uncommitted = adapter.poll_inbox_signal().await.unwrap();
    adapter.commit_inbox_signal(&uncommitted.pending).unwrap();
    let counted = adapter.poll_inbox_signal().await.unwrap();
    adapter.commit_inbox_signal(&counted.pending).unwrap();
    let reordered = adapter.poll_inbox_signal().await.unwrap();

    assert_eq!(first.signal, InboxSignal::Changed { poll_interval: None });
    assert_eq!(first.pending.len(), 2);
    assert_eq!(adapter.conditional_validators().unwrap().len(), 2);
    assert_eq!(unchanged.signal, InboxSignal::Unchanged { poll_interval: None });
    assert_eq!(unchanged.pending.len(), 0);
    assert_eq!(updated.signal, InboxSignal::Changed { poll_interval: None });
    assert_eq!(updated.pending.len(), 1);
    assert_eq!(uncommitted.signal, InboxSignal::Changed { poll_interval: None });
    assert_eq!(uncommitted.pending.len(), 1);
    assert_eq!(counted.signal, InboxSignal::Changed { poll_interval: None });
    assert_eq!(counted.pending.len(), 1);
    assert_eq!(reordered.signal, InboxSignal::Changed { poll_interval: None });
    assert_eq!(reordered.pending.len(), 2);
    assert_eq!(transport.header(2, IF_NONE_MATCH), None);
    transport.assert_exhausted(12);
}
