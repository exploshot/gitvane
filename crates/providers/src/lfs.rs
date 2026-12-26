use std::net::SocketAddr;
use std::time::Duration;

use git_engine::{GitCredential, LfsEndpointSource, LfsObject};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use reqwest::{Method, Request, StatusCode, Url};
use shared_errors::{Error, JobCancellationCause, LfsDownloadRefusal, Result};

use crate::egress::forbidden;
use crate::transport::{HttpTransport, ReqwestTransport};
use address::{AddressClass, address_class};

pub mod address;
pub mod agent;
pub mod checkout;

const LFS_BATCH_PATH_SUFFIX: &str = "/objects/batch";
const LFS_MEDIA_TYPE: &str = "application/vnd.git-lfs+json";
const LFS_OPERATION_DOWNLOAD: &str = "download";
const LFS_OPERATION_UPLOAD: &str = "upload";
const LFS_TRANSFER_BASIC: &str = "basic";
const LFS_HASH_ALGO_SHA256: &str = "sha256";
const MAX_BATCH_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_HOST_BYTES: usize = 253;
const MAX_HREF_BYTES: usize = 8 * 1024;
const MAX_STORAGE_HEADERS: usize = 16;
const MAX_STORAGE_HEADER_NAME_BYTES: usize = 64;
const MAX_STORAGE_HEADER_VALUE_BYTES: usize = 8 * 1024;
const NOT_FOUND_CODE: u32 = 404;
const GONE_CODE: u32 = 410;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DNS_TIMEOUT: Duration = Duration::from_secs(10);
const RESPONSE_HEADER_TIMEOUT: Duration = Duration::from_secs(30);
const OBJECT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MINIMUM_THROUGHPUT_GRACE: Duration = Duration::from_secs(60);
const MINIMUM_THROUGHPUT_BYTES_PER_SEC: u64 = 8 * 1024;
const CANCEL_REASON: &str = "lfs object download was cancelled";
const AUTHORIZATION_HEADER_NAME: &str = "authorization";

fn refusal(host: &str, reason: LfsDownloadRefusal) -> Error {
    Error::LfsDownload { host: Some(host.to_owned()), reason }
}

pub struct LfsEndpoint {
    url: Url,
    host: String,
    foreign: bool,
    allowed_storage: Option<String>,
    reach: Option<Reach>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    Outside,
    Inside,
}

impl LfsEndpoint {
    pub fn new(source: &LfsEndpointSource, allowed_storage: Option<&str>) -> Result<Self> {
        let url = Url::parse(source.url())
            .map_err(|_| refusal(source.remote().host(), LfsDownloadRefusal::EndpointInvalid))?;
        let host = url
            .host_str()
            .ok_or_else(|| refusal(source.remote().host(), LfsDownloadRefusal::EndpointInvalid))?
            .to_owned();
        Ok(Self {
            url,
            host,
            foreign: source.is_foreign(),
            allowed_storage: allowed_storage.map(str::to_owned),
            reach: None,
        })
    }

    pub fn confirmed(self, reach: Reach, may_sign_in: bool) -> Self {
        Self { foreign: !may_sign_in, reach: Some(reach), ..self }
    }

    pub async fn reach(&self) -> Result<Reach> {
        self.reach_of(&resolved(&self.url, self).await?)
    }

    fn reach_of(&self, addresses: &[SocketAddr]) -> Result<Reach> {
        let mut reach = Reach::Outside;
        for address in addresses {
            match address_class(address.ip()) {
                AddressClass::Public => {}
                AddressClass::Never => {
                    return Err(refusal(self.host(), LfsDownloadRefusal::StorageAddressRefused));
                }
                _ => reach = Reach::Inside,
            }
        }
        Ok(reach)
    }

    pub async fn transport(&self, trust: &LfsTrust) -> Result<ReqwestTransport> {
        let addresses = resolve_and_pin(&self.url, self).await?;
        Ok(ReqwestTransport::from_client(storage_client(&self.url, &addresses, trust, self)?))
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    fn port(&self) -> Option<u16> {
        self.url.port_or_known_default()
    }
}

fn batch_url(server: &Url) -> Url {
    let mut url = server.clone();
    let trimmed_path = url.path().trim_end_matches('/').to_owned();
    url.set_path(&format!("{trimmed_path}{LFS_BATCH_PATH_SUFFIX}"));
    url
}

fn status_refusal(status: StatusCode) -> Option<LfsDownloadRefusal> {
    match status {
        StatusCode::UNAUTHORIZED => Some(LfsDownloadRefusal::SignInRefused),
        StatusCode::FORBIDDEN => Some(LfsDownloadRefusal::AccessRefused),
        StatusCode::TOO_MANY_REQUESTS => Some(LfsDownloadRefusal::RateLimited),
        status if status.is_success() => None,
        _ => Some(LfsDownloadRefusal::StorageRefused),
    }
}

pub struct LfsTrust {
    trusted_root_pem: Vec<Vec<u8>>,
}

impl LfsTrust {
    pub fn new(trusted_root_pem: Vec<Vec<u8>>) -> Self {
        Self { trusted_root_pem }
    }

    pub fn none() -> Self {
        Self { trusted_root_pem: Vec::new() }
    }
}

pub trait LfsProgress: Send + Sync {
    fn received(&self, bytes: u64);
    fn cancelled(&self) -> bool;
}

pub struct DownloadAction {
    href: Url,
    headers: Vec<(HeaderName, HeaderValue)>,
}

#[derive(serde::Serialize)]
struct BatchRequestBody<'a> {
    operation: &'static str,
    transfers: Vec<&'a str>,
    hash_algo: &'static str,
    objects: Vec<BatchRequestObject<'a>>,
}

impl<'a> BatchRequestBody<'a> {
    fn upload(objects: impl IntoIterator<Item = &'a LfsObject>) -> Self {
        Self { operation: LFS_OPERATION_UPLOAD, ..Self::download(objects, []) }
    }

    fn download(
        objects: impl IntoIterator<Item = &'a LfsObject>,
        agents: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        Self {
            operation: LFS_OPERATION_DOWNLOAD,
            transfers: agents.into_iter().chain([LFS_TRANSFER_BASIC]).collect(),
            hash_algo: LFS_HASH_ALGO_SHA256,
            objects: objects
                .into_iter()
                .map(|object| BatchRequestObject { oid: object.oid(), size: object.size() })
                .collect(),
        }
    }
}

#[derive(serde::Serialize)]
struct BatchRequestObject<'a> {
    oid: &'a str,
    size: u64,
}

#[derive(serde::Deserialize)]
struct BatchResponseBody {
    #[serde(default)]
    transfer: Option<String>,
    #[serde(default)]
    hash_algo: Option<String>,
    objects: Vec<BatchResponseObject>,
}

impl BatchResponseBody {
    fn is_basic_sha256(&self) -> bool {
        self.transfer.as_ref().is_none_or(|transfer| transfer == LFS_TRANSFER_BASIC)
            && self.is_sha256()
    }

    fn is_sha256(&self) -> bool {
        self.hash_algo.as_ref().is_none_or(|algo| algo == LFS_HASH_ALGO_SHA256)
    }
}

#[derive(serde::Deserialize)]
struct BatchResponseObject {
    oid: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    authenticated: Option<bool>,
    #[serde(default)]
    actions: Option<BatchResponseActions>,
    #[serde(default)]
    error: Option<BatchResponseError>,
}

#[derive(serde::Deserialize)]
struct BatchResponseActions {
    #[serde(default)]
    download: Option<BatchResponseAction>,
    #[serde(default)]
    upload: Option<BatchResponseAction>,
    #[serde(default)]
    verify: Option<BatchResponseAction>,
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct BatchResponseAction {
    href: String,
    #[serde(default)]
    header: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_in: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct BatchResponseError {
    code: u32,
}

impl BatchResponseError {
    fn refusal(&self) -> LfsDownloadRefusal {
        match self.code {
            NOT_FOUND_CODE | GONE_CODE => LfsDownloadRefusal::NotOnServer,
            _ => LfsDownloadRefusal::StorageRefused,
        }
    }
}

pub async fn request_download(
    transport: &dyn HttpTransport,
    endpoint: &LfsEndpoint,
    credential: Option<&GitCredential>,
    object: &LfsObject,
) -> Result<DownloadAction> {
    let credential = if endpoint.foreign { None } else { credential };
    let mut request = Request::new(Method::POST, batch_url(&endpoint.url));
    *request.timeout_mut() = Some(RESPONSE_HEADER_TIMEOUT);
    request.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(LFS_MEDIA_TYPE));
    request.headers_mut().insert(ACCEPT, HeaderValue::from_static(LFS_MEDIA_TYPE));
    let mut sent_authorization = None;
    if let Some(credential) = credential {
        let header = credential.basic_authorization()?;
        let mut value = HeaderValue::from_bytes(header.as_ascii())
            .map_err(|_| refusal(endpoint.host(), LfsDownloadRefusal::SignInRefused))?;
        value.set_sensitive(true);
        sent_authorization = Some(header.as_ascii().to_vec());
        request.headers_mut().insert(AUTHORIZATION, value);
    }
    let encoded = serde_json::to_vec(&BatchRequestBody::download([object], []))
        .map_err(|_| refusal(endpoint.host(), LfsDownloadRefusal::AnswerInvalid))?;
    *request.body_mut() = Some(encoded.into());
    let sent = transport.send(request).await;
    let result = match &sent {
        Ok(response) => {
            parse_batch_response(endpoint, response, sent_authorization.as_deref(), object)
        }
        Err(fault) => Err(fault.error.clone()),
    };
    if let Some(mut sent_authorization) = sent_authorization {
        sent_authorization.fill(0);
    }
    result
}

fn parse_batch_response(
    endpoint: &LfsEndpoint,
    response: &crate::transport::HttpResponse,
    sent_authorization: Option<&[u8]>,
    object: &LfsObject,
) -> Result<DownloadAction> {
    let invalid = || refusal(endpoint.host(), LfsDownloadRefusal::AnswerInvalid);
    if let Some(reason) = status_refusal(response.status) {
        return Err(refusal(endpoint.host(), reason));
    }
    if response.body.len() > MAX_BATCH_RESPONSE_BYTES {
        return Err(invalid());
    }
    let parsed: BatchResponseBody =
        serde_json::from_slice(&response.body).map_err(|_| invalid())?;
    if !parsed.is_basic_sha256() {
        return Err(invalid());
    }
    let [answer] = <[BatchResponseObject; 1]>::try_from(parsed.objects).map_err(|_| invalid())?;
    if answer.oid != object.oid() || answer.size != Some(object.size()) {
        return Err(invalid());
    }
    if let Some(error) = answer.error {
        return Err(refusal(endpoint.host(), error.refusal()));
    }
    let action = answer.actions.and_then(|actions| actions.download).ok_or_else(invalid)?;
    if action.href.len() > MAX_HREF_BYTES {
        return Err(invalid());
    }
    let href = Url::parse(&action.href).map_err(|_| invalid())?;
    if href.scheme() != "https"
        || !href.username().is_empty()
        || href.password().is_some()
        || href.fragment().is_some()
    {
        return Err(invalid());
    }
    let href_host = href.host_str().ok_or_else(invalid)?.to_owned();
    if href_host.len() > MAX_HOST_BYTES {
        return Err(invalid());
    }
    let same_origin = href_host.eq_ignore_ascii_case(endpoint.host())
        && href.port_or_known_default() == endpoint.port();
    if action.header.len() > MAX_STORAGE_HEADERS {
        return Err(refusal(endpoint.host(), LfsDownloadRefusal::StorageHeadersRefused));
    }
    let mut headers = Vec::with_capacity(action.header.len());
    for (name, value) in action.header {
        let headers_refused =
            || refusal(endpoint.host(), LfsDownloadRefusal::StorageHeadersRefused);
        if name.len() > MAX_STORAGE_HEADER_NAME_BYTES
            || value.len() > MAX_STORAGE_HEADER_VALUE_BYTES
        {
            return Err(headers_refused());
        }
        if !value.bytes().all(|byte| (0x20..0x7f).contains(&byte)) {
            return Err(headers_refused());
        }
        let lower = name.to_ascii_lowercase();
        if !allowed_storage_header(&lower) {
            return Err(headers_refused());
        }
        if lower == AUTHORIZATION_HEADER_NAME
            && (endpoint.foreign || endpoint.allowed_storage.as_deref() == Some(href_host.as_str()))
        {
            return Err(headers_refused());
        }
        if lower == AUTHORIZATION_HEADER_NAME
            && !same_origin
            && sent_authorization.is_some_and(|ours| ours == value.as_bytes())
        {
            return Err(headers_refused());
        }
        let header_name = HeaderName::try_from(name).map_err(|_| headers_refused())?;
        let mut header_value = HeaderValue::from_str(&value).map_err(|_| headers_refused())?;
        header_value.set_sensitive(true);
        headers.push((header_name, header_value));
    }
    Ok(DownloadAction { href, headers })
}

fn allowed_storage_header(lower_name: &str) -> bool {
    matches!(lower_name, "authorization" | "accept" | "content-type")
        || lower_name.starts_with("x-amz-")
        || lower_name.starts_with("x-ms-")
        || lower_name.starts_with("x-goog-")
}

pub async fn fetch_object(
    action: &DownloadAction,
    endpoint: &LfsEndpoint,
    trust: &LfsTrust,
    object: &LfsObject,
    progress: &dyn LfsProgress,
) -> Result<Vec<u8>> {
    let addresses = resolve_and_pin(&action.href, endpoint).await?;
    let client = storage_client(&action.href, &addresses, trust, endpoint)?;
    let mut request = client.get(action.href.clone()).timeout(download_timeout(object.size()));
    for (name, value) in &action.headers {
        request = request.header(name.clone(), value.clone());
    }
    receive(request, endpoint.host(), object, progress).await
}

async fn receive(
    request: reqwest::RequestBuilder,
    host: &str,
    object: &LfsObject,
    progress: &dyn LfsProgress,
) -> Result<Vec<u8>> {
    let response = tokio::time::timeout(RESPONSE_HEADER_TIMEOUT, request.send())
        .await
        .map_err(|_| refusal(host, LfsDownloadRefusal::TimedOut))?
        .map_err(|_| refusal(host, LfsDownloadRefusal::Unreachable))?;
    receive_body(response, host, object, progress).await
}

async fn receive_body(
    mut response: reqwest::Response,
    host: &str,
    object: &LfsObject,
    progress: &dyn LfsProgress,
) -> Result<Vec<u8>> {
    if !response.status().is_success() {
        return Err(refusal(host, LfsDownloadRefusal::StorageRefused));
    }
    if response.content_length().is_some_and(|declared| declared != object.size()) {
        return Err(refusal(host, LfsDownloadRefusal::ContentMismatch));
    }
    let mut body = Vec::new();
    let started = std::time::Instant::now();
    loop {
        if progress.cancelled() {
            return Err(Error::JobCancelled {
                query_key: object.oid().to_owned(),
                sequence: 0,
                reason: CANCEL_REASON.to_owned(),
                cause: JobCancellationCause::RequestedByUser,
            });
        }
        let chunk = tokio::time::timeout(OBJECT_IDLE_TIMEOUT, response.chunk())
            .await
            .map_err(|_| refusal(host, LfsDownloadRefusal::TimedOut))?
            .map_err(|_| refusal(host, LfsDownloadRefusal::Unreachable))?;
        let Some(chunk) = chunk else {
            break;
        };
        let received = body.len() + chunk.len();
        if received as u64 > object.size() {
            return Err(refusal(host, LfsDownloadRefusal::ContentMismatch));
        }
        body.extend_from_slice(&chunk);
        progress.received(body.len() as u64);
        let elapsed = started.elapsed();
        if elapsed >= MINIMUM_THROUGHPUT_GRACE {
            let bytes_per_sec = body.len() as u64 / elapsed.as_secs().max(1);
            if bytes_per_sec < MINIMUM_THROUGHPUT_BYTES_PER_SEC {
                return Err(refusal(host, LfsDownloadRefusal::TimedOut));
            }
        }
    }
    object.verify(&body).map_err(|_| refusal(host, LfsDownloadRefusal::ContentMismatch))?;
    Ok(body)
}

fn download_timeout(size: u64) -> Duration {
    DOWNLOAD_TIMEOUT + Duration::from_secs(size / MINIMUM_THROUGHPUT_BYTES_PER_SEC)
}

async fn resolve_and_pin(href: &Url, endpoint: &LfsEndpoint) -> Result<Vec<SocketAddr>> {
    let addresses = resolved(href, endpoint).await?;
    endpoint.validate_storage_addresses(href, &addresses)?;
    Ok(addresses)
}

async fn resolved(href: &Url, endpoint: &LfsEndpoint) -> Result<Vec<SocketAddr>> {
    let host = href
        .host_str()
        .ok_or_else(|| refusal(endpoint.host(), LfsDownloadRefusal::StorageAddressRefused))?;
    let port = href
        .port_or_known_default()
        .ok_or_else(|| refusal(endpoint.host(), LfsDownloadRefusal::StorageAddressRefused))?;
    let lookup_name = format!("{host}:{port}");
    Ok(tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host(lookup_name))
        .await
        .map_err(|_| refusal(endpoint.host(), LfsDownloadRefusal::TimedOut))?
        .map_err(|_| refusal(endpoint.host(), LfsDownloadRefusal::Unreachable))?
        .collect())
}

impl LfsEndpoint {
    pub fn validate_storage_addresses(&self, href: &Url, addresses: &[SocketAddr]) -> Result<()> {
        let host = href
            .host_str()
            .ok_or_else(|| refusal(self.host(), LfsDownloadRefusal::StorageAddressRefused))?;
        if addresses.is_empty() {
            return Err(refusal(self.host(), LfsDownloadRefusal::Unreachable));
        }
        if (!self.foreign || self.reach.is_some()) && href.origin() == self.url.origin() {
            return match self.reach {
                Some(confirmed) if self.reach_of(addresses)? > confirmed => {
                    Err(refusal(host, LfsDownloadRefusal::StorageAddressRefused))
                }
                _ => Ok(()),
            };
        }
        let same_host = host == self.host();
        if !same_host && href.domain().is_none() {
            return Err(refusal(host, LfsDownloadRefusal::StorageAddressRefused));
        }
        let mut private = false;
        for address in addresses {
            let ip = address.ip();
            if forbidden(ip) {
                if shared_errors::is_private_network(ip) && !self.foreign {
                    private = true;
                } else {
                    return Err(refusal(host, LfsDownloadRefusal::StorageAddressRefused));
                }
            }
        }
        if private && !same_host && self.allowed_storage.as_deref() != Some(host) {
            return Err(refusal(host, LfsDownloadRefusal::StorageNeedsConsent));
        }
        Ok(())
    }
}

fn storage_client(
    href: &Url,
    addresses: &[SocketAddr],
    trust: &LfsTrust,
    endpoint: &LfsEndpoint,
) -> Result<reqwest::Client> {
    let host = href
        .host_str()
        .ok_or_else(|| refusal(endpoint.host(), LfsDownloadRefusal::StorageAddressRefused))?;
    let mut builder = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .timeout(DOWNLOAD_TIMEOUT)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(CONNECT_TIMEOUT)
        .resolve_to_addrs(host, addresses);
    for certificate in &trust.trusted_root_pem {
        let certificate = reqwest::Certificate::from_pem(certificate)
            .map_err(|_| refusal(endpoint.host(), LfsDownloadRefusal::StorageRefused))?;
        builder = builder.tls_certs_merge([certificate]);
    }
    builder.build().map_err(|_| refusal(endpoint.host(), LfsDownloadRefusal::Unreachable))
}
