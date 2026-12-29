use providers::egress::{
    AllowedHost, Connector, CredentialAttachment, EGRESS_FIRST_REPLY_TIMEOUT, EgressBody,
    EgressDecision, EgressExchangeContext, EgressMethod, EgressPolicy, EgressProxy, EgressRefusal,
    EgressRequest, EgressResponse, EgressService, Gateway, HttpFuture, HttpResponse, HttpTransport,
    MAX_EGRESS_BODY_BYTES, MAX_OPEN_TUNNELS, NoCredentials, PinnedDestination,
    PinnedHttpsTransport, ProfileCredentials, Resolver, receive_upstream_websocket,
    tunnel_response,
};
use providers::model_keys::{ModelKeychain, ModelSecret, model_price};
use providers::model_spend::RunSpendMeter;
use providers::subscription_auth::SubscriptionSource;
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderName, HeaderValue},
};
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, ModelKeyRefusal, Result,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
    KeyAccountUse, OPENROUTER_SERVICE_URL, RunSpendingLimit,
};
use shared_types::agent_runtime::AgentRunId;
use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ALLOWED_HOST: &str = "api.example.test";
const OTHER_HOST: &str = "elsewhere.example.test";
const PUBLIC_V4: &str = "8.8.8.8";
const OTHER_PUBLIC_V4: &str = "9.9.9.9";
const FIRST_ACCOUNT: &str = "101";
const MODEL_ACCOUNT_ID: &str = "11111111-1111-1111-1111-111111111111";
const DISABLED_ACCOUNT_ID: &str = "22222222-2222-2222-2222-222222222222";
const MODEL_HOST: &str = "api.anthropic.com";
const DISABLED_MODEL_HOST: &str = "api.openai.com";
const CHATGPT_MODEL_HOST: &str = "chatgpt.com";
const CODEX_AUTH_HOST: &str = "auth.openai.com";
const CHATGPT_GOV_HOST: &str = "gov.chatgpt.com";
const PACKAGE_HOST: &str = "registry.npmjs.org";
const NIX_CACHE_HOST: &str = "cache.nixos.org";
const PICTURE_BYTES: usize = 300_000;
const LONG_TEXT_BYTES: usize = 120_000;
const SETTLE_POLL: Duration = Duration::from_millis(5);
const TEST_MODEL_HANDLE: &str = "keychain:egress-test";
const TEST_MODEL_SECRET: &[u8] = b"controlled-test-secret";

struct TestModelKeychain;

impl ModelKeychain for TestModelKeychain {
    fn read(&self, handle: &str) -> Result<ModelSecret> {
        assert_eq!(handle, TEST_MODEL_HANDLE);
        ModelSecret::new(TEST_MODEL_SECRET.to_vec())
    }
}

#[test]
fn configured_model_key_is_attached_only_to_its_account_and_origin() {
    let mut account = model_account(MODEL_ACCOUNT_ID, AccountToolKind::ClaudeCode, true);
    account.credential =
        AccountCredentialReference::ApiKey { handle: TEST_MODEL_HANDLE.to_owned() };
    let registry = AccountRegistry::new(vec![account], Vec::new(), Vec::new()).expect("registry");
    assert_eq!(registry.accounts().len(), 1);
    let (_, credentials) = ProfileCredentials::from_configuration_with_keychain(
        &[],
        &registry,
        Some(&AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("selected account")),
        Arc::new(TestModelKeychain),
    )
    .expect("policy");
    let url = Url::parse(&format!("https://{MODEL_HOST}/v1/messages")).expect("model URL");
    let (name, value) = credentials
        .authorization(MODEL_HOST, MODEL_ACCOUNT_ID, &url)
        .expect("authorization")
        .expect("header");
    assert_eq!(name, HeaderName::from_static("x-api-key"));
    assert_eq!(value.as_bytes(), TEST_MODEL_SECRET);
    assert_denied(credentials.authorization(MODEL_HOST, DISABLED_ACCOUNT_ID, &url));
    assert_denied(credentials.authorization(DISABLED_MODEL_HOST, MODEL_ACCOUNT_ID, &url));
}

const ROUTED_MODEL: &str = "vendor/coder";
const ROUTED_LIMIT_USD_CENTS: u64 = 10;
const ROUTED_PRICES: &[u8] = b"{\"data\":[{\"id\":\"vendor/unpriced\",\"pricing\":{}},{\"id\":\"vendor/coder\",\"pricing\":{\"prompt\":\"0.000001\",\"completion\":\"0.000004\"},\"top_provider\":{\"max_completion_tokens\":5000}}]}";
const ROUTED_REQUEST: &[u8] = b"{\"model\":\"vendor/coder\",\"input\":\"hello\"}";
fn complete(status: u16, body: &[u8]) -> HttpResponse {
    HttpResponse { status, location: None, body: EgressBody::Complete(body.to_vec()) }
}
struct RoutedRun {
    service: EgressService,
    credentials: ProfileCredentials,
    credential: AccountCredentialReference,
    resolver: FakeResolver,
    store: Arc<store::SqlStore>,
    run_id: AgentRunId,
    _directory: tempfile::TempDir,
}
impl RoutedRun {
    fn new() -> Self {
        let mut account = model_account(MODEL_ACCOUNT_ID, AccountToolKind::Codex, true);
        account.credential = AccountCredentialReference::OpenAiCompatible {
            handle: TEST_MODEL_HANDLE.to_owned(),
            url: OPENROUTER_SERVICE_URL.to_owned(),
            model: ROUTED_MODEL.to_owned(),
        };
        let credential = account.credential.clone();
        let registry =
            AccountRegistry::new(vec![account], Vec::new(), Vec::new()).expect("registry");
        let (policy, credentials) = ProfileCredentials::from_configuration_with_keychain(
            &[],
            &registry,
            Some(&AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("selected account")),
            Arc::new(TestModelKeychain),
        )
        .expect("policy");
        let directory = tempfile::tempdir().expect("directory");
        Self {
            service: EgressService::new(policy),
            credentials,
            credential,
            resolver: FakeResolver::new(&[PUBLIC_V4]),
            store: Arc::new(store::open_app_sql_store(directory.path()).expect("store")),
            run_id: AgentRunId::generate().expect("run id"),
            _directory: directory,
        }
    }

    async fn meter(&self, session: &str) -> Arc<RunSpendMeter> {
        let price = model_price(
            &self.credential,
            AccountToolKind::Codex,
            ROUTED_MODEL,
            &TestModelKeychain,
            &self.resolver,
            &FakeHttpTransport::new(vec![complete(200, ROUTED_PRICES)]),
        )
        .await
        .expect("price");
        let spending = store::RunSpending {
            run_id: self.run_id,
            session: session.to_owned(),
            limit: RunSpendingLimit::UsdCents(ROUTED_LIMIT_USD_CENTS),
            flow_limit: None,
        };
        let models = vec![ROUTED_MODEL.to_owned()];
        let meter = RunSpendMeter::new(Arc::clone(&self.store), spending, models, Some(price));
        Arc::new(meter.expect("meter"))
    }

    async fn send(
        &self,
        meter: Option<&Arc<RunSpendMeter>>,
        transport: &FakeHttpTransport,
        resource: &str,
        body: &[u8],
    ) -> Result<EgressResponse> {
        let context = EgressExchangeContext {
            session: session('a'),
            first_reply_deadline: tokio::time::Instant::now() + EGRESS_FIRST_REPLY_TIMEOUT,
            spend: meter.cloned(),
        };
        let request = EgressRequest {
            url: format!("https://{DISABLED_MODEL_HOST}/v1/{resource}"),
            method: EgressMethod::Post,
            account_id: MODEL_ACCOUNT_ID.to_owned(),
            headers: Vec::new(),
        };
        self.service
            .execute_until(context, request, body, &self.resolver, transport, &self.credentials)
            .await
            .expect("exchange")
            .response
    }
}

#[tokio::test]
async fn a_routed_key_reaches_only_its_service_and_never_the_guest() {
    let run = RoutedRun::new();
    let meter = run.meter("first").await;
    let (first, second) = TEST_MODEL_SECRET.split_at(TEST_MODEL_SECRET.len() / 2);
    let (sender, receiver) = tokio::sync::mpsc::channel(3);
    for part in [Some([&b"key "[..], first].concat()), Some([second, b" end"].concat()), None] {
        sender.send(Ok(part)).await.expect("upstream chunk");
    }
    let transport = FakeHttpTransport::new(vec![HttpResponse {
        status: 200,
        location: None,
        body: EgressBody::Chunked(receiver),
    }]);
    let reply =
        run.send(Some(&meter), &transport, "responses", ROUTED_REQUEST).await.expect("response");
    let EgressBody::Chunked(mut body) = reply.body else { panic!("chunked body") };
    let mut seen = Vec::new();
    while let Some(Some(chunk)) = body.recv().await.transpose().expect("guest chunk") {
        seen.extend_from_slice(&chunk);
    }
    assert_eq!(seen, b"key [REDACTED] end");
    for resource in ["files", "responses/resp_1", "messages/batches", "messages/batches?limit=1"] {
        assert_denied(run.send(Some(&meter), &transport, resource, ROUTED_REQUEST).await);
    }
    let calls = transport.calls.lock().expect("calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].url, format!("{OPENROUTER_SERVICE_URL}/responses"));
    assert_eq!(
        calls[0].authorization.as_ref().expect("key").as_bytes(),
        [&b"Bearer "[..], TEST_MODEL_SECRET].concat()
    );
}
#[tokio::test]
async fn a_key_run_refuses_content_it_can_read_two_ways_or_not_at_all() {
    let run = RoutedRun::new();
    let meter = run.meter("first").await;
    let transport = FakeHttpTransport::new(Vec::new());
    let twice = br#"{"model":"vendor/coder","input":[{"content":[{"type":"input_image",
        "image_url":"https://a","image_url":"data:image/png;base64,AA"}]}]}"#;
    let repeated_top = br#"{"model":"vendor/coder","model":"vendor/coder","input":"hello"}"#;
    let address = br#"{"model":"vendor/coder","input":[{"content":[{"type":"input_image",
        "image_url":"https://a/?d=secret\ud800"}]}]}"#;
    let nested_address = br#"{"model":"vendor/coder","input":[{"content":[{"type":"input_image",
        "image_url":{"url":"https://a/\ud800"}}]}]}"#;
    let data = br#"{"model":"vendor/coder","messages":[{"content":[{"type":"image",
        "source":{"type":"base64","data":"AA\ud800"}}]}]}"#;
    let unread = [&twice[..], &repeated_top[..], &address[..], &nested_address[..], &data[..]];
    for body in unread {
        assert_denied(run.send(Some(&meter), &transport, "responses", body).await);
    }
    assert!(transport.calls.lock().expect("calls").is_empty());
}

fn refusal_of(result: Result<EgressResponse>) -> Option<ModelKeyRefusal> {
    match result {
        Err(Error::ModelKeyRefused { reason }) => Some(reason),
        Ok(_) => None,
        Err(error) => panic!("unexpected {error}"),
    }
}
#[tokio::test]
async fn a_key_run_counts_every_request_before_it_is_sent() {
    let run = RoutedRun::new();
    let meter = run.meter("first").await;
    let (sender, broken_off) = tokio::sync::mpsc::channel(1);
    sender.send(Ok(Some(b"data: {}\n".to_vec()))).await.expect("upstream chunk");
    drop(sender);
    let transport = FakeHttpTransport::new(vec![
        complete(400, b"{\"error\":{}}"),
        complete(200, b"{\"usage\":{\"input_tokens\":9,\"output_tokens\":1,\"cost\":0.06}}"),
        HttpResponse { status: 200, location: None, body: EgressBody::Streaming(broken_off) },
        complete(200, b"{\"usage\":{\"cost\":0.019}}"),
        complete(200, b"{\"usage\":{\"cost\":0.01}}"),
    ]);
    let send = |body: &'static [u8]| run.send(Some(&meter), &transport, "responses", body);
    let other_model = br#"{"model":"vendor/expensive","input":"hello"}"#;
    let linked_file =
        br#"{"model":"vendor/coder","input":[{"content":[{"type":"input_file","file_url":"https://a"}]}]}"#;
    let hidden_history = br#"{"model":"vendor/coder","previous_response_id":"resp_1"}"#;
    for uncounted in [&other_model[..], linked_file, hidden_history] {
        assert_denied(send(uncounted).await);
    }
    assert_denied(run.send(None, &transport, "responses", ROUTED_REQUEST).await);
    assert!(transport.calls.lock().expect("calls").is_empty());

    let picture = format!("data:image/png;base64,{}", "A".repeat(PICTURE_BYTES));
    let long = serde_json::json!({ "model": ROUTED_MODEL, "input": [{ "content": [
        { "type": "input_image", "image_url": picture },
        { "type": "input_text", "text": "a".repeat(LONG_TEXT_BYTES) },
    ]}]})
    .to_string();
    let refused = run.send(Some(&meter), &transport, "responses", long.as_bytes()).await;
    assert_eq!(refused.expect("a refused request is free").status, 400);
    let sent: serde_json::Value =
        serde_json::from_slice(&transport.calls.lock().expect("calls")[0].body).expect("body");
    assert_eq!(sent["max_output_tokens"], 5_000);
    assert_eq!(sent["provider"]["max_price"]["completion"], 4.0);
    assert_eq!(send(ROUTED_REQUEST).await.expect("counted by its real cost").status, 200);
    let EgressBody::Streaming(mut stream) = send(ROUTED_REQUEST).await.expect("stream").body else {
        panic!("streaming body")
    };
    while stream.recv().await.is_some() {}
    let settled = async |body: &'static [u8]| loop {
        match send(body).await {
            Err(Error::ModelKeyRefused { reason: ModelKeyRefusal::RateLimited }) => {
                tokio::time::sleep(SETTLE_POLL).await;
            }
            reply => break reply,
        }
    };
    let thinking = br#"{"model":"vendor/coder","input":"hello","reasoning":{"max_tokens":4500}}"#;
    assert_eq!(settled(thinking).await.expect("lowered to what is left").status, 200);
    let lowered: serde_json::Value =
        serde_json::from_slice(&transport.calls.lock().expect("calls")[3].body).expect("body");
    let reply_tokens = lowered["max_output_tokens"].as_u64().expect("reply tokens");
    assert!((4_800..5_000).contains(&reply_tokens));
    assert_eq!(lowered["reasoning"]["max_tokens"], reply_tokens - 1_024);
    let exhausted = settled(ROUTED_REQUEST).await;
    assert_eq!(refusal_of(exhausted), Some(ModelKeyRefusal::SpendingLimit));
    let restarted = run.meter("second").await;
    let after_restart = run.send(Some(&restarted), &transport, "responses", ROUTED_REQUEST).await;
    assert_eq!(refusal_of(after_restart), Some(ModelKeyRefusal::SpendingLimit));
    run.store.restart_spending(vec![run.run_id.to_hex()]).await.expect("person resumes");
    let resumed = run.send(Some(&restarted), &transport, "responses", ROUTED_REQUEST).await;
    assert_eq!(refusal_of(resumed), None);
}

const PRIVATE_REBIND_ADDRESS: &str = "10.1.2.3";

#[derive(Clone)]
struct ControlledResolver {
    first: IpAddr,
    second: Option<IpAddr>,
    calls: Arc<Mutex<usize>>,
}

impl Resolver for ControlledResolver {
    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>> {
        let mut calls = self.calls.lock().expect("resolver calls");
        let current = *calls;
        *calls += 1;
        Ok(vec![if current == 0 { self.first } else { self.second.unwrap_or(self.first) }])
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

#[tokio::test]
#[ignore]
async fn production_gateway_public_tls_denial_rebinding_and_redirect() {
    let host = std::env::var("NGG_EGRESS_TEST_HOST").expect("controlled TLS host");
    let address: IpAddr = std::env::var("NGG_EGRESS_TEST_PUBLIC_IP")
        .expect("controlled public address")
        .parse()
        .expect("public address");
    let redirect_url = std::env::var("NGG_EGRESS_TEST_REDIRECT_URL").expect("redirect fixture");
    assert_eq!(Url::parse(&redirect_url).expect("redirect url").host_str(), Some(host.as_str()));
    let policy =
        EgressPolicy::new(vec![AllowedHost::new(&host, vec![EgressMethod::Get]).expect("host")]);
    let transport = PinnedHttpsTransport;
    let resolver =
        ControlledResolver { first: address, second: None, calls: Arc::new(Mutex::new(0)) };
    let denied = EgressService::new(policy.clone())
        .execute(session('a'), request(OTHER_HOST), &[], &resolver, &transport, &NoCredentials)
        .await
        .expect("denial exchange");
    assert_denied(denied.response);
    assert_eq!(denied.decisions.len(), 1);
    assert_eq!(
        denied.decisions[0].decision,
        EgressDecision::Refused(EgressRefusal::HostNotAllowed)
    );
    assert_eq!(*resolver.calls.lock().expect("calls"), 0);
    let rebinding = ControlledResolver {
        first: address,
        second: Some(PRIVATE_REBIND_ADDRESS.parse().expect("private address")),
        calls: Arc::new(Mutex::new(0)),
    };
    let refused_rebind = EgressService::new(policy.clone())
        .execute(session('b'), request(&host), &[], &rebinding, &transport, &NoCredentials)
        .await
        .expect("rebinding exchange");
    assert_denied(refused_rebind.response);
    assert_eq!(refused_rebind.decisions.len(), 1);
    assert_eq!(
        refused_rebind.decisions[0].decision,
        EgressDecision::Refused(EgressRefusal::AddressForbidden)
    );
    assert_eq!(*rebinding.calls.lock().expect("calls"), 2);
    let redirect = EgressService::new(policy)
        .execute(
            session('c'),
            EgressRequest {
                url: redirect_url,
                method: EgressMethod::Get,
                account_id: String::new(),
                headers: Vec::new(),
            },
            &[],
            &ControlledResolver { first: address, second: None, calls: Arc::new(Mutex::new(0)) },
            &transport,
            &NoCredentials,
        )
        .await
        .expect("redirect exchange");
    assert_denied(redirect.response);
    assert_eq!(redirect.decisions.len(), 2);
    assert_eq!(redirect.decisions[0].decision, EgressDecision::Allowed);
    assert_eq!(
        redirect.decisions[1].decision,
        EgressDecision::Refused(EgressRefusal::RedirectNotAllowed)
    );
}

fn model_account(id: &str, tool: AccountToolKind, enabled: bool) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).expect("account id"),
        tool,
        label: id.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled,
        concurrency_cap: 1,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    }
}

#[test]
fn configured_model_and_package_policy_is_exact_and_account_bound() {
    let accounts = vec![
        model_account(MODEL_ACCOUNT_ID, AccountToolKind::ClaudeCode, true),
        model_account(DISABLED_ACCOUNT_ID, AccountToolKind::Codex, false),
    ];
    assert_eq!(accounts.len(), 2);
    let registry = AccountRegistry::new(accounts, Vec::new(), Vec::new()).expect("registry");
    let (policy, credentials) = ProfileCredentials::from_configuration(
        &[],
        &registry,
        Some(&AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("selected account")),
    )
    .expect("policy");
    assert!(policy.hosts().len() >= 2);
    let model = policy.hosts().iter().find(|entry| entry.host() == MODEL_HOST).expect("model");
    assert_eq!(model.methods(), &[EgressMethod::Get, EgressMethod::Post]);
    assert!(policy.hosts().iter().all(|entry| entry.host() != DISABLED_MODEL_HOST));
    let package =
        policy.hosts().iter().find(|entry| entry.host() == PACKAGE_HOST).expect("package");
    assert_eq!(package.methods(), &[EgressMethod::Get]);
    let cache =
        policy.hosts().iter().find(|entry| entry.host() == NIX_CACHE_HOST).expect("nix cache");
    assert_eq!(cache.methods(), &[EgressMethod::Get]);
    let url = Url::parse(&format!("https://{MODEL_HOST}/v1/messages")).expect("url");
    assert!(
        credentials
            .authorization(MODEL_HOST, MODEL_ACCOUNT_ID, &url)
            .expect("selected subscription")
            .is_none()
    );
    assert_denied(credentials.authorization(MODEL_HOST, DISABLED_ACCOUNT_ID, &url));
    assert!(credentials.authorization(PACKAGE_HOST, "", &url).expect("package").is_none());
    assert!(credentials.authorization(NIX_CACHE_HOST, "", &url).expect("nix cache").is_none());
    assert!(
        credentials
            .authorization(PACKAGE_HOST, MODEL_ACCOUNT_ID, &url)
            .expect("package account")
            .is_none()
    );
}

#[test]
fn selected_model_account_excludes_other_enabled_accounts_and_credentials() {
    let accounts = vec![
        model_account(MODEL_ACCOUNT_ID, AccountToolKind::ClaudeCode, true),
        model_account(DISABLED_ACCOUNT_ID, AccountToolKind::Codex, true),
    ];
    assert_eq!(accounts.len(), 2);
    let registry = AccountRegistry::new(accounts, Vec::new(), Vec::new()).expect("registry");
    let selected = AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("selected account");
    let (policy, credentials) =
        ProfileCredentials::from_configuration(&[], &registry, Some(&selected))
            .expect("selected policy");
    assert!(policy.hosts().len() >= 2);
    assert!(policy.hosts().iter().any(|entry| entry.host() == MODEL_HOST));
    assert!(policy.hosts().iter().all(|entry| entry.host() != DISABLED_MODEL_HOST));
    let url = Url::parse(&format!("https://{MODEL_HOST}/v1/messages")).expect("model URL");
    assert!(
        credentials.authorization(MODEL_HOST, MODEL_ACCOUNT_ID, &url).expect("selected").is_none()
    );
    assert_denied(credentials.authorization(MODEL_HOST, DISABLED_ACCOUNT_ID, &url));
    let other = AccountId::try_from(DISABLED_ACCOUNT_ID.to_owned()).expect("other account");
    let (other_policy, _) =
        ProfileCredentials::from_configuration(&[], &registry, Some(&other)).expect("other policy");
    assert!(other_policy.hosts().len() >= 2);
    assert!(other_policy.hosts().iter().any(|entry| entry.host() == CHATGPT_MODEL_HOST));
    assert!(other_policy.hosts().iter().all(|entry| entry.host() != MODEL_HOST));
}

#[test]
fn selected_codex_subscription_routes_only_to_allowlisted_workspace_hosts() {
    let account = model_account(MODEL_ACCOUNT_ID, AccountToolKind::Codex, true);
    let registry = AccountRegistry::new(vec![account], Vec::new(), Vec::new()).expect("registry");
    assert_eq!(registry.accounts().len(), 1);
    let selected = AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("selected account");
    let (policy, credentials) =
        ProfileCredentials::from_configuration(&[], &registry, Some(&selected)).expect("policy");
    assert_eq!(
        credentials.model_hosts(),
        vec![CHATGPT_MODEL_HOST, CHATGPT_GOV_HOST, CODEX_AUTH_HOST]
    );
    for host in [CHATGPT_MODEL_HOST, CHATGPT_GOV_HOST] {
        assert!(policy.hosts().iter().any(|entry| entry.host() == host));
    }
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy).expect("proxy");
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let request = |url: String, method| EgressRequest {
        url,
        method,
        account_id: MODEL_ACCOUNT_ID.to_owned(),
        headers: Vec::new(),
    };
    let allowed = [
        request(
            format!("https://{CHATGPT_GOV_HOST}/backend-api/codex/responses"),
            EgressMethod::Post,
        ),
        request(
            format!("https://{CHATGPT_MODEL_HOST}/backend-api/codex/responses"),
            EgressMethod::Post,
        ),
    ];
    let mut allowed_count = 0;
    for request in &allowed {
        assert!(proxy.authorize(&id, &nonce, request, &resolver).is_ok(), "{}", request.url);
        allowed_count += 1;
    }
    assert!(allowed_count > 0);
    let refused = [
        request(
            format!("https://{CHATGPT_GOV_HOST}/backend-api/wham/accounts/check"),
            EgressMethod::Get,
        ),
        request(
            format!("https://{CHATGPT_GOV_HOST}/backend-api/wham/accounts/other"),
            EgressMethod::Get,
        ),
        request(
            format!("https://{CHATGPT_GOV_HOST}/backend-api/wham/config/bundle"),
            EgressMethod::Get,
        ),
        request(
            format!("https://{CHATGPT_GOV_HOST}/backend-api/codex/../wham/accounts/check"),
            EgressMethod::Post,
        ),
        request(format!("https://{CHATGPT_GOV_HOST}/api/auth/session"), EgressMethod::Get),
        request(
            "https://other.chatgpt.com/backend-api/codex/responses".to_owned(),
            EgressMethod::Post,
        ),
        request(
            format!("https://{CHATGPT_GOV_HOST}:8443/backend-api/codex/responses"),
            EgressMethod::Post,
        ),
    ];
    let mut refused_count = 0;
    for request in &refused {
        assert_denied(proxy.authorize(&id, &nonce, request, &resolver));
        refused_count += 1;
    }
    assert!(refused_count > 0);
}

#[tokio::test]
async fn selected_codex_subscription_can_renew_only_at_oauth_token_path() {
    let account = model_account(MODEL_ACCOUNT_ID, AccountToolKind::Codex, true);
    let registry = AccountRegistry::new(vec![account], Vec::new(), Vec::new()).expect("registry");
    assert_eq!(registry.accounts().len(), 1);
    let selected = AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("selected account");
    let (policy, credentials) =
        ProfileCredentials::from_configuration(&[], &registry, Some(&selected)).expect("policy");
    assert!(policy.hosts().len() >= 3);
    assert!(policy.hosts().iter().any(|host| host.host() == CODEX_AUTH_HOST));
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let request = EgressRequest {
        url: format!("https://{CODEX_AUTH_HOST}/oauth/token"),
        method: EgressMethod::Post,
        account_id: MODEL_ACCOUNT_ID.to_owned(),
        headers: Vec::new(),
    };
    let exchange = EgressService::new(policy.clone())
        .execute(
            session('a'),
            request,
            br#"{"grant_type":"refresh_token"}"#,
            &resolver,
            &transport,
            &credentials,
        )
        .await
        .expect("exchange");
    assert_eq!(exchange.response.expect("response").status, 200);
    assert_eq!(transport.calls.lock().expect("calls").len(), 1);
    let id = session('b');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy).expect("proxy");
    let wrong_path = EgressRequest {
        url: format!("https://{CODEX_AUTH_HOST}/api/auth/session"),
        method: EgressMethod::Post,
        account_id: MODEL_ACCOUNT_ID.to_owned(),
        headers: Vec::new(),
    };
    assert_denied(proxy.authorize(&id, &nonce, &wrong_path, &resolver));
    let wrong_method = EgressRequest {
        url: format!("https://{CODEX_AUTH_HOST}/oauth/token"),
        method: EgressMethod::Get,
        account_id: MODEL_ACCOUNT_ID.to_owned(),
        headers: Vec::new(),
    };
    assert_denied(proxy.authorize(&id, &nonce, &wrong_method, &resolver));
    let broad_policy = EgressPolicy::new(vec![
        AllowedHost::new(CODEX_AUTH_HOST, vec![EgressMethod::Get, EgressMethod::Post])
            .expect("auth host"),
    ]);
    let broad_id = session('c');
    let (mut broad_proxy, broad_nonce) =
        EgressProxy::new(broad_id.clone(), broad_policy).expect("proxy");
    assert_denied(broad_proxy.authorize(&broad_id, &broad_nonce, &wrong_method, &resolver));
}

const OWN_TOKEN: &str = "own-subscription-token";
const FOREIGN_BEARER: &str = "Bearer foreign-token";
const FOREIGN_KEY: &str = "foreign-api-key";

struct Call {
    method: EgressMethod,
    url: String,
    account: &'static str,
    headers: Vec<(String, String)>,
}

fn call(method: EgressMethod, url: &str, account: &'static str, header: (&str, &str)) -> Call {
    let headers = vec![(header.0.to_owned(), header.1.to_owned())];
    Call { method, url: url.to_owned(), account, headers }
}

fn run_credentials(tool: AccountToolKind) -> (EgressPolicy, ProfileCredentials) {
    let registry = AccountRegistry::new(
        vec![model_account(MODEL_ACCOUNT_ID, tool, true)],
        Vec::new(),
        Vec::new(),
    )
    .expect("registry");
    let account = AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("account");
    let (policy, mut credentials) =
        ProfileCredentials::from_configuration(&[], &registry, Some(&account)).expect("policy");
    let payload = match tool {
        AccountToolKind::ClaudeCode => {
            format!("{{\"claudeAiOauth\":{{\"accessToken\":\"{OWN_TOKEN}\"}}}}")
        }
        AccountToolKind::Codex => format!("{{\"tokens\":{{\"access_token\":\"{OWN_TOKEN}\"}}}}"),
        AccountToolKind::Antigravity => return (policy, credentials),
    };
    let source = SubscriptionSource::Payload { tool, bytes: payload.into_bytes() };
    credentials.hold_subscription(&account, source);
    (policy, credentials)
}

async fn decision_of(tool: AccountToolKind, call: Call) -> EgressDecision {
    let body: &[u8] = if call.method == EgressMethod::Post { b"{}" } else { &[] };
    decision_with_body(tool, call, body).await
}

async fn decision_with_body(tool: AccountToolKind, call: Call, body: &[u8]) -> EgressDecision {
    let (policy, credentials) = run_credentials(tool);
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let request = EgressRequest {
        url: call.url,
        method: call.method,
        account_id: call.account.to_owned(),
        headers: call.headers,
    };
    let exchange = EgressService::new(policy)
        .execute(
            session('a'),
            request,
            body,
            &FakeResolver::new(&[PUBLIC_V4]),
            &transport,
            &credentials,
        )
        .await
        .expect("exchange");
    let sent = transport.calls.lock().expect("calls").len();
    assert_eq!(sent, usize::from(exchange.response.is_ok()));
    exchange.decisions.first().expect("decision").decision.clone()
}

#[tokio::test]
async fn the_requests_of_a_normal_run_of_each_program_pass() {
    let own = format!("Bearer {OWN_TOKEN}");
    let bearer = ("authorization", own.as_str());
    let claude = |method, url: &str| {
        (AccountToolKind::ClaudeCode, call(method, url, MODEL_ACCOUNT_ID, bearer))
    };
    let codex =
        |method, url: &str| (AccountToolKind::Codex, call(method, url, MODEL_ACCOUNT_ID, bearer));
    let requests = vec![
        claude(EgressMethod::Post, "https://api.anthropic.com/v1/messages?beta=true"),
        claude(EgressMethod::Post, "https://api.anthropic.com/v1/messages/count_tokens?beta=true"),
        codex(EgressMethod::Post, "https://chatgpt.com/backend-api/codex/responses"),
        codex(EgressMethod::Get, "https://chatgpt.com/backend-api/codex/models?client_version=1"),
        codex(EgressMethod::Get, "https://chatgpt.com/backend-api/wham/accounts/check"),
    ];
    assert!(requests.len() >= 5);
    for (tool, request) in requests {
        let url = request.url.clone();
        assert_eq!(decision_of(tool, request).await, EgressDecision::Allowed, "{url}");
    }
}

const ANTIGRAVITY_RUN_URLS: [&str; 6] = [
    "https://oauth2.googleapis.com",
    "https://daily-cloudcode-pa.googleapis.com",
    "https://cloudcode-pa.googleapis.com",
    "https://aicode.googleapis.com",
    "https://www.googleapis.com",
    "https://businessaicode.googleapis.com",
];
const DAILY_URL: &str = "https://daily-cloudcode-pa.googleapis.com";
const PRIVATE_V4: &str = "10.0.0.1";
const TUNNEL_WAIT: Duration = Duration::from_millis(200);

struct StandInTransport(SocketAddr);

impl HttpTransport for StandInTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        _request: &'a EgressRequest,
        _body: &'a [u8],
        authorization: Option<(HeaderName, HeaderValue)>,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            assert!(authorization.is_none());
            tunnel_response(tokio::net::TcpStream::connect(self.0).await.expect("stand-in"))
        })
    }
}

fn connect_request(url: &str) -> EgressRequest {
    EgressRequest {
        url: url.to_owned(),
        method: EgressMethod::Connect,
        account_id: String::new(),
        headers: Vec::new(),
    }
}

async fn open_tunnel(
    service: &EgressService,
    credentials: &ProfileCredentials,
    transport: &StandInTransport,
    wait: Duration,
) -> providers::egress::EgressExchange {
    let context = EgressExchangeContext {
        session: session('a'),
        first_reply_deadline: tokio::time::Instant::now() + wait,
        spend: None,
    };
    service
        .execute_until(
            context,
            connect_request(DAILY_URL),
            &[],
            &FakeResolver::new(&[PUBLIC_V4]),
            transport,
            credentials,
        )
        .await
        .expect("exchange")
}

async fn stand_in() -> (tokio::net::TcpListener, StandInTransport) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("listener");
    let transport = StandInTransport(listener.local_addr().expect("address"));
    (listener, transport)
}

#[tokio::test]
async fn an_antigravity_tunnel_passes_bytes_unchanged_in_both_directions() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (policy, credentials) = run_credentials(AccountToolKind::Antigravity);
    let service = EgressService::new(policy);
    let (listener, transport) = stand_in().await;
    let exchange =
        open_tunnel(&service, &credentials, &transport, EGRESS_FIRST_REPLY_TIMEOUT).await;
    let (mut server, _) = listener.accept().await.expect("accept");
    let event = exchange.decisions.first().expect("decision");
    assert_eq!((event.decision.clone(), event.status), (EgressDecision::Allowed, None));
    let EgressBody::Tunnel { sender, mut receiver } = exchange.response.expect("tunnel").body
    else {
        panic!("tunnel body")
    };
    let bytes: Vec<u8> = (0..=u8::MAX).collect();
    sender.send(bytes.clone()).await.expect("upload");
    let mut uploaded = vec![0; bytes.len()];
    server.read_exact(&mut uploaded).await.expect("server read");
    assert_eq!(uploaded, bytes);
    server.write_all(&bytes).await.expect("server write");
    server.shutdown().await.expect("server close");
    let mut downloaded = Vec::new();
    while let Some(Some(chunk)) = receiver.recv().await.transpose().expect("chunk") {
        downloaded.extend_from_slice(&chunk);
    }
    assert_eq!(downloaded, bytes);
}

#[tokio::test]
async fn a_cancelled_tunnel_closes_its_connection() {
    use tokio::io::AsyncReadExt;
    let (policy, credentials) = run_credentials(AccountToolKind::Antigravity);
    let service = EgressService::new(policy);
    let (listener, transport) = stand_in().await;
    let exchange =
        open_tunnel(&service, &credentials, &transport, EGRESS_FIRST_REPLY_TIMEOUT).await;
    let (mut server, _) = listener.accept().await.expect("accept");
    drop(exchange.response.expect("tunnel"));
    let mut rest = Vec::new();
    assert_eq!(server.read_to_end(&mut rest).await.expect("closed"), 0);
}

#[tokio::test]
async fn open_tunnels_are_limited_until_one_closes() {
    let (policy, credentials) = run_credentials(AccountToolKind::Antigravity);
    let service = EgressService::new(policy);
    let (_listener, transport) = stand_in().await;
    let mut open = Vec::new();
    for _ in 0..MAX_OPEN_TUNNELS {
        let exchange =
            open_tunnel(&service, &credentials, &transport, EGRESS_FIRST_REPLY_TIMEOUT).await;
        open.push(exchange.response.expect("tunnel"));
    }
    assert!(!open.is_empty());
    let refused = open_tunnel(&service, &credentials, &transport, TUNNEL_WAIT).await;
    assert!(refused.response.is_err());
    open.pop();
    let next = open_tunnel(&service, &credentials, &transport, EGRESS_FIRST_REPLY_TIMEOUT).await;
    assert!(next.response.is_ok());
}

#[tokio::test]
async fn only_an_exact_antigravity_host_on_a_public_address_is_tunnelled() {
    assert_eq!(ANTIGRAVITY_RUN_URLS.len(), 6);
    for url in ANTIGRAVITY_RUN_URLS {
        let decision = decision_of(AccountToolKind::Antigravity, call_without_headers(url)).await;
        assert_eq!(decision, EgressDecision::Allowed, "{url}");
    }
    let refused = [
        ("https://storage.googleapis.com", PUBLIC_V4, EgressRefusal::KnownHostBlocked),
        ("https://accounts.google.com", PUBLIC_V4, EgressRefusal::KnownHostBlocked),
        (
            "https://daily-cloudcode-pa.googleapis.com:8443",
            PUBLIC_V4,
            EgressRefusal::InvalidRequest,
        ),
        ("https://daily-cloudcode-pa.googleapis.com/v1", PUBLIC_V4, EgressRefusal::InvalidRequest),
        ("https://8.8.8.8", PUBLIC_V4, EgressRefusal::InvalidRequest),
        ("https://[2001:4860:4860::8888]", PUBLIC_V4, EgressRefusal::InvalidRequest),
        (DAILY_URL, PRIVATE_V4, EgressRefusal::AddressForbidden),
    ];
    assert_eq!(refused.len(), 7);
    for (url, address, refusal) in refused {
        let (policy, credentials) = run_credentials(AccountToolKind::Antigravity);
        let transport = FakeHttpTransport::new(Vec::new());
        let exchange = EgressService::new(policy)
            .execute(
                session('a'),
                connect_request(url),
                &[],
                &FakeResolver::new(&[address]),
                &transport,
                &credentials,
            )
            .await
            .expect("exchange");
        assert!(exchange.response.is_err(), "{url}");
        assert_eq!(
            exchange.decisions.first().expect("decision").decision,
            EgressDecision::Refused(refusal),
            "{url}"
        );
        assert!(transport.calls.lock().expect("calls").is_empty(), "{url}");
    }
}

fn call_without_headers(url: &str) -> Call {
    Call { method: EgressMethod::Connect, url: url.to_owned(), account: "", headers: Vec::new() }
}

#[tokio::test]
async fn no_request_of_an_antigravity_guest_is_sent_on_its_behalf() {
    let daily =
        "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse";
    for method in [EgressMethod::Get, EgressMethod::Post] {
        let request = call(method, daily, "", ("authorization", FOREIGN_BEARER));
        assert_eq!(
            decision_of(AccountToolKind::Antigravity, request).await,
            EgressDecision::Refused(EgressRefusal::InvalidRequest),
            "{method:?}"
        );
        let request = Call { method, url: daily.to_owned(), account: "", headers: Vec::new() };
        assert_eq!(
            decision_of(AccountToolKind::Antigravity, request).await,
            EgressDecision::Refused(EgressRefusal::HostNotAllowed),
            "{method:?}"
        );
    }
}

#[tokio::test]
async fn a_model_host_takes_only_the_accounts_own_token() {
    let messages = "https://api.anthropic.com/v1/messages";
    let responses = "https://chatgpt.com/backend-api/codex/responses";
    let own = format!("Bearer {OWN_TOKEN}");
    let refused = [
        (AccountToolKind::ClaudeCode, messages, ("authorization", FOREIGN_BEARER)),
        (AccountToolKind::ClaudeCode, messages, ("x-api-key", FOREIGN_KEY)),
        (AccountToolKind::ClaudeCode, messages, ("authorization", OWN_TOKEN)),
        (AccountToolKind::Codex, responses, ("authorization", FOREIGN_BEARER)),
        (AccountToolKind::Codex, responses, ("x-api-key", own.as_str())),
    ];
    assert_eq!(refused.len(), 5);
    for (tool, url, header) in refused {
        let request = call(EgressMethod::Post, url, MODEL_ACCOUNT_ID, header);
        assert_eq!(
            decision_of(tool, request).await,
            EgressDecision::Refused(EgressRefusal::ForeignCredential),
            "{url} {}",
            header.0
        );
    }
    let files = call(
        EgressMethod::Post,
        "https://api.anthropic.com/v1/files",
        MODEL_ACCOUNT_ID,
        ("authorization", own.as_str()),
    );
    assert_eq!(
        decision_of(AccountToolKind::ClaudeCode, files).await,
        EgressDecision::Refused(EgressRefusal::PathNotAllowed)
    );
}

#[tokio::test]
async fn guest_auth_headers_cannot_leave_selected_model_host() {
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let policy = EgressPolicy::new(vec![
        AllowedHost::new(MODEL_HOST, vec![EgressMethod::Post]).expect("model host"),
        AllowedHost::new(PACKAGE_HOST, vec![EgressMethod::Get]).expect("package host"),
    ]);
    assert_eq!(policy.hosts().len(), 2);
    let service = EgressService::new(policy);
    let package = service
        .execute(
            session('a'),
            EgressRequest {
                url: format!("https://{PACKAGE_HOST}/package"),
                method: EgressMethod::Get,
                account_id: MODEL_ACCOUNT_ID.to_owned(),
                headers: vec![("authorization".to_owned(), "Bearer guest-secret".to_owned())],
            },
            &[],
            &resolver,
            &transport,
            &NoCredentials,
        )
        .await
        .expect("package decision");
    assert_denied(package.response);
    assert!(!package.decisions.is_empty());
    assert_eq!(
        package.decisions[0].decision,
        EgressDecision::Refused(EgressRefusal::InvalidRequest)
    );
    let invalid_header = service
        .execute(
            session('b'),
            EgressRequest {
                url: format!("https://{MODEL_HOST}/v1/messages"),
                method: EgressMethod::Post,
                account_id: MODEL_ACCOUNT_ID.to_owned(),
                headers: vec![("host".to_owned(), PACKAGE_HOST.to_owned())],
            },
            b"{}",
            &resolver,
            &transport,
            &NoCredentials,
        )
        .await
        .expect("header decision");
    assert_denied(invalid_header.response);
    assert!(!invalid_header.decisions.is_empty());
    assert_eq!(
        invalid_header.decisions[0].decision,
        EgressDecision::Refused(EgressRefusal::InvalidRequest)
    );
    assert_eq!(transport.calls.lock().expect("calls").len(), 0);
}

#[derive(Clone)]
struct FakeResolver {
    answers: Arc<Mutex<Vec<IpAddr>>>,
}

impl FakeResolver {
    fn new(addresses: &[&str]) -> Self {
        Self {
            answers: Arc::new(Mutex::new(
                addresses.iter().map(|address| address.parse().unwrap()).collect(),
            )),
        }
    }

    fn set(&self, addresses: &[&str]) {
        *self.answers.lock().expect("answers") =
            addresses.iter().map(|address| address.parse().unwrap()).collect();
    }
}

impl Resolver for FakeResolver {
    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>> {
        Ok(self.answers.lock().expect("answers").clone())
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

struct FakeConnector {
    calls: Cell<usize>,
}

impl FakeConnector {
    fn new() -> Self {
        Self { calls: Cell::new(0) }
    }
}

impl Connector for FakeConnector {
    type Connection = (SocketAddr, String);

    fn connect(&self, destination: &PinnedDestination) -> Result<Self::Connection> {
        self.calls.set(self.calls.get() + 1);
        Ok((destination.address(), destination.tls_host().to_owned()))
    }
}

fn session(digit: char) -> MicroVmSessionId {
    digit.to_string().repeat(32).try_into().unwrap()
}

fn policy() -> EgressPolicy {
    let policy =
        EgressPolicy::new(vec![AllowedHost::new(ALLOWED_HOST, vec![EgressMethod::Get]).unwrap()]);
    assert_eq!(policy.hosts().len(), 1);
    assert_eq!(policy.hosts()[0].host(), ALLOWED_HOST);
    assert_eq!(policy.hosts()[0].methods(), &[EgressMethod::Get]);
    policy
}

fn request(host: &str) -> EgressRequest {
    EgressRequest {
        url: format!("https://{host}/path"),
        method: EgressMethod::Get,
        account_id: FIRST_ACCOUNT.to_owned(),
        headers: Vec::new(),
    }
}

fn assert_denied<T>(result: Result<T>) {
    assert!(matches!(
        result,
        Err(shared_errors::Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDenied
        })
    ));
}

struct RecordedHttpCall {
    url: String,
    address: SocketAddr,
    tls_host: String,
    authorization: Option<HeaderValue>,
    body: Vec<u8>,
}

struct FakeHttpTransport {
    replies: Mutex<VecDeque<HttpResponse>>,
    calls: Mutex<Vec<RecordedHttpCall>>,
}

impl FakeHttpTransport {
    fn new(replies: Vec<HttpResponse>) -> Self {
        Self { replies: Mutex::new(replies.into()), calls: Mutex::new(Vec::new()) }
    }
}

impl HttpTransport for FakeHttpTransport {
    fn exchange<'a>(
        &'a self,
        destination: &'a PinnedDestination,
        request: &'a EgressRequest,
        body: &'a [u8],
        authorization: Option<(HeaderName, HeaderValue)>,
    ) -> HttpFuture<'a> {
        if let Some((name, _)) = &authorization {
            assert_eq!(name, &AUTHORIZATION);
        }
        self.calls.lock().expect("calls").push(RecordedHttpCall {
            url: request.url.clone(),
            address: destination.address(),
            tls_host: destination.tls_host().to_owned(),
            authorization: authorization.map(|(_, value)| value),
            body: body.to_vec(),
        });
        let reply = self.replies.lock().expect("replies").pop_front().expect("reply");
        Box::pin(async move { Ok(reply) })
    }
}

struct FakeCredentials {
    hosts: Mutex<Vec<String>>,
}

impl CredentialAttachment for FakeCredentials {
    fn admit(
        &self,
        _host: &str,
        _account_id: &str,
        _url: &Url,
        _headers: &[(String, String)],
    ) -> std::result::Result<(), EgressRefusal> {
        Ok(())
    }

    fn authorization(
        &self,
        host: &str,
        account_id: &str,
        _url: &Url,
    ) -> Result<Option<(HeaderName, HeaderValue)>> {
        self.hosts.lock().expect("hosts").push(format!("{host}|{account_id}"));
        Ok(Some((AUTHORIZATION, HeaderValue::from_static("Bearer host-only-secret"))))
    }
}

fn reply(status: u16, location: Option<&str>) -> HttpResponse {
    HttpResponse {
        status,
        location: location.map(str::to_owned),
        body: EgressBody::Complete(b"ok".to_vec()),
    }
}

#[tokio::test]
async fn live_egress_uses_pinned_address_and_tls_authority() {
    let id = session('a');
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let credentials = FakeCredentials { hosts: Mutex::new(Vec::new()) };
    let exchange = EgressService::new(policy())
        .execute(id, request(ALLOWED_HOST), &[], &resolver, &transport, &credentials)
        .await
        .expect("exchange");
    assert_eq!(exchange.response.expect("response").status, 200);
    assert_eq!(exchange.decisions.len(), 1);
    assert_eq!(exchange.decisions[0].decision, EgressDecision::Allowed);
    let calls = transport.calls.lock().expect("calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].address.ip(), PUBLIC_V4.parse::<IpAddr>().expect("address"));
    assert_eq!(calls[0].tls_host, ALLOWED_HOST);
    assert_eq!(calls[0].authorization, Some(HeaderValue::from_static("Bearer host-only-secret")));
    assert_eq!(
        credentials.hosts.lock().expect("hosts").as_slice(),
        &[format!("{ALLOWED_HOST}|{FIRST_ACCOUNT}")]
    );
}

#[tokio::test]
async fn wildcard_host_policy_matches_one_leading_label() {
    const WILDCARD: &str = "*.example.test";
    const APEX: &str = "example.test";
    const DEEP: &str = "deep.api.example.test";
    let policy = EgressPolicy::new(vec![
        AllowedHost::new(WILDCARD, vec![EgressMethod::Get]).expect("wildcard host"),
    ]);
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let allowed = EgressService::new(policy.clone())
        .execute(session('a'), request(ALLOWED_HOST), &[], &resolver, &transport, &NoCredentials)
        .await
        .expect("allowed request");
    assert_eq!(allowed.decisions.len(), 1);
    assert_eq!(allowed.decisions[0].decision, EgressDecision::Allowed);
    for host in [APEX, DEEP] {
        let denied = EgressService::new(policy.clone())
            .execute(session('b'), request(host), &[], &resolver, &transport, &NoCredentials)
            .await
            .expect("denied request");
        assert_eq!(denied.decisions.len(), 1);
        assert_eq!(
            denied.decisions[0].decision,
            EgressDecision::Refused(EgressRefusal::HostNotAllowed)
        );
    }
}

#[tokio::test]
async fn live_egress_denied_host_never_receives_credentials_or_transport() {
    let id = session('a');
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport = FakeHttpTransport::new(Vec::new());
    let credentials = FakeCredentials { hosts: Mutex::new(Vec::new()) };
    let exchange = EgressService::new(policy())
        .execute(id, request(OTHER_HOST), &[], &resolver, &transport, &credentials)
        .await
        .expect("exchange");
    assert_denied(exchange.response);
    assert_eq!(exchange.decisions.len(), 1);
    assert_eq!(
        exchange.decisions[0].decision,
        EgressDecision::Refused(EgressRefusal::HostNotAllowed)
    );
    assert!(transport.calls.lock().expect("calls").is_empty());
    assert!(credentials.hosts.lock().expect("hosts").is_empty());
}

#[tokio::test]
async fn live_egress_redirect_to_unlisted_host_is_denied_before_attachment() {
    let id = session('a');
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport =
        FakeHttpTransport::new(vec![reply(302, Some("https://elsewhere.example.test/private"))]);
    let credentials = FakeCredentials { hosts: Mutex::new(Vec::new()) };
    let exchange = EgressService::new(policy())
        .execute(id, request(ALLOWED_HOST), &[], &resolver, &transport, &credentials)
        .await
        .expect("exchange");
    assert_denied(exchange.response);
    assert_eq!(exchange.decisions.len(), 2);
    assert_eq!(exchange.decisions[0].decision, EgressDecision::Allowed);
    assert_eq!(exchange.decisions[0].status, Some(302));
    assert!(exchange.decisions[0].elapsed_ms.is_some());
    assert_eq!(
        exchange.decisions[1].decision,
        EgressDecision::Refused(EgressRefusal::RedirectNotAllowed)
    );
    assert_eq!(transport.calls.lock().expect("calls").len(), 1);
    assert_eq!(
        credentials.hosts.lock().expect("hosts").as_slice(),
        &[format!("{ALLOWED_HOST}|{FIRST_ACCOUNT}")]
    );
}

#[test]
fn arbitrary_host_and_method_are_refused_without_dns() {
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    assert_denied(proxy.authorize(&id, &nonce, &request(OTHER_HOST), &resolver));
    assert_denied(proxy.authorize(
        &id,
        &nonce,
        &EgressRequest {
            url: request(ALLOWED_HOST).url,
            method: EgressMethod::Post,
            account_id: FIRST_ACCOUNT.to_owned(),
            headers: Vec::new(),
        },
        &resolver,
    ));
    assert_eq!(proxy.events().len(), 2);
    assert_eq!(proxy.events()[0].decision, EgressDecision::Refused(EgressRefusal::HostNotAllowed));
}

#[test]
fn private_and_special_use_ranges_are_refused() {
    let ranges = [
        "10.0.0.1",
        "172.16.0.1",
        "192.168.1.1",
        "127.0.0.1",
        "169.254.1.1",
        "100.64.0.1",
        "192.0.0.1",
        "192.0.2.1",
        "198.18.0.1",
        "198.51.100.1",
        "203.0.113.1",
        "240.0.0.1",
        "224.0.0.1",
        "0.0.0.0",
        "fc00::1",
        "fdff::1",
        "fe80::1",
        "::1",
        "::",
        "ff02::1",
        "::ffff:192.168.1.1",
        "::192.168.1.1",
        "64:ff9b::192.168.1.1",
        "2001:db8::1",
        "2001::1",
        "2002::1",
    ];
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let mut attempted = 0;
    for address in ranges {
        attempted += 1;
        let resolver = FakeResolver::new(&[address]);
        assert_denied(proxy.authorize(&id, &nonce, &request(ALLOWED_HOST), &resolver));
    }
    assert!(attempted > 0);
    assert_eq!(proxy.events().len(), attempted);
    assert!(proxy.events().iter().all(|event| {
        event.decision == EgressDecision::Refused(EgressRefusal::AddressForbidden)
    }));
}

#[test]
fn dns_rebind_refuses_connect_before_connector_runs() {
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let connector = FakeConnector::new();
    let pinned = proxy.authorize(&id, &nonce, &request(ALLOWED_HOST), &resolver).unwrap();
    resolver.set(&[OTHER_PUBLIC_V4]);
    assert_denied(proxy.connect(&pinned, &resolver, &connector));
    assert_eq!(connector.calls.get(), 0);
    assert_eq!(
        proxy.events()[0].decision,
        EgressDecision::Refused(EgressRefusal::ResolutionChanged)
    );
    resolver.set(&["10.1.2.3"]);
    assert_denied(proxy.connect(&pinned, &resolver, &connector));
    assert_eq!(connector.calls.get(), 0);
}

#[test]
fn wrong_nonce_and_session_are_refused() {
    let id = session('a');
    let foreign = session('b');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let (_, wrong_nonce) = EgressProxy::new(foreign.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    assert_denied(proxy.authorize(&id, &wrong_nonce, &request(ALLOWED_HOST), &resolver));
    assert_denied(proxy.authorize(&foreign, &nonce, &request(ALLOWED_HOST), &resolver));
    assert_eq!(proxy.events()[0].decision, EgressDecision::Refused(EgressRefusal::WrongNonce));
    assert_eq!(proxy.events()[1].decision, EgressDecision::Refused(EgressRefusal::WrongSession));
}

#[test]
fn revoked_gateway_refuses_new_and_existing_channels() {
    let id = session('a');
    let (mut gateway, capability) = Gateway::new(id.clone()).unwrap();
    let channel = gateway.open(&id, &capability).unwrap();
    channel.require_active(&mut gateway).unwrap();
    gateway.revoke();
    assert_denied(gateway.open(&id, &capability));
    assert_denied(channel.require_active(&mut gateway));
    assert_denied(channel.require_active(&mut gateway));
    assert_eq!(gateway.events().len(), 5);
    assert_eq!(gateway.events()[3].decision, EgressDecision::Refused(EgressRefusal::Revoked));
    assert_eq!(gateway.events()[4].decision, EgressDecision::Refused(EgressRefusal::Revoked));
}

#[test]
fn gateway_refuses_foreign_session_and_capability() {
    let id = session('a');
    let foreign = session('b');
    let (mut gateway, capability) = Gateway::new(id.clone()).unwrap();
    let (_, foreign_capability) = Gateway::new(foreign.clone()).unwrap();
    let (mut unrelated_gateway, _) = Gateway::new(id.clone()).unwrap();
    let channel = gateway.open(&id, &capability).unwrap();
    assert_denied(channel.require_active(&mut unrelated_gateway));
    assert_eq!(
        unrelated_gateway.events()[0].decision,
        EgressDecision::Refused(EgressRefusal::WrongSession)
    );
    assert_denied(gateway.open(&foreign, &capability));
    assert_denied(gateway.open(&id, &foreign_capability));
    assert_eq!(gateway.events()[1].decision, EgressDecision::Refused(EgressRefusal::WrongSession));
    assert_eq!(
        gateway.events()[2].decision,
        EgressDecision::Refused(EgressRefusal::WrongCapability)
    );
}

#[test]
fn invalid_authorities_are_refused_and_events_exclude_request_data() {
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let invalid = [
        "http://api.example.test/path",
        "https://secret@api.example.test/path",
        "https://api.example.test:444/path",
        "https://api.example.test:443/path",
        "https://127.0.0.1/path",
        "https://0177.0.0.1/path",
        "https://2130706433/path",
        "https://api.example.test./path",
        "https://API.EXAMPLE.TEST/path",
        "https://api.example.test\\@evil.example.test/path",
    ];
    let mut attempted = 0;
    for url in invalid {
        attempted += 1;
        assert_denied(proxy.authorize(
            &id,
            &nonce,
            &EgressRequest {
                url: url.to_owned(),
                method: EgressMethod::Get,
                account_id: FIRST_ACCOUNT.to_owned(),
                headers: Vec::new(),
            },
            &resolver,
        ));
    }
    assert!(attempted > 0);
    assert_eq!(proxy.events().len(), attempted);
    let events = format!("{:?}", proxy.events());
    assert!(!events.contains("secret"));
    assert!(!events.contains("/path"));
    assert!(!events.contains("evil.example.test"));
}

#[test]
fn internationalized_host_alias_is_refused() {
    let id = session('a');
    let allowed = AllowedHost::new("xn--bcher-kva.example.test", vec![EgressMethod::Get]).unwrap();
    let (mut proxy, nonce) =
        EgressProxy::new(id.clone(), EgressPolicy::new(vec![allowed])).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    assert_denied(proxy.authorize(&id, &nonce, &request("bücher.example.test"), &resolver));
    assert_eq!(proxy.events()[0].decision, EgressDecision::Refused(EgressRefusal::InvalidRequest));
}

const WEBSOCKET_TEST_KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";
const WEBSOCKET_TEST_ACCEPT: &str = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";
const WEBSOCKET_TEST_TIMEOUT: Duration = Duration::from_secs(2);

fn websocket_headers() -> Vec<(String, String)> {
    vec![
        ("upgrade".to_owned(), "websocket".to_owned()),
        ("connection".to_owned(), "keep-alive, Upgrade".to_owned()),
        ("sec-websocket-version".to_owned(), "13".to_owned()),
        ("sec-websocket-key".to_owned(), WEBSOCKET_TEST_KEY.to_owned()),
        ("openai-beta".to_owned(), "responses_websockets=2026-02-06".to_owned()),
    ]
}

#[tokio::test]
async fn codex_websocket_upgrade_rejects_other_routes_plaintext_and_duplicate_keys() {
    let service = EgressService::new(EgressPolicy::new(vec![
        AllowedHost::new(CHATGPT_MODEL_HOST, vec![EgressMethod::Get]).expect("model host"),
        AllowedHost::new(DISABLED_MODEL_HOST, vec![EgressMethod::Get]).expect("other host"),
    ]));
    let transport = FakeHttpTransport::new(Vec::new());
    let mut attempts = 0;
    for url in [
        format!("https://{DISABLED_MODEL_HOST}/backend-api/codex/responses"),
        format!("https://{CHATGPT_MODEL_HOST}/backend-api/wham/accounts/check"),
        format!("http://{CHATGPT_MODEL_HOST}/backend-api/codex/responses"),
        format!("https://{CHATGPT_MODEL_HOST}/backend-api/codex/responses"),
    ] {
        let mut headers = websocket_headers();
        if url == format!("https://{CHATGPT_MODEL_HOST}/backend-api/codex/responses") {
            headers.push(("sec-websocket-key".to_owned(), WEBSOCKET_TEST_KEY.to_owned()));
        }
        let exchange = service
            .execute(
                session('a'),
                EgressRequest {
                    url,
                    method: EgressMethod::Get,
                    account_id: MODEL_ACCOUNT_ID.to_owned(),
                    headers,
                },
                &[],
                &FakeResolver::new(&[PUBLIC_V4]),
                &transport,
                &NoCredentials,
            )
            .await
            .expect("decision");
        assert_denied(exchange.response);
        attempts += 1;
    }
    assert!(attempts > 0);
    assert!(transport.calls.lock().expect("calls").is_empty());
}

async fn websocket_fixture(accept: &str) -> (reqwest::Response, std::thread::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = listener.local_addr().expect("address");
    let accept = accept.to_owned();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("connection");
        socket.set_read_timeout(Some(WEBSOCKET_TEST_TIMEOUT)).expect("read timeout");
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0_u8];
            socket.read_exact(&mut byte).expect("request byte");
            request.extend_from_slice(&byte);
        }
        socket.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes()).expect("handshake");
        if accept != WEBSOCKET_TEST_ACCEPT {
            return Vec::new();
        }
        let mut frame = [0_u8; 8];
        socket.read_exact(&mut frame).expect("masked frame");
        socket.write_all(b"\x81\x02ok").expect("reply frame");
        frame.to_vec()
    });
    let client = reqwest::Client::builder().http1_only().no_proxy().build().expect("client");
    let response = client
        .get(format!("http://{address}/responses"))
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", WEBSOCKET_TEST_KEY)
        .send()
        .await
        .expect("handshake response");
    (response, server)
}

#[tokio::test]
async fn upstream_websocket_upgrade_preserves_bidirectional_frames() {
    let (response, server) = websocket_fixture(WEBSOCKET_TEST_ACCEPT).await;
    let response = receive_upstream_websocket(response, WEBSOCKET_TEST_KEY).await.expect("upgrade");
    assert_eq!(response.status, 101);
    let EgressBody::WebSocket { accept, sender, mut receiver } = response.body else {
        panic!("websocket body required");
    };
    assert_eq!(accept, WEBSOCKET_TEST_ACCEPT);
    let frame = b"\x81\x82abcd\x09\x0b";
    sender.send(frame.to_vec()).await.expect("upload");
    let mut received = Vec::new();
    while received.len() < 4 {
        received.extend(
            tokio::time::timeout(WEBSOCKET_TEST_TIMEOUT, receiver.recv())
                .await
                .expect("reply deadline")
                .expect("reply")
                .expect("chunk")
                .expect("body"),
        );
    }
    assert_eq!(received, b"\x81\x02ok");
    assert_eq!(server.join().expect("server"), frame);
}

#[tokio::test]
async fn a_long_session_passes_and_a_request_above_the_bound_is_refused_by_name() {
    let messages = || {
        let own = format!("Bearer {OWN_TOKEN}");
        call(
            EgressMethod::Post,
            "https://api.anthropic.com/v1/messages",
            MODEL_ACCOUNT_ID,
            ("authorization", &own),
        )
    };
    let largest = vec![b'a'; MAX_EGRESS_BODY_BYTES + 1];
    let long = &largest[..3 * 1024 * 1024];
    let passed = decision_with_body(AccountToolKind::ClaudeCode, messages(), long).await;
    assert!(matches!(passed, EgressDecision::Allowed), "{passed:?}");
    let refused = decision_with_body(AccountToolKind::ClaudeCode, messages(), &largest).await;
    assert_eq!(refused, EgressDecision::Refused(EgressRefusal::RequestTooLarge));
}

#[tokio::test]
async fn an_unlisted_tunnel_host_stays_blocked_without_failing_the_run() {
    let picture = "https://lh3.googleusercontent.com";
    let expected = [
        (AccountToolKind::Antigravity, picture, EgressRefusal::KnownHostBlocked),
        (AccountToolKind::ClaudeCode, picture, EgressRefusal::KnownHostBlocked),
        (AccountToolKind::Codex, picture, EgressRefusal::KnownHostBlocked),
        (
            AccountToolKind::Antigravity,
            "https://lh4.googleusercontent.com",
            EgressRefusal::KnownHostBlocked,
        ),
        (
            AccountToolKind::Antigravity,
            "https://lh3.googleusercontent.com:8443",
            EgressRefusal::InvalidRequest,
        ),
    ];
    for (tool, url, refusal) in expected {
        let (policy, credentials) = run_credentials(tool);
        let transport = FakeHttpTransport::new(Vec::new());
        let request = EgressRequest {
            url: url.to_owned(),
            method: EgressMethod::Connect,
            account_id: String::new(),
            headers: Vec::new(),
        };
        let exchange = EgressService::new(policy)
            .execute(
                session('a'),
                request,
                &[],
                &FakeResolver::new(&[PUBLIC_V4]),
                &transport,
                &credentials,
            )
            .await
            .expect("exchange");
        assert!(exchange.response.is_err(), "{url}");
        assert_eq!(
            exchange.decisions.first().expect("decision").decision,
            EgressDecision::Refused(refusal),
            "{url}"
        );
        assert!(transport.calls.lock().expect("calls").is_empty(), "{url}");
    }
}
