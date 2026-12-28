use agents::microvm::session::{
    GatewayEgressMethod, GatewayEgressRequest, GatewayEgressVerdict, SelectedCliProfile,
    SessionGateway,
};
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use providers::egress::{
    EgressBody, EgressRequest, HttpFuture, HttpResponse, HttpTransport, PinnedDestination, Resolver,
};
use shared_errors::MicroVmSessionId;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::microvm::EgressDenyReason;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use store::AccountRegistryMutation;
use workspace_runtime::agent_run_credential::InjectedCredentials;

const SESSION: &str = "20852085208520852085208520852085";
const REPOSITORY_ID: &str = "proj-2085-regression";
const NONCE: [u8; 32] = [9; 32];
const EGRESS_REVISION: u64 = 1;
const ACCOUNT_ID: &str = "b13f8562-8239-44d1-8140-b2833c69bdb4";
const PUBLIC_ADDRESS: &str = "8.8.8.8";
const CODEX_RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
const AGENT_HOST: &str = "agent-egress.example.org";
const AGENT_URL: &str = "https://agent-egress.example.org/gitvane";
const OUTSIDE_URL: &str = "https://outside.example.org/";
const AUTHORIZATION_HEADER: &str = "authorization";
const CHATGPT_ACCOUNT_HEADER: &str = "chatgpt-account-id";
const GUEST_BEARER: &str = "Bearer guest-subscription-token";
const GUEST_CHATGPT_ACCOUNT: &str = "acct-subscription";
const GUEST_PROFILE: &str = r#"{"tokens":{"access_token":"guest-subscription-token"}}"#;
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
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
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
        headers: Vec::new(),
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
    let selected = AccountId::try_from(ACCOUNT_ID.to_owned()).expect("selected account");
    let injected = InjectedCredentials::default();
    let run_id = AgentRunId::generate().expect("run id");
    let profile = SelectedCliProfile::new("codex".to_owned(), GUEST_PROFILE.as_bytes().to_vec())
        .expect("profile");
    injected
        .insert_if_absent(run_id, profile, AccountToolKind::Codex, selected.clone())
        .expect("injected run");
    let gateway = ProviderSessionGateway::configured_with_components(
        Arc::clone(&store),
        Arc::new(PublicResolver),
        transport.clone(),
    )
    .with_injected_credentials(injected);
    let session = MicroVmSessionId::try_from(SESSION.to_owned()).expect("session");
    let capability =
        gateway.issue(&session, &NONCE, EGRESS_REVISION, Some(&selected)).expect("capability");
    gateway.bind_run(&session, run_id).expect("bound run");
    let agent_hosts = vec![AGENT_HOST.to_owned()];
    let before_switch = gateway
        .request(
            session.clone(),
            NONCE,
            EGRESS_REVISION,
            request(&capability, AGENT_URL, GatewayEgressMethod::Get),
        )
        .await
        .expect("initial agent host decision");
    assert!(matches!(
        before_switch.decisions.as_slice(),
        [decision] if matches!(
            &decision.verdict,
            GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)
        )
    ));
    assert!(before_switch.response.is_err());
    let digest = workspace_runtime::agent_environment::agent_host_set_digest(&[], &agent_hosts)
        .expect("digest");
    store::approve_agent_egress_hosts(&store, REPOSITORY_ID, &digest).expect("approve");
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &agent_hosts, true)
        .expect("agent phase policy");

    let mut model_request = request(&capability, CODEX_RESPONSES_URL, GatewayEgressMethod::Post);
    model_request.headers = vec![
        (AUTHORIZATION_HEADER.to_owned(), GUEST_BEARER.to_owned()),
        (CHATGPT_ACCOUNT_HEADER.to_owned(), GUEST_CHATGPT_ACCOUNT.to_owned()),
    ];
    let model = gateway
        .request(session.clone(), NONCE, EGRESS_REVISION, model_request)
        .await
        .expect("model decision");
    assert!(matches!(
        model.decisions.as_slice(),
        [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Allowed { .. })
    ));
    assert_eq!(model.response.expect("model response").status, UPSTREAM_OK);

    let agent = gateway
        .request(
            session.clone(),
            NONCE,
            EGRESS_REVISION,
            request(&capability, AGENT_URL, GatewayEgressMethod::Get),
        )
        .await
        .expect("agent decision");
    assert!(matches!(
        agent.decisions.as_slice(),
        [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Allowed { .. })
    ));
    assert_eq!(agent.response.expect("agent response").status, UPSTREAM_OK);
    let calls = transport.0.lock().expect("transport calls").clone();
    assert_eq!(calls, vec![CODEX_RESPONSES_URL.to_owned(), AGENT_URL.to_owned()]);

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
    assert_eq!(transport.0.lock().expect("transport calls").as_slice(), calls.as_slice());
}
