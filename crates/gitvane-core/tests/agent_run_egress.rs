use agents::RepositoryNetworkPolicy;
use agents::microvm::session::{
    GatewayEgressMethod, GatewayEgressRequest, GatewayEgressVerdict, SessionGateway,
};
use gitvane_core::agent_run_egress::{ProviderSessionGateway, install_gateways_with_components};
use providers::egress::{
    AllowedHost, EgressBody, EgressMethod, EgressPolicy, EgressRequest, HttpFuture, HttpResponse,
    HttpTransport, NoCredentials, PinnedDestination, Resolver,
};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::microvm::EgressDenyReason;
use shared_types::{AgentNetworkPolicy, AppSettings};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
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
        GatewayEgressVerdict::Allowed { status: Some(302), .. }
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
async fn preview_install_reaches_only_the_approved_registry_and_nothing_when_network_is_off() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let calls = Arc::new(AtomicUsize::new(0));
    let gateways = install_gateways_with_components(
        Arc::clone(&store),
        Arc::new(PublicResolver(Arc::clone(&calls))),
        Arc::new(OkTransport),
    );
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    let hosts = [PACKAGE_HOST.to_owned()];
    let gateway = gateways(&hosts, &[]).expect("gateway");
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    let registry = gateway
        .request(session.clone(), nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("registry decision");
    assert_eq!(registry.response.expect("registry response").status, TEST_EGRESS_OK_STATUS);
    let resolved = calls.load(Ordering::Acquire);
    assert!(resolved > 0);
    let mut elsewhere = package_request(&capability);
    elsewhere.url = "https://attacker.example.org/gitvane".to_owned();
    let mut upload = package_request(&capability);
    upload.method = GatewayEgressMethod::Post;
    upload.body = b"secret".to_vec();
    for request in [elsewhere, upload] {
        let refused = gateway
            .request(session.clone(), nonce, EGRESS_REVISION, request)
            .await
            .expect("refused decision");
        assert!(matches!(refused.decisions.as_slice(), [decision] if matches!(
            &decision.verdict,
            GatewayEgressVerdict::Denied(_)
        )));
        assert!(refused.response.is_err());
    }
    assert_eq!(calls.load(Ordering::Acquire), resolved);
    let mut verdicts = Vec::new();
    for tunnels in [&[][..], &hosts[..]] {
        let builder = gateways(&hosts, tunnels).expect("builder gateway");
        let capability = builder.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
        let mut tunnel = package_request(&capability);
        tunnel.url = format!("https://{PACKAGE_HOST}");
        tunnel.method = GatewayEgressMethod::Connect;
        let outcome = builder
            .request(session.clone(), nonce, EGRESS_REVISION, tunnel)
            .await
            .expect("tunnel decision");
        verdicts.push(
            outcome
                .decisions
                .iter()
                .any(|decision| matches!(decision.verdict, GatewayEgressVerdict::Denied(_))),
        );
    }
    assert_eq!(verdicts, [true, false]);
    let resolved = calls.load(Ordering::Acquire);
    let mut settings = AppSettings::default();
    settings.sandboxing.network_policy = AgentNetworkPolicy::Off;
    store::put_app_settings(&store, &settings).expect("settings");
    let closed = gateways(&hosts, &[]).expect("closed gateway");
    let capability = closed.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    let refused = closed
        .request(session, nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("closed decision");
    assert!(refused.response.is_err());
    assert_eq!(calls.load(Ordering::Acquire), resolved);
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
    gateway
        .switch_policy(&session, REPOSITORY_ID, &policy(&[], &hosts), true)
        .expect("unapproved policy");
    let unapproved = gateway
        .request(session.clone(), nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("unapproved decision");
    assert!(matches!(unapproved.decisions.as_slice(), [decision] if matches!(
        &decision.verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::HostApprovalRequired)
    )));
    assert_eq!(calls.load(Ordering::Acquire), 0);
    store::approve_agent_egress_hosts(&store, REPOSITORY_ID, FILE_DIGEST).expect("approve");
    gateway
        .switch_policy(&session, REPOSITORY_ID, &policy(&[], &hosts), true)
        .expect("approved policy");
    let approved = gateway
        .request(session.clone(), nonce, EGRESS_REVISION, package_request(&capability))
        .await
        .expect("approved decision");
    assert!(matches!(approved.decisions.as_slice(), [decision] if matches!(
        &decision.verdict,
        GatewayEgressVerdict::Allowed { status: Some(TEST_EGRESS_OK_STATUS), .. }
    )));
    assert_eq!(approved.response.expect("approved response").status, 200);
    assert_eq!(calls.load(Ordering::Acquire), 2);
    let changed = RepositoryNetworkPolicy {
        approval_digest: CHANGED_FILE_DIGEST.to_owned(),
        ..policy(&[], &hosts)
    };
    gateway.switch_policy(&session, REPOSITORY_ID, &changed, true).expect("changed policy");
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
        .switch_policy(&session, REPOSITORY_ID, &policy(&[], &[PACKAGE_WILDCARD.to_owned()]), true)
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
    store::approve_agent_egress_hosts(&store, REPOSITORY_ID, FILE_DIGEST).expect("approve");
    for credentials_enabled in [false, true] {
        gateway
            .switch_policy(
                &session,
                REPOSITORY_ID,
                &policy(&setup_hosts, &agent_hosts),
                credentials_enabled,
            )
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
        .switch_policy(
            &session,
            REPOSITORY_ID,
            &RepositoryNetworkPolicy {
                approval_digest: CHANGED_FILE_DIGEST.to_owned(),
                ..policy(&[], &agent_hosts)
            },
            true,
        )
        .expect("changed file policy");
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

const EGRESS_REVISION: u64 = 1;
const FILE_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHANGED_FILE_DIGEST: &str =
    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn policy(setup_hosts: &[String], agent_hosts: &[String]) -> RepositoryNetworkPolicy {
    RepositoryNetworkPolicy {
        setup_hosts: setup_hosts.to_vec(),
        agent_hosts: agent_hosts.to_vec(),
        approval_digest: FILE_DIGEST.to_owned(),
    }
}
const SESSION_THREE: &str = "33333333333333333333333333333333";
const ACCOUNT_ID: &str = "11111111-1111-1111-1111-111111111111";
const OTHER_ACCOUNT_ID: &str = "22222222-2222-2222-2222-222222222222";
const MODEL_URL: &str = "https://api.anthropic.com/v1/messages";
const TEST_HANDLE: &str = "keychain:egress-test";

fn account(id: &str) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).expect("account id"),
        tool: AccountToolKind::ClaudeCode,
        label: id.to_owned(),
        credential: AccountCredentialReference::ApiKey { handle: TEST_HANDLE.to_owned() },
        enabled: true,
        concurrency_cap: 1,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    }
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
        gateway.switch_policy(
            &session,
            REPOSITORY_ID,
            &policy(&[], &["api.github.com".to_owned()]),
            true
        ),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable })
    ));
    gateway
        .switch_policy(&session, REPOSITORY_ID, &policy(&[], &[]), false)
        .expect("deny all policy");
}

#[test]
fn gateway_rejects_invalid_phase_hosts_and_unknown_sessions() {
    let gateway = ProviderSessionGateway::new();
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let nonce = [7_u8; NONCE_BYTES];
    gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("launch");
    assert!(matches!(
        gateway.switch_policy(
            &session,
            REPOSITORY_ID,
            &policy(&[], &["127.0.0.1".to_owned()]),
            true
        ),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable })
    ));
    assert!(matches!(
        gateway.switch_policy(
            &MicroVmSessionId::try_from(SESSION_TWO.to_owned()).expect("unknown session"),
            REPOSITORY_ID,
            &policy(&[], &[]),
            true,
        ),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable })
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
