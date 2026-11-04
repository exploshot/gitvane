use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc as sync_mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::egress::{
    AllowedHost, Connector, CredentialAttachment, EGRESS_FIRST_REPLY_TIMEOUT, EgressBody,
    EgressDecision, EgressMethod, EgressPolicy, EgressProxy, EgressRefusal, EgressRequest,
    EgressService, Gateway, HttpFuture, HttpResponse, HttpTransport,
    MAX_CONCURRENT_DNS_RESOLUTIONS, MAX_EGRESS_EVENTS, NoCredentials, PinnedDestination,
    PinnedHttpsTransport, ProfileCredentials, Resolver, egress_timeout_contract,
    receive_upstream_response, receive_upstream_response_streaming, receive_upstream_websocket,
};
use providers::model_lanes::{ModelKeychain, ModelSecret};
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderName, HeaderValue},
};
use shared_errors::{MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

const ALLOWED_HOST: &str = "api.example.test";
const OTHER_HOST: &str = "elsewhere.example.test";
const PUBLIC_V4: &str = "8.8.8.8";
const PUBLIC_V6: &str = "2606:4700:4700::1111";
const OTHER_PUBLIC_V4: &str = "9.9.9.9";
static DNS_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const FIRST_ACCOUNT: &str = "101";
const SECOND_ACCOUNT: &str = "202";
const MODEL_ACCOUNT_ID: &str = "11111111-1111-1111-1111-111111111111";
const DISABLED_ACCOUNT_ID: &str = "22222222-2222-2222-2222-222222222222";
const MODEL_HOST: &str = "api.anthropic.com";
const DISABLED_MODEL_HOST: &str = "api.openai.com";
const CHATGPT_MODEL_HOST: &str = "chatgpt.com";
const CODEX_AUTH_HOST: &str = "auth.openai.com";
const CHATGPT_GOV_HOST: &str = "gov.chatgpt.com";
const CHATGPT_ROUTING_HEADER: &str = "x-openai-account-routing-override";
const CHATGPT_ACCOUNT_HEADER: &str = "chatgpt-account-id";
const CHATGPT_FEDRAMP_HEADER: &str = "x-openai-fedramp";
const CHATGPT_SUBSCRIPTION_ID: &str = "acct-subscription";
const PACKAGE_HOST: &str = "registry.npmjs.org";
const NIX_CACHE_HOST: &str = "cache.nixos.org";
const LARGE_POST_BYTES: usize = 32 * 1024;
const TEST_MODEL_HANDLE: &str = "keychain:egress-test";
const TEST_MODEL_SECRET: &[u8] = b"controlled-test-secret";

#[test]
fn guest_first_reply_budget_exceeds_host_header_and_body_budget() {
    let contract = egress_timeout_contract().expect("timeout contract");
    let guest: serde_json::Value =
        serde_json::from_str(include_str!("../../../nix/egress-timeouts.json"))
            .expect("guest timeout contract");
    assert_eq!(guest["first_reply_seconds"], contract.first_reply_seconds);
    assert_eq!(guest["inter_chunk_seconds"], contract.inter_chunk_seconds);
    assert_eq!(guest["total_seconds"], contract.total_seconds);
    assert_eq!(guest["allowed_chunk_count"], contract.allowed_chunk_count);
    assert_eq!(
        contract.total_seconds,
        contract.inter_chunk_seconds * (contract.allowed_chunk_count - 1)
    );
    assert!(
        contract.first_reply_seconds > contract.inter_chunk_seconds * contract.allowed_chunk_count
    );
}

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
fn unselected_model_accounts_have_no_egress_policy() {
    let accounts = vec![
        model_account(MODEL_ACCOUNT_ID, AccountToolKind::ClaudeCode, true),
        model_account(DISABLED_ACCOUNT_ID, AccountToolKind::Codex, true),
    ];
    assert_eq!(accounts.len(), 2);
    let registry = AccountRegistry::new(accounts, Vec::new(), Vec::new()).expect("registry");
    let (policy, credentials) =
        ProfileCredentials::from_configuration(&[], &registry, None).expect("policy");
    assert!(!policy.hosts().is_empty());
    assert!(
        policy
            .hosts()
            .iter()
            .all(|entry| entry.host() != MODEL_HOST && entry.host() != DISABLED_MODEL_HOST)
    );
    let url = Url::parse(&format!("https://{MODEL_HOST}/v1/messages")).expect("url");
    assert_denied(credentials.authorization(MODEL_HOST, MODEL_ACCOUNT_ID, &url));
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
fn selected_codex_subscription_is_limited_to_chatgpt_model_path() {
    let account = model_account(MODEL_ACCOUNT_ID, AccountToolKind::Codex, true);
    let registry = AccountRegistry::new(vec![account], Vec::new(), Vec::new()).expect("registry");
    assert_eq!(registry.accounts().len(), 1);
    let selected = AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("selected account");
    let (policy, _) =
        ProfileCredentials::from_configuration(&[], &registry, Some(&selected)).expect("policy");
    assert!(policy.hosts().len() >= 2);
    assert!(policy.hosts().iter().any(|host| host.host() == CHATGPT_MODEL_HOST));
    assert!(policy.hosts().iter().all(|host| host.host() != DISABLED_MODEL_HOST));
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy).expect("proxy");
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    assert_denied(proxy.authorize(
        &id,
        &nonce,
        &EgressRequest {
            url: format!("https://{CHATGPT_MODEL_HOST}/api/auth/session"),
            method: EgressMethod::Get,
            account_id: MODEL_ACCOUNT_ID.to_owned(),
            headers: Vec::new(),
        },
        &resolver,
    ));
    assert_eq!(resolver.answers.lock().expect("answers").len(), 1);
}

#[test]
fn selected_codex_subscription_admits_only_workspace_bootstrap_gets() {
    let account = model_account(MODEL_ACCOUNT_ID, AccountToolKind::Codex, true);
    let registry = AccountRegistry::new(vec![account], Vec::new(), Vec::new()).expect("registry");
    assert_eq!(registry.accounts().len(), 1);
    let selected = AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("selected account");
    let (policy, _) =
        ProfileCredentials::from_configuration(&[], &registry, Some(&selected)).expect("policy");
    assert!(policy.hosts().iter().any(|host| host.host() == CHATGPT_MODEL_HOST));
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy).expect("proxy");
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let check = format!("https://{CHATGPT_MODEL_HOST}/backend-api/wham/accounts/check");
    let bundle = format!("https://{CHATGPT_MODEL_HOST}/backend-api/wham/config/bundle");
    let request = |url: String, method| EgressRequest {
        url,
        method,
        account_id: MODEL_ACCOUNT_ID.to_owned(),
        headers: Vec::new(),
    };
    assert!(
        proxy.authorize(&id, &nonce, &request(check.clone(), EgressMethod::Get), &resolver).is_ok()
    );
    assert!(
        proxy
            .authorize(&id, &nonce, &request(bundle.clone(), EgressMethod::Get), &resolver)
            .is_ok()
    );
    let mut denied = 0;
    for rejected in [
        request(check.clone(), EgressMethod::Post),
        request(format!("{check}?expand=true"), EgressMethod::Get),
        request(bundle.clone(), EgressMethod::Post),
        request(format!("{bundle}?expand=true"), EgressMethod::Get),
        request(format!("{bundle}?"), EgressMethod::Get),
        request(
            format!("https://{CHATGPT_MODEL_HOST}/backend-api/codex/../wham/config/bundle"),
            EgressMethod::Get,
        ),
        request(
            format!("https://{CHATGPT_MODEL_HOST}/backend-api/wham/accounts/other"),
            EgressMethod::Get,
        ),
        request(format!("{bundle}/other"), EgressMethod::Get),
    ] {
        assert_denied(proxy.authorize(&id, &nonce, &rejected, &resolver));
        denied += 1;
    }
    assert!(denied > 0);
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
async fn codex_fedramp_headers_reach_bundle_discovery_and_gov_workspace_transport() {
    let policy = EgressPolicy::new(vec![
        AllowedHost::new(CHATGPT_GOV_HOST, vec![EgressMethod::Post]).expect("gov host"),
        AllowedHost::new(CHATGPT_MODEL_HOST, vec![EgressMethod::Get]).expect("discovery host"),
    ]);
    assert_eq!(policy.hosts().len(), 2);
    let service = EgressService::new(policy);
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport =
        FakeHttpTransport::new(vec![reply(200, None), reply(200, None), reply(200, None)]);
    let headers = vec![
        (CHATGPT_ACCOUNT_HEADER.to_owned(), CHATGPT_SUBSCRIPTION_ID.to_owned()),
        (CHATGPT_ROUTING_HEADER.to_owned(), "us_cr".to_owned()),
        (CHATGPT_FEDRAMP_HEADER.to_owned(), "true".to_owned()),
    ];
    let requests = [
        (format!("https://{CHATGPT_MODEL_HOST}/backend-api/wham/config/bundle"), EgressMethod::Get),
        (
            format!("https://{CHATGPT_MODEL_HOST}/backend-api/wham/accounts/check"),
            EgressMethod::Get,
        ),
        (format!("https://{CHATGPT_GOV_HOST}/backend-api/codex/responses"), EgressMethod::Post),
    ];
    for (url, method) in requests {
        let body = if method == EgressMethod::Get { &b""[..] } else { &b"{}"[..] };
        let exchange = service
            .execute(
                session('a'),
                EgressRequest {
                    url,
                    method,
                    account_id: MODEL_ACCOUNT_ID.to_owned(),
                    headers: headers.clone(),
                },
                body,
                &resolver,
                &transport,
                &NoCredentials,
            )
            .await
            .expect("workspace decision");
        assert_eq!(exchange.response.expect("response").status, 200);
    }
    let calls = transport.calls.lock().expect("calls");
    assert_eq!(calls.len(), 3);
    for call in calls.iter() {
        assert_eq!(call.headers, headers);
    }
}

#[tokio::test]
async fn codex_fedramp_header_is_refused_unless_true_on_a_chatgpt_workspace_host() {
    let policy = EgressPolicy::new(vec![
        AllowedHost::new(CHATGPT_MODEL_HOST, vec![EgressMethod::Post]).expect("chatgpt host"),
        AllowedHost::new(MODEL_HOST, vec![EgressMethod::Post]).expect("anthropic host"),
    ]);
    assert_eq!(policy.hosts().len(), 2);
    let service = EgressService::new(policy);
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let refused = [
        (CHATGPT_MODEL_HOST, "/backend-api/codex/responses", "false"),
        (CHATGPT_MODEL_HOST, "/backend-api/codex/responses", "True"),
        (CHATGPT_MODEL_HOST, "/backend-api/codex/responses", ""),
        (MODEL_HOST, "/v1/messages", "true"),
    ];
    let mut refused_count = 0;
    for (host, path, value) in refused {
        let exchange = service
            .execute(
                session('a'),
                EgressRequest {
                    url: format!("https://{host}{path}"),
                    method: EgressMethod::Post,
                    account_id: MODEL_ACCOUNT_ID.to_owned(),
                    headers: vec![(CHATGPT_FEDRAMP_HEADER.to_owned(), value.to_owned())],
                },
                b"{}",
                &resolver,
                &transport,
                &NoCredentials,
            )
            .await
            .expect("egress exchange");
        assert_eq!(exchange.decisions.len(), 1);
        assert_eq!(
            exchange.decisions[0].decision,
            EgressDecision::Refused(EgressRefusal::InvalidRequest)
        );
        assert_denied(exchange.response);
        refused_count += 1;
    }
    assert_eq!(refused_count, 4);
    assert!(transport.calls.lock().expect("calls").is_empty());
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

#[tokio::test]
async fn configured_post_accepts_real_cli_body_above_old_bound() {
    let registry = AccountRegistry::new(
        vec![model_account(MODEL_ACCOUNT_ID, AccountToolKind::ClaudeCode, true)],
        Vec::new(),
        Vec::new(),
    )
    .expect("registry");
    let (policy, _) = ProfileCredentials::from_configuration(
        &[],
        &registry,
        Some(&AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("selected account")),
    )
    .expect("policy");
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let body = vec![b'x'; LARGE_POST_BYTES];
    assert!(body.len() > 16 * 1024);
    let exchange = EgressService::new(policy)
        .execute(
            session('a'),
            EgressRequest {
                url: format!("https://{MODEL_HOST}/v1/messages"),
                method: EgressMethod::Post,
                account_id: MODEL_ACCOUNT_ID.to_owned(),
                headers: Vec::new(),
            },
            &body,
            &resolver,
            &transport,
            &NoCredentials,
        )
        .await
        .expect("exchange");
    assert_eq!(exchange.response.expect("response").status, 200);
    assert_eq!(transport.calls.lock().expect("calls").len(), 1);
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

#[tokio::test]
async fn nix_cache_accept_header_reaches_upstream_without_model_credentials() {
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let policy = EgressPolicy::new(vec![
        AllowedHost::new(NIX_CACHE_HOST, vec![EgressMethod::Get]).expect("cache host"),
    ]);
    assert_eq!(policy.hosts().len(), 1);
    let exchange = EgressService::new(policy)
        .execute(
            session('c'),
            EgressRequest {
                url: format!("https://{NIX_CACHE_HOST}/nar/abc.nar.xz"),
                method: EgressMethod::Get,
                account_id: String::new(),
                headers: vec![("accept".to_owned(), "application/x-nix-nar".to_owned())],
            },
            &[],
            &resolver,
            &transport,
            &NoCredentials,
        )
        .await
        .expect("cache exchange");
    assert_eq!(exchange.response.expect("response").status, 200);
    assert_eq!(transport.calls.lock().expect("calls").len(), 1);
}

#[tokio::test]
async fn codex_account_header_reaches_only_chatgpt_transport() {
    let policy = EgressPolicy::new(vec![
        AllowedHost::new(CHATGPT_MODEL_HOST, vec![EgressMethod::Post]).expect("chatgpt host"),
        AllowedHost::new(MODEL_HOST, vec![EgressMethod::Post]).expect("anthropic host"),
    ]);
    assert_eq!(policy.hosts().len(), 2);
    let service = EgressService::new(policy);
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let headers = vec![
        (CHATGPT_ACCOUNT_HEADER.to_owned(), CHATGPT_SUBSCRIPTION_ID.to_owned()),
        ("x-openai-account-routing-override".to_owned(), "us".to_owned()),
    ];
    let allowed = service
        .execute(
            session('a'),
            EgressRequest {
                url: format!("https://{CHATGPT_MODEL_HOST}/backend-api/codex/responses"),
                method: EgressMethod::Post,
                account_id: MODEL_ACCOUNT_ID.to_owned(),
                headers: headers.clone(),
            },
            b"{}",
            &resolver,
            &transport,
            &NoCredentials,
        )
        .await
        .expect("chatgpt decision");
    assert_eq!(allowed.response.expect("response").status, 200);
    let denied = service
        .execute(
            session('b'),
            EgressRequest {
                url: format!("https://{MODEL_HOST}/v1/messages"),
                method: EgressMethod::Post,
                account_id: MODEL_ACCOUNT_ID.to_owned(),
                headers: headers.clone(),
            },
            b"{}",
            &resolver,
            &transport,
            &NoCredentials,
        )
        .await
        .expect("anthropic decision");
    assert_denied(denied.response);
    assert_eq!(denied.decisions.len(), 1);
    assert_eq!(
        denied.decisions[0].decision,
        EgressDecision::Refused(EgressRefusal::InvalidRequest)
    );
    let calls = transport.calls.lock().expect("calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].headers, headers);
}

#[derive(Clone)]
struct FakeResolver {
    answers: Arc<Mutex<Vec<IpAddr>>>,
}

#[derive(Clone)]
struct SlowResolver(Arc<AtomicBool>);

impl Resolver for SlowResolver {
    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>> {
        std::thread::sleep(Duration::from_secs(3));
        self.0.store(true, Ordering::Release);
        Ok(vec![PUBLIC_V4.parse().expect("public address")])
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

#[derive(Clone)]
struct BlockingResolver {
    active: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    release: Arc<AtomicBool>,
}

impl Resolver for BlockingResolver {
    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>> {
        let active = self.active.fetch_add(1, Ordering::AcqRel) + 1;
        self.peak.fetch_max(active, Ordering::AcqRel);
        while !self.release.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.active.fetch_sub(1, Ordering::AcqRel);
        Ok(vec![PUBLIC_V4.parse().expect("public address")])
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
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
    fail: bool,
}

impl FakeConnector {
    fn new() -> Self {
        Self { calls: Cell::new(0), fail: false }
    }

    fn failing() -> Self {
        Self { calls: Cell::new(0), fail: true }
    }
}

impl Connector for FakeConnector {
    type Connection = (SocketAddr, String);

    fn connect(&self, destination: &PinnedDestination) -> Result<Self::Connection> {
        self.calls.set(self.calls.get() + 1);
        if self.fail {
            return Err(shared_errors::Error::MicroVmRefused {
                stage: MicroVmStage::Egress,
                reason: MicroVmRefusal::EgressDenied,
            });
        }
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

fn profile(account_id: &str) -> ProviderProfile {
    let api_origin = format!("https://{ALLOWED_HOST}:443");
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|{api_origin}|{account_id}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: account_id.to_owned(),
            login: account_id.to_owned(),
            api_origin,
            web_origin: "https://example.test:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

#[test]
fn profiles_share_api_host_but_require_a_distinct_account_selector() {
    let profiles = [profile(FIRST_ACCOUNT), profile(SECOND_ACCOUNT)];
    assert_eq!(profiles.len(), 2);
    let (policy, credentials) = ProfileCredentials::from_profiles(&profiles).expect("profiles");
    assert_eq!(policy.hosts().len(), 1);
    assert_eq!(policy.hosts()[0].host(), ALLOWED_HOST);
    let url = Url::parse(&request(ALLOWED_HOST).url).expect("url");
    assert_denied(credentials.authorization(ALLOWED_HOST, "missing", &url));
    assert_denied(ProfileCredentials::from_profiles(&[profiles[0].clone(), profiles[0].clone()]));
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
    address: SocketAddr,
    tls_host: String,
    authorization: Option<HeaderValue>,
    headers: Vec<(String, String)>,
}

struct FakeHttpTransport {
    replies: Mutex<VecDeque<HttpResponse>>,
    calls: Mutex<Vec<RecordedHttpCall>>,
}

struct TimedRedirectTransport {
    calls: AtomicUsize,
    pending: Arc<tokio::sync::Notify>,
}

impl HttpTransport for TimedRedirectTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        _request: &'a EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(HeaderName, HeaderValue)>,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            if self.calls.fetch_add(1, Ordering::AcqRel) == 0 {
                Ok(reply(302, Some("https://elsewhere.example.test/final")))
            } else {
                self.pending.notify_one();
                std::future::pending().await
            }
        })
    }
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
        _body: &'a [u8],
        authorization: Option<(HeaderName, HeaderValue)>,
    ) -> HttpFuture<'a> {
        if let Some((name, _)) = &authorization {
            assert_eq!(name, &AUTHORIZATION);
        }
        self.calls.lock().expect("calls").push(RecordedHttpCall {
            address: destination.address(),
            tls_host: destination.tls_host().to_owned(),
            authorization: authorization.map(|(_, value)| value),
            headers: request.headers.clone(),
        });
        let reply = self.replies.lock().expect("replies").pop_front().expect("reply");
        Box::pin(async move { Ok(reply) })
    }
}

struct FakeCredentials {
    hosts: Mutex<Vec<String>>,
}

impl CredentialAttachment for FakeCredentials {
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
async fn upstream_sse_chunk_arrives_before_upstream_finishes() {
    const FIRST_EVENT: &[u8] = b"data: one\n\n";
    const SECOND_EVENT: &[u8] = b"data: two\n\n";
    const TEST_TIMEOUT: Duration = Duration::from_secs(2);
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = listener.local_addr().expect("address");
    let (finish, released) = sync_mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("connection");
        socket.set_read_timeout(Some(TEST_TIMEOUT)).expect("read timeout");
        let mut request = [0_u8; 1024];
        assert!(socket.read(&mut request).expect("request") > 0);
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: Text/Event-Stream; charset=utf-8\r\nTransfer-Encoding: chunked\r\n\r\nB\r\ndata: one\n\n\r\n",
            )
            .expect("first event");
        released.recv_timeout(TEST_TIMEOUT).expect("release");
        socket.write_all(b"B\r\ndata: two\n\n\r\n0\r\n\r\n").expect("second event");
    });
    let client = reqwest::Client::builder().no_proxy().build().expect("client");
    let response = client.get(format!("http://{address}/events")).send().await.expect("response");
    let response = tokio::time::timeout(TEST_TIMEOUT, receive_upstream_response(response))
        .await
        .expect("receive deadline")
        .expect("upstream response");
    let EgressBody::Streaming(mut stream) = response.body else {
        panic!("SSE body must stream");
    };
    let mut first = Vec::new();
    while first.len() < FIRST_EVENT.len() {
        let chunk = tokio::time::timeout(TEST_TIMEOUT, stream.recv())
            .await
            .expect("first event deadline")
            .expect("first event result")
            .expect("first event chunk")
            .expect("first event body");
        first.extend_from_slice(&chunk);
    }
    assert_eq!(first.as_slice(), FIRST_EVENT);
    finish.send(()).expect("release upstream");
    let mut second = Vec::new();
    while second.len() < SECOND_EVENT.len() {
        let chunk = tokio::time::timeout(TEST_TIMEOUT, stream.recv())
            .await
            .expect("second event deadline")
            .expect("second event result")
            .expect("second event chunk")
            .expect("second event body");
        second.extend_from_slice(&chunk);
    }
    assert_eq!(second.as_slice(), SECOND_EVENT);
    assert!(
        tokio::time::timeout(TEST_TIMEOUT, stream.recv())
            .await
            .expect("completion deadline")
            .expect("stream completion")
            .expect("completion")
            .is_none()
    );
    server.join().expect("server");
}

#[tokio::test]
async fn non_sse_headers_return_before_body_finishes() {
    const TEST_TIMEOUT: Duration = Duration::from_secs(2);
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = listener.local_addr().expect("address");
    let (finish, released) = sync_mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("connection");
        socket.set_read_timeout(Some(TEST_TIMEOUT)).expect("read timeout");
        let mut request = [0_u8; 1024];
        assert!(socket.read(&mut request).expect("request") > 0);
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n")
            .expect("first chunk");
        released.recv_timeout(TEST_TIMEOUT).expect("release");
        socket.write_all(b"0\r\n\r\n").expect("end body");
    });
    let client = reqwest::Client::builder().no_proxy().build().expect("client");
    let response = client.get(format!("http://{address}/body")).send().await.expect("response");
    let response =
        tokio::time::timeout(TEST_TIMEOUT, receive_upstream_response_streaming(response))
            .await
            .expect("first reply deadline")
            .expect("first reply");
    assert_eq!(response.status, 200);
    let EgressBody::Chunked(mut body) = response.body else {
        panic!("non-SSE body must be chunked");
    };
    assert_eq!(body.recv().await.expect("body result").expect("body chunk"), Some(b"{}".to_vec()));
    tokio::time::pause();
    tokio::time::advance(EGRESS_FIRST_REPLY_TIMEOUT + Duration::from_secs(1)).await;
    tokio::time::resume();
    finish.send(()).expect("release upstream");
    assert!(matches!(body.recv().await, Some(Ok(None))));
    server.join().expect("server");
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
async fn stalled_dns_returns_typed_refusal_without_blocking_runtime() {
    let _dns_guard = DNS_TEST_LOCK.lock().await;
    let completed = Arc::new(AtomicBool::new(false));
    let resolver = SlowResolver(Arc::clone(&completed));
    let transport = FakeHttpTransport::new(vec![reply(200, None)]);
    let service = EgressService::new(policy());
    let slow = service.execute(
        session('a'),
        request(ALLOWED_HOST),
        &[],
        &resolver,
        &transport,
        &NoCredentials,
    );
    let exchange = tokio::time::timeout(Duration::from_millis(2500), slow)
        .await
        .expect("DNS deadline")
        .expect("exchange");
    assert!(matches!(
        exchange.response,
        Err(shared_errors::Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDnsTimedOut,
        })
    ));
    assert_eq!(exchange.decisions.len(), 1);
    assert_eq!(
        exchange.decisions[0].decision,
        EgressDecision::Refused(EgressRefusal::ResolutionTimedOut)
    );
    assert!(transport.calls.lock().expect("calls").is_empty());
    let quick = EgressService::new(policy())
        .execute(
            session('b'),
            request(ALLOWED_HOST),
            &[],
            &FakeResolver::new(&[PUBLIC_V4]),
            &FakeHttpTransport::new(vec![reply(200, None)]),
            &NoCredentials,
        )
        .await
        .expect("quick exchange");
    assert_eq!(quick.response.expect("quick response").status, 200);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !completed.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("blocking resolver completed");
}

#[tokio::test]
async fn concurrent_dns_resolvers_are_bounded_while_workers_block() {
    let _dns_guard = DNS_TEST_LOCK.lock().await;
    const START_WAIT: Duration = Duration::from_secs(1);
    let request_count = MAX_CONCURRENT_DNS_RESOLUTIONS + 1;
    let resolver = BlockingResolver {
        active: Arc::new(AtomicUsize::new(0)),
        peak: Arc::new(AtomicUsize::new(0)),
        release: Arc::new(AtomicBool::new(false)),
    };
    let barrier = Arc::new(tokio::sync::Barrier::new(request_count + 1));
    let mut requests = tokio::task::JoinSet::new();
    for _ in 0..request_count {
        let resolver = resolver.clone();
        let barrier = Arc::clone(&barrier);
        requests.spawn(async move {
            barrier.wait().await;
            let transport = FakeHttpTransport::new(vec![reply(200, None)]);
            let exchange = EgressService::new(policy())
                .execute(
                    session('a'),
                    request(ALLOWED_HOST),
                    &[],
                    &resolver,
                    &transport,
                    &NoCredentials,
                )
                .await
                .expect("exchange");
            assert_eq!(exchange.response.expect("response").status, 200);
        });
    }
    barrier.wait().await;
    let reached = tokio::time::timeout(START_WAIT, async {
        while resolver.peak.load(Ordering::Acquire) < MAX_CONCURRENT_DNS_RESOLUTIONS {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    let peak = resolver.peak.load(Ordering::Acquire);
    resolver.release.store(true, Ordering::Release);
    reached.expect("resolver permits exercised");
    let mut completed = 0;
    while let Some(result) = requests.join_next().await {
        result.expect("request");
        completed += 1;
    }
    assert_eq!(completed, request_count);
    assert_eq!(peak, MAX_CONCURRENT_DNS_RESOLUTIONS);
    assert_eq!(resolver.active.load(Ordering::Acquire), 0);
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

#[tokio::test]
async fn redirect_hops_record_their_own_status_and_elapsed_time() {
    const REDIRECT_STATUS: u16 = 302;
    const FINAL_STATUS: u16 = 201;
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let policy = EgressPolicy::new(vec![
        AllowedHost::new(ALLOWED_HOST, vec![EgressMethod::Get]).expect("first host"),
        AllowedHost::new(OTHER_HOST, vec![EgressMethod::Get]).expect("second host"),
    ]);
    assert_eq!(policy.hosts().len(), 2);
    let transport = FakeHttpTransport::new(vec![
        reply(REDIRECT_STATUS, Some("https://elsewhere.example.test/final")),
        reply(FINAL_STATUS, None),
    ]);
    let exchange = EgressService::new(policy)
        .execute(session('a'), request(ALLOWED_HOST), &[], &resolver, &transport, &NoCredentials)
        .await
        .expect("redirect exchange");
    assert_eq!(exchange.response.expect("final response").status, FINAL_STATUS);
    assert_eq!(exchange.decisions.len(), 2);
    assert_eq!(exchange.decisions[0].host, ALLOWED_HOST);
    assert_eq!(exchange.decisions[0].status, Some(REDIRECT_STATUS));
    assert!(exchange.decisions[0].elapsed_ms.is_some());
    assert_eq!(exchange.decisions[1].host, OTHER_HOST);
    assert_eq!(exchange.decisions[1].status, Some(FINAL_STATUS));
    assert!(exchange.decisions[1].elapsed_ms.is_some());
}

#[tokio::test]
async fn later_redirect_timeout_keeps_first_hop_and_failed_host() {
    const TEST_START_TIMEOUT: Duration = Duration::from_secs(2);
    let pending = Arc::new(tokio::sync::Notify::new());
    let transport = Arc::new(TimedRedirectTransport {
        calls: AtomicUsize::new(0),
        pending: Arc::clone(&pending),
    });
    let policy = EgressPolicy::new(vec![
        AllowedHost::new(ALLOWED_HOST, vec![EgressMethod::Get]).expect("first host"),
        AllowedHost::new(OTHER_HOST, vec![EgressMethod::Get]).expect("second host"),
    ]);
    assert_eq!(policy.hosts().len(), 2);
    let task = tokio::spawn(async move {
        EgressService::new(policy)
            .execute(
                session('a'),
                request(ALLOWED_HOST),
                &[],
                &FakeResolver::new(&[PUBLIC_V4]),
                transport.as_ref(),
                &NoCredentials,
            )
            .await
    });
    tokio::time::timeout(TEST_START_TIMEOUT, pending.notified()).await.expect("second hop started");
    tokio::time::pause();
    tokio::time::advance(EGRESS_FIRST_REPLY_TIMEOUT).await;
    tokio::time::resume();
    let exchange = task.await.expect("exchange task").expect("exchange");
    assert!(exchange.response.is_err());
    assert_eq!(exchange.decisions.len(), 2);
    assert_eq!(exchange.decisions[0].host, ALLOWED_HOST);
    assert_eq!(exchange.decisions[0].status, Some(302));
    assert!(exchange.decisions[0].elapsed_ms.is_some());
    assert_eq!(exchange.decisions[1].host, OTHER_HOST);
    assert_eq!(exchange.decisions[1].decision, EgressDecision::ConnectFailed);
}

#[test]
fn allowed_host_connects_to_pinned_address_and_tls_name() {
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let connector = FakeConnector::new();
    let pinned = proxy.authorize(&id, &nonce, &request(ALLOWED_HOST), &resolver).unwrap();
    let (address, tls_host) = proxy.connect(&pinned, &resolver, &connector).unwrap();
    assert_eq!(address.ip(), PUBLIC_V4.parse::<IpAddr>().unwrap());
    assert_eq!(tls_host, ALLOWED_HOST);
    assert_eq!(connector.calls.get(), 1);
    assert_eq!(proxy.events().len(), 1);
    assert!(proxy.events().iter().all(|event| event.decision == EgressDecision::Allowed));
}

#[test]
fn public_ipv6_connects_to_pinned_address() {
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V6]);
    let connector = FakeConnector::new();
    let pinned = proxy.authorize(&id, &nonce, &request(ALLOWED_HOST), &resolver).unwrap();
    let (address, host) = proxy.connect(&pinned, &resolver, &connector).unwrap();
    assert_eq!(address.ip(), PUBLIC_V6.parse::<IpAddr>().unwrap());
    assert_eq!(host, ALLOWED_HOST);
    assert_eq!(connector.calls.get(), 1);
}

#[test]
fn failed_connector_records_failure_after_attempt() {
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let connector = FakeConnector::failing();
    let pinned = proxy.authorize(&id, &nonce, &request(ALLOWED_HOST), &resolver).unwrap();
    assert!(proxy.events().is_empty());
    assert_denied(proxy.connect(&pinned, &resolver, &connector));
    assert_eq!(connector.calls.get(), 1);
    assert_eq!(proxy.events().len(), 1);
    assert_eq!(proxy.events()[0].decision, EgressDecision::ConnectFailed);
}

#[test]
fn pinned_destination_requires_authorization() {
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let connector = FakeConnector::new();
    assert_denied(proxy.authorize(&id, &nonce, &request(OTHER_HOST), &resolver));
    assert_eq!(connector.calls.get(), 0);
    let pinned = proxy.authorize(&id, &nonce, &request(ALLOWED_HOST), &resolver).unwrap();
    assert_eq!(pinned.address().ip(), PUBLIC_V4.parse::<IpAddr>().unwrap());
    proxy.connect(&pinned, &resolver, &connector).unwrap();
    assert_eq!(connector.calls.get(), 1);
}

#[test]
fn proxy_events_are_bounded_and_report_drops() {
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    let attempts = MAX_EGRESS_EVENTS + 17;
    for _ in 0..attempts {
        assert_denied(proxy.authorize(&id, &nonce, &request(OTHER_HOST), &resolver));
    }
    assert_eq!(proxy.events().len(), MAX_EGRESS_EVENTS);
    assert_eq!(proxy.event_overflow().dropped, (attempts - MAX_EGRESS_EVENTS) as u64);
    assert!(
        proxy.events().iter().all(|event| {
            event.decision == EgressDecision::Refused(EgressRefusal::HostNotAllowed)
        })
    );
}

#[test]
fn gateway_events_are_bounded_and_report_drops() {
    let id = session('a');
    let (mut gateway, capability) = Gateway::new(id.clone()).unwrap();
    let attempts = MAX_EGRESS_EVENTS + 19;
    for _ in 0..attempts {
        gateway.open(&id, &capability).unwrap();
    }
    assert_eq!(gateway.events().len(), MAX_EGRESS_EVENTS);
    assert_eq!(gateway.event_overflow().dropped, (attempts - MAX_EGRESS_EVENTS) as u64);
    assert!(gateway.events().iter().all(|event| event.decision == EgressDecision::Allowed));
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
fn redirect_to_unlisted_host_is_refused() {
    let id = session('a');
    let (mut proxy, nonce) = EgressProxy::new(id.clone(), policy()).unwrap();
    let resolver = FakeResolver::new(&[PUBLIC_V4]);
    assert_denied(proxy.authorize_redirect(&id, &nonce, &request(OTHER_HOST), &resolver));
    assert_eq!(
        proxy.events()[0].decision,
        EgressDecision::Refused(EgressRefusal::RedirectNotAllowed)
    );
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
async fn codex_websocket_upgrade_headers_reach_the_pinned_model_route() {
    let service = EgressService::new(EgressPolicy::new(vec![
        AllowedHost::new(CHATGPT_MODEL_HOST, vec![EgressMethod::Get]).expect("model host"),
    ]));
    let transport = FakeHttpTransport::new(vec![reply(426, None)]);
    let exchange = service
        .execute(
            session('a'),
            EgressRequest {
                url: format!("https://{CHATGPT_MODEL_HOST}/backend-api/codex/responses"),
                method: EgressMethod::Get,
                account_id: MODEL_ACCOUNT_ID.to_owned(),
                headers: websocket_headers(),
            },
            &[],
            &FakeResolver::new(&[PUBLIC_V4]),
            &transport,
            &NoCredentials,
        )
        .await
        .expect("exchange");
    assert_eq!(exchange.response.expect("upstream response").status, 426);
    let calls = transport.calls.lock().expect("calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].headers, websocket_headers());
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
async fn upstream_websocket_rejects_unbound_accept_header() {
    let (response, server) = websocket_fixture("wrong-handshake").await;
    assert!(receive_upstream_websocket(response, WEBSOCKET_TEST_KEY).await.is_err());
    server.join().expect("server");
}
