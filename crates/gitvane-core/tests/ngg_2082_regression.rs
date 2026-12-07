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
use shared_types::microvm::EgressDenyReason;
use shared_types::{AgentNetworkPolicy, AppSettings};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use store::AccountRegistryMutation;

const SESSION: &str = "20822082208220822082208220822082";
const REPOSITORY_ID: &str = "ngg-2082-regression";
const NONCE: [u8; 32] = [7; 32];
const EGRESS_REVISION: u64 = 1;
const ACCOUNT_ID: &str = "a02e7451-7128-43c0-b039-a1722b58aca3";
const CODEX_MODEL: &str = "gpt-5.4";
const INSTRUCTIONS: &str = "Review the changes";
const PUBLIC_ADDRESS: &str = "8.8.8.8";
const OPENAI_BASE_URL_PREFIX: &str = "openai_base_url=\"";
const GUEST_PROXY_ORIGIN: &str = "https://127.0.0.1:43176/";
const GUEST_PROXY_ROUTES: &[(&str, &str)] =
    &[("anthropic", "api.anthropic.com"), ("openai", "api.openai.com"), ("chatgpt", "chatgpt.com")];
const MODELS_PATH: &str = "/models?client_version=0.157.0";
const RESPONSES_PATH: &str = "/responses";
const CHATGPT_ACCOUNT_HEADER: &str = "chatgpt-account-id";
const CONTENT_ENCODING_HEADER: &str = "content-encoding";
const ZSTD_CONTENT_ENCODING: &str = "zstd";
const ZSTD_BODY: &[u8] = &[0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x02, 0x11, 0x00, 0x00, 0x7b, 0x7d];
const UNAPPROVED_HOST: &str = "unapproved.example.org";
const UNAPPROVED_URL: &str = "https://unapproved.example.org/";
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

struct RecordedRequest {
    url: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

#[derive(Default)]
struct RecordingTransport(Mutex<Vec<RecordedRequest>>);

impl HttpTransport for RecordingTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        request: &'a EgressRequest,
        body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        self.0.lock().expect("transport calls").push(RecordedRequest {
            url: request.url.clone(),
            headers: request.headers.clone(),
            body: body.to_vec(),
        });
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
    gateway.switch_policy(&session, REPOSITORY_ID, &[], &[], true).expect("agent phase policy");
    let upstream = guest_proxy_upstream(&guest_model_base_url());
    let headers = vec![
        ("authorization".to_owned(), GUEST_BEARER.to_owned()),
        (CHATGPT_ACCOUNT_HEADER.to_owned(), GUEST_CHATGPT_ACCOUNT.to_owned()),
    ];
    let model_headers = headers.clone();
    let mut compressed_headers = headers.clone();
    compressed_headers.push((CONTENT_ENCODING_HEADER.to_owned(), ZSTD_CONTENT_ENCODING.to_owned()));
    let requests = [
        (format!("{upstream}{MODELS_PATH}"), GatewayEgressMethod::Get, Vec::new(), headers),
        (
            format!("{upstream}{RESPONSES_PATH}"),
            GatewayEgressMethod::Post,
            ZSTD_BODY.to_vec(),
            compressed_headers,
        ),
    ];
    assert_eq!(requests.len(), 2);
    for (url, method, body, headers) in requests {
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
                    headers,
                },
            )
            .await
            .expect("egress outcome");
        assert_eq!(outcome.decisions.len(), 1);
        assert!(matches!(outcome.decisions[0].verdict, GatewayEgressVerdict::Allowed { .. }));
        assert_eq!(outcome.response.expect("upstream response").status, UPSTREAM_OK);
    }
    gateway
        .switch_policy(&session, REPOSITORY_ID, &[], &[UNAPPROVED_HOST.to_owned()], true)
        .expect("unapproved agent hosts");
    let model = gateway
        .request(
            session.clone(),
            NONCE,
            EGRESS_REVISION,
            GatewayEgressRequest {
                capability: capability.clone(),
                url: format!("{upstream}{MODELS_PATH}"),
                method: GatewayEgressMethod::Get,
                account_id: ACCOUNT_ID.to_owned(),
                body: Vec::new(),
                headers: model_headers.clone(),
            },
        )
        .await
        .expect("model decision with unapproved agent host");
    assert!(
        matches!(model.decisions.as_slice(), [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Allowed { .. }))
    );
    assert_eq!(model.response.expect("model response").status, UPSTREAM_OK);
    let agent_host = gateway
        .request(
            session.clone(),
            NONCE,
            EGRESS_REVISION,
            GatewayEgressRequest {
                capability: capability.clone(),
                url: UNAPPROVED_URL.to_owned(),
                method: GatewayEgressMethod::Get,
                account_id: ACCOUNT_ID.to_owned(),
                body: Vec::new(),
                headers: Vec::new(),
            },
        )
        .await
        .expect("agent host decision");
    assert!(
        matches!(agent_host.decisions.as_slice(), [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Denied(EgressDenyReason::HostApprovalRequired)))
    );
    let admitted_call_count = {
        let calls = transport.0.lock().expect("transport calls");
        let admitted_call_count = calls.len();
        assert_eq!(admitted_call_count, 3);
        assert!(calls.iter().all(|request| request.url.starts_with(CHATGPT_CODEX_UPSTREAM)));
        assert_eq!(calls[1].body.as_slice(), ZSTD_BODY);
        assert!(
            calls[1]
                .headers
                .contains(&(CONTENT_ENCODING_HEADER.to_owned(), ZSTD_CONTENT_ENCODING.to_owned()))
        );
        admitted_call_count
    };

    let mut settings = AppSettings::default();
    settings.sandboxing.network_policy = AgentNetworkPolicy::Off;
    store::put_app_settings(&store, &settings).expect("network off");
    let model_request = || GatewayEgressRequest {
        capability: capability.clone(),
        url: format!("{upstream}{MODELS_PATH}"),
        method: GatewayEgressMethod::Get,
        account_id: ACCOUNT_ID.to_owned(),
        body: Vec::new(),
        headers: model_headers.clone(),
    };
    let before_switch = gateway
        .request(session.clone(), NONCE, EGRESS_REVISION, model_request())
        .await
        .expect("off decision before switch");
    assert!(
        matches!(before_switch.decisions.as_slice(), [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)))
    );
    assert!(before_switch.response.is_err());
    gateway.switch_policy(&session, REPOSITORY_ID, &[], &[], true).expect("off agent policy");
    let after_switch = gateway
        .request(session.clone(), NONCE, EGRESS_REVISION, model_request())
        .await
        .expect("off decision after switch");
    assert!(
        matches!(after_switch.decisions.as_slice(), [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)))
    );
    assert!(after_switch.response.is_err());
    assert_eq!(transport.0.lock().expect("transport calls").len(), admitted_call_count);

    settings.sandboxing.network_policy = AgentNetworkPolicy::Allowlist;
    store::put_app_settings(&store, &settings).expect("network allowlist");
    let before_restore = gateway
        .request(session.clone(), NONCE, EGRESS_REVISION, model_request())
        .await
        .expect("policy decision before restore");
    assert!(
        matches!(before_restore.decisions.as_slice(), [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)))
    );
    assert!(before_restore.response.is_err());
    gateway.switch_policy(&session, REPOSITORY_ID, &[], &[], true).expect("restored agent policy");
    let restored = gateway
        .request(session, NONCE, EGRESS_REVISION, model_request())
        .await
        .expect("restored model decision");
    assert!(
        matches!(restored.decisions.as_slice(), [decision] if matches!(&decision.verdict, GatewayEgressVerdict::Allowed { .. }))
    );
    assert_eq!(restored.response.expect("restored model response").status, UPSTREAM_OK);
    assert_eq!(transport.0.lock().expect("transport calls").len(), admitted_call_count + 1);
}
