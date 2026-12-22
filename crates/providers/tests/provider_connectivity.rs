use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::capability::Capability;
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::github::GithubAdapter;
use providers::transport::ApiClient;
use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::next_page;
use providers::transport::{HttpTransport, ReqwestTransport, SpendCaller, TransportConfig};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, LINK};
use reqwest::{Method, Request, Url};

const SECRET: &str = "local-fixture-token";
const SOCKET_TIMEOUT: Duration = Duration::from_secs(2);
const RESPONSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
const GHES_USER: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n{\"id\":1}";
const GHES_META: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 30\r\nConnection: close\r\n\r\n{\"installed_version\":\"3.21.0\"}";
const PROXY_REJECTION: &[u8] = b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=fixture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

fn certificate(expired: bool) -> (SslAcceptor, Vec<u8>) {
    let key = PKey::from_ec_key(
        EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap(),
    )
    .unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "localhost").unwrap();
    let name = name.build();
    let mut certificate = X509::builder().unwrap();
    certificate.set_version(2).unwrap();
    certificate
        .set_serial_number(&BigNum::from_u32(58).unwrap().to_asn1_integer().unwrap())
        .unwrap();
    certificate.set_subject_name(&name).unwrap();
    certificate.set_issuer_name(&name).unwrap();
    certificate.set_pubkey(&key).unwrap();
    if expired {
        certificate.set_not_before(&Asn1Time::from_unix(1).unwrap()).unwrap();
        certificate.set_not_after(&Asn1Time::from_unix(2).unwrap()).unwrap();
    } else {
        certificate.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
        certificate.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
    }
    certificate.append_extension(BasicConstraints::new().critical().ca().build().unwrap()).unwrap();
    let names = SubjectAlternativeName::new()
        .dns("localhost")
        .build(&certificate.x509v3_context(None, None))
        .unwrap();
    certificate.append_extension(names).unwrap();
    certificate.sign(&key, MessageDigest::sha256()).unwrap();
    let certificate = certificate.build();
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls_server()).unwrap();
    acceptor.set_certificate(&certificate).unwrap();
    acceptor.set_private_key(&key).unwrap();
    acceptor.check_private_key().unwrap();
    (acceptor.build(), certificate.to_pem().unwrap())
}

fn read_headers(stream: &mut impl Read) -> Vec<u8> {
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        assert!(headers.len() < 16_384);
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        headers.push(byte[0]);
    }
    headers
}

struct LocalTls {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    worker: thread::JoinHandle<()>,
}

impl LocalTls {
    fn start(expired: bool) -> (Self, Vec<u8>) {
        Self::with_reply(expired, RESPONSE)
    }

    fn with_reply(expired: bool, reply: &'static [u8]) -> (Self, Vec<u8>) {
        Self::with_replies(expired, |_| vec![reply.to_vec()])
    }

    fn with_replies(
        expired: bool,
        replies: impl FnOnce(SocketAddr) -> Vec<Vec<u8>>,
    ) -> (Self, Vec<u8>) {
        let (acceptor, pem) = certificate(expired);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let replies = replies(address);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let worker = thread::spawn(move || {
            for reply in replies {
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(SOCKET_TIMEOUT)).unwrap();
                stream.set_write_timeout(Some(SOCKET_TIMEOUT)).unwrap();
                if let Ok(mut stream) = acceptor.accept(stream) {
                    recorded.lock().unwrap().push(read_headers(&mut stream));
                    stream.write_all(&reply).unwrap();
                }
            }
        });
        (Self { address, requests, worker }, pem)
    }

    fn url(&self) -> Url {
        Url::parse(&format!("https://localhost:{}/git/api/v4/user", self.address.port())).unwrap()
    }

    fn finish(self) -> Vec<Vec<u8>> {
        self.worker.join().unwrap();
        Arc::try_unwrap(self.requests).unwrap().into_inner().unwrap()
    }
}

#[tokio::test]
async fn github_enterprise_verifies_prefixed_origin_port_and_capabilities_over_tls() {
    let (server, pem) =
        LocalTls::with_replies(false, |_| vec![GHES_USER.to_vec(), GHES_META.to_vec()]);
    let web = InstanceOrigin::parse(&format!("https://localhost:{}/forge", server.address.port()))
        .unwrap();
    let api =
        InstanceOrigin::parse(&format!("https://localhost:{}/forge/api/v3", server.address.port()))
            .unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitHub, Deployment::SelfHosted, api.clone(), web);
    let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
    let credential =
        BoundCredential::new(scope, api, AuthScheme::Bearer, ApiToken::new(SECRET).unwrap())
            .unwrap();
    let transport = Arc::new(
        ReqwestTransport::new(TransportConfig {
            trusted_root_pem: vec![pem],
            ..Default::default()
        })
        .unwrap(),
    );
    let adapter = GithubAdapter::new(
        ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap(),
    )
    .unwrap();
    let version = adapter.verify_connection().await.unwrap();
    let capabilities = adapter.capabilities_for_version(&version).unwrap();
    assert_eq!(version.release(), Some("3.21.0"));
    assert!(capabilities.supports(Capability::ChangeRequestList));
    assert!(!capabilities.supports(Capability::NativeStacks));
    let requests = server.finish();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].starts_with(b"GET /forge/api/v3/user HTTP/1.1\r\n"));
    assert!(requests[1].starts_with(b"GET /forge/api/v3/meta HTTP/1.1\r\n"));
    assert!(
        requests
            .iter()
            .all(|headers| headers.windows(SECRET.len()).any(|window| window == SECRET.as_bytes()))
    );
}

fn request(url: Url) -> Request {
    Request::new(Method::GET, url)
}

#[tokio::test]
async fn unknown_ca_and_expired_certificate_are_refused() {
    let (unknown, _) = LocalTls::start(false);
    let plain = ReqwestTransport::new(TransportConfig::default()).unwrap();
    let fault = plain.send(request(unknown.url())).await.err().unwrap();
    assert_eq!(fault.failure, ConnectionFailure::Trust);
    assert!(unknown.finish().is_empty());

    let (expired, pem) = LocalTls::start(true);
    let trusted = ReqwestTransport::new(TransportConfig {
        trusted_root_pem: vec![pem],
        ..Default::default()
    })
    .unwrap();
    let fault = trusted.send(request(expired.url())).await.err().unwrap();
    assert_eq!(fault.failure, ConnectionFailure::Trust);
    assert!(expired.finish().is_empty());
}

#[tokio::test]
async fn proxy_authentication_refusal_is_distinct_and_does_not_receive_api_token() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(SOCKET_TIMEOUT)).unwrap();
        let headers = read_headers(&mut stream);
        stream.write_all(PROXY_REJECTION).unwrap();
        headers
    });
    let transport = ReqwestTransport::new(TransportConfig {
        proxy: Some(format!("http://{address}")),
        ..Default::default()
    })
    .unwrap();
    let mut request = request(Url::parse("https://localhost:8443/git/api/v4/user").unwrap());
    request.headers_mut().insert(AUTHORIZATION, HeaderValue::from_str(SECRET).unwrap());
    let fault = transport.send(request).await.err().unwrap();
    assert_eq!(fault.failure, ConnectionFailure::ProxyAuthentication);
    assert!(!format!("{fault:?}").contains(SECRET));
    let headers = worker.join().unwrap();
    assert!(headers.starts_with(b"CONNECT localhost:8443 HTTP/1.1\r\n"));
    assert!(!headers.windows(SECRET.len()).any(|window| window == SECRET.as_bytes()));
}

#[test]
fn configured_origins_bind_credentials_and_pagination_to_port_and_base_path() {
    let api = InstanceOrigin::parse("https://localhost:8443/git/api/v4").unwrap();
    let web = InstanceOrigin::parse("https://localhost:8443/git").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitLab, Deployment::SelfHosted, api.clone(), web);
    let scope = AccountScope::new(instance, AccountId::new("42").unwrap());
    let credential = BoundCredential::new(
        scope,
        api.clone(),
        AuthScheme::GitLabPrivateToken,
        ApiToken::new(SECRET).unwrap(),
    )
    .unwrap();
    let endpoint = api.resolve(&["projects"], &[]).unwrap();
    assert_eq!(endpoint.as_str(), "https://localhost:8443/git/api/v4/projects");
    let (_, authorization) = credential.authorize(&endpoint).unwrap();
    assert!(authorization.is_sensitive());
    assert!(!endpoint.as_str().contains(SECRET));
    let graphql = api.gitlab_graphql_url().unwrap();
    assert_eq!(graphql.as_str(), "https://localhost:8443/git/api/graphql");
    assert!(credential.authorize(&graphql).is_ok());
    assert!(
        credential
            .authorize(&Url::parse("https://localhost:9443/git/api/v4/projects").unwrap())
            .is_err()
    );
    assert!(
        credential
            .authorize(&Url::parse("https://localhost:8443/other/projects").unwrap())
            .is_err()
    );
    assert!(
        credential
            .authorize(&Url::parse("https://other.test/git/api/v4/projects").unwrap())
            .is_err()
    );

    let mut headers = HeaderMap::new();
    headers.insert(
        LINK,
        HeaderValue::from_static("<https://localhost:8443/git/api/v4/projects?page=2>; rel=next"),
    );
    assert_eq!(next_page(&headers, &api).unwrap().unwrap().path(), endpoint.path());
    headers.insert(
        LINK,
        HeaderValue::from_static("<https://other.test/git/api/v4/projects?page=2>; rel=next"),
    );
    assert!(next_page(&headers, &api).is_err());
    headers.insert(
        LINK,
        HeaderValue::from_static("<https://localhost:8443/other/projects?page=2>; rel=next"),
    );
    assert!(next_page(&headers, &api).is_err());
}

#[tokio::test]
async fn relay_watch_tls_rejects_untrusted_certificate_before_sending_token() {
    use git_engine::network_timeouts::NetworkTimeouts;
    use providers::gitvane_account::RelayOrigin;
    use providers::oauth::secret::OAuthSecret;
    use providers::relay_watch::RelayWatch;
    use shared_errors::{Error, RelayWatchError};

    let (acceptor, _) = certificate(false);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = RelayOrigin::parse(&format!(
        "https://localhost:{}/",
        listener.local_addr().unwrap().port()
    ))
    .unwrap();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(SOCKET_TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(SOCKET_TIMEOUT)).unwrap();
        assert!(acceptor.accept(stream).is_err());
    });
    let limits = NetworkTimeouts::from_overrides(Some("1000"), Some("1000")).unwrap();
    let error = RelayWatch::connect(&origin, &OAuthSecret::new(SECRET).unwrap(), &limits)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, Error::RelayWatch { reason: RelayWatchError::Transport }));
    assert!(!format!("{error:?} {error}").contains(SECRET));
    server.join().unwrap();
}
