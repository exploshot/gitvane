use agents::microvm::session::{
    GatewayEgressMethod, GatewayEgressRequest, GatewayEgressVerdict, SessionGateway,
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
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use store::AccountRegistryMutation;

const SESSION: &str = "20852085208520852085208520852085";
const REPOSITORY_ID: &str = "ngg-2085-regression";
const NONCE: [u8; 32] = [9; 32];
const EGRESS_REVISION: u64 = 1;
const ACCOUNT_ID: &str = "b13f8562-8239-44d1-8140-b2833c69bdb4";
const PUBLIC_ADDRESS: &str = "8.8.8.8";
const CODEX_RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
const CODEX_UPSTREAM_PREFIX: &str = "https://chatgpt.com/backend-api/codex/";
const AGENT_HOST: &str = "registry.npmjs.org";
const AGENT_URL: &str = "https://registry.npmjs.org/gitvane";
const OUTSIDE_URL: &str = "https://outside.example.org/";
const GUEST_BEARER: &str = "Bearer guest-subscription-token";
const GUEST_CHATGPT_ACCOUNT: &str = "acct-subscription";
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
struct RecordingTransport(Mutex<Vec<String>>);

impl HttpTransport for RecordingTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        request: &'a EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        self.0.lock().expect("transport calls").push(request.url.clone());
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

fn request(capability: &[u8], url: &str, method: GatewayEgressMethod) -> GatewayEgressRequest {
    GatewayEgressRequest {
        capability: capability.to_vec(),
        url: url.to_owned(),
        method,
        account_id: ACCOUNT_ID.to_owned(),
        body: Vec::new(),
        headers: vec![
            ("authorization".to_owned(), GUEST_BEARER.to_owned()),
            ("chatgpt-account-id".to_owned(), GUEST_CHATGPT_ACCOUNT.to_owned()),
        ],
    }
}

#[tokio::test]
async fn model_host_survives_a_non_empty_repository_agent_host_list() {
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
    let agent_hosts = vec![AGENT_HOST.to_owned()];
    assert_eq!(agent_hosts.len(), 1);
    let digest = workspace_runtime::agent_environment::agent_host_set_digest(&[], &agent_hosts)
        .expect("digest");
    store::approve_agent_egress_hosts(&store, REPOSITORY_ID, &digest).expect("approve");
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &agent_hosts, true)
        .expect("agent phase policy");

    let allowed_urls =
        [(CODEX_RESPONSES_URL, GatewayEgressMethod::Post), (AGENT_URL, GatewayEgressMethod::Get)];
    assert_eq!(allowed_urls.len(), 2);
    for (url, method) in allowed_urls {
        let outcome = gateway
            .request(session.clone(), NONCE, EGRESS_REVISION, request(&capability, url, method))
            .await
            .expect("allowed decision");
        assert!(matches!(
            outcome.decisions.as_slice(),
            [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Allowed)
        ));
        assert_eq!(outcome.response.expect("upstream response").status, UPSTREAM_OK);
    }
    let calls = transport.0.lock().expect("transport calls").clone();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].starts_with(CODEX_UPSTREAM_PREFIX));
    assert_eq!(calls[1], AGENT_URL);

    let outside = gateway
        .request(
            session,
            NONCE,
            EGRESS_REVISION,
            request(&capability, OUTSIDE_URL, GatewayEgressMethod::Get),
        )
        .await
        .expect("outside decision");
    assert!(matches!(
        outside.decisions.as_slice(),
        [decision] if matches!(
            &decision.verdict,
            GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)
        )
    ));
    assert!(outside.response.is_err());
    assert_eq!(transport.0.lock().expect("transport calls").len(), calls.len());
}
