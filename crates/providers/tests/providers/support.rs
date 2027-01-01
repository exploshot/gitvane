use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    RepositoryIdentity, RepositoryLocator,
};
use providers::transport::origin::InstanceOrigin;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use openssl::{
    asn1::Asn1Time,
    bn::BigNum,
    ec::{EcGroup, EcKey},
    hash::MessageDigest,
    nid::Nid,
    pkey::PKey,
    ssl::{SslAcceptor, SslMethod},
    x509::extension::{BasicConstraints, SubjectAlternativeName},
    x509::{X509, X509NameBuilder},
};
use providers::transport::{HttpTransport, ResponseFuture, TransportResult};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Request, StatusCode};
use serde_json::Value;

pub(super) struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    pub(super) requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    pub(super) fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    pub(super) fn assert_exhausted(&self, expected_requests: usize) {
        let population = self.request_count();
        assert!(population >= 1);
        assert_eq!(population, expected_requests);
        self.assert_consumed();
    }

    pub(super) fn assert_consumed(&self) {
        assert!(self.replies.lock().unwrap().is_empty());
    }

    pub(super) fn assert_zero_requests(&self) {
        let requests = self.requests.lock().unwrap();
        let population = requests.len();
        assert_eq!(population, 0);
        assert_eq!(requests.len(), 0);
    }

    pub(super) fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    pub(super) fn request_paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.url().path().to_owned())
            .collect()
    }

    pub(super) fn urls(&self) -> Vec<String> {
        self.requests.lock().unwrap().iter().map(|request| request.url().to_string()).collect()
    }

    pub(super) fn bodies(&self) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| {
                let bytes = request.body().and_then(|body| body.as_bytes()).unwrap();
                serde_json::from_slice(bytes).unwrap()
            })
            .collect()
    }

    pub(super) fn path_and_query(&self, index: usize) -> String {
        let requests = self.requests.lock().unwrap();
        let url = requests[index].url();
        format!("{}?{}", url.path(), url.query().unwrap_or_default())
    }

    pub(super) fn header(&self, index: usize, name: &str) -> Option<String> {
        self.requests.lock().unwrap()[index]
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_owned())
    }

    pub(super) fn header_count(&self, index: usize, name: &str) -> usize {
        self.requests.lock().unwrap()[index].headers().get_all(name).iter().count()
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

pub(super) fn client(
    scope: &providers::contract::identity::AccountScope,
    transport: Arc<dyn HttpTransport>,
    scheme: providers::contract::auth::AuthScheme,
    secret: &str,
) -> providers::transport::ApiClient {
    use providers::contract::auth::{ApiToken, BoundCredential};
    use providers::transport::{ApiClient, SpendCaller};
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        scheme,
        ApiToken::new(secret).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap()
}

pub(super) fn response(value: Value) -> TransportResult {
    Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

pub(super) fn instance(kind: ProviderKind, deployment: Deployment) -> ProviderInstance {
    let (api, web) = match (kind, deployment) {
        (ProviderKind::GitHub, Deployment::Cloud) => {
            ("https://api.github.com", "https://github.com")
        }
        (ProviderKind::GitHub, Deployment::SelfHosted) => {
            ("https://enterprise.test:8443/api/v3", "https://enterprise.test:8443")
        }
        (ProviderKind::GitLab, Deployment::Cloud) => {
            ("https://gitlab.com/api/v4", "https://gitlab.com")
        }
        (ProviderKind::GitLab, Deployment::SelfHosted) => {
            ("https://gitlab.test:8443/forge/api/v4", "https://gitlab.test:8443/forge")
        }
        (ProviderKind::Forgejo, Deployment::Cloud) => {
            ("https://codeberg.org/api/v1", "https://codeberg.org")
        }
        (ProviderKind::Forgejo, Deployment::SelfHosted) => {
            ("https://forgejo.test:8443/forge/api/v1", "https://forgejo.test:8443/forge")
        }
    };
    ProviderInstance::new(
        kind,
        deployment,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    )
}

pub(super) fn cloud_scope(kind: ProviderKind, account: &str) -> AccountScope {
    AccountScope::new(instance(kind, Deployment::Cloud), AccountId::new(account).unwrap())
}

pub(super) fn project_identity(scope: &AccountScope) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}

pub(super) fn empty_reply(status: StatusCode, pairs: &[(&str, &str)]) -> TransportResult {
    text_reply(status, "{}", pairs)
}

pub(super) fn text_reply(
    status: StatusCode,
    body: &str,
    pairs: &[(&str, &str)],
) -> TransportResult {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    Ok(providers::transport::HttpResponse { status, headers, body: body.as_bytes().to_vec() })
}

pub(super) fn certificate(expired: bool) -> (SslAcceptor, Vec<u8>) {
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
        .set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap())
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
