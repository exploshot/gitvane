pub mod backoff;
pub mod bounded;
pub mod diagnostics;
pub mod freshness;
pub mod jitter;
pub mod origin;
pub mod pagination;
pub mod rate_limit;
pub mod refresh;
pub mod validators;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use reqwest::{
    header::{HeaderMap, HeaderValue, ACCEPT, CONTENT_TYPE, USER_AGENT},
    Method, Request, StatusCode, Url,
};
use serde_json::Value;
use shared_errors::{Error, Result};

use crate::contract::{
    auth::BoundCredential,
    dto::{WriteOutcome, UNCERTAIN_WRITE},
    identity::{AccountScope, ProviderKind},
};
use diagnostics::{classify_status, classify_transport, ErrorSignature};
use pagination::{next_page, Page, PageCursor, RateLimit};

pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
pub const MAX_CERTIFICATE_BYTES: usize = 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_TIMEOUT: Duration = Duration::from_secs(120);
const USER_AGENT_VALUE: &str = "GitVane/0.1";
const JSON_CONTENT_TYPE: &str = "application/json";
const GITHUB_ACCEPT: &str = "application/vnd.github+json";
const GITHUB_VERSION: &str = "2022-11-28";

pub struct TransportConfig {
    pub timeout: Duration,
    pub proxy: Option<String>,
    pub trusted_root_pem: Vec<Vec<u8>>,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self { timeout: DEFAULT_TIMEOUT, proxy: None, trusted_root_pem: Vec::new() }
    }
}

pub struct HttpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub type ResponseFuture<'a> = Pin<Box<dyn Future<Output = Result<HttpResponse>> + Send + 'a>>;

pub trait HttpTransport: Send + Sync {
    fn send(&self, request: Request) -> ResponseFuture<'_>;
}

pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    pub fn new(config: TransportConfig) -> Result<Self> {
        if config.timeout.is_zero() || config.timeout > MAX_TIMEOUT {
            return Err(invalid("provider timeout is outside the supported range"));
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .https_only(true)
            .timeout(config.timeout)
            .connect_timeout(CONNECT_TIMEOUT)
            .no_proxy();
        if let Some(proxy) = config.proxy {
            let url = Url::parse(&proxy).map_err(|_| invalid("invalid provider proxy origin"))?;
            if !matches!(url.scheme(), "https" | "http")
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || url.path() != "/"
            {
                return Err(invalid(
                    "provider proxy must be an HTTP(S) origin without credentials",
                ));
            }
            builder = builder.proxy(
                reqwest::Proxy::all(url.as_str())
                    .map_err(|_| invalid("invalid provider proxy origin"))?,
            );
        }
        let certificate_bytes: usize = config.trusted_root_pem.iter().map(Vec::len).sum();
        if certificate_bytes > MAX_CERTIFICATE_BYTES {
            return Err(invalid("provider CA bundle exceeds its size limit"));
        }
        for certificate in config.trusted_root_pem {
            let certificate = reqwest::Certificate::from_pem(&certificate)
                .map_err(|_| invalid("invalid provider CA certificate"))?;
            builder = builder.tls_certs_merge([certificate]);
        }
        let client = builder.build().map_err(|error| transport_error(&error))?;
        Ok(Self { client })
    }
}

impl HttpTransport for ReqwestTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let mut response =
                self.client.execute(request).await.map_err(|error| transport_error(&error))?;
            if response.content_length().is_some_and(|size| size > MAX_RESPONSE_BYTES as u64) {
                return Err(invalid("provider response exceeds its size limit"));
            }
            let status = response.status();
            let headers = response.headers().clone();
            let mut body = Vec::new();
            while let Some(chunk) =
                response.chunk().await.map_err(|error| transport_error(&error))?
            {
                if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                    return Err(invalid("provider response exceeds its size limit"));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(HttpResponse { status, headers, body })
        })
    }
}

pub struct ApiClient {
    credential: BoundCredential,
    transport: Arc<dyn HttpTransport>,
    session: Option<Arc<crate::oauth::session::OAuthSession>>,
}

impl ApiClient {
    pub fn new(credential: BoundCredential, transport: Arc<dyn HttpTransport>) -> Self {
        Self { credential, transport, session: None }
    }

    pub fn with_session(
        mut self,
        session: Arc<crate::oauth::session::OAuthSession>,
    ) -> Result<Self> {
        if session.scope() != self.credential.scope() {
            return Err(invalid("OAuth session does not belong to this provider account"));
        }
        self.session = Some(session);
        Ok(self)
    }

    pub fn session(&self) -> Option<&Arc<crate::oauth::session::OAuthSession>> {
        self.session.as_ref()
    }

    pub async fn authenticate(mut self) -> Result<(Self, String)> {
        let value = self.get(&["user"]).await?;
        let id = crate::contract::identity::AccountId::new(
            &crate::wire::count(&value, "id")?.to_string(),
        )?;
        let login = crate::wire::text(
            &value,
            match self.scope().instance().kind() {
                ProviderKind::GitHub => "login",
                ProviderKind::GitLab => "username",
            },
        )?;
        self.credential.bind_account(id);
        Ok((self, login))
    }

    pub fn save_credential(
        &self,
        store: &dyn crate::contract::auth::ApiCredentialStore,
    ) -> Result<()> {
        self.credential.save(store)
    }

    pub fn scope(&self) -> &AccountScope {
        self.credential.scope()
    }

    pub async fn get(&self, segments: &[&str]) -> Result<Value> {
        let url = self.credential.origin().resolve(segments, &[])?;
        let response = self.request(Method::GET, url, None).await?;
        self.check_status(&response)?;
        decode_response(&response)
    }

    pub async fn get_capability(
        &self,
        segments: &[&str],
        capability: crate::contract::capability::Capability,
    ) -> Result<crate::contract::capability::CapabilityOutcome<Value>> {
        let url = self.credential.origin().resolve(segments, &[])?;
        let response = self.request(Method::GET, url, None).await?;
        if matches!(
            response.status,
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
        ) {
            return Ok(crate::contract::capability::CapabilityOutcome::unavailable(capability));
        }
        self.check_status(&response)?;
        Ok(crate::contract::capability::CapabilityOutcome::Available(decode_response(&response)?))
    }

    pub async fn page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        cursor: PageCursor,
    ) -> Result<Page<Value>> {
        let endpoint = self.credential.origin().resolve(segments, query)?;
        let url = match cursor {
            PageCursor::First => endpoint.clone(),
            PageCursor::Next(url) => {
                self.credential.origin().accept(&url)?;
                validate_page_url(&endpoint, &url)?;
                url
            }
        };
        let response = self.request(Method::GET, url.clone(), None).await?;
        self.check_status(&response)?;
        let next = next_page(&response.headers, self.credential.origin())?;
        if let Some(next) = &next {
            validate_page_url(&endpoint, next)?;
            if next == &url {
                return Err(invalid("pagination cursor repeated the provider page"));
            }
        }
        let value = decode_response(&response)?;
        let items = match self.scope().instance().kind() {
            ProviderKind::GitHub if value.is_object() && value.get("check_runs").is_some() => {
                crate::wire::list(&value, "check_runs")?.clone()
            }
            _ => crate::wire::root_list(&value, "items")?.clone(),
        };
        Ok(Page { items, next, rate_limit: RateLimit::from_headers(&response.headers)? })
    }

    pub async fn post(&self, segments: &[&str], payload: Value) -> Result<WriteOutcome<Value>> {
        let url = self.credential.origin().resolve(segments, &[])?;
        let bytes = serde_json::to_vec(&payload)
            .map_err(|_| invalid("provider request could not be encoded"))?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(invalid("provider request exceeds its size limit"));
        }
        let response = match self.request(Method::POST, url, Some(bytes)).await {
            Ok(response) => response,
            Err(error) => {
                return Ok(WriteOutcome::Uncertain {
                    detail: format!("{UNCERTAIN_WRITE}: {error}"),
                })
            }
        };
        if response.status.is_server_error() {
            return Ok(WriteOutcome::uncertain());
        }
        self.check_status(&response)?;
        match decode_response(&response) {
            Ok(value) => Ok(WriteOutcome::Confirmed(value)),
            Err(error) => {
                Ok(WriteOutcome::Uncertain { detail: format!("{UNCERTAIN_WRITE}: {error}") })
            }
        }
    }

    async fn request(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
    ) -> Result<HttpResponse> {
        let (name, value) = match &self.session {
            None => self.credential.authorize(&url)?,
            Some(session) => {
                let token = session.access_token().await?;
                self.credential.authorize_with(&url, &token)?
            }
        };
        let mut request = Request::new(method, url);
        let headers = request.headers_mut();
        headers.insert(name, value);
        headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));
        match self.scope().instance().kind() {
            ProviderKind::GitHub => {
                headers.insert(ACCEPT, HeaderValue::from_static(GITHUB_ACCEPT));
                headers.insert("x-github-api-version", HeaderValue::from_static(GITHUB_VERSION));
            }
            ProviderKind::GitLab => {
                headers.insert(ACCEPT, HeaderValue::from_static(JSON_CONTENT_TYPE));
            }
        }
        if let Some(body) = body {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static(JSON_CONTENT_TYPE));
            *request.body_mut() = Some(body.into());
        }
        self.transport.send(request).await
    }

    fn check_status(&self, response: &HttpResponse) -> Result<()> {
        match classify_status(response.status, &response.headers) {
            Some(failure) => Err(Error::Provider {
                provider: self.scope().instance().kind().label().to_string(),
                detail: failure.detail().to_string(),
            }),
            None => Ok(()),
        }
    }
}

fn validate_page_url(endpoint: &Url, candidate: &Url) -> Result<()> {
    if candidate.path() != endpoint.path() {
        return Err(invalid("pagination cursor changed the provider endpoint"));
    }
    let mut fixed: Vec<_> = endpoint.query_pairs().collect();
    fixed.sort();
    let mut actual = Vec::new();
    let mut page_seen = false;
    for (key, value) in candidate.query_pairs() {
        if key == "page" {
            if page_seen || value.parse::<u64>().map_or(true, |page| page == 0) {
                return Err(invalid("pagination cursor has an invalid page"));
            }
            page_seen = true;
        } else {
            actual.push((key, value));
        }
    }
    actual.sort();
    if actual != fixed {
        return Err(invalid("pagination cursor changed the provider query filters"));
    }
    Ok(())
}

fn decode_response(response: &HttpResponse) -> Result<Value> {
    if response.body.len() > MAX_RESPONSE_BYTES {
        return Err(invalid("provider response exceeds its size limit"));
    }
    serde_json::from_slice(&response.body)
        .map_err(|_| invalid("provider response is not valid JSON"))
}

fn transport_error(error: &reqwest::Error) -> Error {
    let failure = classify_transport(&ErrorSignature::from_transport_error(error));
    Error::Provider { provider: "transport".to_string(), detail: failure.detail().to_string() }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}
