use providers::transport::SpendCaller;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::contract::time::Clock;
use providers::gitlab::GitlabAdapter;
use providers::oauth::config::{
    GITHUB_TOKEN_URL, GITLAB_READ_ONLY_SCOPES, GITLAB_TOKEN_URL, OAuthClientConfig, api_origin,
    web_origin,
};
use providers::oauth::grant::GrantedToken;
use providers::oauth::secret::{OAuthCredentialEnvelope, OAuthCredentialStore};
use providers::oauth::session::{
    MetadataFuture, OAuthMetadataSink, OAuthRefreshLock, OAuthSession, OAuthSessionParts,
    RefreshLockFuture,
};
use providers::token_scope::TokenWriteAccess;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture,
    origin::InstanceOrigin,
    refresh::{MAX_REFRESH_CONCURRENCY, MIN_REFRESH_INTERVAL_SECONDS, RefreshLimiter},
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderOAuthGrant, ProviderOAuthGrantRecord};
use tokio::sync::Notify;

const START: i64 = 1_700_000_000;
const OLD_ACCESS: &str = "fixture-old-access";
const OLD_REFRESH: &str = "fixture-old-refresh";
const NEW_ACCESS: &str = "fixture-new-access";
const NEW_REFRESH: &str = "fixture-new-refresh";
const LATEST_ACCESS: &str = "fixture-latest-access";
const LATEST_REFRESH: &str = "fixture-latest-refresh";
const DISCONNECT_WAIT: Duration = Duration::from_millis(100);

#[derive(Default)]
struct AccountLock(Arc<tokio::sync::Mutex<()>>);

impl OAuthRefreshLock for AccountLock {
    fn acquire(&self, _: &AccountScope) -> RefreshLockFuture<'_> {
        let lock = Arc::clone(&self.0);
        Box::pin(async move { Ok(Box::new(lock.lock_owned().await) as Box<dyn Send>) })
    }
}

fn failure() -> Error {
    Error::Ipc { detail: "injected fixture failure".into() }
}
struct TestClock(AtomicI64);
impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}
#[derive(Default)]
struct Credentials {
    saved: Mutex<HashMap<String, OAuthCredentialEnvelope>>,
    fail_save: AtomicBool,
    fail_delete: AtomicBool,
    saves: AtomicUsize,
}
impl OAuthCredentialStore for Credentials {
    fn load(&self, scope: &AccountScope) -> Result<OAuthCredentialEnvelope> {
        self.saved.lock().unwrap().get(&scope.id()).cloned().ok_or_else(failure)
    }
    fn save(&self, scope: &AccountScope, envelope: &OAuthCredentialEnvelope) -> Result<()> {
        self.saves.fetch_add(1, Ordering::SeqCst);
        if self.fail_save.load(Ordering::SeqCst) {
            return Err(failure());
        }
        self.saved.lock().unwrap().insert(scope.id(), envelope.clone());
        Ok(())
    }
    fn disconnect(&self, scope: &AccountScope) -> Result<()> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(failure());
        }
        self.saved.lock().unwrap().remove(&scope.id());
        Ok(())
    }
}
#[derive(Default)]
struct Metadata {
    fail: AtomicBool,
    records: Mutex<Vec<ProviderOAuthGrantRecord>>,
}
impl OAuthMetadataSink for Metadata {
    fn record(&self, _: AccountScope, record: ProviderOAuthGrantRecord) -> MetadataFuture<'_> {
        Box::pin(async move {
            if self.fail.load(Ordering::SeqCst) {
                return Err(failure());
            }
            self.records.lock().unwrap().push(record);
            Ok(())
        })
    }
}
struct Transport {
    responses: Mutex<VecDeque<Value>>,
    requests: Mutex<Vec<(String, String)>>,
    gated: AtomicBool,
    entered: Notify,
    release: Notify,
}
impl HttpTransport for Transport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let body = std::str::from_utf8(request.body().unwrap().as_bytes().unwrap())
                .unwrap()
                .to_owned();
            self.requests.lock().unwrap().push((request.url().to_string(), body));
            self.entered.notify_one();
            if self.gated.load(Ordering::SeqCst) {
                self.release.notified().await;
            }
            let response = self.responses.lock().unwrap().pop_front().expect("scripted response");
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: serde_json::to_vec(&response).unwrap(),
            })
        })
    }
}
struct Fixture {
    kind: ProviderKind,
    scope: AccountScope,
    credentials: Arc<Credentials>,
    metadata: Arc<Metadata>,
    transport: Arc<Transport>,
    clock: Arc<TestClock>,
    refresh_limiter: Arc<RefreshLimiter>,
}
impl Fixture {
    fn new(kind: ProviderKind) -> Self {
        let scope = AccountScope::new(
            ProviderInstance::new(
                kind,
                Deployment::Cloud,
                InstanceOrigin::parse(api_origin(kind)).unwrap(),
                InstanceOrigin::parse(web_origin(kind)).unwrap(),
            ),
            AccountId::new("42").unwrap(),
        );
        let clock = Arc::new(TestClock(AtomicI64::new(START)));
        let refresh_limiter = Arc::new(
            RefreshLimiter::new(
                MAX_REFRESH_CONCURRENCY,
                Duration::from_secs(MIN_REFRESH_INTERVAL_SECONDS),
                clock.clone(),
            )
            .unwrap(),
        );
        Self { kind, scope, credentials: Arc::new(Credentials::default()), metadata: Arc::new(Metadata::default()),
            transport: Arc::new(Transport { responses: Mutex::new(vec![json!({ "access_token": NEW_ACCESS, "refresh_token": NEW_REFRESH, "expires_in": 7200, "scope": fixture_scope(kind) })].into()), requests: Mutex::new(Vec::new()), gated: AtomicBool::new(false), entered: Notify::new(), release: Notify::new() }),
            clock, refresh_limiter }
    }
    fn parts(&self) -> OAuthSessionParts {
        OAuthSessionParts {
            scope: self.scope.clone(),
            config: OAuthClientConfig::new(self.kind, "fixture-client").unwrap(),
            grant: match self.kind {
                ProviderKind::GitHub => ProviderOAuthGrant::DeviceCode,
                ProviderKind::GitLab => ProviderOAuthGrant::AuthorizationCodePkce,
            },
            scopes: vec![fixture_scope(self.kind).into()],
            credentials: self.credentials.clone(),
            metadata: self.metadata.clone(),
            transport: self.transport.clone(),
            clock: self.clock.clone(),
            refresh_limiter: self.refresh_limiter.clone(),
            refresh_lock: None,
        }
    }
    fn session(&self) -> Arc<OAuthSession> {
        let prepared = OAuthSession::prepare(self.parts(), GrantedToken::parse(&json!({ "access_token": OLD_ACCESS, "refresh_token": OLD_REFRESH, "expires_in": 3600, "scope": fixture_scope(self.kind) })).unwrap()).unwrap();
        self.credentials.save(&self.scope, &prepared.envelope).unwrap();
        Arc::new(prepared.session)
    }
    fn requests(&self) -> Vec<(String, String)> {
        self.transport.requests.lock().unwrap().clone()
    }
}
fn fixture_scope(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::GitHub => "repo",
        ProviderKind::GitLab => "api",
    }
}

#[tokio::test]
async fn gitlab_oauth_read_only_session_resolves_through_token_scope_without_introspection() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let mut parts = fixture.parts();
    parts.scopes = GITLAB_READ_ONLY_SCOPES.iter().map(|scope| (*scope).to_owned()).collect();
    let granted = GrantedToken::parse(&json!({
        "access_token": OLD_ACCESS,
        "scope": GITLAB_READ_ONLY_SCOPES.join(" ")
    }))
    .unwrap();
    let prepared = OAuthSession::prepare(parts, granted).unwrap();
    let credential = BoundCredential::new(
        fixture.scope.clone(),
        fixture.scope.instance().origin().clone(),
        AuthScheme::Bearer,
        prepared.token,
    )
    .unwrap();
    let client = ApiClient::new(credential, fixture.transport.clone(), SpendCaller::ManualRefresh)
        .unwrap()
        .with_session(Arc::new(prepared.session))
        .unwrap();
    let adapter = GitlabAdapter::new(client).unwrap();

    let access = adapter.token_write_access().await.unwrap();

    assert_eq!(access, TokenWriteAccess::ReadOnly);
    assert!(!access.permits_write());
}

fn assert_token(token: &ApiToken, scope: &AccountScope, expected: &str) {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new("fixture-unused").unwrap(),
    )
    .unwrap();
    let url = reqwest::Url::parse(api_origin(scope.instance().kind())).unwrap();
    let (_, value) = credential.authorize_with(&url, token).unwrap();
    assert_eq!(value.to_str().unwrap(), format!("Bearer {expected}"));
}

#[tokio::test]
async fn both_provider_refreshes_use_only_their_bound_endpoint_without_pkce_or_secret() {
    let mut populations = Vec::new();
    for kind in [ProviderKind::GitHub, ProviderKind::GitLab] {
        let fixture = Fixture::new(kind);
        let session = fixture.session();
        fixture.clock.0.store(START + 3590, Ordering::SeqCst);
        let token = session.access_token().await.unwrap();
        assert_token(&token, &fixture.scope, NEW_ACCESS);
        let requests = fixture.requests();
        assert_eq!(requests.len(), 1);
        populations.push(requests.len());
        let expected = match kind {
            ProviderKind::GitHub => GITHUB_TOKEN_URL,
            ProviderKind::GitLab => GITLAB_TOKEN_URL,
        };
        assert_eq!(requests[0].0, expected);
        assert!(requests[0].1.contains(OLD_REFRESH));
        assert!(
            !requests[0].1.contains("code_verifier") && !requests[0].1.contains("client_secret")
        );
        let saved = fixture.credentials.load(&fixture.scope).unwrap();
        assert_eq!(saved.refresh().unwrap().expose(), NEW_REFRESH);
        assert_eq!(saved.expires_at(), Some(START + 3590 + 7200));
    }
    assert_eq!(populations.len(), 2);
}

#[tokio::test]
async fn nonexpiring_github_token_does_not_poll_and_cannot_refresh_without_a_refresh_token() {
    let fixture = Fixture::new(ProviderKind::GitHub);
    let prepared = OAuthSession::prepare(
        fixture.parts(),
        GrantedToken::parse(
            &json!({ "access_token": OLD_ACCESS, "scope": fixture_scope(fixture.kind) }),
        )
        .unwrap(),
    )
    .unwrap();
    fixture.clock.0.store(START + 10_000_000, Ordering::SeqCst);
    assert_token(&prepared.session.access_token().await.unwrap(), &fixture.scope, OLD_ACCESS);
    assert!(prepared.session.refresh_now().await.is_err());
    assert_eq!(fixture.transport.responses.lock().unwrap().len(), 1);
    assert!(fixture.requests().is_empty());
}

#[test]
fn mismatched_provider_grant_origin_and_account_bindings_fail_before_network() {
    let fixture = Fixture::new(ProviderKind::GitHub);
    let _session = fixture.session();
    let mut cases = Vec::new();
    let mut parts = fixture.parts();
    parts.config = OAuthClientConfig::new(ProviderKind::GitLab, "fixture-client").unwrap();
    cases.push(parts);
    let mut parts = fixture.parts();
    parts.grant = ProviderOAuthGrant::AuthorizationCodePkce;
    cases.push(parts);
    let mut parts = fixture.parts();
    parts.scope = AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            Deployment::SelfHosted,
            InstanceOrigin::parse("https://github.company/api/v3").unwrap(),
            InstanceOrigin::parse("https://github.company").unwrap(),
        ),
        AccountId::new("42").unwrap(),
    );
    cases.push(parts);
    assert_eq!(cases.len(), 3);
    for parts in cases {
        assert!(OAuthSession::restore(parts).is_err());
    }
    let mut other = fixture.parts();
    other.config = OAuthClientConfig::new(ProviderKind::GitHub, "other-client").unwrap();
    assert!(OAuthSession::restore(other).is_err());
    let mut other = fixture.parts();
    other.scope =
        AccountScope::new(fixture.scope.instance().clone(), AccountId::new("99").unwrap());
    let copied = fixture.credentials.load(&fixture.scope).unwrap();
    fixture.credentials.saved.lock().unwrap().insert(other.scope.id(), copied);
    assert!(OAuthSession::restore(other).is_err());
    assert!(fixture.requests().is_empty());
    assert_eq!(fixture.transport.responses.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn failed_rotated_credential_save_retries_the_retained_pair_without_refreshing_again() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let session = fixture.session();
    fixture.credentials.fail_save.store(true, Ordering::SeqCst);
    assert!(session.refresh_now().await.is_err());
    assert!(session.access_token().await.is_err());
    assert_eq!(fixture.credentials.load(&fixture.scope).unwrap().access().expose(), OLD_ACCESS);
    fixture.credentials.fail_save.store(false, Ordering::SeqCst);
    assert_token(&session.access_token().await.unwrap(), &fixture.scope, NEW_ACCESS);
    assert_eq!(fixture.requests().len(), 1);
    assert_eq!(
        fixture.credentials.load(&fixture.scope).unwrap().refresh().unwrap().expose(),
        NEW_REFRESH
    );
    let (restored, _) = OAuthSession::restore(fixture.parts()).unwrap();
    assert_token(&restored.access_token().await.unwrap(), &fixture.scope, NEW_ACCESS);
    assert_eq!(fixture.requests().len(), 1);
}

#[tokio::test]
async fn failed_metadata_write_stays_pending_and_restart_uses_the_envelope_expiry() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let session = fixture.session();
    fixture.metadata.fail.store(true, Ordering::SeqCst);
    assert!(session.refresh_now().await.is_err());
    assert!(session.access_token().await.is_err());
    assert_eq!(fixture.credentials.load(&fixture.scope).unwrap().access().expose(), NEW_ACCESS);
    let (restored, _) = OAuthSession::restore(fixture.parts()).unwrap();
    assert!(restored.access_token().await.is_err());
    fixture.metadata.fail.store(false, Ordering::SeqCst);
    assert_token(&restored.access_token().await.unwrap(), &fixture.scope, NEW_ACCESS);
    assert_eq!(fixture.requests().len(), 1);
    let records = fixture.metadata.records.lock().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].expires_at, Some(START + 7200));
}

#[tokio::test]
async fn reduced_scope_refresh_deletes_the_saved_credential_before_reconnect() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let session = fixture.session();
    assert_eq!(fixture.credentials.load(&fixture.scope).unwrap().access().expose(), OLD_ACCESS);
    *fixture.transport.responses.lock().unwrap() = vec![
        json!({ "access_token": NEW_ACCESS, "refresh_token": NEW_REFRESH, "expires_in": 7200, "scope": "read_user" }),
    ]
    .into();

    assert!(session.refresh_now().await.is_err());
    assert!(fixture.credentials.load(&fixture.scope).is_err());
    assert!(OAuthSession::restore(fixture.parts()).is_err());
    assert!(session.access_token().await.is_err());
}

#[tokio::test]
async fn disconnect_blocks_late_refresh_publication_and_erases_session_access() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let session = fixture.session();
    fixture.transport.gated.store(true, Ordering::SeqCst);
    let worker = {
        let session = session.clone();
        tokio::spawn(async move { session.refresh_now().await })
    };
    fixture.transport.entered.notified().await;
    let disconnecting = session.clone();
    let mut disconnect = tokio::spawn(async move { disconnecting.disconnect().await });
    assert!(tokio::time::timeout(DISCONNECT_WAIT, &mut disconnect).await.is_err());
    fixture.transport.release.notify_one();
    assert_token(&worker.await.unwrap().unwrap(), &fixture.scope, NEW_ACCESS);
    disconnect.await.unwrap().unwrap();
    assert!(session.access_token().await.is_err());
    assert!(session.record().await.is_err());
    assert_eq!(fixture.requests().len(), 1);
    assert_eq!(fixture.credentials.saves.load(Ordering::SeqCst), 2);
    assert!(fixture.credentials.saved.lock().unwrap().is_empty());
    assert_eq!(fixture.metadata.records.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn retirement_waits_for_rotation_so_restore_reads_the_authoritative_new_pair() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let session = fixture.session();
    fixture.transport.gated.store(true, Ordering::SeqCst);
    let worker = {
        let session = session.clone();
        tokio::spawn(async move { session.refresh_now().await })
    };
    fixture.transport.entered.notified().await;
    let retirement = {
        let session = session.clone();
        tokio::spawn(async move { session.retire().await })
    };
    fixture.transport.release.notify_one();
    assert_token(&worker.await.unwrap().unwrap(), &fixture.scope, NEW_ACCESS);
    retirement.await.unwrap().unwrap();
    assert!(session.access_token().await.is_err());
    let (restored, raw) = OAuthSession::restore(fixture.parts()).unwrap();
    assert_token(&raw, &fixture.scope, NEW_ACCESS);
    assert_token(&restored.access_token().await.unwrap(), &fixture.scope, NEW_ACCESS);
    assert_eq!(fixture.requests().len(), 1);
}

#[tokio::test]
async fn retirement_refuses_to_discard_a_pending_rotated_pair_until_it_is_durable() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let session = fixture.session();
    fixture.credentials.fail_save.store(true, Ordering::SeqCst);
    assert!(session.refresh_now().await.is_err());
    assert!(session.retire().await.is_err());
    fixture.credentials.fail_save.store(false, Ordering::SeqCst);
    session.retire().await.unwrap();
    assert!(session.record().await.is_err());
    let (restored, raw) = OAuthSession::restore(fixture.parts()).unwrap();
    assert_token(&raw, &fixture.scope, NEW_ACCESS);
    assert_token(&restored.access_token().await.unwrap(), &fixture.scope, NEW_ACCESS);
    assert_eq!(fixture.requests().len(), 1);
}

#[tokio::test]
async fn failed_disconnect_keeps_the_session_active_until_credential_deletion_succeeds() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let session = fixture.session();
    fixture.credentials.fail_delete.store(true, Ordering::SeqCst);
    assert!(session.disconnect().await.is_err());
    assert_token(&session.access_token().await.unwrap(), &fixture.scope, OLD_ACCESS);
    assert_eq!(fixture.credentials.load(&fixture.scope).unwrap().access().expose(), OLD_ACCESS);
    assert!(session.record().await.is_ok());
    fixture.credentials.fail_delete.store(false, Ordering::SeqCst);
    session.disconnect().await.unwrap();
    assert!(fixture.credentials.load(&fixture.scope).is_err());
    assert!(session.access_token().await.is_err());
    assert!(session.record().await.is_err());
}

#[test]
fn api_client_rejects_a_session_for_another_account_on_the_same_instance() {
    let fixture = Fixture::new(ProviderKind::GitHub);
    let session = fixture.session();
    let other = AccountScope::new(fixture.scope.instance().clone(), AccountId::new("99").unwrap());
    let credential = BoundCredential::new(
        other,
        fixture.scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new(OLD_ACCESS).unwrap(),
    )
    .unwrap();
    assert!(
        ApiClient::new(credential, fixture.transport.clone(), SpendCaller::ManualRefresh)
            .unwrap()
            .with_session(session)
            .is_err()
    );
    assert_eq!(fixture.credentials.saved.lock().unwrap().len(), 1);
    assert!(fixture.requests().is_empty());
}

#[tokio::test]
async fn concurrent_refreshes_share_one_rotation_and_publish_one_new_pair() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let session = fixture.session();
    fixture.transport.gated.store(true, Ordering::SeqCst);
    let worker = {
        let session = session.clone();
        tokio::spawn(async move { tokio::join!(session.refresh_now(), session.refresh_now()) })
    };
    fixture.transport.entered.notified().await;
    fixture.transport.release.notify_one();
    let (first, second) = worker.await.unwrap();
    assert_token(&first.unwrap(), &fixture.scope, NEW_ACCESS);
    assert_token(&second.unwrap(), &fixture.scope, NEW_ACCESS);
    assert_eq!(fixture.requests().len(), 1);
    assert_eq!(fixture.credentials.saves.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.metadata.records.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn expired_replacement_from_another_session_refreshes_and_saves_its_rotated_pair() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let _initial = fixture.session();
    let lock = Arc::new(AccountLock::default());
    let mut first_parts = fixture.parts();
    first_parts.refresh_lock = Some(lock.clone());
    let mut second_parts = fixture.parts();
    second_parts.refresh_lock = Some(lock);
    let (first, _) = OAuthSession::restore(first_parts).unwrap();
    let (second, _) = OAuthSession::restore(second_parts).unwrap();
    assert_token(&first.access_token().await.unwrap(), &fixture.scope, OLD_ACCESS);
    assert_token(&second.access_token().await.unwrap(), &fixture.scope, OLD_ACCESS);
    *fixture.transport.responses.lock().unwrap() = vec![
        json!({ "access_token": NEW_ACCESS, "refresh_token": NEW_REFRESH, "expires_in": 1, "scope": fixture_scope(fixture.kind) }),
        json!({ "access_token": LATEST_ACCESS, "refresh_token": LATEST_REFRESH, "expires_in": 7200, "scope": fixture_scope(fixture.kind) }),
    ]
    .into();
    assert_token(&first.refresh_now().await.unwrap(), &fixture.scope, NEW_ACCESS);
    fixture.clock.0.fetch_add(MIN_REFRESH_INTERVAL_SECONDS as i64, Ordering::SeqCst);
    assert_token(&second.refresh_now().await.unwrap(), &fixture.scope, LATEST_ACCESS);
    let requests = fixture.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].1.contains(OLD_REFRESH));
    assert!(requests[1].1.contains(NEW_REFRESH));
    let saved = fixture.credentials.load(&fixture.scope).unwrap();
    assert_eq!(saved.access().expose(), LATEST_ACCESS);
    assert_eq!(saved.refresh().unwrap().expose(), LATEST_REFRESH);
}

#[tokio::test]
async fn disconnect_waits_for_another_session_refresh_and_removes_the_rotated_pair() {
    let fixture = Fixture::new(ProviderKind::GitLab);
    let _initial = fixture.session();
    let lock = Arc::new(AccountLock::default());
    let mut refresh_parts = fixture.parts();
    refresh_parts.refresh_lock = Some(lock.clone());
    let mut disconnect_parts = fixture.parts();
    disconnect_parts.refresh_lock = Some(lock);
    let (refresh_session, _) = OAuthSession::restore(refresh_parts).unwrap();
    let (disconnect_session, _) = OAuthSession::restore(disconnect_parts).unwrap();
    assert_token(&refresh_session.access_token().await.unwrap(), &fixture.scope, OLD_ACCESS);
    fixture.transport.gated.store(true, Ordering::SeqCst);
    let refresh = tokio::spawn(async move { refresh_session.refresh_now().await });
    fixture.transport.entered.notified().await;
    let mut disconnect = tokio::spawn(async move { disconnect_session.disconnect().await });
    assert!(tokio::time::timeout(DISCONNECT_WAIT, &mut disconnect).await.is_err());
    fixture.transport.release.notify_one();
    assert_token(&refresh.await.unwrap().unwrap(), &fixture.scope, NEW_ACCESS);
    disconnect.await.unwrap().unwrap();
    assert!(fixture.credentials.load(&fixture.scope).is_err());
    assert_eq!(fixture.requests().len(), 1);
}

#[tokio::test]
async fn unknown_refresh_errors_never_echo_provider_fields_and_keep_known_reconnect_categories() {
    for kind in [ProviderKind::GitHub, ProviderKind::GitLab] {
        let fixture = Fixture::new(kind);
        let session = fixture.session();
        *fixture.transport.responses.lock().unwrap() = vec![
            json!({ "error": "fixture_refresh_secret_echo", "error_description": OLD_REFRESH }),
            json!({ "error": "invalid_grant", "error_description": OLD_REFRESH }),
        ]
        .into();
        let unknown = session.refresh_now().await.expect_err("unknown error refused");
        let rendered = format!("{unknown:?} {unknown}");
        assert!(!rendered.contains("fixture_refresh_secret_echo"));
        assert!(!rendered.contains(OLD_REFRESH));
        assert!(!matches!(unknown, Error::ProviderReconnectRequired { .. }));
        fixture.clock.0.fetch_add(MIN_REFRESH_INTERVAL_SECONDS as i64, Ordering::SeqCst);
        let revoked = session.refresh_now().await.expect_err("revoked error refused");
        assert!(matches!(revoked, Error::ProviderReconnectRequired { .. }));
        assert_eq!(fixture.requests().len(), 2);
        assert_eq!(fixture.credentials.saves.load(Ordering::SeqCst), 1);
        assert_eq!(fixture.credentials.load(&fixture.scope).unwrap().access().expose(), OLD_ACCESS);
    }
}
