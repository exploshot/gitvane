use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT};
use reqwest::{StatusCode, Url};
use shared_errors::{DependencyInsightsRejection, Result};
use shared_types::dependency_insights::Ecosystem;
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::{ReleaseFuture, ReleaseRequest, ReleaseTransport, rejected};
use crate::retry_after::{ParsedRetryAfter, parse_retry_after};

const CRATES_API_ORIGIN: &str = "https://crates.io";
const NPM_REGISTRY_ORIGIN: &str = "https://registry.npmjs.org";
const CRATES_INDEX_ORIGIN: &str = "https://index.crates.io";
pub const RELEASE_ORIGIN_ALLOWLIST: [&str; 3] =
    [CRATES_API_ORIGIN, NPM_REGISTRY_ORIGIN, CRATES_INDEX_ORIGIN];
pub const RELEASE_USER_AGENT: &str =
    "GitVane/0.1 (desktop dependency release metadata; opt-in scan)";
pub const MAX_RELEASE_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
pub const RELEASE_REQUEST_INTERVAL_SECONDS: u64 = 1;
const REQUEST_TIMEOUT_SECONDS: u64 = 60;
const CONNECT_TIMEOUT_SECONDS: u64 = 10;
const MAX_RETRY_DELAY_SECONDS: u64 = 86_400;
const FALLBACK_RETRY_DELAY_SECONDS: u64 = 60;
const JSON_ACCEPT: &str = "application/json";
const NPM_ACCEPT: &str = "application/vnd.npm.install-v1+json";
const CRATES_PATH: &str = "/api/v1/crates/";
static NEXT_CRATES_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);
static NEXT_NPM_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);

pub type ReleaseHttpFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

enum RetryAfterParseError {
    Invalid,
    Overflow,
}

pub trait ReleaseBody: Send {
    fn next_chunk(&mut self) -> ReleaseHttpFuture<'_, Option<Vec<u8>>>;
}

pub struct ReleaseResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub content_length: Option<u64>,
    pub body: Box<dyn ReleaseBody>,
}

pub struct ReleaseHttpRequest {
    ecosystem: Ecosystem,
    url: Url,
    headers: HeaderMap,
}

impl ReleaseHttpRequest {
    pub fn url(&self) -> &Url {
        &self.url
    }
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }
}

pub trait ReleaseHttp: Send + Sync {
    fn get(&self, request: ReleaseHttpRequest) -> ReleaseHttpFuture<'_, ReleaseResponse>;
    fn request_schedule(&self, ecosystem: Ecosystem) -> &Mutex<Option<Instant>>;
}

pub struct RegistryReleaseTransport<H> {
    http: H,
}

impl<H: ReleaseHttp> RegistryReleaseTransport<H> {
    pub fn new(http: H) -> Self {
        Self { http }
    }

    async fn fetch(&self, request: ReleaseRequest) -> Result<shared_types::ReleaseAvailability> {
        let ecosystem = request.ecosystem();
        let url = request_url(&request)?;
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static(RELEASE_USER_AGENT));
        headers.insert(
            ACCEPT,
            HeaderValue::from_static(match ecosystem {
                Ecosystem::CratesIo => JSON_ACCEPT,
                Ecosystem::Npm => NPM_ACCEPT,
            }),
        );
        let mut next = self.http.request_schedule(ecosystem).lock().await;
        if let Some(deadline) = *next {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining >= Duration::from_secs(REQUEST_TIMEOUT_SECONDS) {
                return Err(rejected(DependencyInsightsRejection::ReleaseRateLimited {
                    ecosystem: ecosystem.name().to_owned(),
                    retry_after_seconds: Some(remaining.as_secs()),
                }));
            }
            tokio::time::sleep_until(deadline).await;
        }
        *next = Some(Instant::now() + Duration::from_secs(RELEASE_REQUEST_INTERVAL_SECONDS));
        let mut response = self.http.get(ReleaseHttpRequest { ecosystem, url, headers }).await?;
        if response.status == StatusCode::TOO_MANY_REQUESTS {
            let (retry_after_seconds, delay) = release_retry_delay_seconds(&response.headers);
            *next = Some(Instant::now() + Duration::from_secs(delay));
            return Err(rejected(DependencyInsightsRejection::ReleaseRateLimited {
                ecosystem: ecosystem.name().to_owned(),
                retry_after_seconds,
            }));
        }
        if !response.status.is_success() {
            return Err(rejected(DependencyInsightsRejection::ReleaseHttpStatusRejected {
                ecosystem: ecosystem.name().to_owned(),
                status: response.status.as_u16(),
            }));
        }
        if let Some(length) = response.content_length {
            check_size(length)?;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.body.next_chunk().await? {
            check_size(bytes.len() as u64 + chunk.len() as u64)?;
            bytes.extend_from_slice(&chunk);
        }
        if response.content_length.is_some_and(|length| length != bytes.len() as u64) {
            return Err(super::payload::invalid(ecosystem, "response length mismatch"));
        }
        super::payload::parse(&request, &bytes)
    }
}

impl<H: ReleaseHttp> ReleaseTransport for RegistryReleaseTransport<H> {
    fn lookup(&self, request: ReleaseRequest) -> ReleaseFuture<'_> {
        Box::pin(async move {
            let ecosystem = request.ecosystem();
            tokio::time::timeout(Duration::from_secs(REQUEST_TIMEOUT_SECONDS), self.fetch(request))
                .await
                .map_err(|_| failed(ecosystem, "release request deadline exceeded"))?
        })
    }
}

pub struct ReqwestReleaseHttp {
    client: reqwest::Client,
}

impl ReqwestReleaseHttp {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECONDS))
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECONDS))
            .user_agent(RELEASE_USER_AGENT)
            .build()
            .map_err(|_| failed(Ecosystem::CratesIo, "cannot construct registry HTTPS client"))?;
        Ok(Self { client })
    }
}

struct ResponseBody {
    response: reqwest::Response,
    ecosystem: Ecosystem,
}

impl ReleaseBody for ResponseBody {
    fn next_chunk(&mut self) -> ReleaseHttpFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            self.response
                .chunk()
                .await
                .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
                .map_err(|_| failed(self.ecosystem, "release response interrupted"))
        })
    }
}

impl ReleaseHttp for ReqwestReleaseHttp {
    fn request_schedule(&self, ecosystem: Ecosystem) -> &Mutex<Option<Instant>> {
        match ecosystem {
            Ecosystem::CratesIo => &NEXT_CRATES_REQUEST,
            Ecosystem::Npm => &NEXT_NPM_REQUEST,
        }
    }

    fn get(&self, request: ReleaseHttpRequest) -> ReleaseHttpFuture<'_, ReleaseResponse> {
        Box::pin(async move {
            let ReleaseHttpRequest { ecosystem, url, headers } = request;
            validate_origin(ecosystem, &url)?;
            let response = self
                .client
                .get(url)
                .headers(headers)
                .send()
                .await
                .map_err(|_| failed(ecosystem, "registry HTTPS request failed"))?;
            Ok(ReleaseResponse {
                status: response.status(),
                headers: response.headers().clone(),
                content_length: response.content_length(),
                body: Box::new(ResponseBody { response, ecosystem }),
            })
        })
    }
}

fn request_url(request: &ReleaseRequest) -> Result<Url> {
    let origin = origin(request.ecosystem());
    let encoded = request.package().as_str().replace('@', "%40").replace('/', "%2F");
    let path = match request.ecosystem() {
        Ecosystem::CratesIo => format!("{CRATES_PATH}{encoded}"),
        Ecosystem::Npm => format!("/{encoded}"),
    };
    let url = Url::parse(&format!("{origin}{path}"))
        .map_err(|_| failed(request.ecosystem(), "cannot build registry URL"))?;
    validate_origin(request.ecosystem(), &url)?;
    Ok(url)
}

fn origin(ecosystem: Ecosystem) -> &'static str {
    match ecosystem {
        Ecosystem::CratesIo => CRATES_API_ORIGIN,
        Ecosystem::Npm => NPM_REGISTRY_ORIGIN,
    }
}

fn origin_allowed(ecosystem: Ecosystem, serialized: &str) -> bool {
    serialized == origin(ecosystem)
        || (ecosystem == Ecosystem::CratesIo && serialized == CRATES_INDEX_ORIGIN)
}

fn validate_origin(ecosystem: Ecosystem, url: &Url) -> Result<()> {
    if !origin_allowed(ecosystem, &url.origin().ascii_serialization())
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(rejected(DependencyInsightsRejection::ReleaseOriginRejected {
            origin: url.origin().ascii_serialization(),
        }));
    }
    Ok(())
}

fn check_size(bytes: u64) -> Result<()> {
    if bytes > MAX_RELEASE_RESPONSE_BYTES {
        return Err(rejected(DependencyInsightsRejection::ReleaseResponseOverCap {
            bytes,
            limit: MAX_RELEASE_RESPONSE_BYTES,
        }));
    }
    Ok(())
}

fn retry_after_seconds(header: &HeaderValue) -> std::result::Result<u64, RetryAfterParseError> {
    let reference_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| RetryAfterParseError::Invalid)?
        .as_secs();
    let reference_time = UNIX_EPOCH
        .checked_add(Duration::from_secs(reference_seconds))
        .ok_or(RetryAfterParseError::Invalid)?;
    match parse_retry_after(header.as_bytes(), reference_time)
        .map_err(|_| RetryAfterParseError::Invalid)?
    {
        ParsedRetryAfter::Seconds(seconds) => Ok(seconds),
        ParsedRetryAfter::Overflow => Err(RetryAfterParseError::Overflow),
    }
}

pub fn release_retry_delay_seconds(headers: &HeaderMap) -> (Option<u64>, u64) {
    let retry_after = headers.get(RETRY_AFTER).map(retry_after_seconds);
    match retry_after {
        None | Some(Err(RetryAfterParseError::Invalid)) => (None, FALLBACK_RETRY_DELAY_SECONDS),
        Some(Ok(seconds)) => (
            Some(seconds),
            seconds.clamp(RELEASE_REQUEST_INTERVAL_SECONDS, MAX_RETRY_DELAY_SECONDS),
        ),
        Some(Err(RetryAfterParseError::Overflow)) => {
            (Some(MAX_RETRY_DELAY_SECONDS), MAX_RETRY_DELAY_SECONDS)
        }
    }
}

fn failed(ecosystem: Ecosystem, detail: &str) -> shared_errors::Error {
    rejected(DependencyInsightsRejection::ReleaseRequestFailed {
        ecosystem: ecosystem.name().to_owned(),
        detail: detail.to_owned(),
    })
}
