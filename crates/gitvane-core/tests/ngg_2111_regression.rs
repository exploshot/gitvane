use agents::microvm::session::{
    GatewayEgressMethod, GatewayEgressOutcome, GatewayEgressRequest, GatewayEgressVerdict,
    SessionGateway,
};
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use providers::egress::{
    EgressBody, EgressRequest, HttpFuture, HttpResponse, HttpTransport, PinnedDestination, Resolver,
};
use shared_errors::MicroVmSessionId;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::microvm::EgressDenyReason;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use store::AccountRegistryMutation;

const SESSION: &str = "21112111211121112111211121112111";
const REPOSITORY_ID: &str = "ngg-2111-regression";
const NONCE: [u8; 32] = [11; 32];
const EGRESS_REVISION: u64 = 1;
const ACCOUNT_ID: &str = "4f1d2c3b-2111-4a5b-8c6d-7e8f90a1b2c3";
const PUBLIC_ADDRESS: &str = "8.8.8.8";
const AGENT_HOST: &str = "agent-egress.example.org";
const AGENT_URL: &str = "https://agent-egress.example.org/gitvane";
const MIRROR_PATTERN: &str = "*.mirror.example.org";
const MIRROR_URL: &str = "https://cdn.mirror.example.org/gitvane";
const OUTSIDE_URL: &str = "https://outside.example.org/";
const PROVIDER_ACCOUNT_ID: &str = "2111";
const PROVIDER_API_HOST: &str = "api.github.com";
const PROVIDER_API_ORIGIN: &str = "https://api.github.com:443";
const PROVIDER_WEB_ORIGIN: &str = "https://github.com:443";
const PROVIDER_REQUEST_URL: &str = "https://api.github.com/repos";
const UPSTREAM_OK: u16 = 200;

#[derive(Clone)]
struct PublicResolver;

impl Resolver for PublicResolver {
    fn resolve(&self, _host: &str) -> shared_errors::Result<Vec<IpAddr>> {
        Ok(vec![PUBLIC_ADDRESS.parse().expect("public address")])
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

#[derive(Default)]
struct RecordingTransport(Mutex<Vec<(String, bool)>>);

impl RecordingTransport {
    fn calls(&self) -> Vec<(String, bool)> {
        self.0.lock().expect("transport calls").clone()
    }
}

impl HttpTransport for RecordingTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        request: &'a EgressRequest,
        _body: &'a [u8],
        authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        self.0
            .lock()
            .expect("transport calls")
            .push((request.url.clone(), authorization.is_some()));
        Box::pin(async {
            Ok(HttpResponse {
                status: UPSTREAM_OK,
                location: None,
                body: EgressBody::Complete(Vec::new()),
            })
        })
    }
}

fn subscription_account() -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(ACCOUNT_ID.to_owned()).expect("account id"),
        tool: AccountToolKind::Codex,
        label: ACCOUNT_ID.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: 1,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    }
}

fn provider_profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|{PROVIDER_API_ORIGIN}|{PROVIDER_ACCOUNT_ID}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: PROVIDER_ACCOUNT_ID.to_owned(),
            login: "reviewer".to_owned(),
            api_origin: PROVIDER_API_ORIGIN.to_owned(),
            web_origin: PROVIDER_WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

fn request(capability: &[u8], url: &str, account_id: &str) -> GatewayEgressRequest {
    GatewayEgressRequest {
        capability: capability.to_vec(),
        url: url.to_owned(),
        method: GatewayEgressMethod::Get,
        account_id: account_id.to_owned(),
        body: Vec::new(),
        headers: Vec::new(),
    }
}

async fn send(
    gateway: &ProviderSessionGateway,
    session: &MicroVmSessionId,
    capability: &[u8],
    url: &str,
    account_id: &str,
) -> GatewayEgressOutcome {
    gateway
        .request(session.clone(), NONCE, EGRESS_REVISION, request(capability, url, account_id))
        .await
        .expect("egress outcome")
}

fn assert_denied(outcome: GatewayEgressOutcome, reason: EgressDenyReason) {
    assert!(matches!(
        outcome.decisions.as_slice(),
        [decision] if matches!(
            &decision.verdict,
            GatewayEgressVerdict::Denied(actual) if *actual == reason
        )
    ));
    assert!(outcome.response.is_err());
}

fn assert_allowed(outcome: GatewayEgressOutcome) {
    assert!(matches!(
        outcome.decisions.as_slice(),
        [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Allowed { .. })
    ));
    assert_eq!(outcome.response.expect("upstream response").status, UPSTREAM_OK);
}

#[tokio::test]
async fn approved_repository_hosts_reach_transport_without_model_credentials() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(subscription_account()),
        )
        .expect("registered account");
    let transport = Arc::new(RecordingTransport::default());
    let gateway = ProviderSessionGateway::configured_with_components(
        Arc::clone(&store),
        Arc::new(PublicResolver),
        transport.clone(),
    );
    let session = MicroVmSessionId::try_from(SESSION.to_owned()).expect("session");
    let selected = AccountId::try_from(ACCOUNT_ID.to_owned()).expect("selected account");
    let capability =
        gateway.issue(&session, &NONCE, EGRESS_REVISION, Some(&selected)).expect("capability");
    let agent_hosts = vec![AGENT_HOST.to_owned(), MIRROR_PATTERN.to_owned()];
    let approved_urls = [AGENT_URL, MIRROR_URL];

    for url in approved_urls {
        let before_switch = send(&gateway, &session, &capability, url, ACCOUNT_ID).await;
        assert_denied(before_switch, EgressDenyReason::HostNotAllowed);
    }
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &agent_hosts, true)
        .expect("unapproved agent policy");
    for url in approved_urls {
        let unapproved = send(&gateway, &session, &capability, url, ACCOUNT_ID).await;
        assert_denied(unapproved, EgressDenyReason::HostApprovalRequired);
    }
    assert!(transport.calls().is_empty());

    let digest = workspace_runtime::agent_environment::agent_host_set_digest(&[], &agent_hosts)
        .expect("digest");
    store::approve_agent_egress_hosts(&store, REPOSITORY_ID, &digest).expect("approve");
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &agent_hosts, true)
        .expect("approved agent policy");
    for url in approved_urls {
        assert_allowed(send(&gateway, &session, &capability, url, ACCOUNT_ID).await);
    }
    let outside = send(&gateway, &session, &capability, OUTSIDE_URL, ACCOUNT_ID).await;
    assert_denied(outside, EgressDenyReason::HostNotAllowed);

    let calls = transport.calls();
    let expected: Vec<(String, bool)> =
        approved_urls.iter().map(|url| ((*url).to_owned(), false)).collect();
    assert!(!calls.is_empty());
    assert_eq!(calls, expected);
}

#[tokio::test]
async fn approved_provider_api_host_reaches_transport_without_provider_credentials() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    store::put_provider_profile(&store, &provider_profile()).expect("connected profile");
    let transport = Arc::new(RecordingTransport::default());
    let gateway = ProviderSessionGateway::configured_with_components(
        Arc::clone(&store),
        Arc::new(PublicResolver),
        transport.clone(),
    );
    let session = MicroVmSessionId::try_from(SESSION.to_owned()).expect("session");
    let capability = gateway.issue(&session, &NONCE, EGRESS_REVISION, None).expect("capability");
    let agent_hosts = vec![PROVIDER_API_HOST.to_owned()];
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &agent_hosts, true)
        .expect("unapproved agent policy");
    let unapproved =
        send(&gateway, &session, &capability, PROVIDER_REQUEST_URL, PROVIDER_ACCOUNT_ID).await;
    assert_denied(unapproved, EgressDenyReason::HostApprovalRequired);
    assert!(transport.calls().is_empty());

    let digest = workspace_runtime::agent_environment::agent_host_set_digest(&[], &agent_hosts)
        .expect("digest");
    store::approve_agent_egress_hosts(&store, REPOSITORY_ID, &digest).expect("approve");
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &agent_hosts, true)
        .expect("approved agent policy");
    assert_allowed(
        send(&gateway, &session, &capability, PROVIDER_REQUEST_URL, PROVIDER_ACCOUNT_ID).await,
    );
    let outside = send(&gateway, &session, &capability, OUTSIDE_URL, PROVIDER_ACCOUNT_ID).await;
    assert_denied(outside, EgressDenyReason::HostNotAllowed);

    let calls = transport.calls();
    assert!(!calls.is_empty());
    assert_eq!(calls, vec![(PROVIDER_REQUEST_URL.to_owned(), false)]);
}
