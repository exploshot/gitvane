use std::future::Future;
use std::io::Read;
use std::pin::Pin;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use reqwest::header::{ACCEPT, CONTENT_ENCODING, HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT};
use reqwest::{StatusCode, Url};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{DependencyIdentity, Ecosystem};
use shared_types::package_versions::maven_coordinates;
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::{GoEnv, ReleaseFuture, ReleaseRequest, ReleaseTransport, rejected};
use crate::retry_after::{ParsedRetryAfter, parse_retry_after};

const NPM_REGISTRY_ORIGIN: &str = "https://registry.npmjs.org";
const CRATES_INDEX_ORIGIN: &str = "https://index.crates.io";
const NUGET_ORIGIN: &str = "https://api.nuget.org";
const NUGET_REGISTRATION: &str = "/v3/registration5-gz-semver2";
const PYPI_ORIGIN: &str = "https://pypi.org";
const GO_PROXY_ORIGIN: &str = "https://proxy.golang.org";
const MAVEN_ORIGIN: &str = "https://repo.maven.apache.org";
const GO_ESCAPE: char = '!';
const GZIP_ENCODING: &str = "gzip";
const MAX_REGISTRATION_PAGES: usize = 64;
const MAX_POM_PARENTS: usize = 3;
pub const RELEASE_USER_AGENT: &str =
    "GitVane/0.1 (desktop dependency release metadata; opt-in scan)";
pub const MAX_RELEASE_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const RELEASE_REQUEST_INTERVAL: Duration = Duration::from_millis(50);
const MIN_RETRY_DELAY_SECONDS: u64 = 1;
const REQUEST_TIMEOUT_SECONDS: u64 = 60;
const CONNECT_TIMEOUT_SECONDS: u64 = 10;
const MAX_RETRY_DELAY_SECONDS: u64 = 86_400;
const FALLBACK_RETRY_DELAY_SECONDS: u64 = 60;
const TEXT_ACCEPT: &str = "text/plain";
const XML_ACCEPT: &str = "text/xml";
const NPM_ACCEPT: &str = "application/vnd.npm.install-v1+json";
const JSON_ACCEPT: &str = "application/json";
static NEXT_CRATES_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);
static NEXT_NPM_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);
static NEXT_NUGET_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);
static NEXT_PYPI_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);
static NEXT_GO_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);
static NEXT_MAVEN_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);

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
    fn go_env(&self) -> Option<&GoEnv> {
        None
    }
}

pub struct RegistryReleaseTransport<H> {
    http: H,
}

impl<H: ReleaseHttp> RegistryReleaseTransport<H> {
    pub fn new(http: H) -> Self {
        Self { http }
    }

    async fn reserve_start(&self, ecosystem: Ecosystem) -> Result<Instant> {
        let mut next = self.http.request_schedule(ecosystem).lock().await;
        let now = Instant::now();
        let start = next.map_or(now, |scheduled| scheduled.max(now));
        let remaining = start.saturating_duration_since(now);
        if remaining >= Duration::from_secs(REQUEST_TIMEOUT_SECONDS) {
            return Err(rejected(DependencyInsightsRejection::ReleaseRateLimited {
                ecosystem: ecosystem.name().to_owned(),
                retry_after_seconds: Some(remaining.as_secs()),
            }));
        }
        *next = Some(start + RELEASE_REQUEST_INTERVAL);
        Ok(start)
    }

    async fn fetch(&self, request: &ReleaseRequest) -> Result<shared_types::ReleaseAvailability> {
        let ecosystem = request.ecosystem();
        let url = request_url(request)?;
        let headers = request_headers(request);
        let bytes = self.document(ecosystem, url, headers.clone()).await?;
        let pages = self.follow_ups(request, &bytes, &headers).await?;
        super::payload::parse(request, &bytes, &pages)
    }

    async fn installed_license(
        &self,
        request: &ReleaseRequest,
        version: &str,
    ) -> Result<shared_types::ReleaseAvailability> {
        let license = match request.ecosystem() {
            Ecosystem::PyPi => {
                let package = Ecosystem::PyPi.package_key(request.package().as_str());
                let url = registry_url(request, &format!("/pypi/{package}/{version}/json"))?;
                let bytes = self.document(Ecosystem::PyPi, url, request_headers(request)).await?;
                super::payload::python_release_license(request, &bytes)?
            }
            Ecosystem::Maven => self.pom_license(request, version).await?,
            Ecosystem::CratesIo
            | Ecosystem::Npm
            | Ecosystem::NuGet
            | Ecosystem::Go
            | Ecosystem::Conan
            | Ecosystem::Vcpkg
            | Ecosystem::Other => None,
        };
        Ok(shared_types::ReleaseAvailability { license, ..Default::default() })
    }

    async fn pom_license(&self, request: &ReleaseRequest, version: &str) -> Result<Option<String>> {
        let mut coordinates = request.package().as_str().to_owned();
        let mut version = version.to_owned();
        for _ in 0..=MAX_POM_PARENTS {
            let (group, artifact) = maven_coordinates(&coordinates)
                .ok_or_else(|| failed(Ecosystem::Maven, NO_PACKAGE_PATH))?;
            let folder = format!("/maven2/{}/{artifact}/{version}", group.replace('.', "/"));
            let url = registry_url(request, &format!("{folder}/{artifact}-{version}.pom"))?;
            let bytes = self.document(Ecosystem::Maven, url, request_headers(request)).await?;
            match super::payload::pom(&bytes, artifact)? {
                super::payload::Pom::Licensed(license) => return Ok(license),
                super::payload::Pom::Inherits { coordinates: parent, version: parent_version } => {
                    coordinates = parent;
                    version = parent_version;
                }
            }
        }
        Ok(None)
    }

    async fn follow_ups(
        &self,
        request: &ReleaseRequest,
        first: &[u8],
        headers: &HeaderMap,
    ) -> Result<Vec<Vec<u8>>> {
        let ecosystem = request.ecosystem();
        let urls = match ecosystem {
            Ecosystem::Npm
            | Ecosystem::CratesIo
            | Ecosystem::PyPi
            | Ecosystem::Maven
            | Ecosystem::Conan
            | Ecosystem::Vcpkg
            | Ecosystem::Other => Vec::new(),
            Ecosystem::NuGet => registration_urls(request, first)?,
            Ecosystem::Go => version_info_urls(request, first)?,
        };
        let mut total = first.len() as u64;
        let mut pages = Vec::with_capacity(urls.len());
        for url in urls {
            let bytes = self.document(ecosystem, url, headers.clone()).await?;
            total = total.saturating_add(bytes.len() as u64);
            check_size(total)?;
            pages.push(bytes);
        }
        Ok(pages)
    }

    async fn document(
        &self,
        ecosystem: Ecosystem,
        url: Url,
        headers: HeaderMap,
    ) -> Result<Vec<u8>> {
        tokio::time::sleep_until(self.reserve_start(ecosystem).await?).await;
        let mut response = self.http.get(ReleaseHttpRequest { ecosystem, url, headers }).await?;
        if response.status == StatusCode::TOO_MANY_REQUESTS {
            let (retry_after_seconds, delay) = release_retry_delay_seconds(&response.headers);
            let resumed = Instant::now() + Duration::from_secs(delay);
            let mut next = self.http.request_schedule(ecosystem).lock().await;
            *next = (*next).max(Some(resumed));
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
        let compressed = response
            .headers
            .get(CONTENT_ENCODING)
            .is_some_and(|encoding| encoding.as_bytes() == GZIP_ENCODING.as_bytes());
        if compressed { inflate(ecosystem, &bytes) } else { Ok(bytes) }
    }
}

fn request_headers(request: &ReleaseRequest) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(RELEASE_USER_AGENT));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static(match request.ecosystem() {
            Ecosystem::CratesIo
            | Ecosystem::Go
            | Ecosystem::Conan
            | Ecosystem::Vcpkg
            | Ecosystem::Other => TEXT_ACCEPT,
            Ecosystem::Npm if request.include_release_times => JSON_ACCEPT,
            Ecosystem::Npm => NPM_ACCEPT,
            Ecosystem::NuGet | Ecosystem::PyPi => JSON_ACCEPT,
            Ecosystem::Maven => XML_ACCEPT,
        }),
    );
    headers
}

fn inflate(ecosystem: Ecosystem, bytes: &[u8]) -> Result<Vec<u8>> {
    let mut inflated = Vec::new();
    GzDecoder::new(bytes)
        .take(MAX_RELEASE_RESPONSE_BYTES + 1)
        .read_to_end(&mut inflated)
        .map_err(|_| super::payload::invalid(ecosystem, "invalid compressed response"))?;
    check_size(inflated.len() as u64)?;
    Ok(inflated)
}

impl<H: ReleaseHttp> ReleaseTransport for RegistryReleaseTransport<H> {
    fn withholds(&self, identity: &DependencyIdentity) -> bool {
        identity.ecosystem == Ecosystem::Go
            && self.http.go_env().is_some_and(|go| go.withholds(&identity.name))
    }

    fn lookup(&self, mut request: ReleaseRequest) -> ReleaseFuture<'_> {
        Box::pin(async move {
            let ecosystem = request.ecosystem();
            tokio::time::timeout(Duration::from_secs(REQUEST_TIMEOUT_SECONDS), async {
                let result = match &request.license_of {
                    Some(version) => self.installed_license(&request, version).await,
                    None => self.fetch(&request).await,
                };
                if ecosystem == Ecosystem::Npm
                    && request.include_release_times
                    && result.as_ref().is_err_and(super::payload::over_limit)
                {
                    request.include_release_times = false;
                    let mut release = self.fetch(&request).await?;
                    release.latest_release_day = None;
                    release.release_days.clear();
                    return Ok(release);
                }
                match result {
                    Err(Error::DependencyInsights {
                        reason:
                            DependencyInsightsRejection::ReleaseHttpStatusRejected { status, .. },
                    }) if (ecosystem == Ecosystem::Maven || request.license_of.is_some())
                        && status == StatusCode::NOT_FOUND.as_u16() =>
                    {
                        Ok(shared_types::ReleaseAvailability::default())
                    }
                    other => other,
                }
            })
            .await
            .map_err(|_| failed(ecosystem, "release request deadline exceeded"))?
        })
    }
}

pub struct ReqwestReleaseHttp {
    client: reqwest::Client,
    go: GoEnv,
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
        Ok(Self { client, go: GoEnv::from_process() })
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
    fn go_env(&self) -> Option<&GoEnv> {
        Some(&self.go)
    }

    fn request_schedule(&self, ecosystem: Ecosystem) -> &Mutex<Option<Instant>> {
        match ecosystem {
            Ecosystem::CratesIo => &NEXT_CRATES_REQUEST,
            Ecosystem::Npm | Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other => {
                &NEXT_NPM_REQUEST
            }
            Ecosystem::NuGet => &NEXT_NUGET_REQUEST,
            Ecosystem::PyPi => &NEXT_PYPI_REQUEST,
            Ecosystem::Go => &NEXT_GO_REQUEST,
            Ecosystem::Maven => &NEXT_MAVEN_REQUEST,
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

fn registration_urls(request: &ReleaseRequest, index: &[u8]) -> Result<Vec<Url>> {
    let ecosystem = request.ecosystem();
    let missing = super::payload::missing_pages(index)?;
    if missing.len() > MAX_REGISTRATION_PAGES {
        return Err(super::payload::invalid(ecosystem, "too many release pages"));
    }
    let package = request.package().as_str().to_ascii_lowercase();
    let prefix = format!("{NUGET_ORIGIN}{NUGET_REGISTRATION}/{package}/");
    missing
        .into_iter()
        .map(|page| {
            let url = Url::parse(&page)
                .map_err(|_| failed(ecosystem, "cannot read registry page URL"))?;
            validate_origin(ecosystem, &url)?;
            if !url.as_str().starts_with(&prefix) {
                return Err(super::payload::invalid(ecosystem, "release page outside the package"));
            }
            Ok(url)
        })
        .collect()
}

fn go_escaped(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for character in raw.chars() {
        if character.is_ascii_uppercase() {
            escaped.push(GO_ESCAPE);
        }
        escaped.push(character.to_ascii_lowercase());
    }
    escaped
}

fn version_info_urls(request: &ReleaseRequest, list: &[u8]) -> Result<Vec<Url>> {
    let package = go_escaped(request.package().as_str());
    super::payload::selected_go_versions(request, list)?
        .iter()
        .map(|version| {
            registry_url(request, &format!("/{package}/@v/{}.info", go_escaped(version)))
        })
        .collect()
}

fn registry_url(request: &ReleaseRequest, path: &str) -> Result<Url> {
    let url = Url::parse(&format!("{}{path}", origin(request.ecosystem())))
        .map_err(|_| failed(request.ecosystem(), "cannot build registry URL"))?;
    validate_origin(request.ecosystem(), &url)?;
    Ok(url)
}

const NO_PACKAGE_PATH: &str = "package name has no repository path";
const NO_RELEASE_SOURCE: &str = "this package system has no public release source";

fn request_url(request: &ReleaseRequest) -> Result<Url> {
    let package = request.package().as_str();
    let path = match request.ecosystem() {
        Ecosystem::CratesIo => crates_index_path(&package.to_ascii_lowercase()),
        Ecosystem::Npm => format!("/{}", package.replace('@', "%40").replace('/', "%2F")),
        Ecosystem::NuGet => {
            format!("{NUGET_REGISTRATION}/{}/index.json", package.to_ascii_lowercase())
        }
        Ecosystem::PyPi => format!("/pypi/{}/json", Ecosystem::PyPi.package_key(package)),
        Ecosystem::Go => format!("/{}/@v/list", go_escaped(package)),
        Ecosystem::Maven => {
            let (group, artifact) = maven_coordinates(package)
                .ok_or_else(|| failed(Ecosystem::Maven, NO_PACKAGE_PATH))?;
            format!("/maven2/{}/{artifact}/maven-metadata.xml", group.replace('.', "/"))
        }
        ecosystem @ (Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other) => {
            return Err(failed(ecosystem, NO_RELEASE_SOURCE));
        }
    };
    registry_url(request, &path)
}

fn crates_index_path(name: &str) -> String {
    match name.len() {
        length @ (1 | 2) => format!("/{length}/{name}"),
        3 => format!("/3/{}/{name}", &name[..1]),
        _ => format!("/{}/{}/{name}", &name[..2], &name[2..4]),
    }
}

fn origin(ecosystem: Ecosystem) -> &'static str {
    match ecosystem {
        Ecosystem::CratesIo => CRATES_INDEX_ORIGIN,
        Ecosystem::Npm => NPM_REGISTRY_ORIGIN,
        Ecosystem::NuGet => NUGET_ORIGIN,
        Ecosystem::PyPi => PYPI_ORIGIN,
        Ecosystem::Go => GO_PROXY_ORIGIN,
        Ecosystem::Maven => MAVEN_ORIGIN,
        Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other => "",
    }
}

fn validate_origin(ecosystem: Ecosystem, url: &Url) -> Result<()> {
    if url.origin().ascii_serialization() != origin(ecosystem)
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
        Some(Ok(seconds)) => {
            (Some(seconds), seconds.clamp(MIN_RETRY_DELAY_SECONDS, MAX_RETRY_DELAY_SECONDS))
        }
        Some(Err(RetryAfterParseError::Overflow)) => {
            (Some(MAX_RETRY_DELAY_SECONDS), MAX_RETRY_DELAY_SECONDS)
        }
    }
}

fn failed(ecosystem: Ecosystem, detail: &str) -> Error {
    rejected(DependencyInsightsRejection::ReleaseRequestFailed {
        ecosystem: ecosystem.name().to_owned(),
        detail: detail.to_owned(),
    })
}
