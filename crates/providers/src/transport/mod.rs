use exchange::{
    confirmed_outcome, decode_body, encode_request, endpoint_absent, log_absent,
    oversized_response, provider_error, rate_limited_refusal, read_post_commit_fault, stack_absent,
    transport_error, transport_fault, uncertain_decode_detail, write_outcome_for,
};
pub use graphql::{
    GitHubConversationProbeRequest, GitHubGraphQlRequest, GitHubHoverReviewRequest,
    GitHubInboxRequest, GitHubPullRequestRefRequest, GitHubPullRequestTimelineRequest,
    GitHubReviewThreadsRequest, GitHubSyncRequest, GitHubThreadCommentsRequest,
};
use graphql::{graphql_cost, graphql_error_category, validate_graphql_envelope};
use list_pages::ListPageCache;
pub(crate) use pages::{MAX_PROVIDER_CURSOR_TOKEN_BYTES, PROVIDER_CURSOR_PARAMETER};

mod exchange;
mod graphql;
mod pages;

pub mod backoff;
pub mod bounded;
pub mod conditional;
pub mod diagnostics;
pub mod headers;
pub mod jitter;
mod list_pages;
mod mutation;
pub mod origin;
pub mod pagination;
pub mod rate_limit;
pub mod refresh;
pub mod resource;
pub mod tracker;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use graphql_client::{GraphQLQuery, Response};
use reqwest::{
    Method, Request, StatusCode, Url,
    header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue, LOCATION, USER_AGENT},
};
use serde::Deserialize;
use serde_json::Value;
use shared_errors::{DispatchPhase, Error, RateLimitKind, Result};
use shared_types::pull_request_inbox::{
    ConditionalValidatorRecord, PrInboxBucket, PrInboxStateScope,
};
use shared_types::text_safety::is_bidi_control;
use tokio::sync::Semaphore;

use crate::contract::{
    auth::BoundCredential,
    capability::{Capability, CapabilityOutcome},
    dto::{UNCERTAIN_WRITE, WriteOutcome},
    identity::{AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId},
    inbox::checked_inbox_cursor,
    sync::{PullRequestSyncPass, SYNC_PAGE_SIZE_DIVISOR, SYNC_PAGE_SIZE_FLOOR, SyncPageBudget},
    time::{Clock, Sleeper, SystemClock, Timestamp, TokioSleeper},
};
use crate::github_graphql::{
    PullRequestInboxPage, PullRequestSyncPage, ReadQuery, pull_request_conversation_probe,
    pull_request_hover_review, pull_request_inbox_page, pull_request_inbox_probe,
    pull_request_review_threads, pull_request_sync_page, pull_request_sync_probe,
    pull_request_timeline, review_thread_comments,
};
use crate::wire::{self, invalid};
use backoff::{
    BASE_BACKOFF, BackoffPolicy, MAX_CALL_DEADLINE, MAX_CALL_DEADLINE_SECONDS, RetryContext,
    RetryDecision, RetrySchedule, RetryStop,
};
use bounded::BoundedFifoMap;
use conditional::{
    CachedValidator, ConditionalFetch, ConditionalOutcome, ProbeFingerprint, RequestKey,
    ValidatorCache, ValidatorCapture, quoted_fingerprint, reading_value,
};
use diagnostics::{
    BodyExpectation, ConnectionFailure, CredentialSource, ErrorSignature, WriteDelivery,
    classify_conditional_response, classify_response, classify_transport,
    is_body_secondary_rate_limit, is_secondary_rate_limit, is_write_refusal_status,
    status_delivery,
};
use headers::{
    HeaderReading, RATE_LIMIT_LIMIT_HEADERS, RATE_LIMIT_REMAINING_HEADERS,
    RATE_LIMIT_RESET_HEADERS, RATE_LIMIT_RESOURCE_HEADER, RETRY_AFTER_HEADER,
    poll_interval as read_poll_interval, read_etag, read_first_numeric_header,
};
use jitter::{Jitter, SystemJitter};
use pagination::{
    DEFAULT_PAGE_SIZE, FIRST_PROVIDER_PAGE_NUMBER, FORGEJO_PAGE_SIZE, FORGEJO_PAGE_SIZE_PARAMETER,
    MAX_PROVIDER_PAGE_NUMBER, PAGE_PARAMETER, Page, PageCursor, RateLimit, continues_by_count,
    next_page, total_count,
};
use rate_limit::{
    GITHUB_CODE_SEARCH_RESOURCE, GITHUB_CORE_RESOURCE, GITHUB_GRAPHQL_RESOURCE,
    GITHUB_SEARCH_RESOURCE, RateLimitHeaderFault, RateLimitLedger, RateLimitStatus,
    RateLimitVerdict, RetryAdvice, bounded_reset, budgeted_resource, ledger_for, reset_at,
    retry_advice,
};
use resource::{repository_noun, resource_noun};

pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
pub const MAX_CERTIFICATE_BYTES: usize = 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_TIMEOUT: Duration = Duration::from_secs(120);
const USER_AGENT_VALUE: &str = "GitVane/0.1";
const GITHUB_RAW_ACCEPT: &str = "application/vnd.github.raw+json";
const GITHUB_PUBLIC_RAW: &str = "https://raw.githubusercontent.com/";
const GITHUB_IMAGE_UNAVAILABLE: &str = "GitHub image unavailable";
const UNTRUSTED_IMAGE_REDIRECT: &str = "GitHub image redirect targets a host outside the allowlist";
pub const MAX_GITHUB_CONCURRENT_REQUESTS: usize = 2;
const CACHED_GITHUB_PULLS: usize = 3;
pub const MAX_CACHED_GITHUB_FILE_PAGES: usize = CACHED_GITHUB_PULLS
    * crate::review_capture::GITHUB_REVIEW_FILES_PAGE_CEILING.div_ceil(DEFAULT_PAGE_SIZE as usize);
const MAX_CACHED_DETAIL_PAGES: usize = 32;
const POISONED_GITHUB_LIMITERS: &str = "provider request concurrency limiters are unavailable";
const INVALID_API_ROUTE: &str = "provider request is outside the configured API origin";
const PATH_PLACEHOLDER: &str = "{value}";
const CODE_SEARCH_SEGMENT: &str = "code";
const NOTIFICATIONS_SEGMENT: &str = "notifications";
const USER_SEGMENT: &str = "user";
const ORGANIZATIONS_SEGMENT: &str = "orgs";
const GITLAB_PROJECTS_SEGMENT: &str = "projects";
const REPOSITORY_ROUTE_LABEL: &str = "repository";
const OTHER_ROUTE_LABEL: &str = "other";
const GUI_POLL_CALLER: &str = "gui_poll";
const MANUAL_REFRESH_CALLER: &str = "manual_refresh";
const CLI_CALLER: &str = "cli";
const DAEMON_CALLER: &str = "daemon";
const GHES_API_SEGMENT: &str = "api";
const REPOSITORY_ROUTE_SEGMENTS: [&str; 10] = [
    "pulls", "checks", "issues", "actions", "commits", "statuses", "reviews", "comments", "runs",
    "teams",
];
const GITLAB_TOP_LEVEL_SEGMENTS: [&str; 5] =
    ["version", "projects", "personal_access_tokens", "users", "merge_requests"];
const GITLAB_PROJECT_SEGMENTS: [&str; 5] =
    ["merge_requests", "issues", "repository", "pipelines", "jobs"];
const REPOSITORY_ITEM_SEGMENTS: [&str; 7] =
    ["files", "reviews", "comments", "commits", "statuses", "runs", "checks"];

struct ApiRoute<'a> {
    kind: ProviderKind,
    segments: Vec<&'a str>,
}

impl<'a> ApiRoute<'a> {
    fn parse(instance: &ProviderInstance, url: &'a Url) -> Result<Self> {
        let origin = instance.origin();
        let kind = instance.kind();
        let base_path = if origin.contains(url) {
            origin.base_path()
        } else if kind == ProviderKind::GitLab && origin.gitlab_graphql_url()? == *url {
            origin.gitlab_rest_prefix()?
        } else if kind == ProviderKind::GitHub
            && instance.deployment() == Deployment::SelfHosted
            && origin.ghes_graphql_url()? == *url
        {
            origin.ghes_rest_prefix()?
        } else {
            return Err(invalid(INVALID_API_ROUTE));
        };
        let path = url.path().strip_prefix(base_path).ok_or_else(|| invalid(INVALID_API_ROUTE))?;
        Ok(Self { kind, segments: path.split('/').filter(|segment| !segment.is_empty()).collect() })
    }

    fn resource(&self) -> &'static str {
        match self.segments.as_slice() {
            [GITHUB_GRAPHQL_RESOURCE] => GITHUB_GRAPHQL_RESOURCE,
            [GHES_API_SEGMENT, GITHUB_GRAPHQL_RESOURCE] if self.kind == ProviderKind::GitHub => {
                GITHUB_GRAPHQL_RESOURCE
            }
            [GITHUB_SEARCH_RESOURCE, CODE_SEARCH_SEGMENT, ..] => GITHUB_CODE_SEARCH_RESOURCE,
            [GITHUB_SEARCH_RESOURCE, ..] => GITHUB_SEARCH_RESOURCE,
            _ => GITHUB_CORE_RESOURCE,
        }
    }

    fn label(&self) -> &'static str {
        match self.segments.as_slice() {
            [GITHUB_GRAPHQL_RESOURCE] | [GHES_API_SEGMENT, GITHUB_GRAPHQL_RESOURCE] => {
                GITHUB_GRAPHQL_RESOURCE
            }
            [NOTIFICATIONS_SEGMENT, ..] => NOTIFICATIONS_SEGMENT,
            [GITHUB_SEARCH_RESOURCE, ..] => GITHUB_SEARCH_RESOURCE,
            [USER_SEGMENT, ..] => USER_SEGMENT,
            [ORGANIZATIONS_SEGMENT, ..] => ORGANIZATIONS_SEGMENT,
            ["repos", _, _, segment, ..] | ["repositories", _, segment, ..] => {
                known_label(&REPOSITORY_ROUTE_SEGMENTS, segment, REPOSITORY_ROUTE_LABEL)
            }
            [GITLAB_PROJECTS_SEGMENT, _, segment, ..] => {
                known_label(&GITLAB_PROJECT_SEGMENTS, segment, REPOSITORY_ROUTE_LABEL)
            }
            [segment, ..] => known_label(&GITLAB_TOP_LEVEL_SEGMENTS, segment, OTHER_ROUTE_LABEL),
            [] => OTHER_ROUTE_LABEL,
        }
    }

    fn endpoint_template(&self) -> String {
        let mut path = String::new();
        for (index, segment) in self.segments.iter().enumerate() {
            path.push('/');
            if is_route_segment(&self.segments, index) {
                path.push_str(segment);
            } else {
                path.push_str(PATH_PLACEHOLDER);
            }
        }
        if path.is_empty() { String::from("/") } else { path }
    }
}

fn known_label(
    known: &'static [&'static str],
    segment: &str,
    fallback: &'static str,
) -> &'static str {
    match known.iter().find(|label| **label == segment) {
        Some(label) => label,
        None => fallback,
    }
}

fn is_route_segment(route: &[&str], index: usize) -> bool {
    match (route, index) {
        (["repos", _, _, ..], 0)
        | (["repositories", _, ..], 0)
        | (["search", ..], 0)
        | (["graphql", ..], 0)
        | (["user", ..], 0)
        | (["notifications", ..], 0)
        | (["orgs", ..], 0) => true,
        (["repos", _, _, segment, ..], 3) => REPOSITORY_ROUTE_SEGMENTS.contains(segment),
        (["repos", _, _, "pulls" | "issues" | "commits" | "checks", _, segment, ..], 5)
        | (["repositories", _, "pulls" | "issues" | "commits" | "checks", _, segment, ..], 4) => {
            REPOSITORY_ITEM_SEGMENTS.contains(segment)
        }
        (["repos", _, _, "actions", "jobs", _, "logs", ..], 4 | 6) => true,
        (["repositories", _, segment, ..], 2) => REPOSITORY_ROUTE_SEGMENTS.contains(segment),
        (["search", CODE_SEARCH_SEGMENT, ..], 1)
        | ([GHES_API_SEGMENT, GITHUB_GRAPHQL_RESOURCE], 0 | 1)
        | (["user", "repos" | "teams", ..], 1)
        | (["orgs", _, "teams" | "repos", ..], 2) => true,
        _ => false,
    }
}
const WRITE_REFUSAL_DETAIL_MAX_CHARS: usize = 512;
const RETRY_DELAY_OUT_OF_RANGE: &str = "provider retry delay exceeds the supported range";
const RETRY_JITTER_OUT_OF_RANGE: &str = "provider retry jitter exceeded its full-jitter ceiling";
const MALFORMED_REDIRECT_LOCATION: &str =
    "provider job log redirect location is missing or malformed";
const NON_TEXT_REDIRECT_LOCATION: &str = "provider job log redirect location is not valid text";
const UNTRUSTED_REDIRECT_HOST: &str =
    "provider job log redirect targets a host outside the trusted allowlist";
const GITHUB_JOB_LOG_REDIRECT_HOST_SUFFIX: &str = ".blob.core.windows.net";
pub const CLOUD_GITHUB_API_ORIGIN: &str = "https://api.github.com:443";
const GRAPHQL_ERROR_RATE_LIMITED: &str = "rate_limited";
const REQUEST_NOT_ENCODABLE: &str = "provider request could not be encoded";
const RESPONSE_NOT_DECODABLE: &str = "provider response could not be decoded";
const DECODE_ERROR_MAX_CHARS: usize = 200;

pub fn is_cloud_github_api(origin: &crate::transport::origin::InstanceOrigin) -> bool {
    origin.canonical() == CLOUD_GITHUB_API_ORIGIN
}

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

#[derive(Clone)]
pub struct HttpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub struct TransportFault {
    pub failure: ConnectionFailure,
    pub error: Error,
    pub delivery: WriteDelivery,
}

impl TransportFault {
    pub fn new(failure: ConnectionFailure) -> Self {
        Self::with_delivery(failure, WriteDelivery::Unconfirmed)
    }

    pub fn with_delivery(failure: ConnectionFailure, delivery: WriteDelivery) -> Self {
        Self { failure, error: provider_error(failure), delivery }
    }

    pub fn with_error(failure: ConnectionFailure, error: Error) -> Self {
        Self { failure, error, delivery: WriteDelivery::Unconfirmed }
    }
}

pub type TransportResult = std::result::Result<HttpResponse, TransportFault>;

struct Attempted {
    response: HttpResponse,
    post_commit_fault: Option<Error>,
    delivery: WriteDelivery,
}

impl Attempted {
    fn clean(response: HttpResponse, delivery: WriteDelivery) -> Self {
        Self { response, post_commit_fault: None, delivery }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum SpendCaller {
    GuiPoll,
    ManualRefresh,
    Cli,
    Daemon,
}

impl SpendCaller {
    pub fn label(self) -> &'static str {
        match self {
            Self::GuiPoll => GUI_POLL_CALLER,
            Self::ManualRefresh => MANUAL_REFRESH_CALLER,
            Self::Cli => CLI_CALLER,
            Self::Daemon => DAEMON_CALLER,
        }
    }
}

#[derive(Clone, Copy)]
struct SpendCall {
    graphql_operation: Option<&'static str>,
    source: CredentialSource,
    caller: SpendCaller,
}

struct AttemptPlan {
    classify: Method,
    policy: BackoffPolicy,
    graphql_operation: Option<&'static str>,
}

impl AttemptPlan {
    fn new(
        classify: Method,
        policy: BackoffPolicy,
        graphql_operation: Option<&'static str>,
    ) -> Self {
        Self { classify, policy, graphql_operation }
    }

    fn standard(classify: Method) -> Self {
        Self::new(classify, BackoffPolicy::bounded(), None)
    }
}

pub struct GraphQlResponse {
    pub value: Value,
    pub rate_limit: RateLimit,
    pub headers: HeaderMap,
}

impl GraphQlResponse {
    pub(crate) fn into_data<D: serde::de::DeserializeOwned>(self) -> Result<(D, RateLimit)> {
        let data = serde_json::from_value::<Response<D>>(self.value)
            .map_err(|error| {
                let detail: String = error
                    .to_string()
                    .chars()
                    .filter(|character| !character.is_control() && !is_bidi_control(*character))
                    .take(DECODE_ERROR_MAX_CHARS)
                    .collect();
                invalid(&format!("{RESPONSE_NOT_DECODABLE}: {detail}"))
            })?
            .data
            .ok_or_else(|| invalid(RESPONSE_NOT_DECODABLE))?;
        Ok((data, self.rate_limit))
    }
}

pub type ResponseFuture<'a> = Pin<Box<dyn Future<Output = TransportResult> + Send + 'a>>;

pub trait HttpTransport: Send + Sync {
    fn send(&self, request: Request) -> ResponseFuture<'_>;
}

pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    pub(crate) fn from_client(client: reqwest::Client) -> Self {
        Self { client }
    }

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
            let mut response = self
                .client
                .execute(request)
                .await
                .map_err(|error| transport_fault(&error, false))?;
            if let Some(declared) =
                response.content_length().filter(|size| *size > MAX_RESPONSE_BYTES as u64)
            {
                return Err(oversized_response(declared));
            }
            let status = response.status();
            let headers = response.headers().clone();
            let mut body = Vec::new();
            while let Some(chunk) =
                response.chunk().await.map_err(|error| transport_fault(&error, true))?
            {
                let received = body.len() + chunk.len();
                if received > MAX_RESPONSE_BYTES {
                    return Err(oversized_response(received as u64));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(HttpResponse { status, headers, body })
        })
    }
}

#[derive(Debug, Clone)]
pub enum GuardedPage {
    Available(Page<Value>),
    EndpointUnavailable,
    Unauthorized,
}

tokio::task_local! {
    static BACKGROUND_PASS: ();
}

fn in_background_pass() -> bool {
    BACKGROUND_PASS.try_with(|_| ()).is_ok()
}

pub async fn run_background_pass<F: Future>(pass: F) -> F::Output {
    BACKGROUND_PASS.scope((), pass).await
}

pub struct ApiClient {
    credential: BoundCredential,
    transport: Arc<dyn HttpTransport>,
    session: Option<Arc<crate::oauth::session::OAuthSession>>,
    rate_limits: Arc<RateLimitLedger>,
    pub(crate) clock: Arc<dyn Clock>,
    sleeper: Arc<dyn Sleeper>,
    jitter: Arc<dyn Jitter>,
    validators: Arc<ValidatorCache>,
    credential_source: CredentialSource,
    caller: SpendCaller,
    github_requests: Arc<Semaphore>,
    file_pages: PageCache,
    detail_pages: PageCache,
    list_pages: ListPageCache,
}

type PageCache = Mutex<BoundedFifoMap<CachedPage>>;

#[derive(Clone)]
struct CachedPage {
    validator: CachedValidator,
    response: HttpResponse,
}

fn github_requests_for(scope: &AccountScope) -> Result<Arc<Semaphore>> {
    static LIMITERS: OnceLock<Mutex<HashMap<AccountScope, Weak<Semaphore>>>> = OnceLock::new();
    let mut limiters = LIMITERS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| invalid(POISONED_GITHUB_LIMITERS))?;
    if let Some(limiter) = limiters.get(scope).and_then(Weak::upgrade) {
        return Ok(limiter);
    }
    limiters.retain(|_, limiter| limiter.strong_count() > 0);
    let limiter = Arc::new(Semaphore::new(MAX_GITHUB_CONCURRENT_REQUESTS));
    limiters.insert(scope.clone(), Arc::downgrade(&limiter));
    Ok(limiter)
}

impl ApiClient {
    pub fn new(
        credential: BoundCredential,
        transport: Arc<dyn HttpTransport>,
        caller: SpendCaller,
    ) -> Result<Self> {
        let github_requests = github_requests_for(credential.scope())?;
        Ok(Self {
            credential,
            transport,
            session: None,
            rate_limits: ledger_for(CredentialSource::Supplied)?,
            clock: Arc::new(SystemClock),
            sleeper: Arc::new(TokioSleeper),
            jitter: Arc::new(SystemJitter),
            validators: Arc::new(ValidatorCache::new()?),
            credential_source: CredentialSource::Supplied,
            caller,
            github_requests,
            file_pages: Mutex::new(BoundedFifoMap::new(MAX_CACHED_GITHUB_FILE_PAGES)?),
            detail_pages: Mutex::new(BoundedFifoMap::new(MAX_CACHED_DETAIL_PAGES)?),
            list_pages: ListPageCache::new()?,
        })
    }

    pub fn with_credential_source(mut self, source: CredentialSource) -> Result<Self> {
        self.rate_limits = ledger_for(source)?;
        self.credential_source = source;
        Ok(self)
    }

    pub async fn wait_for_retry_backoff(&self, retry: u32) -> Result<()> {
        let ceiling = BackoffPolicy::bounded().ceiling_for(retry);
        let ceiling_millis = u64::try_from(ceiling.as_millis())
            .map_err(|_| Error::Validation { reason: RETRY_DELAY_OUT_OF_RANGE.to_owned() })?;
        let delay_millis = self.jitter.millis_upto(ceiling_millis)?;
        if delay_millis > ceiling_millis {
            return Err(Error::Validation { reason: RETRY_JITTER_OUT_OF_RANGE.to_owned() });
        }
        self.sleeper.sleep(Duration::from_millis(delay_millis)).await;
        Ok(())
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
        if self.scope().instance().kind() == ProviderKind::GitLab {
            self.credential.origin().gitlab_rest_prefix()?;
        }
        let value = self.get(&["user"]).await?;
        let id = crate::contract::identity::AccountId::new(
            &crate::wire::count(&value, "id")?.to_string(),
        )?;
        let login = crate::wire::text(
            &value,
            match self.scope().instance().kind() {
                ProviderKind::GitHub | ProviderKind::Forgejo => "login",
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

    pub async fn review_repository_credentials(
        &self,
        identity: &crate::review_repository::ReviewRepositoryIdentity,
        login: &str,
    ) -> Result<crate::review_repository::ReviewRepositoryCredentialSource> {
        use shared_errors::ReviewRepositoryRejection;

        if identity.scope() != self.scope() {
            return Err(Error::ReviewRepository {
                reason: ReviewRepositoryRejection::IdentityMismatch,
            });
        }
        let token = match &self.session {
            Some(session) => session.access_token().await,
            None => self.credential.review_token(),
        }
        .map_err(|_| Error::ReviewRepository {
            reason: ReviewRepositoryRejection::CredentialUnavailable,
        })?;
        crate::review_repository::ReviewRepositoryCredentialSource::new(
            identity,
            login,
            self.session.is_some()
                || self.credential.scheme() == crate::contract::auth::AuthScheme::Bearer,
            token,
        )
    }

    pub fn scope(&self) -> &AccountScope {
        self.credential.scope()
    }

    fn decode_context(&self, url: &Url, operation: &str) -> Result<String> {
        let provider = self.scope().instance().kind();
        let route = ApiRoute::parse(self.scope().instance(), url)?;
        Ok(format!("{} {operation} {}", provider.label(), route.endpoint_template()))
    }

    fn decode_response(
        &self,
        response: &HttpResponse,
        url: &Url,
        operation: &str,
    ) -> Result<Value> {
        decode_body(response, &self.decode_context(url, operation)?)
    }

    pub async fn get(&self, segments: &[&str]) -> Result<Value> {
        self.get_with_query(segments, &[]).await
    }

    pub async fn get_with_server_date(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
    ) -> Result<(Value, Option<i64>)> {
        let url = self.credential.origin().resolve(segments, query)?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        self.check_status(&url, &response)?;
        let server_seconds = headers::server_date_seconds(&response.headers)?;
        Ok((self.decode_response(&response, &url, Method::GET.as_str())?, server_seconds))
    }

    pub(crate) async fn get_once(&self, segments: &[&str]) -> Result<Value> {
        let url = self.credential.origin().resolve(segments, &[])?;
        let route = ApiRoute::parse(self.scope().instance(), &url)?;
        let call = self.call(None);
        self.check_rate_limit(&route, call, &self.clock.now()?)?;
        let request = self.signed_request(&Method::GET, &url, None, &HeaderMap::new()).await?;
        let permit = self.github_permit().await?;
        self.check_rate_limit(&route, call, &self.clock.now()?)?;
        let response = self.transport.send(request).await.map_err(|fault| fault.error)?;
        self.observe_delivery(&route, &response, call)?;
        drop(permit);
        self.reject_missing_native_stack(&response)?;
        self.check_status(&url, &response)?;
        self.decode_response(&response, &url, Method::GET.as_str())
    }

    pub(crate) async fn get_with_query(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
    ) -> Result<Value> {
        let url = self.credential.origin().resolve(segments, query)?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        self.check_status(&url, &response)?;
        self.decode_response(&response, &url, Method::GET.as_str())
    }

    pub async fn get_capability(
        &self,
        segments: &[&str],
        capability: Capability,
    ) -> Result<CapabilityOutcome<Value>> {
        let url = self.credential.origin().resolve(segments, &[])?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        let absent = endpoint_absent(response.status);
        self.capability_outcome(&url, &response, capability, absent)
    }

    pub(crate) async fn get_commit_pull_requests(
        &self,
        segments: &[&str],
        commit_oid: &str,
    ) -> Result<CapabilityOutcome<Option<Value>>> {
        let query = [(
            "per_page",
            crate::contract::commit_pull_requests::MAX_COMMIT_PULL_REQUESTS.to_string(),
        )];
        let url = self.credential.origin().resolve(segments, &query)?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        match response.status {
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => {
                Ok(CapabilityOutcome::unavailable(Capability::CommitPullRequests))
            }
            StatusCode::NOT_FOUND => Ok(CapabilityOutcome::Available(None)),
            StatusCode::UNPROCESSABLE_ENTITY
                if self.scope().instance().kind() == ProviderKind::GitHub =>
            {
                let value = self.decode_response(&response, &url, Method::GET.as_str())?;
                let missing = format!("No commit found for SHA: {commit_oid}");
                if value.get("message").and_then(Value::as_str) == Some(missing.as_str()) {
                    return Ok(CapabilityOutcome::Available(None));
                }
                self.check_status(&url, &response)?;
                Err(invalid("unexpected commit pull request response status"))
            }
            _ => {
                self.check_status(&url, &response)?;
                Ok(CapabilityOutcome::Available(Some(self.decode_response(
                    &response,
                    &url,
                    Method::GET.as_str(),
                )?)))
            }
        }
    }

    fn capability_outcome(
        &self,
        url: &Url,
        response: &HttpResponse,
        capability: Capability,
        absent: bool,
    ) -> Result<CapabilityOutcome<Value>> {
        if absent {
            return Ok(CapabilityOutcome::unavailable(capability));
        }
        self.check_status(url, response)?;
        Ok(CapabilityOutcome::Available(self.decode_response(
            response,
            url,
            Method::GET.as_str(),
        )?))
    }

    fn reject_missing_native_stack(&self, response: &HttpResponse) -> Result<()> {
        if response.status == StatusCode::NOT_FOUND && missing_native_stack(response)? {
            return Err(Error::ProviderNativeStackMissing {
                provider: self.scope().instance().kind().label().to_string(),
            });
        }
        Ok(())
    }

    pub(crate) async fn github_file(&self, segments: &[&str], reference: &str) -> Result<Vec<u8>> {
        let url = self.credential.origin().resolve(segments, &[("ref", reference.to_owned())])?;
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static(GITHUB_RAW_ACCEPT));
        let response = self
            .attempt_response(Method::GET, url.clone(), None, &headers, BodyExpectation::Opaque)
            .await?;
        self.check_status(&url, &response)?;
        Ok(response.body)
    }

    pub(crate) async fn public_github_file(&self, segments: &[&str]) -> Result<Vec<u8>> {
        let url = origin::InstanceOrigin::parse(GITHUB_PUBLIC_RAW)?.resolve(segments, &[])?;
        let response =
            self.transport.send(unauthenticated_get(&url)).await.map_err(|fault| fault.error)?;
        if response.status != StatusCode::OK {
            return Err(invalid(GITHUB_IMAGE_UNAVAILABLE));
        }
        Ok(response.body)
    }

    pub(crate) async fn public_image(
        &self,
        url: &Url,
        redirect_permitted: fn(&Url) -> bool,
    ) -> Result<Vec<u8>> {
        let first =
            self.transport.send(unauthenticated_get(url)).await.map_err(|fault| fault.error)?;
        let response = if first.status.is_redirection() {
            let target = redirect_location(&first.headers)?;
            if !redirect_permitted(&target) {
                return Err(invalid(UNTRUSTED_IMAGE_REDIRECT));
            }
            self.transport.send(unauthenticated_get(&target)).await.map_err(|fault| fault.error)?
        } else {
            first
        };
        if response.status != StatusCode::OK {
            return Err(invalid(GITHUB_IMAGE_UNAVAILABLE));
        }
        Ok(response.body)
    }

    pub async fn job_log(
        &self,
        segments: &[&str],
        capability: Capability,
    ) -> Result<CapabilityOutcome<Vec<u8>>> {
        let url = self.credential.origin().resolve(segments, &[])?;
        let response =
            self.request_expecting(Method::GET, url.clone(), None, BodyExpectation::Opaque).await?;
        if log_absent(response.status) {
            return Ok(CapabilityOutcome::unavailable(capability));
        }
        // GitHub job logs 302 to a signed, non-origin-fixed URL.
        if response.status.is_redirection() {
            let target = redirect_target(self.scope().instance(), &response.headers)?;
            let redirected = self
                .transport
                .send(unauthenticated_get(&target))
                .await
                .map_err(|fault| fault.error)?;
            if log_absent(redirected.status) {
                return Ok(CapabilityOutcome::unavailable(capability));
            }
            self.check_status(&target, &redirected)?;
            return Ok(CapabilityOutcome::Available(redirected.body));
        }
        self.check_status(&url, &response)?;
        Ok(CapabilityOutcome::Available(response.body))
    }

    pub(crate) async fn text(&self, segments: &[&str]) -> Result<Vec<u8>> {
        let url = self.credential.origin().resolve(segments, &[])?;
        let response =
            self.request_expecting(Method::GET, url.clone(), None, BodyExpectation::Opaque).await?;
        self.check_status(&url, &response)?;
        Ok(response.body)
    }

    pub async fn post(&self, segments: &[&str], payload: Value) -> Result<WriteOutcome<Value>> {
        self.write(Method::POST, segments, Some(payload)).await
    }

    pub async fn post_empty(&self, segments: &[&str]) -> Result<WriteOutcome<Value>> {
        self.write(Method::POST, segments, None).await
    }

    pub async fn delete(&self, segments: &[&str]) -> Result<WriteOutcome<Value>> {
        self.write(Method::DELETE, segments, None).await
    }

    pub async fn delete_with_payload(
        &self,
        segments: &[&str],
        payload: Value,
    ) -> Result<WriteOutcome<Value>> {
        self.write(Method::DELETE, segments, Some(payload)).await
    }

    pub async fn patch(&self, segments: &[&str], payload: Value) -> Result<WriteOutcome<Value>> {
        self.write(Method::PATCH, segments, Some(payload)).await
    }

    pub async fn put(&self, segments: &[&str], payload: Value) -> Result<WriteOutcome<Value>> {
        self.write(Method::PUT, segments, Some(payload)).await
    }

    async fn write(
        &self,
        method: Method,
        segments: &[&str],
        payload: Option<Value>,
    ) -> Result<WriteOutcome<Value>> {
        let url = self
            .credential
            .origin()
            .resolve(segments, &[])
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
        let bytes = payload
            .map(|payload| encode_request(&payload))
            .transpose()
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
        let operation = method.as_str().to_string();
        let attempted =
            match self.attempt(method, url.clone(), bytes, BodyExpectation::Opaque).await {
                Ok(attempted) => attempted,
                Err(refused) => return write_outcome_for(refused),
            };
        let response = attempted.response;
        if !response.status.is_success() && attempted.delivery == WriteDelivery::Unconfirmed {
            return Ok(WriteOutcome::uncertain());
        }
        self.check_write_status(&url, &response, self.call(None))
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PostSend))?;
        let may_be_empty = response.status == StatusCode::NO_CONTENT
            || self.scope().instance().kind() == ProviderKind::Forgejo;
        if may_be_empty && response.body.is_empty() {
            return Ok(confirmed_outcome(Value::Null, attempted.post_commit_fault));
        }
        match self.decode_response(&response, &url, &operation) {
            Ok(value) => Ok(confirmed_outcome(value, attempted.post_commit_fault)),
            Err(error) => Ok(WriteOutcome::Uncertain {
                detail: uncertain_decode_detail(&error, attempted.post_commit_fault.as_ref()),
            }),
        }
    }

    pub async fn stacks_page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        cursor: PageCursor,
        capability: Capability,
        repository_id: &RemoteRepositoryId,
    ) -> Result<CapabilityOutcome<Page<Value>>> {
        let alternate = self
            .credential
            .origin()
            .resolve(&["repositories", repository_id.as_str(), "stacks"], query)?;
        let (endpoint, url, visited_pages) =
            self.page_url(segments, query, cursor, Some(alternate.path()))?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        if stack_absent(response.status) {
            return Ok(CapabilityOutcome::unavailable(capability));
        }
        Ok(CapabilityOutcome::Available(self.page_from_response(
            &endpoint,
            &url,
            &response,
            Some(alternate.path()),
            visited_pages,
        )?))
    }
}

const GITHUB_STACK_GET_DOCUMENTATION_URL: &str =
    "https://docs.github.com/rest/pulls/stacks#get-a-pull-request-stack";

fn provider_message(body: &[u8]) -> Option<String> {
    if body.len() > MAX_RESPONSE_BYTES {
        return None;
    }
    refusal_text(&serde_json::from_slice::<Value>(body).ok()?)
}

fn refusal_text(value: &Value) -> Option<String> {
    let field = value.get("message").or_else(|| value.get("error"))?;
    let mut text = match field.as_str() {
        Some(text) => text.to_owned(),
        None => field.to_string(),
    };
    let entries = value.get("errors").and_then(Value::as_array);
    for entry in entries.into_iter().flatten().filter_map(refusal_entry) {
        text = format!("{text}: {entry}");
    }
    Some(
        text.chars()
            .filter(|character| !character.is_control() && !is_bidi_control(*character))
            .take(WRITE_REFUSAL_DETAIL_MAX_CHARS)
            .collect(),
    )
}

fn refusal_entry(entry: &Value) -> Option<String> {
    match entry.as_str().or_else(|| entry.get("message")?.as_str()) {
        Some(text) => Some(text.to_owned()),
        None => Some(format!("{} {}", entry.get("field")?.as_str()?, entry.get("code")?.as_str()?)),
    }
}

fn missing_native_stack(response: &HttpResponse) -> Result<bool> {
    if response.body.is_empty() {
        return Ok(false);
    }
    if response.body.len() > MAX_RESPONSE_BYTES {
        return Err(invalid("provider response exceeds its size limit"));
    }
    Ok(serde_json::from_slice::<Value>(&response.body).is_ok_and(|value| {
        value.get("message").and_then(Value::as_str) == Some("Not Found")
            && value.get("documentation_url").and_then(Value::as_str)
                == Some(GITHUB_STACK_GET_DOCUMENTATION_URL)
            && value.get("status").and_then(Value::as_str) == Some("404")
    }))
}

fn redirect_location(headers: &HeaderMap) -> Result<Url> {
    let location = headers.get(LOCATION).ok_or_else(|| invalid(MALFORMED_REDIRECT_LOCATION))?;
    let location = location.to_str().map_err(|_| invalid(NON_TEXT_REDIRECT_LOCATION))?;
    if location.is_empty() || location.len() > origin::MAX_REQUEST_URL_BYTES {
        return Err(invalid(MALFORMED_REDIRECT_LOCATION));
    }
    let url = Url::parse(location).map_err(|_| invalid(MALFORMED_REDIRECT_LOCATION))?;
    if url.scheme() != origin::HTTPS_SCHEME
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return Err(invalid(MALFORMED_REDIRECT_LOCATION));
    }
    Ok(url)
}

fn redirect_target(
    instance: &crate::contract::identity::ProviderInstance,
    headers: &HeaderMap,
) -> Result<Url> {
    let url = redirect_location(headers)?;
    let host = url.host_str().ok_or_else(|| invalid(MALFORMED_REDIRECT_LOCATION))?;
    if instance.kind() != ProviderKind::GitHub
        || instance.deployment() != crate::contract::identity::Deployment::Cloud
        || !host.to_ascii_lowercase().ends_with(GITHUB_JOB_LOG_REDIRECT_HOST_SUFFIX)
    {
        return Err(invalid(UNTRUSTED_REDIRECT_HOST));
    }
    Ok(url)
}

fn unauthenticated_get(url: &Url) -> Request {
    let mut request = Request::new(Method::GET, url.clone());
    request.headers_mut().insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));
    request
}

struct RefusedCall {
    error: Error,
    delivery: WriteDelivery,
    exhausted_on: Option<ConnectionFailure>,
}

struct GraphQlFailure {
    error: Error,
    exhausted_on: Option<ConnectionFailure>,
    refusal: Option<(StatusCode, ConnectionFailure)>,
}

impl GraphQlFailure {
    fn halves_page(&self) -> bool {
        self.exhausted_on.is_some_and(ConnectionFailure::halves_page)
    }
}

impl From<Error> for GraphQlFailure {
    fn from(error: Error) -> Self {
        Self { error, exhausted_on: None, refusal: None }
    }
}

impl From<RefusedCall> for GraphQlFailure {
    fn from(refused: RefusedCall) -> Self {
        Self { error: refused.error, exhausted_on: refused.exhausted_on, refusal: None }
    }
}

enum Probe {
    Answered(HttpResponse),
    Unavailable(HttpResponse),
}

enum ConditionalExchange {
    NotModified { poll_interval: Option<Duration>, server_at: Option<i64> },
    Modified { response: HttpResponse, poll_interval: Option<Duration> },
    Unavailable(HttpResponse),
}
