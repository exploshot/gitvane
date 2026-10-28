use agents::microvm::session::{
    GatewayEgressMethod, GatewayEgressRequest, GatewayEgressVerdict, SessionGateway,
};
use agents::{AgentCliDriver, AgentLaunchRequest, CodexDriver};
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use providers::egress::{
    EgressBody, EgressRequest, HttpFuture, HttpResponse, HttpTransport, PinnedDestination, Resolver,
};
use shared_errors::MicroVmSessionId;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use shared_types::agent_tooling::ModelField;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use store::AccountRegistryMutation;

const SESSION: &str = "20822082208220822082208220822082";
const NONCE: [u8; 32] = [7; 32];
const EGRESS_REVISION: u64 = 1;
const ACCOUNT_ID: &str = "a02e7451-7128-43c0-b039-a1722b58aca3";
const CODEX_MODEL: &str = "gpt-5.4";
const INSTRUCTIONS: &str = "Review the changes";
const PUBLIC_ADDRESS: &str = "8.8.8.8";
const OPENAI_BASE_URL_PREFIX: &str = "openai_base_url=\"";
const GUEST_PROXY_ORIGIN: &str = "http://127.0.0.1:43175/";
const GUEST_PROXY_ROUTES: &[(&str, &str)] =
    &[("anthropic", "api.anthropic.com"), ("openai", "api.openai.com"), ("chatgpt", "chatgpt.com")];
const MODELS_PATH: &str = "/models?client_version=0.157.0";
const RESPONSES_PATH: &str = "/responses";
const CHATGPT_ACCOUNT_HEADER: &str = "chatgpt-account-id";
const GUEST_BEARER: &str = "Bearer guest-subscription-token";
const GUEST_CHATGPT_ACCOUNT: &str = "acct-subscription";
const UPSTREAM_OK: u16 = 200;
const CHATGPT_CODEX_UPSTREAM: &str = "https://chatgpt.com/backend-api/codex/";
const CODEX_HOME_KEY: &str = "CODEX_HOME";
const CODEX_GUEST_HOME: &str = "/run/gitvane/codex";
const EGRESS_ACCOUNT_KEY: &str = "GITVANE_EGRESS_ACCOUNT_ID";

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

fn guest_model_base_url() -> String {
    let model = ModelField::new(CODEX_MODEL.to_owned()).expect("model");
    let input =
        AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned()).expect("text"), vec![])
            .expect("input");
    let request = AgentLaunchRequest::new(
        input,
        vec![model.clone()],
        vec![
            (CODEX_HOME_KEY.to_owned(), CODEX_GUEST_HOME.to_owned()),
            (EGRESS_ACCOUNT_KEY.to_owned(), ACCOUNT_ID.to_owned()),
        ],
    )
    .expect("launch request");
    let command = CodexDriver::new(model, None).guest_launch(&request).expect("guest command");
    let configured: Vec<&String> = command
        .arguments
        .iter()
        .filter(|argument| argument.starts_with(OPENAI_BASE_URL_PREFIX))
        .collect();
    assert_eq!(configured.len(), 1);
    configured[0]
        .strip_prefix(OPENAI_BASE_URL_PREFIX)
        .and_then(|value| value.strip_suffix('"'))
        .expect("quoted base URL")
        .to_owned()
}

fn guest_proxy_upstream(base_url: &str) -> String {
    let route = base_url.strip_prefix(GUEST_PROXY_ORIGIN).expect("guest proxy origin");
    let parts: Vec<&str> = route.splitn(3, '/').collect();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[1], ACCOUNT_ID);
    let host = GUEST_PROXY_ROUTES
        .iter()
        .find(|(name, _)| *name == parts[0])
        .map(|(_, host)| *host)
        .expect("guest proxy route");
    format!("https://{host}/{}", parts[2])
}

#[tokio::test]
async fn subscription_codex_model_requests_are_admitted_by_the_session_gateway() {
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
    let upstream = guest_proxy_upstream(&guest_model_base_url());
    let headers = vec![
        ("authorization".to_owned(), GUEST_BEARER.to_owned()),
        (CHATGPT_ACCOUNT_HEADER.to_owned(), GUEST_CHATGPT_ACCOUNT.to_owned()),
    ];
    let requests = [
        (format!("{upstream}{MODELS_PATH}"), GatewayEgressMethod::Get, Vec::new()),
        (format!("{upstream}{RESPONSES_PATH}"), GatewayEgressMethod::Post, b"{}".to_vec()),
    ];
    assert_eq!(requests.len(), 2);
    for (url, method, body) in requests {
        let outcome = gateway
            .request(
                session.clone(),
                NONCE,
                EGRESS_REVISION,
                GatewayEgressRequest {
                    capability: capability.clone(),
                    url,
                    method,
                    account_id: ACCOUNT_ID.to_owned(),
                    body,
                    headers: headers.clone(),
                },
            )
            .await
            .expect("egress outcome");
        assert_eq!(outcome.decisions.len(), 1);
        assert!(matches!(outcome.decisions[0].verdict, GatewayEgressVerdict::Allowed));
        assert_eq!(outcome.response.expect("upstream response").status, UPSTREAM_OK);
    }
    let calls = transport.0.lock().expect("transport calls");
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|url| url.starts_with(CHATGPT_CODEX_UPSTREAM)));
}
