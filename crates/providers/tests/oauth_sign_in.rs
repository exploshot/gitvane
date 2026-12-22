use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Barrier, Mutex, Once};
use std::time::Duration;

use providers::contract::identity::ProviderKind;
use providers::contract::time::{Clock, SleepFuture, Sleeper};
use providers::oauth::attempt::{
    ATTEMPT_ID_CHARACTERS, BrowserOpener, ConnectFuture, MAX_ACTIVE_ATTEMPTS,
    MAX_ATTEMPT_LIFETIME_SECONDS, SignInCompletion, SignInRegistry, SignInSink,
};
use providers::oauth::config::{GITHUB_CLIENT_ID_VARIABLE, GITLAB_CLIENT_ID_VARIABLE};
use providers::oauth::pkce::base64url;
use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, TransportFault};
use reqwest::{Request, StatusCode, Url, header::HeaderMap};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderAccountView, ProviderDeployment, ProviderOAuthGrant,
    ProviderScopeProfile, ProviderSignInErrorCode, ProviderSignInState, ProviderSignInStatus,
};
use tokio::sync::{Notify, oneshot};

const GITHUB_CLIENT_ID: &str = "Iv1.fixture-github-client";
const GITLAB_CLIENT_ID: &str = "fixture-gitlab-client";
const DEVICE_CODE: &str = "fixture-device-code-never-live";
const ACCESS_TOKEN: &str = "fixture-access-token-never-live";
const REFRESH_TOKEN: &str = "fixture-refresh-token-never-live";
const AUTHORIZATION_CODE: &str = "fixture-authorization-code";
const USER_CODE: &str = "WDJB-MJHT";
const VERIFICATION_URL: &str = "https://github.com/login/device";
const LOGIN: &str = "octocat";
const SETTLE_TICK: Duration = Duration::from_millis(2);
const MAX_SETTLE_TICKS: usize = 500;
const BACKGROUND_SETTLE_TIMEOUT: Duration = Duration::from_secs(5);

static CONFIGURE: Once = Once::new();

fn configure() {
    CONFIGURE.call_once(|| {
        unsafe { std::env::set_var(GITHUB_CLIENT_ID_VARIABLE, GITHUB_CLIENT_ID) };
        unsafe { std::env::set_var(GITLAB_CLIENT_ID_VARIABLE, GITLAB_CLIENT_ID) };
    });
}

struct FakeClock {
    seconds: AtomicI64,
}

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self { seconds: AtomicI64::new(1_700_000_000) })
    }
    fn advance(&self, seconds: u64) {
        self.seconds.fetch_add(seconds as i64, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.seconds.load(Ordering::SeqCst))
    }
}

struct FakeSleeper {
    clock: Arc<FakeClock>,
    expire_lifetime: bool,
    slept: Mutex<Vec<u64>>,
}

impl FakeSleeper {
    fn new(clock: &Arc<FakeClock>, expire_lifetime: bool) -> Arc<Self> {
        Arc::new(Self { clock: Arc::clone(clock), expire_lifetime, slept: Mutex::new(Vec::new()) })
    }
    fn intervals(&self) -> Vec<u64> {
        self.slept.lock().expect("sleep log").clone()
    }
}

impl Sleeper for FakeSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        Box::pin(async move {
            if duration.as_secs() >= MAX_ATTEMPT_LIFETIME_SECONDS && !self.expire_lifetime {
                std::future::pending::<()>().await;
            }
            self.slept.lock().expect("sleep log").push(duration.as_secs());
            self.clock.advance(duration.as_secs());
            tokio::time::sleep(SETTLE_TICK).await;
        })
    }
}

struct RecordingOpener {
    fails: bool,
    urls: Mutex<Vec<String>>,
}

impl RecordingOpener {
    fn new(fails: bool) -> Arc<Self> {
        Arc::new(Self { fails, urls: Mutex::new(Vec::new()) })
    }
    fn urls(&self) -> Vec<String> {
        self.urls.lock().expect("opened urls").clone()
    }
}

impl BrowserOpener for RecordingOpener {
    fn open(&self, url: &str) -> Result<providers::oauth::attempt::BrowserExit> {
        self.urls.lock().expect("opened urls").push(url.to_owned());
        if self.fails {
            return Err(Error::Ipc { detail: "browser unavailable".to_owned() });
        }
        Ok(Box::pin(std::future::ready(Ok(()))))
    }
}

struct BlockingOpener {
    entered: Arc<Barrier>,
    release: Arc<Barrier>,
}

impl BrowserOpener for BlockingOpener {
    fn open(&self, _url: &str) -> Result<providers::oauth::attempt::BrowserExit> {
        self.entered.wait();
        self.release.wait();
        Ok(Box::pin(std::future::ready(Ok(()))))
    }
}

struct BlockingReopenOpener {
    calls: AtomicI64,
    entered: Arc<Barrier>,
    release: Arc<Barrier>,
}

struct DeferredOpener {
    result: Mutex<Option<oneshot::Receiver<Result<()>>>>,
    calls: AtomicI64,
    first_ready: bool,
    urls: Mutex<Vec<String>>,
}

impl DeferredOpener {
    fn urls(&self) -> Vec<String> {
        self.urls.lock().expect("opened urls").clone()
    }
}

impl BrowserOpener for DeferredOpener {
    fn open(&self, url: &str) -> Result<providers::oauth::attempt::BrowserExit> {
        self.urls.lock().expect("opened urls").push(url.to_owned());
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if self.first_ready && call == 0 {
            return Ok(Box::pin(std::future::ready(Ok(()))));
        }
        let receiver = self.result.lock().unwrap().take().unwrap();
        Ok(Box::pin(async move { receiver.await.unwrap() }))
    }
}

fn deferred_opener(first_ready: bool) -> (Arc<DeferredOpener>, oneshot::Sender<Result<()>>) {
    let (sender, receiver) = oneshot::channel();
    (
        Arc::new(DeferredOpener {
            result: Mutex::new(Some(receiver)),
            calls: AtomicI64::new(0),
            first_ready,
            urls: Mutex::new(Vec::new()),
        }),
        sender,
    )
}

impl BrowserOpener for BlockingReopenOpener {
    fn open(&self, _url: &str) -> Result<providers::oauth::attempt::BrowserExit> {
        if self.calls.fetch_add(1, Ordering::SeqCst) > 0 {
            self.entered.wait();
            self.release.wait();
        }
        Ok(Box::pin(std::future::ready(Ok(()))))
    }
}

struct ScriptedTransport {
    replies: Mutex<VecDeque<Value>>,
    statuses: Mutex<VecDeque<StatusCode>>,
    repeat: Option<Value>,
    requests: Mutex<Vec<(String, String)>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<Value>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            statuses: Mutex::new(VecDeque::new()),
            repeat: None,
            requests: Mutex::new(Vec::new()),
        })
    }
    fn with_statuses(replies: Vec<Value>, statuses: Vec<StatusCode>) -> Arc<Self> {
        assert!(!replies.is_empty());
        assert_eq!(replies.len(), statuses.len());
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            statuses: Mutex::new(statuses.into()),
            repeat: None,
            requests: Mutex::new(Vec::new()),
        })
    }
    fn repeating(replies: Vec<Value>, repeat: Value) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            statuses: Mutex::new(VecDeque::new()),
            repeat: Some(repeat),
            requests: Mutex::new(Vec::new()),
        })
    }
    fn requests(&self) -> Vec<(String, String)> {
        self.requests.lock().expect("requests").clone()
    }
    fn remaining(&self) -> usize {
        self.replies.lock().expect("replies").len()
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        let url = request.url().to_string();
        let body = request
            .body()
            .and_then(reqwest::Body::as_bytes)
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
            .unwrap_or_default();
        self.requests.lock().expect("requests").push((url, body));
        let status = self.statuses.lock().expect("statuses").pop_front().unwrap_or(StatusCode::OK);
        Box::pin(async move {
            let next = self.replies.lock().expect("replies").pop_front();
            let value = match next.or_else(|| self.repeat.clone()) {
                Some(value) => value,
                None => {
                    return Err(TransportFault::with_error(
                        ConnectionFailure::Protocol,
                        Error::Ipc { detail: "unscripted provider request".to_owned() },
                    ));
                }
            };
            Ok(HttpResponse {
                status,
                headers: HeaderMap::new(),
                body: serde_json::to_vec(&value).unwrap(),
            })
        })
    }
}

struct RecordingSink {
    gate: Option<Arc<Notify>>,
    publication_gate: Option<Arc<Notify>>,
    publication_started: Notify,
    completions: Mutex<Vec<CompletionRecord>>,
    reject: bool,
}

#[derive(Clone)]
struct CompletionRecord {
    kind: ProviderKind,
    client_id: String,
    grant: ProviderOAuthGrant,
    scope_profile: ProviderScopeProfile,
    access: String,
    refresh: Option<String>,
    scopes: Vec<String>,
}

impl RecordingSink {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            gate: None,
            publication_gate: None,
            publication_started: Notify::new(),
            completions: Mutex::new(Vec::new()),
            reject: false,
        })
    }
    fn gated(gate: &Arc<Notify>) -> Arc<Self> {
        Arc::new(Self {
            gate: Some(Arc::clone(gate)),
            publication_gate: None,
            publication_started: Notify::new(),
            completions: Mutex::new(Vec::new()),
            reject: false,
        })
    }
    fn rejecting() -> Arc<Self> {
        Arc::new(Self {
            gate: None,
            publication_gate: None,
            publication_started: Notify::new(),
            completions: Mutex::new(Vec::new()),
            reject: true,
        })
    }
    fn completions(&self) -> Vec<CompletionRecord> {
        self.completions.lock().expect("completions").clone()
    }
}

impl SignInSink for RecordingSink {
    fn connect(&self, completion: SignInCompletion) -> ConnectFuture<'_> {
        Box::pin(async move {
            if let Some(gate) = &self.gate {
                gate.notified().await;
            }
            let publication = completion.publication.acquire().await?;
            self.publication_started.notify_one();
            if let Some(gate) = &self.publication_gate {
                gate.notified().await;
            }
            self.completions.lock().expect("completions").push(CompletionRecord {
                kind: completion.kind,
                client_id: completion.client_id.clone(),
                grant: completion.grant,
                scope_profile: completion.scope_profile,
                access: completion.token.access.expose().to_owned(),
                refresh: completion.token.refresh.as_ref().map(|secret| secret.expose().to_owned()),
                scopes: completion.token.scopes.clone(),
            });
            if self.reject {
                return Err(Error::Provider {
                    provider: "GitHub".to_owned(),
                    detail: "fixture connection refused".to_owned(),
                });
            }
            publication.complete(account_view(completion.kind)).await;
            Ok(account_view(completion.kind))
        })
    }
}

fn account_view(kind: ProviderKind) -> ProviderAccountView {
    ProviderAccountView::new(account(kind), "provider_account:1".to_string())
}

fn account(kind: ProviderKind) -> ProviderAccount {
    let (label, api, web) = match kind {
        ProviderKind::GitHub => ("github", "https://api.github.com:443", "https://github.com:443"),
        ProviderKind::GitLab => {
            ("gitlab", "https://gitlab.com:443/api/v4", "https://gitlab.com:443")
        }
    };
    ProviderAccount {
        connection_id: format!("{label}|{api}|4242"),
        kind,
        deployment: ProviderDeployment::Cloud,
        account_id: "4242".to_owned(),
        login: LOGIN.to_owned(),
        api_origin: api.to_owned(),
        web_origin: web.to_owned(),
        server_version: None,
    }
}

fn device_authorization(expires_in: u64, interval: u64) -> Value {
    json!({
        "device_code": DEVICE_CODE,
        "user_code": USER_CODE,
        "verification_uri": VERIFICATION_URL,
        "expires_in": expires_in,
        "interval": interval
    })
}

fn github_grant() -> Value {
    json!({ "access_token": ACCESS_TOKEN, "scope": "repo,read:user,read:org,read:packages" })
}

fn gitlab_grant() -> Value {
    json!({
        "access_token": ACCESS_TOKEN,
        "refresh_token": REFRESH_TOKEN,
        "expires_in": 7200,
        "scope": "api"
    })
}

struct Harness {
    registry: Arc<SignInRegistry>,
    transport: Arc<ScriptedTransport>,
    opener: Arc<RecordingOpener>,
    sleeper: Arc<FakeSleeper>,
    sink: Arc<RecordingSink>,
}

fn harness(
    transport: Arc<ScriptedTransport>,
    opener: Arc<RecordingOpener>,
    sleeper: Arc<FakeSleeper>,
    sink: Arc<RecordingSink>,
) -> Harness {
    configure();
    let registry = Arc::new(SignInRegistry::new(
        Arc::clone(&transport) as Arc<dyn HttpTransport>,
        Arc::clone(&opener) as Arc<dyn BrowserOpener>,
        Arc::clone(&sleeper) as Arc<dyn Sleeper>,
        Arc::new(FakeClock { seconds: AtomicI64::new(1_700_000_000) }) as Arc<dyn Clock>,
        Arc::clone(&sink) as Arc<dyn SignInSink>,
    ));
    Harness { registry, transport, opener, sleeper, sink }
}

fn device_harness(replies: Vec<Value>) -> Harness {
    let clock = FakeClock::new();
    let sleeper = FakeSleeper::new(&clock, false);
    configure();
    let transport = ScriptedTransport::new(replies);
    let opener = RecordingOpener::new(false);
    let sink = RecordingSink::new();
    let registry = Arc::new(SignInRegistry::new(
        Arc::clone(&transport) as Arc<dyn HttpTransport>,
        Arc::clone(&opener) as Arc<dyn BrowserOpener>,
        Arc::clone(&sleeper) as Arc<dyn Sleeper>,
        Arc::clone(&clock) as Arc<dyn Clock>,
        Arc::clone(&sink) as Arc<dyn SignInSink>,
    ));
    Harness { registry, transport, opener, sleeper, sink }
}

async fn settle<F>(registry: &Arc<SignInRegistry>, attempt: &str, ready: F) -> ProviderSignInStatus
where
    F: Fn(&ProviderSignInStatus) -> bool,
{
    for _ in 0..MAX_SETTLE_TICKS {
        let status = registry.status(attempt).await.expect("attempt status");
        if ready(&status) {
            return status;
        }
        tokio::time::sleep(SETTLE_TICK).await;
    }
    panic!("sign-in attempt did not reach the expected state");
}

async fn wait_until_settled(registry: &SignInRegistry, attempt: &str) {
    tokio::time::timeout(BACKGROUND_SETTLE_TIMEOUT, registry.wait_until_settled(attempt))
        .await
        .expect("background attempt did not settle")
        .expect("attempt completion signal");
}

fn terminal(status: &ProviderSignInStatus) -> bool {
    matches!(
        status.state,
        ProviderSignInState::Connected
            | ProviderSignInState::Cancelled
            | ProviderSignInState::Expired
            | ProviderSignInState::Denied
            | ProviderSignInState::Failed
    )
}

fn authorize_parameter(url: &str, name: &str) -> String {
    let parsed = Url::parse(url).expect("authorize url");
    parsed
        .query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_else(|| panic!("authorize url has no {name} parameter"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_flow_connects_and_never_exposes_the_device_code() {
    let harness = device_harness(vec![
        device_authorization(900, 5),
        json!({ "error": "authorization_pending" }),
        github_grant(),
    ]);
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    assert_eq!(started.attempt_id.len(), ATTEMPT_ID_CHARACTERS);
    let waiting =
        settle(&harness.registry, &started.attempt_id, |status| status.user_code.is_some()).await;
    assert_eq!(waiting.user_code.as_deref(), Some(USER_CODE));
    assert_eq!(waiting.verification_url.as_deref(), Some(VERIFICATION_URL));
    assert_eq!(waiting.poll_interval_seconds, Some(5));

    let connected = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(connected.state, ProviderSignInState::Connected);
    assert_eq!(connected.account.map(|view| view.login), Some(LOGIN.to_owned()));
    assert!(connected.failure.is_none());

    let rendered = serde_json::to_string(&waiting).expect("status json");
    assert!(!rendered.contains(DEVICE_CODE));
    assert!(!rendered.contains(ACCESS_TOKEN));

    let completions = harness.sink.completions();
    assert_eq!(completions.len(), 1);
    assert_eq!(completions[0].kind, ProviderKind::GitHub);
    assert_eq!(completions[0].client_id, GITHUB_CLIENT_ID);
    assert_eq!(completions[0].grant, ProviderOAuthGrant::DeviceCode);
    assert_eq!(completions[0].scope_profile, ProviderScopeProfile::Full);
    assert_eq!(completions[0].access, ACCESS_TOKEN);
    assert_eq!(
        completions[0].scopes,
        vec![
            "repo".to_owned(),
            "read:user".to_owned(),
            "read:org".to_owned(),
            "read:packages".to_owned()
        ]
    );

    let requests = harness.transport.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(harness.transport.remaining(), 0);
    assert!(requests.iter().all(|(_, body)| !body.contains("client_secret")));
    assert!(requests[0].1.contains("scope=repo+read%3Auser+read%3Aorg+read%3Apackages"));
    assert_eq!(harness.opener.urls(), vec![VERIFICATION_URL.to_owned()]);
    assert_eq!(harness.sleeper.intervals(), vec![5, 5]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_down_widens_the_documented_poll_interval() {
    let harness = device_harness(vec![
        device_authorization(900, 5),
        json!({ "error": "slow_down" }),
        json!({ "error": "authorization_pending" }),
        github_grant(),
    ]);
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let connected = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(connected.state, ProviderSignInState::Connected);
    let intervals = harness.sleeper.intervals();
    assert_eq!(intervals.len(), 3);
    assert_eq!(intervals, vec![5, 10, 10]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rate_limited_device_polling_backs_off_and_reuses_the_attempt() {
    let clock = FakeClock::new();
    let transport = ScriptedTransport::with_statuses(
        vec![
            device_authorization(900, 5),
            Value::Null,
            json!({ "access_token": REFRESH_TOKEN, "scope": "repo,read:user,read:org,read:packages" }),
            github_grant(),
        ],
        vec![
            StatusCode::OK,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::OK,
        ],
    );
    let opener = RecordingOpener::new(false);
    let sleeper = FakeSleeper::new(&clock, false);
    let sink = RecordingSink::new();
    configure();
    let registry = Arc::new(SignInRegistry::new(
        Arc::clone(&transport) as Arc<dyn HttpTransport>,
        Arc::clone(&opener) as Arc<dyn BrowserOpener>,
        Arc::clone(&sleeper) as Arc<dyn Sleeper>,
        Arc::clone(&clock) as Arc<dyn Clock>,
        Arc::clone(&sink) as Arc<dyn SignInSink>,
    ));
    let started = registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let connected = settle(&registry, &started.attempt_id, terminal).await;
    assert_eq!(connected.state, ProviderSignInState::Connected);
    assert_eq!(connected.attempt_id, started.attempt_id);
    assert_eq!(connected.poll_interval_seconds, Some(15));
    assert_eq!(sleeper.intervals(), vec![5, 10, 15]);
    let requests = transport.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(sink.completions().len(), 1);
    assert_eq!(sink.completions()[0].access, ACCESS_TOKEN);
    assert_eq!(opener.urls(), vec![VERIFICATION_URL.to_owned()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_denial_and_provider_expiry_are_reported_separately() {
    let denied =
        device_harness(vec![device_authorization(900, 5), json!({ "error": "access_denied" })]);
    let attempt =
        denied.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let status = settle(&denied.registry, &attempt.attempt_id, terminal).await;
    assert_eq!(status.state, ProviderSignInState::Denied);
    assert_eq!(status.failure.map(|failure| failure.code), Some(ProviderSignInErrorCode::Denied));
    assert!(denied.sink.completions().is_empty());

    let expired =
        device_harness(vec![device_authorization(900, 5), json!({ "error": "expired_token" })]);
    let attempt =
        expired.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let status = settle(&expired.registry, &attempt.attempt_id, terminal).await;
    assert_eq!(status.state, ProviderSignInState::Expired);
    assert_eq!(status.failure.map(|failure| failure.code), Some(ProviderSignInErrorCode::Expired));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_attempt_expires_when_the_clock_passes_the_deadline() {
    let harness = device_harness(vec![
        device_authorization(10, 5),
        json!({ "error": "authorization_pending" }),
    ]);
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let status = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(status.state, ProviderSignInState::Expired);
    assert_eq!(harness.transport.requests().len(), 2);
    assert_eq!(harness.transport.remaining(), 0);
    assert!(harness.sink.completions().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_interval_must_be_shorter_than_its_lifetime() {
    for (expires_in, interval) in [(10, 10), (10, 11)] {
        let harness = device_harness(vec![device_authorization(expires_in, interval)]);
        let started =
            harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
        let status = settle(&harness.registry, &started.attempt_id, terminal).await;
        assert_eq!(status.state, ProviderSignInState::Failed);
        assert_eq!(
            status.failure.map(|failure| failure.code),
            Some(ProviderSignInErrorCode::ProviderRejected)
        );
        assert_eq!(harness.transport.requests().len(), 1);
        assert_eq!(harness.sleeper.intervals().len(), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_missing_the_organization_read_scope_never_reaches_the_connection_sink() {
    let harness = device_harness(vec![
        device_authorization(900, 5),
        json!({ "access_token": ACCESS_TOKEN, "scope": "repo,read:user" }),
    ]);
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let status = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(status.state, ProviderSignInState::Failed);
    assert_eq!(
        status.failure.map(|failure| failure.code),
        Some(ProviderSignInErrorCode::ProviderRejected)
    );
    assert!(harness.sink.completions().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_connection_fails_the_attempt_without_an_account() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(vec![device_authorization(900, 5), github_grant()]),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::rejecting(),
    );
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let status = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(status.state, ProviderSignInState::Failed);
    assert!(status.account.is_none());
    assert_eq!(harness.sink.completions().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_browser_launch_is_surfaced_but_does_not_stop_the_device_grant() {
    let clock = FakeClock::new();
    let gate = Arc::new(Notify::new());
    let sleeper = FakeSleeper::new(&clock, false);
    configure();
    let transport = ScriptedTransport::new(vec![device_authorization(900, 5), github_grant()]);
    let opener = RecordingOpener::new(true);
    let sink = RecordingSink::gated(&gate);
    let registry = Arc::new(SignInRegistry::new(
        Arc::clone(&transport) as Arc<dyn HttpTransport>,
        Arc::clone(&opener) as Arc<dyn BrowserOpener>,
        Arc::clone(&sleeper) as Arc<dyn Sleeper>,
        Arc::clone(&clock) as Arc<dyn Clock>,
        Arc::clone(&sink) as Arc<dyn SignInSink>,
    ));
    let started = registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let pending = settle(&registry, &started.attempt_id, |status| {
        status.state == ProviderSignInState::Exchanging
    })
    .await;
    assert_eq!(
        pending.failure.map(|failure| failure.code),
        Some(ProviderSignInErrorCode::BrowserLaunchFailed)
    );
    assert_eq!(pending.user_code.as_deref(), Some(USER_CODE));
    assert_eq!(opener.urls().len(), 1);

    gate.notify_one();
    let connected = settle(&registry, &started.attempt_id, terminal).await;
    assert_eq!(connected.state, ProviderSignInState::Connected);
    assert!(connected.failure.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delayed_device_browser_failure_is_surfaced_while_polling_continues() {
    let clock = FakeClock::new();
    let sleeper = FakeSleeper::new(&clock, false);
    configure();
    let transport = ScriptedTransport::repeating(
        vec![device_authorization(900, 5)],
        json!({ "error": "authorization_pending" }),
    );
    let (opener, browser_result) = deferred_opener(false);
    let registry = Arc::new(SignInRegistry::new(
        transport as Arc<dyn HttpTransport>,
        opener as Arc<dyn BrowserOpener>,
        sleeper as Arc<dyn Sleeper>,
        clock as Arc<dyn Clock>,
        RecordingSink::new() as Arc<dyn SignInSink>,
    ));
    let started = registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    settle(&registry, &started.attempt_id, |status| status.state == ProviderSignInState::Waiting)
        .await;
    browser_result.send(Err(Error::Ipc { detail: "browser exited".to_owned() })).unwrap();
    let waiting = settle(&registry, &started.attempt_id, |status| {
        status
            .failure
            .as_ref()
            .is_some_and(|failure| failure.code == ProviderSignInErrorCode::BrowserLaunchFailed)
    })
    .await;
    assert_eq!(waiting.state, ProviderSignInState::Waiting);
    registry.cancel(&started.attempt_id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_device_attempt_is_final() {
    let harness = {
        let clock = FakeClock::new();
        let sleeper = FakeSleeper::new(&clock, false);
        configure();
        let transport = ScriptedTransport::repeating(
            vec![device_authorization(900, 5)],
            json!({ "error": "authorization_pending" }),
        );
        let opener = RecordingOpener::new(false);
        let sink = RecordingSink::new();
        let registry = Arc::new(SignInRegistry::new(
            Arc::clone(&transport) as Arc<dyn HttpTransport>,
            Arc::clone(&opener) as Arc<dyn BrowserOpener>,
            Arc::clone(&sleeper) as Arc<dyn Sleeper>,
            Arc::clone(&clock) as Arc<dyn Clock>,
            Arc::clone(&sink) as Arc<dyn SignInSink>,
        ));
        Harness { registry, transport, opener, sleeper, sink }
    };
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &started.attempt_id, |status| {
        status.user_code.is_some() && harness.transport.requests().len() >= 2
    })
    .await;
    let cancelled = harness.registry.cancel(&started.attempt_id).await.unwrap();
    assert_eq!(cancelled.state, ProviderSignInState::Cancelled);
    let requests_at_cancel = harness.transport.requests().len();
    wait_until_settled(&harness.registry, &started.attempt_id).await;
    let after = harness.registry.status(&started.attempt_id).await.unwrap();
    assert_eq!(after.state, ProviderSignInState::Cancelled);
    assert!(harness.sink.completions().is_empty());
    assert_eq!(harness.transport.requests().len(), requests_at_cancel);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_serializes_with_manual_device_verification_reopen() {
    let clock = FakeClock::new();
    let sleeper = FakeSleeper::new(&clock, false);
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    configure();
    let transport = ScriptedTransport::repeating(
        vec![device_authorization(900, 5)],
        json!({ "error": "authorization_pending" }),
    );
    let registry = Arc::new(SignInRegistry::new(
        Arc::clone(&transport) as Arc<dyn HttpTransport>,
        Arc::new(BlockingReopenOpener {
            calls: AtomicI64::new(0),
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
        }) as Arc<dyn BrowserOpener>,
        Arc::clone(&sleeper) as Arc<dyn Sleeper>,
        Arc::clone(&clock) as Arc<dyn Clock>,
        RecordingSink::new() as Arc<dyn SignInSink>,
    ));
    let started = registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    settle(&registry, &started.attempt_id, |status| status.user_code.is_some()).await;

    let reopen_registry = Arc::clone(&registry);
    let reopen_id = started.attempt_id.clone();
    let reopening =
        tokio::spawn(async move { reopen_registry.reopen_verification(&reopen_id).await });
    let entered_barrier = Arc::clone(&entered);
    tokio::task::spawn_blocking(move || entered_barrier.wait()).await.unwrap();

    let cancel_registry = Arc::clone(&registry);
    let cancel_id = started.attempt_id.clone();
    let mut cancellation = tokio::spawn(async move { cancel_registry.cancel(&cancel_id).await });
    let cancelled_before_reopen_completed =
        tokio::time::timeout(SETTLE_TICK, &mut cancellation).await.is_ok();
    release.wait();
    assert!(!cancelled_before_reopen_completed);
    reopening.await.unwrap().unwrap();
    assert_eq!(cancellation.await.unwrap().unwrap().state, ProviderSignInState::Cancelled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_manual_reopen_returns_and_observes_late_exit_failure() {
    let clock = FakeClock::new();
    let sleeper = FakeSleeper::new(&clock, false);
    configure();
    let transport = ScriptedTransport::repeating(
        vec![device_authorization(900, 5)],
        json!({ "error": "authorization_pending" }),
    );
    let (opener, browser_result) = deferred_opener(true);
    let registry = Arc::new(SignInRegistry::new(
        transport as Arc<dyn HttpTransport>,
        Arc::clone(&opener) as Arc<dyn BrowserOpener>,
        sleeper as Arc<dyn Sleeper>,
        clock as Arc<dyn Clock>,
        RecordingSink::new() as Arc<dyn SignInSink>,
    ));
    let started = registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    settle(&registry, &started.attempt_id, |status| status.state == ProviderSignInState::Waiting)
        .await;
    let reopen_registry = Arc::clone(&registry);
    let attempt_id = started.attempt_id.clone();
    let reopening =
        tokio::spawn(async move { reopen_registry.reopen_verification(&attempt_id).await });
    for _ in 0..MAX_SETTLE_TICKS {
        if opener.calls.load(Ordering::SeqCst) == 2 {
            break;
        }
        tokio::time::sleep(SETTLE_TICK).await;
    }
    assert_eq!(opener.calls.load(Ordering::SeqCst), 2);
    tokio::time::timeout(BACKGROUND_SETTLE_TIMEOUT, reopening).await.unwrap().unwrap().unwrap();
    assert_eq!(
        registry.status(&started.attempt_id).await.unwrap().state,
        ProviderSignInState::Waiting
    );
    browser_result.send(Err(Error::Ipc { detail: "browser exited".to_owned() })).unwrap();
    let waiting = settle(&registry, &started.attempt_id, |status| {
        status
            .failure
            .as_ref()
            .is_some_and(|failure| failure.code == ProviderSignInErrorCode::BrowserLaunchFailed)
    })
    .await;
    assert_eq!(waiting.state, ProviderSignInState::Waiting);
    assert_eq!(
        registry.cancel(&started.attempt_id).await.unwrap().state,
        ProviderSignInState::Cancelled
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wellformed_github_browser_callback_never_completes_a_device_attempt() {
    let harness = {
        let clock = FakeClock::new();
        let sleeper = FakeSleeper::new(&clock, false);
        configure();
        let transport = ScriptedTransport::repeating(
            vec![device_authorization(900, 5)],
            json!({ "error": "authorization_pending" }),
        );
        let opener = RecordingOpener::new(false);
        let sink = RecordingSink::new();
        let registry = Arc::new(SignInRegistry::new(
            Arc::clone(&transport) as Arc<dyn HttpTransport>,
            Arc::clone(&opener) as Arc<dyn BrowserOpener>,
            Arc::clone(&sleeper) as Arc<dyn Sleeper>,
            Arc::clone(&clock) as Arc<dyn Clock>,
            Arc::clone(&sink) as Arc<dyn SignInSink>,
        ));
        Harness { registry, transport, opener, sleeper, sink }
    };
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &started.attempt_id, |status| status.user_code.is_some()).await;

    let callback = "dev.gitvane.app://oauth/github?state=whatever-a-browser-sent&code=xyz";
    assert!(harness.registry.deliver_callback(callback).await.is_err());

    let status = harness.registry.status(&started.attempt_id).await.unwrap();
    assert_eq!(status.state, ProviderSignInState::Waiting);
    assert!(harness.sink.completions().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pkce_flow_binds_the_verifier_to_the_published_challenge() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(vec![gitlab_grant()]),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let started =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &started.attempt_id, |status| {
        status.state == ProviderSignInState::Waiting
    })
    .await;
    let opened = harness.opener.urls();
    assert_eq!(opened.len(), 1);
    let state = authorize_parameter(&opened[0], "state");
    let challenge = authorize_parameter(&opened[0], "code_challenge");
    assert_eq!(authorize_parameter(&opened[0], "code_challenge_method"), "S256");
    assert_eq!(authorize_parameter(&opened[0], "client_id"), GITLAB_CLIENT_ID);
    assert_eq!(authorize_parameter(&opened[0], "redirect_uri"), "dev.gitvane.app://oauth/gitlab");
    assert_eq!(authorize_parameter(&opened[0], "scope"), "api");
    assert!(!state.is_empty() && !challenge.is_empty());

    harness
        .registry
        .deliver_callback(&format!(
            "dev.gitvane.app://oauth/gitlab?state={state}&code={AUTHORIZATION_CODE}"
        ))
        .await
        .expect("callback delivered");
    let connected = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(connected.state, ProviderSignInState::Connected);
    assert_eq!(
        connected.account.as_ref().unwrap().kind,
        shared_types::provider::ProviderKind::GitLab
    );

    let completions = harness.sink.completions();
    assert_eq!(completions.len(), 1);
    assert_eq!(completions[0].grant, ProviderOAuthGrant::AuthorizationCodePkce);
    assert_eq!(completions[0].refresh.as_deref(), Some(REFRESH_TOKEN));

    let requests = harness.transport.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].0.starts_with("https://gitlab.com/oauth/token"));
    let form = Url::parse(&format!("https://fixture.invalid/?{}", requests[0].1)).unwrap();
    let verifier =
        form.query_pairs().find(|(key, _)| key == "code_verifier").unwrap().1.into_owned();
    assert_eq!(base64url(Sha256::digest(verifier.as_bytes()).as_slice()), challenge);
    assert!(requests[0].1.contains("code_verifier="));
    assert!(requests[0].1.contains("grant_type=authorization_code"));
    assert!(!requests[0].1.contains("client_secret"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_callback_with_a_foreign_state_is_rejected_and_leaves_the_attempt_waiting() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(Vec::new()),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let started =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &started.attempt_id, |status| {
        status.state == ProviderSignInState::Waiting
    })
    .await;
    let rejected = [
        "dev.gitvane.app://oauth/gitlab?state=not-the-issued-state&code=xyz",
        "dev.gitvane.app://oauth/gitlab?state=another-foreign-state&error=access_denied",
    ];
    assert_eq!(rejected.len(), 2);
    for raw in rejected {
        assert!(harness.registry.deliver_callback(raw).await.is_err());
    }
    let status = harness.registry.status(&started.attempt_id).await.unwrap();
    assert_eq!(status.state, ProviderSignInState::Waiting);
    assert!(harness.sink.completions().is_empty());
    assert!(harness.transport.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replayed_callback_is_refused_after_the_first_delivery() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(vec![gitlab_grant()]),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let started =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &started.attempt_id, |status| {
        status.state == ProviderSignInState::Waiting
    })
    .await;
    let state = authorize_parameter(&harness.opener.urls()[0], "state");
    let callback =
        format!("dev.gitvane.app://oauth/gitlab?state={state}&code={AUTHORIZATION_CODE}");
    harness.registry.deliver_callback(&callback).await.expect("first delivery");
    settle(&harness.registry, &started.attempt_id, terminal).await;
    assert!(harness.registry.deliver_callback(&callback).await.is_err());
    assert_eq!(harness.sink.completions().len(), 1);
    assert_eq!(harness.transport.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_callback_arriving_after_cancellation_connects_nothing() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(vec![gitlab_grant()]),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let started =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &started.attempt_id, |status| {
        status.state == ProviderSignInState::Waiting
    })
    .await;
    let state = authorize_parameter(&harness.opener.urls()[0], "state");
    let cancelled = harness.registry.cancel(&started.attempt_id).await.unwrap();
    assert_eq!(cancelled.state, ProviderSignInState::Cancelled);
    assert!(
        harness
            .registry
            .deliver_callback(&format!(
                "dev.gitvane.app://oauth/gitlab?state={state}&code={AUTHORIZATION_CODE}"
            ))
            .await
            .is_err()
    );
    wait_until_settled(&harness.registry, &started.attempt_id).await;
    let after = harness.registry.status(&started.attempt_id).await.unwrap();
    assert_eq!(after.state, ProviderSignInState::Cancelled);
    assert!(harness.sink.completions().is_empty());
    assert!(harness.transport.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_waits_for_oauth_callback_installation_and_browser_launch() {
    let clock = FakeClock::new();
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    configure();
    let registry = Arc::new(SignInRegistry::new(
        ScriptedTransport::new(Vec::new()) as Arc<dyn HttpTransport>,
        Arc::new(BlockingOpener { entered: entered.clone(), release: release.clone() })
            as Arc<dyn BrowserOpener>,
        FakeSleeper::new(&clock, false) as Arc<dyn Sleeper>,
        clock as Arc<dyn Clock>,
        RecordingSink::new() as Arc<dyn SignInSink>,
    ));
    let started = registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    let entered_barrier = entered.clone();
    tokio::task::spawn_blocking(move || entered_barrier.wait()).await.unwrap();

    let cancel_registry = registry.clone();
    let cancel_id = started.attempt_id.clone();
    let mut cancellation = tokio::spawn(async move { cancel_registry.cancel(&cancel_id).await });
    let cancelled_before_launch_completed =
        tokio::time::timeout(SETTLE_TICK, &mut cancellation).await.is_ok();
    release.wait();
    assert!(!cancelled_before_launch_completed, "cancellation completed during browser launch");
    let cancelled = cancellation.await.unwrap().unwrap();
    assert_eq!(cancelled.state, ProviderSignInState::Cancelled);
    wait_until_settled(&registry, &started.attempt_id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_denied_callback_moves_only_its_own_attempt() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(Vec::new()),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let first =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &first.attempt_id, |status| {
        status.state == ProviderSignInState::Waiting
    })
    .await;
    let second =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::ReadOnly).await.unwrap();
    settle(&harness.registry, &second.attempt_id, |status| {
        status.state == ProviderSignInState::Waiting
    })
    .await;
    assert_ne!(first.attempt_id, second.attempt_id);
    let opened = harness.opener.urls();
    assert_eq!(opened.len(), 2);
    assert_eq!(authorize_parameter(&opened[1], "scope"), "read_api");
    let second_state = authorize_parameter(&opened[1], "state");
    assert_ne!(authorize_parameter(&opened[0], "state"), second_state);

    harness
        .registry
        .deliver_callback(&format!(
            "dev.gitvane.app://oauth/gitlab?state={second_state}&error=access_denied"
        ))
        .await
        .expect("denied callback delivered");
    let denied = settle(&harness.registry, &second.attempt_id, terminal).await;
    assert_eq!(denied.state, ProviderSignInState::Denied);
    let untouched = harness.registry.status(&first.attempt_id).await.unwrap();
    assert_eq!(untouched.state, ProviderSignInState::Waiting);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gitlab_callback_never_matches_a_github_attempt() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::repeating(
            vec![device_authorization(900, 5)],
            json!({ "error": "authorization_pending" }),
        ),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let github =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &github.attempt_id, |status| status.user_code.is_some()).await;
    assert!(
        harness
            .registry
            .deliver_callback("dev.gitvane.app://oauth/gitlab?state=abc&code=xyz")
            .await
            .is_err()
    );
    let status = harness.registry.status(&github.attempt_id).await.unwrap();
    assert_eq!(status.state, ProviderSignInState::Waiting);
    harness.registry.cancel(&github.attempt_id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pkce_attempt_expires_when_its_lifetime_elapses() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(Vec::new()),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, true),
        RecordingSink::new(),
    );
    let started =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    let status = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(status.state, ProviderSignInState::Expired);
    assert_eq!(harness.sleeper.intervals(), vec![MAX_ATTEMPT_LIFETIME_SECONDS]);
    assert!(harness.sink.completions().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gitlab_browser_failure_stops_the_attempt_before_any_callback() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(Vec::new()),
        RecordingOpener::new(true),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let started =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    let status = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(status.state, ProviderSignInState::Failed);
    assert_eq!(
        status.failure.map(|failure| failure.code),
        Some(ProviderSignInErrorCode::BrowserLaunchFailed)
    );
    let state = authorize_parameter(&harness.opener.urls()[0], "state");
    assert!(
        harness
            .registry
            .deliver_callback(&format!(
                "dev.gitvane.app://oauth/gitlab?state={state}&code={AUTHORIZATION_CODE}"
            ))
            .await
            .is_err()
    );
    assert!(harness.sink.completions().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delayed_gitlab_browser_failure_stops_the_attempt_before_any_callback() {
    let clock = FakeClock::new();
    let sleeper = FakeSleeper::new(&clock, false);
    configure();
    let (opener, browser_result) = deferred_opener(false);
    let registry = Arc::new(SignInRegistry::new(
        ScriptedTransport::new(Vec::new()) as Arc<dyn HttpTransport>,
        opener as Arc<dyn BrowserOpener>,
        sleeper as Arc<dyn Sleeper>,
        clock as Arc<dyn Clock>,
        RecordingSink::new() as Arc<dyn SignInSink>,
    ));
    let started = registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    settle(&registry, &started.attempt_id, |status| status.state == ProviderSignInState::Waiting)
        .await;
    browser_result.send(Err(Error::Ipc { detail: "browser exited".to_owned() })).unwrap();
    let failed = settle(&registry, &started.attempt_id, terminal).await;
    assert_eq!(failed.state, ProviderSignInState::Failed);
    assert_eq!(
        failed.failure.map(|failure| failure.code),
        Some(ProviderSignInErrorCode::BrowserLaunchFailed)
    );
}

#[tokio::test]
async fn a_delivered_gitlab_callback_wins_over_a_ready_browser_failure() {
    let clock = FakeClock::new();
    let sleeper = FakeSleeper::new(&clock, false);
    configure();
    let (opener, browser_result) = deferred_opener(false);
    let sink = RecordingSink::new();
    let registry = Arc::new(SignInRegistry::new(
        ScriptedTransport::new(vec![gitlab_grant()]) as Arc<dyn HttpTransport>,
        Arc::clone(&opener) as Arc<dyn BrowserOpener>,
        sleeper as Arc<dyn Sleeper>,
        clock as Arc<dyn Clock>,
        Arc::clone(&sink) as Arc<dyn SignInSink>,
    ));
    let started = registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    settle(&registry, &started.attempt_id, |status| status.state == ProviderSignInState::Waiting)
        .await;
    let state = authorize_parameter(&opener.urls()[0], "state");
    registry
        .deliver_callback(&format!(
            "dev.gitvane.app://oauth/gitlab?state={state}&code={AUTHORIZATION_CODE}"
        ))
        .await
        .unwrap();
    browser_result.send(Err(Error::Ipc { detail: "browser exited".to_owned() })).unwrap();
    let settled = settle(&registry, &started.attempt_id, terminal).await;
    assert_eq!(settled.state, ProviderSignInState::Connected);
    assert!(settled.failure.is_none());
    assert_eq!(sink.completions().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_attempts_are_capped_and_isolated() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(Vec::new()),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let mut ids = Vec::new();
    for _ in 0..MAX_ACTIVE_ATTEMPTS {
        let started =
            harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
        settle(&harness.registry, &started.attempt_id, |status| {
            status.state == ProviderSignInState::Waiting
        })
        .await;
        ids.push(started.attempt_id);
    }
    assert_eq!(ids.len(), MAX_ACTIVE_ATTEMPTS);
    let mut unique = ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), MAX_ACTIVE_ATTEMPTS);
    assert!(
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.is_err()
    );

    harness.registry.cancel(&ids[0]).await.unwrap();
    let readmitted =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    assert!(!ids.contains(&readmitted.attempt_id));
    for id in &ids[1..] {
        let status = harness.registry.status(id).await.unwrap();
        assert_eq!(status.state, ProviderSignInState::Waiting);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_and_malformed_attempt_identifiers_are_refused() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(Vec::new()),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let unknown = "0".repeat(ATTEMPT_ID_CHARACTERS);
    let refused = ["", "not-an-attempt", "00", unknown.as_str()];
    assert_eq!(refused.len(), 4);
    for raw in refused {
        assert!(harness.registry.status(raw).await.is_err(), "status accepted: {raw:?}");
        assert!(harness.registry.cancel(raw).await.is_err(), "cancel accepted: {raw:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_during_identity_preparation_prevents_every_publication() {
    let clock = FakeClock::new();
    let gate = Arc::new(Notify::new());
    let harness = harness(
        ScriptedTransport::new(vec![device_authorization(900, 5), github_grant()]),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::gated(&gate),
    );
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &started.attempt_id, |s| s.state == ProviderSignInState::Exchanging)
        .await;
    let cancelled = harness.registry.cancel(&started.attempt_id).await.unwrap();
    assert_eq!(cancelled.state, ProviderSignInState::Cancelled);
    gate.notify_one();
    wait_until_settled(&harness.registry, &started.attempt_id).await;
    assert_eq!(harness.transport.requests().len(), 2);
    assert!(harness.sink.completions().is_empty());
    assert_eq!(
        harness.registry.status(&started.attempt_id).await.unwrap().state,
        ProviderSignInState::Cancelled
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_after_publication_begins_reports_connected_instead_of_false_cancellation() {
    let clock = FakeClock::new();
    let gate = Arc::new(Notify::new());
    let sink = Arc::new(RecordingSink {
        gate: None,
        publication_gate: Some(gate.clone()),
        publication_started: Notify::new(),
        completions: Mutex::new(Vec::new()),
        reject: false,
    });
    let harness = harness(
        ScriptedTransport::new(vec![device_authorization(900, 5), github_grant()]),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        sink.clone(),
    );
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    sink.publication_started.notified().await;
    let cancelled = {
        let registry = harness.registry.clone();
        let id = started.attempt_id.clone();
        tokio::spawn(async move { registry.cancel(&id).await })
    };
    gate.notify_one();
    assert_eq!(cancelled.await.unwrap().unwrap().state, ProviderSignInState::Connected);
    assert_eq!(harness.sink.completions().len(), 1);
    assert_eq!(harness.transport.requests().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_attempt_refuses_a_manual_verification_reopen() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(Vec::new()),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let unknown = "0".repeat(ATTEMPT_ID_CHARACTERS);
    assert!(harness.registry.reopen_verification(&unknown).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_device_code_attempt_refuses_a_manual_verification_reopen() {
    let clock = FakeClock::new();
    let harness = harness(
        ScriptedTransport::new(Vec::new()),
        RecordingOpener::new(false),
        FakeSleeper::new(&clock, false),
        RecordingSink::new(),
    );
    let started =
        harness.registry.begin(ProviderKind::GitLab, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &started.attempt_id, |status| {
        status.state == ProviderSignInState::Waiting
    })
    .await;
    assert!(harness.registry.reopen_verification(&started.attempt_id).await.is_err());
    assert_eq!(harness.opener.urls().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_device_code_attempt_refuses_a_manual_verification_reopen() {
    let harness =
        device_harness(vec![device_authorization(900, 5), json!({ "error": "access_denied" })]);
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let status = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(status.state, ProviderSignInState::Denied);
    assert!(harness.registry.reopen_verification(&started.attempt_id).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_verification_reopen_calls_the_opener_again_with_the_stored_url() {
    let harness = device_harness(vec![
        device_authorization(900, 5),
        json!({ "error": "authorization_pending" }),
    ]);
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    settle(&harness.registry, &started.attempt_id, |status| status.user_code.is_some()).await;
    assert_eq!(harness.opener.urls(), vec![VERIFICATION_URL.to_owned()]);
    harness.registry.reopen_verification(&started.attempt_id).await.unwrap();
    assert_eq!(
        harness.opener.urls(),
        vec![VERIFICATION_URL.to_owned(), VERIFICATION_URL.to_owned()]
    );
    harness.registry.cancel(&started.attempt_id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_intervals_and_repeated_slow_down_are_never_capped_to_sixty_seconds() {
    let harness = device_harness(vec![
        device_authorization(900, 70),
        json!({"error":"slow_down"}),
        json!({"error":"slow_down"}),
        github_grant(),
    ]);
    let started =
        harness.registry.begin(ProviderKind::GitHub, ProviderScopeProfile::Full).await.unwrap();
    let connected = settle(&harness.registry, &started.attempt_id, terminal).await;
    assert_eq!(connected.state, ProviderSignInState::Connected);
    assert_eq!(harness.sleeper.intervals(), vec![70, 75, 80]);
    assert_eq!(harness.transport.requests().len(), 4);
    assert_eq!(connected.poll_interval_seconds, Some(80));
}
#[test]
fn account_conflicts_keep_typed_sign_in_refusals() {
    let refusal = shared_errors::Error::ProviderAccountInUse {
        connection_id: "github|https://api.github.com:443|1538".to_owned(),
    };
    let failure = providers::oauth::attempt::classify(&refusal);
    assert_eq!(failure.code, shared_types::provider::ProviderSignInErrorCode::AccountInUse);
    assert!(failure.message.contains("Disconnect"));

    let mismatch = shared_errors::Error::ProviderAccountMismatch { provider: "gitlab".into() };
    let failure = providers::oauth::attempt::classify(&mismatch);
    assert_eq!(failure.code, shared_types::provider::ProviderSignInErrorCode::ProviderRejected);
}

#[test]
fn typed_provider_failures_still_reject_sign_in() {
    for error in [
        Error::ProviderReconnectRequired { provider: "github".into() },
        Error::ProviderAccountNotConnected,
        Error::ProviderPageRepeated,
    ] {
        assert_eq!(
            providers::oauth::attempt::classify(&error).code,
            ProviderSignInErrorCode::ProviderRejected
        );
    }
}
