use agents::microvm::session::{
    GatewayEgressMethod, GatewayEgressRequest, GatewayEgressVerdict, SessionGateway,
};
use agents::read_selected_cli_credential;
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use gitvane_core::model_providers::model_provider_profile_root;
use providers::egress::{
    AllowedHost, EGRESS_FIRST_REPLY_TIMEOUT, EgressBody, EgressMethod, EgressPolicy, EgressRequest,
    HttpFuture, HttpResponse, HttpTransport, NoCredentials, PinnedDestination, Resolver,
};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::microvm::EgressDenyReason;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::{AgentNetworkPolicy, AppSettings};
use std::net::IpAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use store::AccountRegistryMutation;

const SESSION_ONE: &str = "11111111111111111111111111111111";
const SESSION_TWO: &str = "22222222222222222222222222222222";
const NONCE_BYTES: usize = 32;
const REPOSITORY_ID: &str = "egress-test-repository";
const PACKAGE_HOST: &str = "registry.npmjs.org";
const PACKAGE_URL: &str = "https://registry.npmjs.org/gitvane";
const DEEP_PACKAGE_URL: &str = "https://deep.registry.npmjs.org/gitvane";
const PACKAGE_WILDCARD: &str = "*.npmjs.org";
const PUBLIC_ADDRESS: &str = "8.8.8.8";
const TEST_EXCHANGE_START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
const TEST_EGRESS_OK_STATUS: u16 = 200;

#[derive(Clone)]
struct PublicResolver(Arc<AtomicUsize>);

impl Resolver for PublicResolver {
    fn resolve(&self, _host: &str) -> shared_errors::Result<Vec<IpAddr>> {
        self.0.fetch_add(1, Ordering::AcqRel);
        Ok(vec![PUBLIC_ADDRESS.parse().expect("public address")])
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

struct OkTransport;

struct ErrorTransport;

struct RedirectTransport;

impl HttpTransport for RedirectTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        _request: &'a EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        Box::pin(async {
            Ok(HttpResponse {
                status: 302,
                location: Some("https://elsewhere.example.test/private".to_owned()),
                body: EgressBody::Complete(Vec::new()),
            })
        })
    }
}

impl HttpTransport for ErrorTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        _request: &'a EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        Box::pin(async {
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Egress,
                reason: MicroVmRefusal::EgressDenied,
            })
        })
    }
}

struct PendingTransport(Arc<tokio::sync::Notify>);

impl HttpTransport for PendingTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        _request: &'a EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            self.0.notify_one();
            std::future::pending().await
        })
    }
}

fn gateway_with_transport(transport: Arc<dyn HttpTransport>) -> ProviderSessionGateway {
    ProviderSessionGateway::with_components(
        EgressPolicy::new(vec![
            AllowedHost::new(PACKAGE_HOST, vec![EgressMethod::Get]).expect("allowed host"),
        ]),
        Arc::new(NoCredentials),
        Arc::new(PublicResolver(Arc::new(AtomicUsize::new(0)))),
        transport,
    )
}

#[tokio::test]
async fn gateway_execute_error_returns_failed_decision_and_response() {
    let gateway = gateway_with_transport(Arc::new(ErrorTransport));
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    let outcome = gateway
        .request(session, nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("gateway outcome");
    assert_eq!(outcome.decisions.len(), 1);
    assert!(matches!(
        outcome.decisions[0].verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed)
    ));
    assert!(matches!(
        outcome.response,
        Err(Error::MicroVmFailed { stage: MicroVmStage::Egress, .. })
    ));
}

#[tokio::test]
async fn gateway_execute_timeout_returns_failed_decision_and_response() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let gateway =
        Arc::new(gateway_with_transport(Arc::new(PendingTransport(Arc::clone(&entered)))));
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    let task = tokio::spawn(async move {
        gateway.request(session, nonce, EGRESS_REVISION, package_request(&capability)).await
    });
    tokio::time::timeout(TEST_EXCHANGE_START_TIMEOUT, entered.notified())
        .await
        .expect("exchange started");
    tokio::time::pause();
    tokio::time::advance(EGRESS_FIRST_REPLY_TIMEOUT).await;
    tokio::time::resume();
    let outcome = task.await.expect("gateway task").expect("gateway outcome");
    assert_eq!(outcome.decisions.len(), 1);
    assert!(matches!(
        outcome.decisions[0].verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed)
    ));
    assert!(matches!(
        outcome.response,
        Err(Error::MicroVmFailed { stage: MicroVmStage::Egress, .. })
    ));
}

#[tokio::test]
async fn gateway_keeps_allowed_redirect_when_later_host_is_denied() {
    let gateway = gateway_with_transport(Arc::new(RedirectTransport));
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    let outcome = gateway
        .request(session, nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("gateway outcome");
    assert_eq!(outcome.decisions.len(), 2);
    assert_eq!(outcome.decisions[0].host.as_str(), PACKAGE_HOST);
    assert!(matches!(
        outcome.decisions[0].verdict,
        GatewayEgressVerdict::Allowed { status: 302, .. }
    ));
    assert!(matches!(
        outcome.decisions[1].verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::RedirectNotAllowed)
    ));
    assert!(outcome.response.is_err());
}

impl HttpTransport for OkTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        _request: &'a EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        Box::pin(async {
            Ok(HttpResponse { status: 200, location: None, body: EgressBody::Complete(Vec::new()) })
        })
    }
}

struct RefreshTransport {
    response: Vec<u8>,
    requests: Mutex<Vec<Vec<u8>>>,
}

impl HttpTransport for RefreshTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        _request: &'a EgressRequest,
        body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        self.requests.lock().expect("requests").push(body.to_vec());
        Box::pin(async move {
            Ok(HttpResponse {
                status: 200,
                location: None,
                body: EgressBody::Complete(self.response.clone()),
            })
        })
    }
}

const TEST_CODEX_ACCESS_TOKEN: &str = "e30.eyJleHAiOjQxMDI0NDQ4MDAsImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6eyJjaGF0Z3B0X2FjY291bnRfaWQiOiJmaXh0dXJlLWFjY291bnQifX0.c2ln";
const TEST_CODEX_REFRESH_URL: &str = "https://auth.openai.com/oauth/token";
const TEST_REFRESH_CHANNEL_CAPACITY: usize = 1;
const TEST_REFRESH_SETTLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const TEST_LOCK_HOLD: std::time::Duration = std::time::Duration::from_millis(300);
const MANAGED_CREDENTIAL_LOCK_FILE: &str = ".gitvane-auth.lock";
const PRIVATE_FILE_MODE: u32 = 0o600;
const TEST_GATEWAY_REPLY_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

struct CodexRefreshFixture {
    _root: tempfile::TempDir,
    gateway: Arc<ProviderSessionGateway>,
    session: MicroVmSessionId,
    nonce: [u8; NONCE_BYTES],
    capability: Vec<u8>,
    profile_root: std::path::PathBuf,
    directory: std::path::PathBuf,
    credential: Vec<u8>,
    guest_handle: String,
    request_body: Vec<u8>,
}

impl CodexRefreshFixture {
    fn start_request(
        &self,
    ) -> tokio::task::JoinHandle<
        shared_errors::Result<agents::microvm::session::GatewayEgressOutcome>,
    > {
        let gateway = Arc::clone(&self.gateway);
        let session = self.session.clone();
        let nonce = self.nonce;
        let request = GatewayEgressRequest {
            capability: self.capability.clone(),
            url: TEST_CODEX_REFRESH_URL.to_owned(),
            method: GatewayEgressMethod::Post,
            account_id: ACCOUNT_ID.to_owned(),
            body: self.request_body.clone(),
            headers: Vec::new(),
        };
        tokio::spawn(async move { gateway.request(session, nonce, EGRESS_REVISION, request).await })
    }
}

async fn codex_refresh_fixture(transport: Arc<dyn HttpTransport>) -> CodexRefreshFixture {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let mut selected = account(ACCOUNT_ID);
    selected.tool = AccountToolKind::Codex;
    selected.credential = AccountCredentialReference::SubscriptionProfile;
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(selected.clone()),
        )
        .expect("selected account");
    let profile_root = model_provider_profile_root(root.path());
    let directory = profile_root.join(selected.directory_name());
    std::fs::create_dir_all(&directory).expect("profile directory");
    let credential = serde_json::to_vec(&serde_json::json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "access_token": TEST_CODEX_ACCESS_TOKEN,
            "refresh_token": "old-refresh",
            "account_id": "fixture-account",
        },
    }))
    .expect("credential");
    std::fs::write(directory.join("auth.json"), &credential).expect("profile credential");
    let gateway = Arc::new(
        ProviderSessionGateway::configured_with_components(
            Arc::clone(&store),
            Arc::new(PublicResolver(Arc::new(AtomicUsize::new(0)))),
            transport,
        )
        .with_profile_root(profile_root.clone()),
    );
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway
        .issue(&session, &nonce, EGRESS_REVISION, Some(&selected.id))
        .expect("guest session");
    let network: Arc<dyn providers::transport::HttpTransport> = Arc::new(
        providers::transport::ReqwestTransport::new(
            providers::transport::TransportConfig::default(),
        )
        .expect("network transport"),
    );
    let guest = providers::subscription_auth::prepare_guest_subscription_credential(
        AccountToolKind::Codex,
        &profile_root,
        &directory,
        &network,
    )
    .await
    .expect("guest credential");
    let guest: serde_json::Value = serde_json::from_slice(&guest).expect("guest JSON");
    let guest_handle = guest["tokens"]["refresh_token"].as_str().expect("guest handle").to_owned();
    assert_ne!(guest_handle, "old-refresh");
    let request_body = serde_json::to_vec(&serde_json::json!({
        "grant_type": "refresh_token",
        "client_id": "app_EMoamEEZ73f0CkXaXp7hrann",
        "refresh_token": guest_handle,
    }))
    .expect("request");
    CodexRefreshFixture {
        _root: root,
        gateway,
        session,
        nonce,
        capability,
        profile_root,
        directory,
        credential,
        guest_handle,
        request_body,
    }
}

fn rotated_refresh_response() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "access_token": TEST_CODEX_ACCESS_TOKEN,
        "refresh_token": "new-refresh",
    }))
    .expect("response")
}

#[tokio::test]
async fn selected_codex_guest_refresh_settles_rotated_token_on_host() {
    let transport = Arc::new(RefreshTransport {
        response: rotated_refresh_response(),
        requests: Mutex::new(Vec::new()),
    });
    let fixture = codex_refresh_fixture(transport.clone()).await;
    let outcome = fixture.start_request().await.expect("gateway task").expect("renewal exchange");
    let response = outcome.response.expect("renewal response");
    assert_eq!(response.status, TEST_EGRESS_OK_STATUS);
    let agents::microvm::session::GatewayEgressBody::Complete(body) = response.body else {
        panic!("expected complete response");
    };
    let guest_response: serde_json::Value = serde_json::from_slice(&body).expect("guest response");
    assert_eq!(guest_response["refresh_token"], fixture.guest_handle);
    assert_ne!(guest_response["refresh_token"], "new-refresh");
    {
        let requests = transport.requests.lock().expect("requests");
        assert_eq!(requests.len(), 1);
        let outbound: serde_json::Value =
            serde_json::from_slice(&requests[0]).expect("outbound JSON");
        assert_eq!(outbound["refresh_token"], "old-refresh");
    }
    let effective = read_selected_cli_credential(
        AccountToolKind::Codex,
        &fixture.profile_root,
        &fixture.directory,
    )
    .expect("host credential");
    let effective: serde_json::Value = serde_json::from_slice(&effective).expect("host JSON");
    assert_eq!(effective["tokens"]["refresh_token"], "new-refresh");
    assert_eq!(
        std::fs::read(fixture.directory.join("auth.json")).expect("base credential"),
        fixture.credential
    );

    let pending = providers::subscription_auth::begin_guest_codex_refresh(
        &fixture.profile_root,
        &fixture.directory,
        &fixture.request_body,
    )
    .await
    .expect("held refresh lock");
    let timed = fixture.start_request();
    tokio::task::yield_now().await;
    tokio::time::pause();
    tokio::time::advance(EGRESS_FIRST_REPLY_TIMEOUT + TEST_GATEWAY_REPLY_GRACE).await;
    tokio::time::resume();
    let timed = timed.await.expect("gateway task").expect("gateway outcome");
    assert_eq!(timed.decisions.len(), 1);
    assert!(matches!(
        timed.decisions[0].verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed)
    ));
    assert!(matches!(timed.response, Err(Error::SubscriptionRefreshBusy)));
    drop(pending);
}

struct RefreshStreamTransport {
    body: Mutex<Option<EgressBody>>,
    entered: Arc<tokio::sync::Notify>,
}

impl HttpTransport for RefreshStreamTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        _request: &'a EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            let body = self.body.lock().expect("stream body").take().expect("one exchange");
            self.entered.notify_one();
            Ok(HttpResponse { status: TEST_EGRESS_OK_STATUS, location: None, body })
        })
    }
}

async fn streamed_refresh_fixture(
    chunked: bool,
) -> (
    CodexRefreshFixture,
    tokio::sync::mpsc::Sender<shared_errors::Result<Option<Vec<u8>>>>,
    Arc<tokio::sync::Notify>,
) {
    let (sender, receiver) = tokio::sync::mpsc::channel(TEST_REFRESH_CHANNEL_CAPACITY);
    let entered = Arc::new(tokio::sync::Notify::new());
    let body =
        if chunked { EgressBody::Chunked(receiver) } else { EgressBody::Streaming(receiver) };
    let fixture = codex_refresh_fixture(Arc::new(RefreshStreamTransport {
        body: Mutex::new(Some(body)),
        entered: Arc::clone(&entered),
    }))
    .await;
    (fixture, sender, entered)
}

#[tokio::test]
async fn streamed_refresh_waits_for_token_validation_and_persistence_before_success() {
    for chunked in [false, true] {
        let (fixture, sender, entered) = streamed_refresh_fixture(chunked).await;
        let task = fixture.start_request();
        tokio::time::timeout(TEST_EXCHANGE_START_TIMEOUT, entered.notified())
            .await
            .expect("exchange started");
        tokio::task::yield_now().await;
        assert!(!task.is_finished(), "upstream status must wait for settlement");
        sender.send(Ok(Some(rotated_refresh_response()))).await.expect("refresh body");
        tokio::task::yield_now().await;
        assert!(!task.is_finished(), "upstream status must wait for stream completion");
        assert_eq!(
            std::fs::read(fixture.directory.join("auth.json")).expect("base credential"),
            fixture.credential
        );
        sender.send(Ok(None)).await.expect("refresh complete");
        let outcome = task.await.expect("gateway task").expect("gateway outcome");
        assert_eq!(outcome.decisions.len(), 1);
        assert!(matches!(
            outcome.decisions[0].verdict,
            GatewayEgressVerdict::Allowed { status: TEST_EGRESS_OK_STATUS, .. }
        ));
        let response = outcome.response.expect("settled response");
        assert_eq!(response.status, TEST_EGRESS_OK_STATUS);
        let agents::microvm::session::GatewayEgressBody::Complete(body) = response.body else {
            panic!("refresh response must be settled before exposing status");
        };
        let guest_response: serde_json::Value = serde_json::from_slice(&body).expect("guest JSON");
        assert_eq!(guest_response["refresh_token"], fixture.guest_handle);
        assert_ne!(guest_response["refresh_token"], "new-refresh");
        let effective = read_selected_cli_credential(
            AccountToolKind::Codex,
            &fixture.profile_root,
            &fixture.directory,
        )
        .expect("host credential");
        let effective: serde_json::Value = serde_json::from_slice(&effective).expect("host JSON");
        assert_eq!(effective["tokens"]["refresh_token"], "new-refresh");
    }
}

#[tokio::test]
async fn invalid_streamed_refresh_returns_typed_failure_before_exposing_status() {
    for chunked in [false, true] {
        let (fixture, sender, entered) = streamed_refresh_fixture(chunked).await;
        let task = fixture.start_request();
        tokio::time::timeout(TEST_EXCHANGE_START_TIMEOUT, entered.notified())
            .await
            .expect("exchange started");
        sender.send(Ok(Some(b"{}".to_vec()))).await.expect("invalid body");
        sender.send(Ok(None)).await.expect("refresh complete");
        let outcome = task.await.expect("gateway task").expect("gateway outcome");
        assert_eq!(outcome.decisions.len(), 1);
        assert_eq!(outcome.decisions[0].host.as_str(), "auth.openai.com");
        assert!(matches!(outcome.response, Err(Error::SubscriptionRefreshInterrupted)));
        assert_eq!(
            std::fs::read(fixture.directory.join("auth.json")).expect("base credential"),
            fixture.credential
        );
    }
}

#[tokio::test]
async fn stalled_streamed_refresh_times_out_before_status_and_releases_refresh_lock() {
    for chunked in [false, true] {
        let (fixture, sender, entered) = streamed_refresh_fixture(chunked).await;
        let task = fixture.start_request();
        tokio::time::timeout(TEST_EXCHANGE_START_TIMEOUT, entered.notified())
            .await
            .expect("exchange started");
        tokio::task::yield_now().await;
        assert!(!task.is_finished(), "upstream status must wait for settlement");
        tokio::time::pause();
        tokio::time::advance(EGRESS_FIRST_REPLY_TIMEOUT + TEST_GATEWAY_REPLY_GRACE).await;
        tokio::time::resume();
        let outcome = task.await.expect("gateway task").expect("gateway outcome");
        assert_eq!(outcome.decisions.len(), 1);
        assert!(matches!(
            outcome.decisions[0].verdict,
            GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed)
        ));
        assert!(matches!(outcome.response, Err(Error::SubscriptionRefreshInterrupted)));
        assert!(!sender.is_closed(), "settlement must outlive the guest request");
        tokio::time::pause();
        tokio::time::advance(TEST_REFRESH_SETTLE_TIMEOUT).await;
        tokio::time::resume();
        let pending = tokio::time::timeout(
            TEST_EXCHANGE_START_TIMEOUT,
            providers::subscription_auth::begin_guest_codex_refresh(
                &fixture.profile_root,
                &fixture.directory,
                &fixture.request_body,
            ),
        )
        .await
        .expect("refresh lock released")
        .expect("refresh can restart");
        drop(pending);
        assert!(sender.is_closed(), "timed-out settlement must release the upstream stream");
        assert_eq!(
            std::fs::read(fixture.directory.join("auth.json")).expect("base credential"),
            fixture.credential
        );
    }
}

#[tokio::test]
async fn a_guest_refresh_that_times_out_still_stores_the_rotated_token() {
    let (fixture, sender, entered) = streamed_refresh_fixture(false).await;
    let task = fixture.start_request();
    tokio::time::timeout(TEST_EXCHANGE_START_TIMEOUT, entered.notified())
        .await
        .expect("exchange started");
    tokio::time::pause();
    tokio::time::advance(EGRESS_FIRST_REPLY_TIMEOUT + TEST_GATEWAY_REPLY_GRACE).await;
    tokio::time::resume();
    let outcome = task.await.expect("gateway task").expect("gateway outcome");
    assert!(matches!(outcome.response, Err(Error::SubscriptionRefreshInterrupted)));
    sender.send(Ok(Some(rotated_refresh_response()))).await.expect("late refresh body");
    sender.send(Ok(None)).await.expect("late refresh complete");
    tokio::time::timeout(TEST_EXCHANGE_START_TIMEOUT, sender.closed())
        .await
        .expect("refresh settled");
    let effective = read_selected_cli_credential(
        AccountToolKind::Codex,
        &fixture.profile_root,
        &fixture.directory,
    )
    .expect("host credential");
    let effective: serde_json::Value = serde_json::from_slice(&effective).expect("host JSON");
    assert_eq!(effective["tokens"]["refresh_token"], "new-refresh");
}

#[tokio::test]
async fn a_token_rotated_while_the_guest_waits_is_returned_without_a_request() {
    let transport = Arc::new(RefreshTransport {
        response: rotated_refresh_response(),
        requests: Mutex::new(Vec::new()),
    });
    let fixture = codex_refresh_fixture(transport.clone()).await;
    let holder = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_FILE_MODE)
        .open(fixture.directory.join(MANAGED_CREDENTIAL_LOCK_FILE))
        .expect("lock file");
    holder.lock().expect("lock held by the other process");
    let task = fixture.start_request();
    tokio::time::sleep(TEST_LOCK_HOLD).await;
    let finished_while_held = task.is_finished();
    let rotated_access = format!("{TEST_CODEX_ACCESS_TOKEN}cm90YXRlZA");
    let mut rotated: serde_json::Value =
        serde_json::from_slice(&fixture.credential).expect("credential");
    rotated["tokens"]["access_token"] = serde_json::Value::String(rotated_access.clone());
    rotated["tokens"]["refresh_token"] = serde_json::Value::String("rotated-elsewhere".to_owned());
    std::fs::write(
        fixture.directory.join("auth.json"),
        serde_json::to_vec(&rotated).expect("rotated JSON"),
    )
    .expect("credential rotated by the other process");
    drop(holder);
    let outcome = task.await.expect("gateway task").expect("gateway outcome");
    assert_eq!(transport.requests.lock().expect("requests").len(), 0);
    assert!(!finished_while_held);
    let response = outcome.response.expect("refresh reply");
    assert_eq!(response.status, TEST_EGRESS_OK_STATUS);
    let agents::microvm::session::GatewayEgressBody::Complete(body) = response.body else {
        panic!("expected complete response");
    };
    let guest: serde_json::Value = serde_json::from_slice(&body).expect("guest JSON");
    assert_eq!(guest["access_token"], rotated_access);
    assert_eq!(guest["refresh_token"], fixture.guest_handle);
}

fn package_request(capability: &[u8]) -> GatewayEgressRequest {
    GatewayEgressRequest {
        capability: capability.to_vec(),
        url: PACKAGE_URL.to_owned(),
        method: GatewayEgressMethod::Get,
        account_id: String::new(),
        body: Vec::new(),
        headers: Vec::new(),
    }
}

#[tokio::test]
async fn repository_host_set_requires_durable_digest_approval_before_egress() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let calls = Arc::new(AtomicUsize::new(0));
    let gateway = ProviderSessionGateway::configured_with_components(
        Arc::clone(&store),
        Arc::new(PublicResolver(Arc::clone(&calls))),
        Arc::new(OkTransport),
    );
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    let hosts = vec![PACKAGE_HOST.to_owned()];
    gateway.switch_policy(&session, REPOSITORY_ID, &[], &hosts, true).expect("unapproved policy");
    let unapproved = gateway
        .request(session.clone(), nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("unapproved decision");
    assert!(matches!(unapproved.decisions.as_slice(), [decision] if matches!(
        &decision.verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::HostApprovalRequired)
    )));
    assert_eq!(calls.load(Ordering::Acquire), 0);
    let digest =
        workspace_runtime::agent_environment::agent_host_set_digest(&[], &hosts).expect("digest");
    store::approve_agent_egress_hosts(&store, REPOSITORY_ID, &digest).expect("approve");
    gateway.switch_policy(&session, REPOSITORY_ID, &[], &hosts, true).expect("approved policy");
    let approved = gateway
        .request(session.clone(), nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("approved decision");
    assert!(matches!(approved.decisions.as_slice(), [decision] if matches!(
        &decision.verdict,
        GatewayEgressVerdict::Allowed { status: TEST_EGRESS_OK_STATUS, .. }
    )));
    assert_eq!(approved.response.expect("approved response").status, 200);
    assert_eq!(calls.load(Ordering::Acquire), 2);
    let changed = vec![PACKAGE_HOST.to_owned(), "attacker.example.org".to_owned()];
    gateway.switch_policy(&session, REPOSITORY_ID, &[], &changed, true).expect("changed policy");
    let refused = gateway
        .request(session.clone(), nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("changed decision");
    assert!(matches!(refused.decisions.as_slice(), [decision] if matches!(
        &decision.verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::HostApprovalRequired)
    )));
    assert_eq!(calls.load(Ordering::Acquire), 2);
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &[PACKAGE_WILDCARD.to_owned()], true)
        .expect("wildcard policy");
    let mut deep_request = package_request(&capability);
    deep_request.url = DEEP_PACKAGE_URL.to_owned();
    let deep = gateway
        .request(session, nonce, EGRESS_REVISION, deep_request)
        .await
        .expect("deep decision");
    assert!(matches!(deep.decisions.as_slice(), [decision] if matches!(
        &decision.verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)
    )));
    assert_eq!(calls.load(Ordering::Acquire), 2);
}

#[tokio::test]
async fn setup_hosts_require_durable_approval_without_credentials() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let calls = Arc::new(AtomicUsize::new(0));
    let gateway = ProviderSessionGateway::configured_with_components(
        Arc::clone(&store),
        Arc::new(PublicResolver(Arc::clone(&calls))),
        Arc::new(OkTransport),
    );
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    let hosts = vec![PACKAGE_HOST.to_owned()];
    gateway.switch_policy(&session, REPOSITORY_ID, &hosts, &[], false).expect("setup policy");
    let unapproved = gateway
        .request(session.clone(), nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("unapproved decision");
    assert!(matches!(unapproved.decisions.as_slice(), [decision] if matches!(
        &decision.verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::HostApprovalRequired)
    )));
    assert_eq!(calls.load(Ordering::Acquire), 0);
    let digest =
        workspace_runtime::agent_environment::agent_host_set_digest(&hosts, &[]).expect("digest");
    store::approve_agent_egress_hosts(&store, REPOSITORY_ID, &digest).expect("approve");
    gateway
        .switch_policy(&session, REPOSITORY_ID, &hosts, &[], false)
        .expect("approved setup policy");
    let approved = gateway
        .request(session, nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("approved decision");
    assert!(matches!(approved.decisions.as_slice(), [decision] if matches!(
        &decision.verdict,
        GatewayEgressVerdict::Allowed { .. }
    )));
    assert_eq!(approved.response.expect("response").status, 200);
    assert_eq!(calls.load(Ordering::Acquire), 2);
}

#[tokio::test]
async fn one_approval_covers_both_phases_and_a_changed_phase_requires_reapproval() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let calls = Arc::new(AtomicUsize::new(0));
    let gateway = ProviderSessionGateway::configured_with_components(
        Arc::clone(&store),
        Arc::new(PublicResolver(Arc::clone(&calls))),
        Arc::new(OkTransport),
    );
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    let setup_hosts = vec![PACKAGE_HOST.to_owned()];
    let agent_hosts = vec![PACKAGE_HOST.to_owned()];
    let digest =
        workspace_runtime::agent_environment::agent_host_set_digest(&setup_hosts, &agent_hosts)
            .expect("digest");
    store::approve_agent_egress_hosts(&store, REPOSITORY_ID, &digest).expect("approve");
    for credentials_enabled in [false, true] {
        gateway
            .switch_policy(&session, REPOSITORY_ID, &setup_hosts, &agent_hosts, credentials_enabled)
            .expect("approved policy");
        let approved = gateway
            .request(session.clone(), nonce, EGRESS_REVISION, package_request(&capability))
            .await
            .expect("approved decision");
        assert!(matches!(approved.decisions.as_slice(), [decision] if matches!(
            &decision.verdict,
            GatewayEgressVerdict::Allowed { .. }
        )));
    }
    assert_eq!(calls.load(Ordering::Acquire), 4);
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &agent_hosts, true)
        .expect("changed setup policy");
    let refused = gateway
        .request(session, nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("changed decision");
    assert!(matches!(refused.decisions.as_slice(), [decision] if matches!(
        &decision.verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::HostApprovalRequired)
    )));
    assert_eq!(calls.load(Ordering::Acquire), 4);
}

#[tokio::test]
async fn storeless_gateway_refuses_repository_hosts_in_both_phases() {
    let calls = Arc::new(AtomicUsize::new(0));
    let gateway = ProviderSessionGateway::with_components(
        providers::egress::EgressPolicy::new(Vec::new()),
        Arc::new(providers::egress::NoCredentials),
        Arc::new(PublicResolver(Arc::clone(&calls))),
        Arc::new(OkTransport),
    );
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    let hosts = vec![PACKAGE_HOST.to_owned()];
    for credentials_enabled in [false, true] {
        gateway
            .switch_policy(&session, REPOSITORY_ID, &hosts, &hosts, credentials_enabled)
            .expect("policy");
        let outcome = gateway
            .request(session.clone(), nonce, EGRESS_REVISION, package_request(&capability))
            .await
            .expect("decision");
        assert!(matches!(outcome.decisions.as_slice(), [decision] if matches!(
            &decision.verdict,
            GatewayEgressVerdict::Denied(EgressDenyReason::HostApprovalRequired)
        )));
    }
    assert_eq!(calls.load(Ordering::Acquire), 0);
}
const EGRESS_REVISION: u64 = 1;
const SESSION_THREE: &str = "33333333333333333333333333333333";
const ACCOUNT_ID: &str = "11111111-1111-1111-1111-111111111111";
const OTHER_ACCOUNT_ID: &str = "22222222-2222-2222-2222-222222222222";
const MODEL_URL: &str = "https://api.anthropic.com/v1/messages";
const TEST_HANDLE: &str = "keychain:egress-test";
const API_ORIGIN: &str = "https://api.github.com:443";
const API_REQUEST_URL: &str = "https://api.github.com/repos";
const UNLISTED_REQUEST_URL: &str = "https://registry.npmjs.org/package";
const WEB_ORIGIN: &str = "https://github.com:443";
const PROVIDER_ACCOUNT_ID: &str = "101";
const PROXY_ORIGIN: &str = "https://proxy.example.test:443";
const LOCAL_GITLAB_API_ORIGIN: &str = "https://localhost:443/api/v4";
const LOCAL_GITLAB_WEB_ORIGIN: &str = "https://localhost:443";
const LOCAL_GITLAB_REQUEST_URL: &str = "https://localhost/api/v4/projects";
const INVALID_PROFILE_VERSION: u8 = u8::MAX;

fn profile(proxy: Option<&str>) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|{API_ORIGIN}|{PROVIDER_ACCOUNT_ID}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: PROVIDER_ACCOUNT_ID.to_owned(),
            login: "reviewer".to_owned(),
            api_origin: API_ORIGIN.to_owned(),
            web_origin: WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: proxy.map(str::to_owned),
        trusted_root_pem: None,
        oauth: None,
    }
}

fn local_gitlab_profile() -> ProviderProfile {
    let mut connected = profile(None);
    connected.account.connection_id =
        format!("gitlab|{LOCAL_GITLAB_API_ORIGIN}|{PROVIDER_ACCOUNT_ID}");
    connected.account.kind = ProviderKind::GitLab;
    connected.account.deployment = ProviderDeployment::SelfHosted;
    connected.account.api_origin = LOCAL_GITLAB_API_ORIGIN.to_owned();
    connected.account.web_origin = LOCAL_GITLAB_WEB_ORIGIN.to_owned();
    connected
}

fn account(id: &str) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).expect("account id"),
        tool: AccountToolKind::ClaudeCode,
        label: id.to_owned(),
        credential: AccountCredentialReference::ApiKey { handle: TEST_HANDLE.to_owned() },
        enabled: true,
        concurrency_cap: 1,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    }
}

#[test]
fn configured_gateway_loads_profiles_for_each_run_launch() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let gateway = ProviderSessionGateway::configured(Arc::clone(&store));
    let nonce = [7_u8; NONCE_BYTES];
    let first = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("first session");
    gateway.issue(&first, &nonce, EGRESS_REVISION, None).expect("empty profile launch");
    store::put_provider_profile(&store, &profile(None)).expect("connected profile");
    let loaded = store::list_provider_profiles(&store).expect("listed profiles");
    assert_eq!(loaded.profiles.len(), 1);
    let second = MicroVmSessionId::try_from(SESSION_TWO.to_owned()).expect("second session");
    gateway.issue(&second, &nonce, EGRESS_REVISION, None).expect("connected profile launch");
    store::put_provider_profile(&store, &profile(Some(PROXY_ORIGIN)))
        .expect("unsupported profile update");
    let third = MicroVmSessionId::try_from(SESSION_THREE.to_owned()).expect("third session");
    assert!(matches!(
        gateway.issue(&third, &nonce, EGRESS_REVISION, None),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Egress, .. })
    ));
}

#[test]
fn configured_gateway_refuses_agent_hosts_when_network_is_off() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let mut settings = AppSettings::default();
    settings.sandboxing.network_policy = AgentNetworkPolicy::Off;
    store::put_app_settings(&store, &settings).expect("network policy");
    let gateway = ProviderSessionGateway::configured(store);
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("launch");
    assert!(matches!(
        gateway.switch_policy(&session, REPOSITORY_ID, &[], &["api.github.com".to_owned()], true),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable })
    ));
    gateway.switch_policy(&session, REPOSITORY_ID, &[], &[], false).expect("deny all policy");
}

#[test]
fn gateway_rejects_invalid_phase_hosts_and_unknown_sessions() {
    let gateway = ProviderSessionGateway::new();
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("launch");
    assert!(matches!(
        gateway.switch_policy(&session, REPOSITORY_ID, &[], &["127.0.0.1".to_owned()], true),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable })
    ));
    assert!(matches!(
        gateway.switch_policy(
            &MicroVmSessionId::try_from(SESSION_TWO.to_owned()).expect("unknown session"),
            REPOSITORY_ID,
            &[],
            &[],
            true,
        ),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable })
    ));
}

#[tokio::test]
async fn offline_setup_policy_precedes_agent_egress() {
    let gateway = ProviderSessionGateway::new();
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("launch");
    gateway.switch_policy(&session, REPOSITORY_ID, &[], &[], false).expect("offline setup policy");
    let setup = gateway
        .request(
            session.clone(),
            nonce,
            EGRESS_REVISION,
            GatewayEgressRequest {
                capability: capability.clone(),
                url: API_REQUEST_URL.to_owned(),
                method: GatewayEgressMethod::Get,
                account_id: PROVIDER_ACCOUNT_ID.to_owned(),
                body: Vec::new(),
                headers: Vec::new(),
            },
        )
        .await
        .expect("setup decision");
    assert!(matches!(
        setup.decisions.as_slice(),
        [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed))
    ));
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &["api.github.com".to_owned()], true)
        .expect("agent policy");
    let agent = gateway
        .request(
            session,
            nonce,
            EGRESS_REVISION,
            GatewayEgressRequest {
                capability,
                url: UNLISTED_REQUEST_URL.to_owned(),
                method: GatewayEgressMethod::Get,
                account_id: PROVIDER_ACCOUNT_ID.to_owned(),
                body: Vec::new(),
                headers: Vec::new(),
            },
        )
        .await
        .expect("agent decision");
    assert!(matches!(
        agent.decisions.as_slice(),
        [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed))
    ));
}

#[tokio::test]
async fn configured_gateway_applies_connected_gitlab_host_policy() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    store::put_provider_profile(&store, &local_gitlab_profile()).expect("connected profile");
    let gateway = ProviderSessionGateway::configured(store);
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("launch");
    let outcome = gateway
        .request(
            session,
            nonce,
            EGRESS_REVISION,
            GatewayEgressRequest {
                capability,
                url: LOCAL_GITLAB_REQUEST_URL.to_owned(),
                method: GatewayEgressMethod::Get,
                account_id: PROVIDER_ACCOUNT_ID.to_owned(),
                body: Vec::new(),
                headers: Vec::new(),
            },
        )
        .await
        .expect("egress outcome");
    assert_eq!(outcome.decisions.len(), 1);
    assert!(matches!(
        &outcome.decisions[0].verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::AddressForbidden)
    ));
    assert!(outcome.response.is_err());
}

#[tokio::test]
async fn disabled_agent_network_rejects_a_configured_provider_host() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    store::put_provider_profile(&store, &profile(None)).expect("connected profile");
    let mut settings = AppSettings::default();
    settings.sandboxing.network_policy = AgentNetworkPolicy::Off;
    store::put_app_settings(&store, &settings).expect("network policy");
    let gateway = ProviderSessionGateway::configured(store);
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("launch");
    let outcome = gateway
        .request(
            session,
            nonce,
            EGRESS_REVISION,
            GatewayEgressRequest {
                capability,
                url: API_REQUEST_URL.to_owned(),
                method: GatewayEgressMethod::Get,
                account_id: PROVIDER_ACCOUNT_ID.to_owned(),
                body: Vec::new(),
                headers: Vec::new(),
            },
        )
        .await
        .expect("egress outcome");
    assert_eq!(outcome.decisions.len(), 1);
    assert!(matches!(
        outcome.decisions[0].verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)
    ));
    assert!(outcome.response.is_err());
}

#[test]
fn configured_gateway_refuses_unavailable_profile_metadata() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let connected = profile(None);
    store::put_provider_profile(&store, &connected).expect("connected profile");
    store::put_raw_provider_profile_for_test(
        &store,
        &connected.account.connection_id,
        &[INVALID_PROFILE_VERSION],
    )
    .expect("corrupt profile metadata");
    let loaded = store::list_provider_profiles(&store).expect("loaded profiles");
    assert_eq!(loaded.unavailable.len(), 1);
    let gateway = ProviderSessionGateway::configured(store);
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    assert!(matches!(
        gateway.issue(&session, &[7_u8; NONCE_BYTES], EGRESS_REVISION, None),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Egress, .. })
    ));
}

#[tokio::test]
async fn configured_gateway_denies_global_account_without_session_selection() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(account(ACCOUNT_ID)),
        )
        .expect("registered account");
    let gateway = ProviderSessionGateway::configured(Arc::clone(&store));
    let nonce = [7_u8; NONCE_BYTES];
    let first = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("first session");
    let capability = gateway.issue(&first, &nonce, EGRESS_REVISION, None).expect("guest session");
    let outcome = gateway
        .request(
            first,
            nonce,
            EGRESS_REVISION,
            GatewayEgressRequest {
                capability,
                url: MODEL_URL.to_owned(),
                method: GatewayEgressMethod::Post,
                account_id: ACCOUNT_ID.to_owned(),
                body: b"{}".to_vec(),
                headers: Vec::new(),
            },
        )
        .await
        .expect("egress outcome");
    assert!(!outcome.decisions.is_empty());
    assert!(matches!(
        &outcome.decisions[0].verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)
    ));
    assert!(outcome.response.is_err());
    let other = AccountId::try_from(OTHER_ACCOUNT_ID.to_owned()).expect("other account");
    let second = MicroVmSessionId::try_from(SESSION_TWO.to_owned()).expect("second session");
    assert!(matches!(
        gateway.issue(&second, &nonce, EGRESS_REVISION, Some(&other)),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Egress, .. })
    ));
    let selected = AccountId::try_from(ACCOUNT_ID.to_owned()).expect("selected account");
    let third = MicroVmSessionId::try_from(SESSION_THREE.to_owned()).expect("third session");
    gateway
        .issue(&third, &nonce, EGRESS_REVISION, Some(&selected))
        .expect("selected account session");
}

#[test]
fn gateway_capability_is_session_nonce_revision_bound_and_revoked() {
    let gateway = ProviderSessionGateway::new();
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let unknown = MicroVmSessionId::try_from(SESSION_TWO.to_owned()).expect("unknown");
    let nonce = [7_u8; NONCE_BYTES];
    let wrong_nonce = [8_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    gateway.open(&session, &nonce, EGRESS_REVISION, &capability).expect("open");
    let attempts = [
        gateway.issue(&session, &nonce, EGRESS_REVISION, None),
        gateway.issue(&unknown, &[], EGRESS_REVISION, None),
        gateway.open(&unknown, &nonce, EGRESS_REVISION, &capability).map(|_| Vec::new()),
        gateway.open(&session, &wrong_nonce, EGRESS_REVISION, &capability).map(|_| Vec::new()),
        gateway.open(&session, &nonce, EGRESS_REVISION + 1, &capability).map(|_| Vec::new()),
        gateway.revoke(&unknown).map(|_| Vec::new()),
    ];
    assert!(!attempts.is_empty());
    assert_eq!(attempts.len(), 6);
    for result in attempts {
        assert!(matches!(
            result,
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Egress,
                reason: MicroVmRefusal::EgressDenied
            })
        ));
    }
    gateway.revoke(&session).expect("revoke");
    assert!(matches!(
        gateway.open(&session, &nonce, EGRESS_REVISION, &capability),
        Err(Error::MicroVmRefused { .. })
    ));
    assert!(matches!(
        gateway.issue(&session, &nonce, EGRESS_REVISION, None),
        Err(Error::MicroVmRefused { .. })
    ));
}
