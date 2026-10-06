use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;

use providers::egress::{
    AllowedHost, Connector, CredentialAttachment, EgressDecision, EgressMethod, EgressPolicy,
    EgressProxy, EgressRefusal, EgressRequest, EgressService, Gateway, HttpFuture, HttpResponse,
    HttpTransport, MAX_EGRESS_EVENTS, PinnedDestination, ProfileCredentials, Resolver,
};
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderName, HeaderValue},
};
use shared_errors::{MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

const ALLOWED_HOST: &str = "api.example.test";
const OTHER_HOST: &str = "elsewhere.example.test";
const PUBLIC_V4: &str = "8.8.8.8";
const PUBLIC_V6: &str = "2606:4700:4700::1111";
const OTHER_PUBLIC_V4: &str = "9.9.9.9";
const FIRST_ACCOUNT: &str = "101";
const SECOND_ACCOUNT: &str = "202";

struct FakeResolver {
    answers: RefCell<Vec<IpAddr>>,
}

impl FakeResolver {
    fn new(addresses: &[&str]) -> Self {
        Self {
            answers: RefCell::new(
                addresses.iter().map(|address| address.parse().unwrap()).collect(),
            ),
        }
    }

    fn set(&self, addresses: &[&str]) {
        *self.answers.borrow_mut() =
            addresses.iter().map(|address| address.parse().unwrap()).collect();
    }
}

impl Resolver for FakeResolver {
    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>> {
        Ok(self.answers.borrow().clone())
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

struct FakeHttpTransport {
    replies: Mutex<VecDeque<HttpResponse>>,
    calls: Mutex<Vec<(SocketAddr, String, Option<HeaderValue>)>>,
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
        _request: &'a EgressRequest,
        _body: &'a [u8],
        authorization: Option<(HeaderName, HeaderValue)>,
    ) -> HttpFuture<'a> {
        if let Some((name, _)) = &authorization {
            assert_eq!(name, &AUTHORIZATION);
        }
        self.calls.lock().expect("calls").push((
            destination.address(),
            destination.tls_host().to_owned(),
            authorization.map(|(_, value)| value),
        ));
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
    HttpResponse { status, location: location.map(str::to_owned), body: b"ok".to_vec() }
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
    assert_eq!(calls[0].0.ip(), PUBLIC_V4.parse::<IpAddr>().expect("address"));
    assert_eq!(calls[0].1, ALLOWED_HOST);
    assert_eq!(calls[0].2, Some(HeaderValue::from_static("Bearer host-only-secret")));
    assert_eq!(
        credentials.hosts.lock().expect("hosts").as_slice(),
        &[format!("{ALLOWED_HOST}|{FIRST_ACCOUNT}")]
    );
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
