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

use std::collections::{BTreeSet, HashMap};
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
use crate::wire::invalid;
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
use list_pages::ListPageCache;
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
const JSON_CONTENT_TYPE: &str = "application/json";
const GITHUB_RAW_ACCEPT: &str = "application/vnd.github.raw+json";
const GITHUB_PUBLIC_RAW: &str = "https://raw.githubusercontent.com/";
const GITHUB_IMAGE_UNAVAILABLE: &str = "GitHub image unavailable";
const UNTRUSTED_IMAGE_REDIRECT: &str = "GitHub image redirect targets a host outside the allowlist";
const GITHUB_ACCEPT: &str = "application/vnd.github+json";
const GITHUB_VERSION: &str = "2022-11-28";
pub const MAX_GITHUB_CONCURRENT_REQUESTS: usize = 2;
const CACHED_GITHUB_PULLS: usize = 3;
pub const MAX_CACHED_GITHUB_FILE_PAGES: usize = CACHED_GITHUB_PULLS
    * crate::review_capture::GITHUB_REVIEW_FILES_PAGE_CEILING.div_ceil(DEFAULT_PAGE_SIZE as usize);
const MAX_CACHED_DETAIL_PAGES: usize = 32;
const MAX_CACHED_PAGE_BYTES: usize = 2 * 1024 * 1024;
const POISONED_PAGE_CACHE: &str = "provider page cache is unavailable";
const GITHUB_PERMIT_CLOSED: &str = "provider request concurrency limiter is closed";
const POISONED_GITHUB_LIMITERS: &str = "provider request concurrency limiters are unavailable";
const VALIDATOR_ON_CONTINUED_PAGE: &str =
    "a conditional validator applies only to the first provider page";
const UNAVAILABLE_CONDITIONAL_ENDPOINT: &str =
    "the provider endpoint answered a conditional request as unavailable";
const STALE_PAGE: &str = "provider returned an unchanged page without a cached response";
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
const RATE_LIMIT_COOLOFF_ACTIVE: &str = "the provider rate limit is in cool-off";
const BACKGROUND_RESERVE_ACTIVE: &str =
    "the remaining provider budget is reserved for interactive requests until it resets";
const TRANSPORT_PROVIDER: &str = "transport";
const OVERSIZED_RESPONSE: &str = "provider response exceeds its size limit";
const INVALID_JSON_RESPONSE: &str = "provider response is not valid JSON";
const JSON_CATEGORY_IO: &str = "io";
const JSON_CATEGORY_SYNTAX: &str = "syntax";
const JSON_CATEGORY_DATA: &str = "data";
const JSON_CATEGORY_EOF: &str = "eof";
const HEADER_DIAGNOSTICS_PREFIX: &str = "; header diagnostics: ";
const HEADER_DIAGNOSTICS_JOIN: &str = ", ";
const READ_POST_COMMIT_FAULT: &str =
    "the response was received but the rate-limit ledger could not record it";
const RETRY_DELAY_OUT_OF_RANGE: &str = "provider retry delay exceeds the supported range";
const RETRY_JITTER_OUT_OF_RANGE: &str = "provider retry jitter exceeded its full-jitter ceiling";
const GITHUB_LIST_FIELDS: [&str; 4] = ["check_runs", "jobs", "workflow_runs", "items"];
const FORGEJO_LIST_FIELDS: [&str; 1] = ["data"];
const SINGLE_ROW_PAGE: &str = "1";
const NON_SEQUENTIAL_PROVIDER_PAGE: &str = "pagination link skipped a provider page";
const POST_COMMIT_FAULT_PREFIX: &str = "; post-commit fault: ";
const MALFORMED_REDIRECT_LOCATION: &str =
    "provider job log redirect location is missing or malformed";
const NON_TEXT_REDIRECT_LOCATION: &str = "provider job log redirect location is not valid text";
const UNTRUSTED_REDIRECT_HOST: &str =
    "provider job log redirect targets a host outside the trusted allowlist";
const GITHUB_JOB_LOG_REDIRECT_HOST_SUFFIX: &str = ".blob.core.windows.net";
pub const CLOUD_GITHUB_API_ORIGIN: &str = "https://api.github.com:443";
const MALFORMED_GRAPHQL_ENVELOPE: &str = "the provider GraphQL response envelope is malformed";
const GRAPHQL_ERRORS: &str = "the provider returned GraphQL errors for the query";
const GRAPHQL_ERROR_DIAGNOSTICS_LIMIT: usize = 3;
const GRAPHQL_ERROR_PATH_SEGMENTS_LIMIT: usize = 5;
const GRAPHQL_ERROR_UNKNOWN: &str = "unknown";
const GRAPHQL_SEGMENT: &str = "graphql";
const GRAPHQL_ERROR_FORBIDDEN: &str = "forbidden";
const GRAPHQL_ERROR_NOT_FOUND: &str = "not_found";
const REFUSED_REPOSITORY: &str = "repository";
const GRAPHQL_ERROR_RATE_LIMITED: &str = "rate_limited";
const GRAPHQL_RATE_LIMIT_FIELD: &str = "rateLimit";
const GRAPHQL_RESET_AT_FIELD: &str = "resetAt";
const GRAPHQL_RESET_AT_MALFORMED: &str = "; resetAt malformed";
const TRANSPORT_OPERATION: &str = "transport";
const GRAPHQL_ERROR_INVALID: &str = "invalid";
const GRAPHQL_ERROR_INSUFFICIENT_SCOPES: &str = "insufficient_scopes";
const GRAPHQL_ERROR_RESOURCE_ACCESS: &str = "resource_access";
const GRAPHQL_ERROR_COMPLEXITY: &str = "complexity";
const GRAPHQL_ERROR_INTERNAL: &str = "internal";
const GRAPHQL_ERROR_BAD_CREDENTIALS_MESSAGE: &str = "bad credentials";
const GRAPHQL_ERROR_REQUIRED_SCOPES_MESSAGE: &str = "required scopes";
const GRAPHQL_ERROR_REQUIRES_AUTHENTICATION_MESSAGE: &str = "requires authentication";
const GRAPHQL_ERROR_MUST_BE_AUTHENTICATED_MESSAGE: &str = "must be authenticated";
const GRAPHQL_ERROR_NOT_AUTHORIZED_MESSAGE: &str = "not authorized";
const GRAPHQL_ERROR_RESOURCE_ACCESS_MESSAGE: &str = "resource not accessible";
const GRAPHQL_ERROR_VALIDATION_MESSAGE: &str = "validation";
const GRAPHQL_ERROR_UNDEFINED_FIELD_MESSAGE: &str = "cannot query field";
const GRAPHQL_ERROR_COMPLEXITY_MESSAGE: &str = "complexity";
const GRAPHQL_ERROR_NODE_LIMIT_MESSAGE: &str = "node limit";
const GRAPHQL_ERROR_RESOURCE_LIMIT_MESSAGE: &str = "resource limit";
const GRAPHQL_ERROR_RATE_LIMIT_MESSAGE: &str = "rate limit";
const GRAPHQL_ERROR_INTERNAL_MESSAGE: &str = "internal server error";
const GRAPHQL_ERROR_EXECUTION_MESSAGE: &str = "something went wrong while executing";
const REQUEST_TOO_LARGE: &str = "provider request exceeds its size limit";
const REQUEST_NOT_ENCODABLE: &str = "provider request could not be encoded";
const RESPONSE_NOT_DECODABLE: &str = "provider response could not be decoded";
const DECODE_ERROR_MAX_CHARS: usize = 200;
const GRAPHQL_INBOX_OPERATION: &str = "PullRequestInboxPage";
const GRAPHQL_SYNC_OPERATION: &str = "PullRequestSyncPage";
const THREAD_ID_FIELD: &str = "review thread id";
const REVIEW_THREADS_PAGE_SIZE: usize = 50;
const REVIEW_THREAD_COMMENTS_PAGE_SIZE: usize = 100;
const INVALID_GITLAB_QUERY: &str = "GitLab query is invalid";
const GITLAB_REVIEWER_SIZE_FIELD: &str = "reviewerSize";
const GITLAB_REVIEWERS_OPERATION: &str = "GitLabMergeRequestReviewerStates";
const GITLAB_BASE_REFS_OPERATION: &str = "GitLabMergeRequestBaseRefs";
const GRAPHQL_INBOX_SEARCH_PATH: &str = "search";
const GRAPHQL_INBOX_AUTHOR_PATH: &str = "search.nodes.author";
const GRAPHQL_INBOX_REPOSITORY_PATH: &str = "search.nodes.repository";
const GRAPHQL_INBOX_LABELS_PATH: &str = "search.nodes.labels";
const GRAPHQL_INBOX_REVIEW_REQUESTS_PATH: &str = "search.nodes.reviewRequests";
const GRAPHQL_INBOX_LATEST_REVIEWS_PATH: &str = "search.nodes.latestReviews";
const GRAPHQL_SYNC_REPOSITORY_PATH: &str = "repository";
const GRAPHQL_SYNC_AUTHOR_PATH: &str = "repository.pullRequests.nodes.author";
const GRAPHQL_SYNC_LABELS_PATH: &str = "repository.pullRequests.nodes.labels";
const GRAPHQL_SYNC_REVIEW_REQUESTS_PATH: &str = "repository.pullRequests.nodes.reviewRequests";
const GRAPHQL_SYNC_LATEST_REVIEWS_PATH: &str = "repository.pullRequests.nodes.latestReviews";
const STALE_NOT_MODIFIED: &str =
    "the provider answered not-modified for a validator that is no longer cached";
const AUTHORED_INBOX_QUALIFIER: &str = "author:@me";
const REVIEW_REQUESTED_INBOX_QUALIFIER: &str = "review-requested:@me";
const OPEN_INBOX_STATE_QUALIFIER: &str = "is:open";
const RECENT_INBOX_STATE_QUALIFIER: &str = "is:closed";
const OPEN_INBOX_SORT: &str = "created-desc";
const RECENT_INBOX_SORT: &str = "updated-desc";
const INVALID_OWNER: &str = "invalid repository owner";
const INVALID_NAME: &str = "invalid repository name";
const INVALID_SYNC_CURSOR: &str = "invalid sync cursor";

pub fn is_cloud_github_api(origin: &crate::transport::origin::InstanceOrigin) -> bool {
    origin.canonical() == CLOUD_GITHUB_API_ORIGIN
}

// see NGG-226: unforgeable parameters for fixed GraphQL PR sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubSyncRequest {
    owner: String,
    name: String,
    cursor: Option<String>,
    pass: PullRequestSyncPass,
    page_size: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubHoverReviewRequest {
    repository: GitHubSyncRequest,
    number: u32,
}

impl GitHubHoverReviewRequest {
    pub(crate) fn variables(&self) -> pull_request_hover_review::Variables {
        pull_request_hover_review::Variables {
            owner: self.repository.owner().to_owned(),
            name: self.repository.name().to_owned(),
            number: i64::from(self.number),
        }
    }

    pub(crate) fn new(owner: &str, name: &str, number: u64) -> Result<Self> {
        Ok(Self {
            repository: GitHubSyncRequest::new(owner, name, None, PullRequestSyncPass::Full)?,
            number: crate::contract::sync::checked_pr_number(number)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubPullRequestTimelineRequest {
    repository: GitHubSyncRequest,
    number: u32,
}

impl GitHubPullRequestTimelineRequest {
    pub(crate) fn variables(&self, limit: usize) -> Result<pull_request_timeline::Variables> {
        Ok(pull_request_timeline::Variables {
            owner: self.repository.owner().to_owned(),
            name: self.repository.name().to_owned(),
            number: i64::from(self.number),
            limit: to_graphql_int(limit)?,
        })
    }

    pub(crate) fn new(owner: &str, name: &str, number: u64) -> Result<Self> {
        Ok(Self {
            repository: GitHubSyncRequest::new(owner, name, None, PullRequestSyncPass::Full)?,
            number: crate::contract::sync::checked_pr_number(number)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubConversationProbeRequest {
    repository: GitHubSyncRequest,
    number: u32,
}

impl GitHubConversationProbeRequest {
    pub(crate) fn variables(&self) -> pull_request_conversation_probe::Variables {
        pull_request_conversation_probe::Variables {
            owner: self.repository.owner().to_owned(),
            name: self.repository.name().to_owned(),
            number: i64::from(self.number),
        }
    }

    pub(crate) fn new(owner: &str, name: &str, number: u64) -> Result<Self> {
        Ok(Self {
            repository: GitHubSyncRequest::new(owner, name, None, PullRequestSyncPass::Full)?,
            number: crate::contract::sync::checked_pr_number(number)?,
        })
    }
}

fn checked_cursor(cursor: &str) -> Result<String> {
    if cursor.is_empty()
        || cursor.len() > crate::contract::sync::MAX_SYNC_CURSOR_BYTES
        || !cursor.is_ascii()
        || cursor.chars().any(char::is_control)
    {
        return Err(invalid(INVALID_SYNC_CURSOR));
    }
    Ok(cursor.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubThreadCommentsRequest {
    thread_id: String,
    cursor: String,
}

impl GitHubThreadCommentsRequest {
    pub(crate) fn new(thread_id: &str, cursor: &str) -> Result<Self> {
        Ok(Self {
            thread_id: crate::github_mutations::node_id(thread_id, THREAD_ID_FIELD)?,
            cursor: checked_cursor(cursor)?,
        })
    }

    pub(crate) fn variables(&self) -> Result<review_thread_comments::Variables> {
        Ok(review_thread_comments::Variables {
            thread_id: self.thread_id.clone(),
            cursor: Some(self.cursor.clone()),
            comment_size: to_graphql_int(REVIEW_THREAD_COMMENTS_PAGE_SIZE)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubReviewThreadsRequest {
    repository: GitHubSyncRequest,
    number: u32,
}

impl GitHubReviewThreadsRequest {
    pub(crate) fn variables(&self) -> Result<pull_request_review_threads::Variables> {
        Ok(pull_request_review_threads::Variables {
            owner: self.repository.owner().to_owned(),
            name: self.repository.name().to_owned(),
            number: i64::from(self.number),
            cursor: self.repository.cursor().map(str::to_owned),
            thread_size: to_graphql_int(REVIEW_THREADS_PAGE_SIZE)?,
            comment_size: to_graphql_int(REVIEW_THREAD_COMMENTS_PAGE_SIZE)?,
        })
    }

    pub(crate) fn new(owner: &str, name: &str, number: u64, cursor: Option<&str>) -> Result<Self> {
        Ok(Self {
            repository: GitHubSyncRequest::new(owner, name, cursor, PullRequestSyncPass::Full)?,
            number: crate::contract::sync::checked_pr_number(number)?,
        })
    }
}

impl GitHubSyncRequest {
    pub(crate) fn new(
        owner: &str,
        name: &str,
        cursor: Option<&str>,
        pass: PullRequestSyncPass,
    ) -> Result<Self> {
        let max_segment = crate::contract::identity::MAX_LOCATOR_SEGMENT_BYTES;
        if owner.is_empty() || owner.len() > max_segment || owner.chars().any(char::is_control) {
            return Err(invalid(INVALID_OWNER));
        }
        if name.is_empty() || name.len() > max_segment || name.chars().any(char::is_control) {
            return Err(invalid(INVALID_NAME));
        }
        let cursor = cursor.map(checked_cursor).transpose()?;
        Ok(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            cursor,
            pass,
            page_size: pass.page_size(),
        })
    }

    pub(crate) fn page_size(&self) -> usize {
        self.page_size
    }

    pub(crate) fn capped_to(&self, cap: usize) -> Self {
        Self { page_size: self.page_size.min(cap), ..self.clone() }
    }

    pub(crate) fn halved(&self) -> Self {
        let halved = (self.page_size / SYNC_PAGE_SIZE_DIVISOR).max(SYNC_PAGE_SIZE_FLOOR);
        Self { page_size: halved, ..self.clone() }
    }

    pub(crate) fn states(&self) -> Vec<pull_request_sync_page::PullRequestState> {
        use PullRequestSyncPass::{Full, History, Open};
        use pull_request_sync_page::PullRequestState::{CLOSED, MERGED, OPEN};
        match self.pass {
            Open => vec![OPEN],
            History => vec![MERGED, CLOSED],
            Full => vec![OPEN, MERGED, CLOSED],
        }
    }

    pub(crate) fn probe_variables(&self) -> Result<pull_request_sync_probe::Variables> {
        Ok(pull_request_sync_probe::Variables {
            owner: self.owner.clone(),
            name: self.name.clone(),
            cursor: self.cursor.clone(),
            states: self.states(),
            page_size: to_graphql_int(self.page_size)?,
        })
    }

    pub(crate) fn owner(&self) -> &str {
        &self.owner
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }
}

// see NGG-329: fixed GraphQL search for one inbox bucket; no caller text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubInboxRequest {
    bucket: PrInboxBucket,
    state: PrInboxStateScope,
    recent_since: String,
    cursor: Option<String>,
}

impl GitHubInboxRequest {
    pub fn new(
        bucket: PrInboxBucket,
        state: PrInboxStateScope,
        recent_since: String,
        cursor: Option<&str>,
    ) -> Result<Self> {
        let cursor = match cursor {
            Some(raw) => Some(checked_inbox_cursor(raw)?.to_owned()),
            None => None,
        };
        Ok(Self { bucket, state, recent_since, cursor })
    }

    pub fn bucket(&self) -> PrInboxBucket {
        self.bucket
    }

    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    pub(crate) fn probe_variables(&self) -> Result<pull_request_inbox_probe::Variables> {
        Ok(pull_request_inbox_probe::Variables {
            search: self.search(),
            cursor: self.cursor.clone(),
            page_size: to_graphql_int(INBOX_GRAPHQL_PAGE_SIZE)?,
        })
    }

    pub fn search(&self) -> String {
        let role = match self.bucket {
            PrInboxBucket::Authored => AUTHORED_INBOX_QUALIFIER,
            PrInboxBucket::ReviewRequested => REVIEW_REQUESTED_INBOX_QUALIFIER,
        };
        match self.state {
            PrInboxStateScope::Open => {
                format!(
                    "is:pr {OPEN_INBOX_STATE_QUALIFIER} archived:false {role} sort:{OPEN_INBOX_SORT}"
                )
            }
            PrInboxStateScope::Recent => format!(
                "is:pr {RECENT_INBOX_STATE_QUALIFIER} archived:false {role} updated:>={} sort:{RECENT_INBOX_SORT}",
                self.recent_since
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubGraphQlRequest {
    Sync(GitHubSyncRequest),
    Inbox(GitHubInboxRequest),
}

impl GitHubGraphQlRequest {
    fn operation(&self) -> &'static str {
        match self {
            Self::Sync(_) => GRAPHQL_SYNC_OPERATION,
            Self::Inbox(_) => GRAPHQL_INBOX_OPERATION,
        }
    }

    fn payload(&self) -> Result<Value> {
        let page_size = to_graphql_int(match self {
            Self::Sync(request) => request.page_size(),
            Self::Inbox(_) => crate::contract::sync::MAX_PULL_REQUESTS_PER_PAGE,
        })?;
        let label_size = to_graphql_int(crate::contract::sync::MAX_SYNC_LABELS)?;
        let reviewer_size = to_graphql_int(crate::contract::sync::MAX_SYNC_REVIEWERS)?;
        let encoded = match self {
            Self::Sync(request) => serde_json::to_value(PullRequestSyncPage::build_query(
                pull_request_sync_page::Variables {
                    owner: request.owner().to_owned(),
                    name: request.name().to_owned(),
                    cursor: request.cursor().map(str::to_owned),
                    states: request.states(),
                    page_size,
                    label_size,
                    reviewer_size,
                },
            )),
            Self::Inbox(request) => serde_json::to_value(PullRequestInboxPage::build_query(
                pull_request_inbox_page::Variables {
                    search: request.search(),
                    cursor: request.cursor().map(str::to_owned),
                    page_size: to_graphql_int(INBOX_GRAPHQL_PAGE_SIZE)?,
                    label_size,
                    reviewer_size,
                },
            )),
        };
        encoded.map_err(|_| invalid(REQUEST_NOT_ENCODABLE))
    }
}

fn to_graphql_int(value: usize) -> Result<i64> {
    i64::try_from(value).map_err(|_| invalid(REQUEST_NOT_ENCODABLE))
}

const GITHUB_GRAPHQL_REQUESTS_PER_POINT: usize = 100;
const INBOX_SEARCH_REQUESTS: usize = 1;
const INBOX_NESTED_CONNECTIONS: usize = 4;
// see NGG-3539
pub(crate) const INBOX_GRAPHQL_PAGE_SIZE: usize =
    (GITHUB_GRAPHQL_REQUESTS_PER_POINT - INBOX_SEARCH_REQUESTS) / INBOX_NESTED_CONNECTIONS;

const GITLAB_REVIEWERS_QUERY: &str = r#"query GitLabMergeRequestReviewerStates($projectPath: ID!, $iids: [String!]!, $pageSize: Int!, $reviewerSize: Int!) {
  project(fullPath: $projectPath) {
    fullPath
    mergeRequests(iids: $iids, first: $pageSize) {
      nodes {
        iid
        reviewers(first: $reviewerSize) {
          nodes {
            username
            mergeRequestInteraction { reviewState }
          }
          pageInfo { hasNextPage }
        }
      }
      pageInfo { hasNextPage }
    }
  }
}
"#;

const GITLAB_BASE_REFS_QUERY: &str = r#"query GitLabMergeRequestBaseRefs($projectPath: ID!, $iids: [String!]!, $pageSize: Int!) {
  project(fullPath: $projectPath) {
    fullPath
    mergeRequests(iids: $iids, first: $pageSize) {
      nodes {
        iid
        diffRefs { baseSha }
      }
      pageInfo { hasNextPage }
    }
  }
}
"#;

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
    pub fn new(config: TransportConfig) -> Result<Self> {
        Self::build(config, true)
    }

    pub fn oauth_loopback_fixture() -> Result<Self> {
        Self::build(TransportConfig::default(), false)
    }

    fn build(config: TransportConfig, https_only: bool) -> Result<Self> {
        if config.timeout.is_zero() || config.timeout > MAX_TIMEOUT {
            return Err(invalid("provider timeout is outside the supported range"));
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .https_only(https_only)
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

    // see NGG-336: seed from store records; persist `validator_records`.
    pub fn with_validators(self, records: &[ConditionalValidatorRecord]) -> Result<Self> {
        self.validators.seed(&self.scope().id(), records)?;
        Ok(self)
    }

    pub fn validator_records(&self) -> Result<Vec<ConditionalValidatorRecord>> {
        self.validators.records(&self.scope().id())
    }

    // see NGG-336: commit a signal's pending captures after its sweep succeeds.
    pub fn commit_validators(&self, pending: &[ValidatorCapture]) -> Result<()> {
        self.validators.commit(&self.scope().id(), pending)
    }

    pub async fn conditional_get(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
    ) -> Result<ConditionalOutcome> {
        let url = self.credential.origin().resolve(segments, query)?;
        let key = RequestKey::for_url(&url)?;
        let sent = self.validators.lookup(&key)?;
        let exchange = self.conditional_exchange(&url, &key, sent.as_ref(), true).await?;
        let (response, poll_interval) = match exchange {
            ConditionalExchange::Unavailable(_) => return Ok(ConditionalOutcome::Unavailable),
            ConditionalExchange::NotModified { poll_interval, .. } => {
                return Ok(ConditionalOutcome::NotModified { poll_interval });
            }
            ConditionalExchange::Modified { response, poll_interval } => (response, poll_interval),
        };
        let rate_limit = RateLimit::from_headers(&response.headers)?;
        let value = self.decode_response(&response, &url, Method::GET.as_str())?;
        let validator = ValidatorCache::capture(
            &self.scope().id(),
            &key,
            &response.headers,
            self.clock.unix_seconds()?,
        )?;
        Ok(ConditionalOutcome::Modified { value, poll_interval, rate_limit, validator })
    }

    pub async fn conditional_fetch(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<Value>> {
        let url = self.credential.origin().resolve(segments, query)?;
        self.supplied_exchange(&url, validator)
            .await?
            .try_map(|response| self.decode_response(&response, &url, Method::GET.as_str()))
    }

    pub async fn conditional_page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        mut cursor: PageCursor,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<Page<Value>>> {
        if validator.is_some() && cursor != PageCursor::First {
            return Err(invalid(VALIDATOR_ON_CONTINUED_PAGE));
        }
        let first = cursor == PageCursor::First;
        let sweep = cursor.take_sweep();
        let (endpoint, url, visited_pages) = self.page_url(segments, query, cursor, None)?;
        if validator.is_none() && self.is_github_file_route(segments) {
            let page = self
                .revalidated_page(
                    &endpoint,
                    &url,
                    visited_pages,
                    crate::github::check_changed_file,
                    &self.file_pages,
                )
                .await?;
            return Ok(ConditionalFetch::Fresh { value: page, validator: None, server_at: None });
        }
        let key = RequestKey::for_url(&url)?;
        if let Some(validator) = validator
            && let Some(set) = self.list_pages.complete(&key, validator)?
            && let Some(unchanged) = self.unchanged_list(&set.pages).await?
        {
            return Ok(unchanged);
        }
        let fetched = self.supplied_exchange(&url, validator).await?.try_map(|response| {
            self.page_from_response(&endpoint, &url, &response, None, visited_pages)
        })?;
        Ok(match fetched {
            ConditionalFetch::Fresh { mut value, validator, server_at } => {
                let full = self.is_full_page(value.items.len());
                let validator = if first {
                    match (validator, &value.next) {
                        (Some(etag), Some(next)) => {
                            let now = self.clock.unix_seconds()?;
                            Some(self.list_pages.begin(&key, &url, etag, next, now)?)
                        }
                        (validator, None) => validator.filter(|_| !full),
                        (None, Some(_)) => None,
                    }
                } else {
                    if let Some(sweep) = &sweep {
                        let next = value.next.as_ref();
                        self.list_pages.extend(sweep, &url, validator.clone(), next, full)?;
                    }
                    validator.filter(|_| value.next.is_none())
                };
                let carried = if first { validator.as_deref() } else { sweep.as_deref() };
                if let (Some(next), Some(carried)) = (value.next.as_mut(), carried) {
                    next.set_fragment(Some(carried.trim_matches('"')));
                }
                ConditionalFetch::Fresh { value, validator, server_at }
            }
            not_modified => not_modified,
        })
    }

    async fn unchanged_list(
        &self,
        pages: &[(Url, String)],
    ) -> Result<Option<ConditionalFetch<Page<Value>>>> {
        let mut latest = None;
        for (url, etag) in pages {
            match self.supplied_exchange(url, Some(etag)).await? {
                ConditionalFetch::NotModified { server_at } => latest = server_at,
                ConditionalFetch::Fresh { .. } => return Ok(None),
            }
        }
        Ok(Some(ConditionalFetch::NotModified { server_at: latest }))
    }

    async fn supplied_exchange(
        &self,
        url: &Url,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<HttpResponse>> {
        let key = RequestKey::for_url(url)?;
        let sent = validator.map(CachedValidator::from_etag).transpose()?;
        match self.conditional_exchange(url, &key, sent.as_ref(), false).await? {
            ConditionalExchange::NotModified { server_at, .. } => {
                Ok(ConditionalFetch::NotModified { server_at })
            }
            ConditionalExchange::Unavailable(response) => {
                self.check_status(url, &response)?;
                Err(invalid(UNAVAILABLE_CONDITIONAL_ENDPOINT))
            }
            ConditionalExchange::Modified { response, .. } => {
                self.check_status(url, &response)?;
                let captured = ValidatorCache::capture(
                    &self.scope().id(),
                    &key,
                    &response.headers,
                    self.clock.unix_seconds()?,
                )?;
                let validator =
                    captured.stored().and_then(|record| record.etag()).map(str::to_owned);
                let server_at = headers::server_date_seconds(&response.headers)?;
                Ok(ConditionalFetch::Fresh { value: response, validator, server_at })
            }
        }
    }

    async fn conditional_exchange(
        &self,
        url: &Url,
        key: &RequestKey,
        sent: Option<&CachedValidator>,
        cached: bool,
    ) -> Result<ConditionalExchange> {
        let conditional_headers = match sent {
            Some(validator) => validator.request_headers()?,
            None => HeaderMap::new(),
        };
        let response = match self.probe_response(url, &conditional_headers, sent.is_some()).await? {
            Probe::Unavailable(response) => {
                return Ok(ConditionalExchange::Unavailable(response));
            }
            Probe::Answered(response) => response,
        };
        let poll_interval = read_poll_interval(&response.headers)?;
        if let (StatusCode::NOT_MODIFIED, Some(validator)) = (response.status, sent) {
            if cached && !self.validators.holds(key, validator)? {
                return Err(invalid(STALE_NOT_MODIFIED));
            }
            let server_at = headers::server_date_seconds(&response.headers)?;
            return Ok(ConditionalExchange::NotModified { poll_interval, server_at });
        }
        Ok(ConditionalExchange::Modified { response, poll_interval })
    }

    // see NGG-336: an unconditional probe compared by a caller fingerprint.
    pub async fn fingerprint_get(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        fingerprint: ProbeFingerprint,
    ) -> Result<ConditionalOutcome> {
        let url = self.credential.origin().resolve(segments, query)?;
        let key = RequestKey::for_url(&url)?;
        let Probe::Answered(response) = self.probe_response(&url, &HeaderMap::new(), false).await?
        else {
            return Ok(ConditionalOutcome::Unavailable);
        };
        let poll_interval = read_poll_interval(&response.headers)?;
        let rate_limit = RateLimit::from_headers(&response.headers)?;
        let value = self.decode_response(&response, &url, Method::GET.as_str())?;
        let observed = fingerprint(&value, &response.headers)?;
        if let Some(current) = &observed
            && self.validators.holds_fingerprint(&key, &quoted_fingerprint(current))?
        {
            return Ok(ConditionalOutcome::NotModified { poll_interval });
        }
        let validator = ValidatorCache::capture_fingerprint(
            &self.scope().id(),
            &key,
            observed,
            self.clock.unix_seconds()?,
        )?;
        Ok(ConditionalOutcome::Modified { value, poll_interval, rate_limit, validator })
    }

    async fn probe_response(
        &self,
        url: &Url,
        conditional_headers: &HeaderMap,
        validator_sent: bool,
    ) -> Result<Probe> {
        let response = self
            .attempt_response(
                Method::GET,
                url.clone(),
                None,
                conditional_headers,
                BodyExpectation::Json,
            )
            .await?;
        match classify_conditional_response(
            response.status,
            &response.headers,
            &response.body,
            validator_sent,
            BodyExpectation::Json,
        ) {
            None => Ok(Probe::Answered(response)),
            Some(ConnectionFailure::Authorization) => Ok(Probe::Unavailable(response)),
            Some(_) if endpoint_absent(response.status) => Ok(Probe::Unavailable(response)),
            Some(failure) => Err(self.failure_error(self.call(None), url, &response, failure)),
        }
    }

    pub fn with_retry_environment(
        mut self,
        rate_limits: Arc<RateLimitLedger>,
        clock: Arc<dyn Clock>,
        sleeper: Arc<dyn Sleeper>,
        jitter: Arc<dyn Jitter>,
    ) -> Self {
        self.rate_limits = rate_limits;
        self.clock = clock;
        self.sleeper = sleeper;
        self.jitter = jitter;
        self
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
        if endpoint_absent(response.status) {
            return Ok(CapabilityOutcome::unavailable(capability));
        }
        // see NGG-202: GitHub job logs 302 to a signed, non-origin-fixed URL.
        if response.status.is_redirection() {
            let target = redirect_target(self.scope().instance(), &response.headers)?;
            let redirected = self
                .transport
                .send(unauthenticated_get(&target))
                .await
                .map_err(|fault| fault.error)?;
            if endpoint_absent(redirected.status) {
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

    pub(crate) async fn listed_total(&self, segments: &[&str]) -> Result<Option<u64>> {
        let query = [(FORGEJO_PAGE_SIZE_PARAMETER, SINGLE_ROW_PAGE.to_owned())];
        let url = self.credential.origin().resolve(segments, &query)?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        self.check_status(&url, &response)?;
        total_count(&response.headers)
    }

    pub async fn page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        mut cursor: PageCursor,
    ) -> Result<Page<Value>> {
        let sweep = cursor.take_sweep();
        let (endpoint, url, visited_pages) = self.page_url(segments, query, cursor, None)?;
        if self.is_github_file_route(segments) {
            return self
                .revalidated_page(
                    &endpoint,
                    &url,
                    visited_pages,
                    crate::github::check_changed_file,
                    &self.file_pages,
                )
                .await;
        }
        let response = self.request(Method::GET, url.clone(), None).await?;
        let mut page = self.page_from_response(&endpoint, &url, &response, None, visited_pages)?;
        if let Some(sweep) = sweep {
            self.list_pages.extend(
                &sweep,
                &url,
                reading_value(read_etag(&response.headers)),
                page.next.as_ref(),
                self.is_full_page(page.items.len()),
            )?;
            if let Some(next) = page.next.as_mut() {
                next.set_fragment(Some(&sweep));
            }
        }
        Ok(page)
    }

    pub(crate) async fn numbered_page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        page: u32,
    ) -> Result<Page<Value>> {
        let endpoint = self.credential.origin().resolve(segments, query)?;
        let cursor = if page == FIRST_PROVIDER_PAGE_NUMBER {
            PageCursor::First
        } else {
            PageCursor::Next(numbered_page_url(&endpoint, page))
        };
        self.page(segments, query, cursor).await
    }

    pub(crate) async fn detail_page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        cursor: PageCursor,
    ) -> Result<Page<Value>> {
        let (endpoint, url, visited_pages) = self.page_url(segments, query, cursor, None)?;
        self.revalidated_page(&endpoint, &url, visited_pages, |_| Ok(()), &self.detail_pages).await
    }

    fn is_github_file_route(&self, segments: &[&str]) -> bool {
        self.scope().instance().kind() == ProviderKind::GitHub
            && matches!(
                segments,
                ["repos", _, _, "pulls", _, "files"] | ["repositories", _, "pulls", _, "files"]
            )
    }

    async fn revalidated_page(
        &self,
        endpoint: &Url,
        url: &Url,
        visited_pages: BTreeSet<u32>,
        accept: fn(&Value) -> Result<()>,
        cache: &PageCache,
    ) -> Result<Page<Value>> {
        let key = RequestKey::for_url(url)?;
        let cached =
            cache.lock().map_err(|_| invalid(POISONED_PAGE_CACHE))?.get(key.as_str()).cloned();
        let conditional = match &cached {
            Some(page) => page.validator.request_headers()?,
            None => HeaderMap::new(),
        };
        let fetched = self
            .attempt_response(Method::GET, url.clone(), None, &conditional, BodyExpectation::Json)
            .await?;
        if fetched.status == StatusCode::NOT_MODIFIED {
            let mut response =
                cached.map(|page| page.response).ok_or_else(|| invalid(STALE_PAGE))?;
            for name in RATE_LIMIT_LIMIT_HEADERS
                .into_iter()
                .chain(RATE_LIMIT_REMAINING_HEADERS)
                .chain(RATE_LIMIT_RESET_HEADERS)
                .chain([RATE_LIMIT_RESOURCE_HEADER, RETRY_AFTER_HEADER])
            {
                response.headers.remove(name);
                for value in fetched.headers.get_all(name).iter() {
                    response.headers.append(name, value.clone());
                }
            }
            return self.page_from_response(endpoint, url, &response, None, visited_pages);
        }
        let response = fetched;
        let page = self.page_from_response(endpoint, url, &response, None, visited_pages)?;
        for item in &page.items {
            accept(item)?;
        }
        if response.status.is_success() {
            let may_gain_a_successor = page.next.is_none() && self.is_full_page(page.items.len());
            let validator = if response.body.len() <= MAX_CACHED_PAGE_BYTES && !may_gain_a_successor
            {
                CachedValidator::from_headers(&response.headers, self.clock.unix_seconds()?)
            } else {
                None
            };
            let mut pages = cache.lock().map_err(|_| invalid(POISONED_PAGE_CACHE))?;
            match validator {
                Some(validator) => {
                    pages.insert(key.as_str(), CachedPage { validator, response: response.clone() })
                }
                None => {
                    pages.remove(key.as_str());
                }
            }
        }
        Ok(page)
    }

    // see NGG-359: a 403 without rate-limit signals is an unauthorized scope.
    pub async fn guarded_page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        cursor: PageCursor,
    ) -> Result<GuardedPage> {
        let (endpoint, url, visited_pages) = self.page_url(segments, query, cursor, None)?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        if endpoint_absent(response.status) {
            return Ok(GuardedPage::EndpointUnavailable);
        }
        if classify_response(response.status, &response.headers, &response.body)
            == Some(ConnectionFailure::Authorization)
        {
            return Ok(GuardedPage::Unauthorized);
        }
        Ok(GuardedPage::Available(self.page_from_response(
            &endpoint,
            &url,
            &response,
            None,
            visited_pages,
        )?))
    }

    fn is_full_page(&self, items: usize) -> bool {
        let page_size = match self.scope().instance().kind() {
            ProviderKind::GitHub | ProviderKind::GitLab => DEFAULT_PAGE_SIZE,
            ProviderKind::Forgejo => FORGEJO_PAGE_SIZE,
        };
        items >= page_size as usize
    }

    pub(crate) fn page_query(&self) -> Vec<(&'static str, String)> {
        match self.scope().instance().kind() {
            ProviderKind::GitHub | ProviderKind::GitLab => crate::github::page_query(),
            ProviderKind::Forgejo => {
                vec![(FORGEJO_PAGE_SIZE_PARAMETER, FORGEJO_PAGE_SIZE.to_string())]
            }
        }
    }

    fn page_url(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        cursor: PageCursor,
        alternate_path: Option<&str>,
    ) -> Result<(Url, Url, BTreeSet<u32>)> {
        let endpoint = self.credential.origin().resolve(segments, query)?;
        let (url, visited_pages) = match cursor {
            PageCursor::First => (endpoint.clone(), BTreeSet::new()),
            PageCursor::Next(url) => {
                self.credential.origin().accept(&url)?;
                validate_page_url(&endpoint, &url, alternate_path)?;
                (url, BTreeSet::new())
            }
            PageCursor::Walk { url, visited_pages } => {
                self.credential.origin().accept(&url)?;
                validate_page_url(&endpoint, &url, alternate_path)?;
                if visited_pages.contains(&page_number(&url)?) {
                    return Err(invalid("pagination cursor repeated a provider page"));
                }
                (url, visited_pages)
            }
        };
        Ok((endpoint, url, visited_pages))
    }

    fn page_from_response(
        &self,
        endpoint: &Url,
        url: &Url,
        response: &HttpResponse,
        alternate_path: Option<&str>,
        mut visited_pages: BTreeSet<u32>,
    ) -> Result<Page<Value>> {
        self.check_status(url, response)?;
        let current_page = page_number(url)?;
        visited_pages.insert(current_page);
        let linked = next_page(&response.headers, self.credential.origin())?
            .map(|link| self.following_url(endpoint, link, alternate_path))
            .transpose()?;
        if let Some(next) = &linked {
            let next_page = page_number(next)?;
            if next_page <= current_page || visited_pages.contains(&next_page) {
                return Err(Error::ProviderPageRepeated);
            }
            if next_page != current_page + 1 {
                return Err(invalid(NON_SEQUENTIAL_PROVIDER_PAGE));
            }
        }
        let value = self.decode_response(response, url, Method::GET.as_str())?;
        let kind = self.scope().instance().kind();
        let fields: &[&str] = match kind {
            ProviderKind::GitHub => &GITHUB_LIST_FIELDS,
            ProviderKind::Forgejo => &FORGEJO_LIST_FIELDS,
            ProviderKind::GitLab => &[],
        };
        let listed = fields.iter().find(|field| value.get(**field).is_some());
        let mut items = match listed {
            Some(field) => crate::wire::list(&value, field)?.clone(),
            None => crate::wire::root_list(&value, "items")?.clone(),
        };
        let counted = linked.is_none()
            && kind == ProviderKind::Forgejo
            && continues_by_count(&response.headers, url.path(), current_page, items.len())?;
        let next =
            if counted { Some(numbered_page_url(endpoint, current_page + 1)) } else { linked };
        if kind == ProviderKind::Forgejo {
            items.retain(|item| !item.is_null());
        }
        Ok(Page {
            items,
            next,
            rate_limit: RateLimit::from_headers(&response.headers)?,
            visited_pages,
        })
    }

    // see NGG-4333: GitLab links echo every default and rewrite typed filters.
    fn following_url(
        &self,
        endpoint: &Url,
        link: Url,
        alternate_path: Option<&str>,
    ) -> Result<Url> {
        let echoes_defaults = self.scope().instance().kind() == ProviderKind::GitLab;
        if echoes_defaults && !keeps_page_filters(endpoint, &link) {
            validate_page_path(endpoint, &link, alternate_path)?;
            return Ok(numbered_page_url(endpoint, page_number(&link)?));
        }
        validate_page_url(endpoint, &link, alternate_path)?;
        Ok(link)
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

    // see NGG-377: base retarget writes (GitHub PATCH pulls, GitLab PUT MRs).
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

    // see NGG-377, NGG-390
    pub async fn get_stack_capability(
        &self,
        segments: &[&str],
        capability: Capability,
    ) -> Result<CapabilityOutcome<Value>> {
        let url = self.credential.origin().resolve(segments, &[])?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        self.reject_missing_native_stack(&response)?;
        let absent = stack_absent(response.status);
        self.capability_outcome(&url, &response, capability, absent)
    }

    // see NGG-377: paginated stacks list with the same 404/422 probe rule.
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

    // see NGG-226: narrow fixed query seam for cloud GitHub PR sync.
    pub(crate) async fn execute_github_sync(
        &self,
        request: &GitHubSyncRequest,
        budget: &SyncPageBudget,
    ) -> Result<GraphQlResponse> {
        let mut attempt = request.capped_to(budget.cap());
        loop {
            let degradable = attempt.page_size() > SYNC_PAGE_SIZE_FLOOR;
            let policy =
                if degradable { BackoffPolicy::degrading() } else { BackoffPolicy::minimum_page() };
            let url = self.credential.origin().resolve(&[GRAPHQL_SEGMENT], &[])?;
            let graphql = GitHubGraphQlRequest::Sync(attempt.clone());
            match self
                .execute_graphql_classified(url, graphql.payload()?, graphql.operation(), policy)
                .await
            {
                Ok(response) => return Ok(response),
                Err(failure) if degradable && failure.halves_page() => {
                    self.sleeper.sleep(BASE_BACKOFF).await;
                    attempt = attempt.halved();
                    budget.lower_to(attempt.page_size());
                }
                Err(failure) => return Err(failure.error),
            }
        }
    }

    // see NGG-329: closed set of read-only GraphQL queries, retried like GET.
    pub async fn execute_github_graphql(
        &self,
        request: &GitHubGraphQlRequest,
    ) -> Result<GraphQlResponse> {
        let url = self.github_graphql_url()?;
        self.execute_graphql(url, request.payload()?, request.operation(), BackoffPolicy::bounded())
            .await
    }

    pub(crate) fn github_graphql_url(&self) -> Result<Url> {
        let origin = self.credential.origin();
        match self.scope().instance().deployment() {
            Deployment::SelfHosted => origin.ghes_graphql_url(),
            Deployment::Cloud => origin.resolve(&[GRAPHQL_SEGMENT], &[]),
        }
    }

    pub(crate) async fn execute_github_query<Q: ReadQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<Q::ResponseData> {
        self.execute_github_response::<Q>(variables).await?.into_data().map(|(data, _)| data)
    }

    pub(crate) async fn execute_github_response<Q: ReadQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<GraphQlResponse> {
        let (url, payload, operation) = self.github_request::<Q>(variables)?;
        self.execute_graphql(url, payload, operation, BackoffPolicy::bounded()).await
    }

    pub(crate) async fn execute_github_listing<Q: ReadQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<GraphQlResponse> {
        let (url, payload, operation) = self.github_request::<Q>(variables)?;
        self.execute_graphql_classified(url, payload, operation, BackoffPolicy::bounded())
            .await
            .map_err(|failure| match failure.refusal {
                Some((status, refusal)) => Error::ProviderResponse {
                    provider: self.scope().instance().kind().label().to_string(),
                    status_code: status.as_u16(),
                    detail: refusal
                        .detail_for(self.call(Some(operation)).source, Some(REFUSED_REPOSITORY)),
                },
                None => failure.error,
            })
    }

    fn github_request<Q: ReadQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<(Url, Value, &'static str)> {
        let url = self.github_graphql_url()?;
        let body = Q::build_query(variables);
        let payload = serde_json::to_value(&body).map_err(|_| invalid(REQUEST_NOT_ENCODABLE))?;
        Ok((url, payload, body.operation_name))
    }

    pub(crate) async fn execute_gitlab_base_refs(
        &self,
        project_path: &str,
        iids: &[u32],
    ) -> Result<GraphQlResponse> {
        self.execute_gitlab_pull_request_query(
            project_path,
            iids,
            (GITLAB_BASE_REFS_QUERY, GITLAB_BASE_REFS_OPERATION),
            None,
        )
        .await
    }

    pub(crate) async fn execute_gitlab_reviewer_states(
        &self,
        project_path: &str,
        iids: &[u32],
    ) -> Result<GraphQlResponse> {
        self.execute_gitlab_pull_request_query(
            project_path,
            iids,
            (GITLAB_REVIEWERS_QUERY, GITLAB_REVIEWERS_OPERATION),
            Some(crate::contract::sync::MAX_SYNC_REVIEWERS),
        )
        .await
    }

    async fn execute_gitlab_pull_request_query(
        &self,
        project_path: &str,
        iids: &[u32],
        (query, operation): (&str, &'static str),
        reviewer_size: Option<usize>,
    ) -> Result<GraphQlResponse> {
        if self.scope().instance().kind() != ProviderKind::GitLab
            || iids.is_empty()
            || iids.len() > crate::contract::sync::MAX_PULL_REQUESTS_PER_PAGE
        {
            return Err(invalid(&format!("{operation}: {INVALID_GITLAB_QUERY}")));
        }
        let url = self.credential.origin().gitlab_graphql_url()?;
        let iids: Vec<String> = iids.iter().map(u32::to_string).collect();
        let mut variables = serde_json::json!({
            "projectPath": project_path,
            "iids": iids,
            "pageSize": crate::contract::sync::MAX_PULL_REQUESTS_PER_PAGE,
        });
        if let Some(size) = reviewer_size {
            variables[GITLAB_REVIEWER_SIZE_FIELD] = size.into();
        }
        let payload = serde_json::json!({ "query": query, "variables": variables });
        self.execute_graphql(url, payload, operation, BackoffPolicy::bounded()).await
    }

    async fn execute_graphql(
        &self,
        url: Url,
        payload: Value,
        operation: &'static str,
        policy: BackoffPolicy,
    ) -> Result<GraphQlResponse> {
        self.execute_graphql_classified(url, payload, operation, policy)
            .await
            .map_err(|failure| failure.error)
    }

    async fn execute_graphql_classified(
        &self,
        url: Url,
        payload: Value,
        operation: &'static str,
        policy: BackoffPolicy,
    ) -> std::result::Result<GraphQlResponse, GraphQlFailure> {
        let bytes = encode_request(&payload)?;
        let checked_url = url.clone();
        let attempted = self
            .attempt_classified(
                Method::POST,
                AttemptPlan::new(Method::GET, policy, Some(operation)),
                url,
                Some(bytes),
                &HeaderMap::new(),
                BodyExpectation::Json,
            )
            .await?;
        match attempted.post_commit_fault {
            Some(fault) => {
                Err(read_post_commit_fault(self.scope().instance().kind().label(), &fault).into())
            }
            None => {
                let call = self.call(Some(operation));
                self.check_status_as(&checked_url, &attempted.response, call)?;
                let rate_limit = RateLimit::from_headers(&attempted.response.headers)?;
                let context = self.decode_context(&checked_url, operation)?;
                let value =
                    decode_body(&attempted.response, &context).map_err(|error| GraphQlFailure {
                        error,
                        exhausted_on: Some(ConnectionFailure::MalformedResponse),
                        refusal: None,
                    })?;
                validate_graphql_envelope(
                    &value,
                    operation,
                    call,
                    self.scope().instance().kind(),
                    &self.clock.now()?,
                    || self.response_reset_at(&attempted.response.headers),
                )
                .map_err(|error| GraphQlFailure {
                    exhausted_on: envelope_exhaustion(&value),
                    refusal: envelope_refusal(&value),
                    error,
                })?;
                Ok(GraphQlResponse { value, rate_limit, headers: attempted.response.headers })
            }
        }
    }

    async fn request(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
    ) -> Result<HttpResponse> {
        self.request_expecting(method, url, body, BodyExpectation::Json).await
    }

    async fn request_expecting(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        expectation: BodyExpectation,
    ) -> Result<HttpResponse> {
        self.attempt_response(method, url, body, &HeaderMap::new(), expectation).await
    }

    async fn attempt_response(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        conditional: &HeaderMap,
        expectation: BodyExpectation,
    ) -> Result<HttpResponse> {
        let plan = AttemptPlan::standard(method.clone());
        let attempted = self
            .attempt_classified(method, plan, url, body, conditional, expectation)
            .await
            .map_err(|refused| refused.error)?;
        match attempted.post_commit_fault {
            Some(fault) => {
                Err(read_post_commit_fault(self.scope().instance().kind().label(), &fault))
            }
            None => Ok(attempted.response),
        }
    }

    async fn attempt(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        expectation: BodyExpectation,
    ) -> std::result::Result<Attempted, RefusedCall> {
        let plan = AttemptPlan::standard(method.clone());
        self.attempt_classified(method, plan, url, body, &HeaderMap::new(), expectation).await
    }

    // see NGG-226: classify drives retry safety (backoff::idempotent_method);
    // wire method stays POST while read queries retry like GET.
    async fn attempt_classified(
        &self,
        method: Method,
        plan: AttemptPlan,
        url: Url,
        body: Option<Vec<u8>>,
        conditional: &HeaderMap,
        expectation: BodyExpectation,
    ) -> std::result::Result<Attempted, RefusedCall> {
        let validator_sent = !conditional.is_empty();
        let mut schedule =
            RetrySchedule::new(plan.policy, self.sleeper.clone(), self.jitter.clone());
        let provider = self.scope().instance().kind().label().to_string();
        let mut delivery = WriteDelivery::NeverSent;
        let route = ApiRoute::parse(self.scope().instance(), &url)
            .map_err(|error| refused(error, delivery))?;
        let call_started = self.clock.now().map_err(|error| refused(error, delivery))?;
        let mut elapsed_watermark: u64 = 0;
        let mut rate_limited_kind: Option<RateLimitKind> = None;
        let mut observed_reset_at: Option<i64> = None;
        let operation = route.endpoint_template();
        let call = self.call(plan.graphql_operation);
        loop {
            let now = self.clock.now().map_err(|error| refused(error, delivery))?;
            let sample = now.seconds_since(&call_started).max(0).unsigned_abs();
            elapsed_watermark = elapsed_watermark.max(sample);
            if elapsed_watermark >= MAX_CALL_DEADLINE_SECONDS {
                let detail = RetryStop::DeadlineExhausted.detail().to_string();
                let error = exhaustion_error(
                    rate_limited_kind,
                    &provider,
                    &operation,
                    call,
                    detail,
                    observed_reset_at,
                );
                return Err(refused(error, delivery));
            }
            let budget = MAX_CALL_DEADLINE.saturating_sub(Duration::from_secs(elapsed_watermark));
            self.check_rate_limit(&route, call, &now).map_err(|error| refused(error, delivery))?;
            if in_background_pass() {
                let reserved = self
                    .rate_limits
                    .reserve_reset_for(self.scope(), route.resource(), &now)
                    .map_err(|error| refused(error, delivery))?;
                if let Some(reset) = reserved {
                    let detail = BACKGROUND_RESERVE_ACTIVE.to_owned();
                    let error = rate_limited_refusal(
                        &provider,
                        RateLimitKind::BackgroundReserve,
                        &operation,
                        Some(call),
                        detail,
                        Some(reset),
                    );
                    return Err(refused(error, delivery));
                }
            }
            let request = self
                .signed_request(&method, &url, body.as_ref(), conditional)
                .await
                .map_err(|error| refused(error, delivery))?;
            let permit = self.github_permit().await.map_err(|error| refused(error, delivery))?;
            let sending_at = self.clock.now().map_err(|error| refused(error, delivery))?;
            self.check_rate_limit(&route, call, &sending_at)
                .map_err(|error| refused(error, delivery))?;
            let sent = self.transport.send(request).await;
            let response = match sent {
                Ok(response) => response,
                Err(fault) => {
                    drop(permit);
                    rate_limited_kind = None;
                    observed_reset_at = None;
                    let attempt_delivery = fault.delivery;
                    delivery = delivery.across(attempt_delivery);
                    let context = RetryContext {
                        method: &plan.classify,
                        failure: fault.failure,
                        delivery: attempt_delivery,
                        advice: RetryAdvice::Absent,
                        budget,
                    };
                    match schedule.wait_for_retry(context).await {
                        Err(error) => return Err(refused(error, delivery)),
                        Ok(RetryDecision::Retry { .. }) => continue,
                        Ok(RetryDecision::GiveUp { .. }) => {
                            return Err(refused_after(fault.error, delivery, fault.failure));
                        }
                    }
                }
            };
            let attempt_delivery = status_delivery(response.status);
            delivery = delivery.across(attempt_delivery);
            let Some(failure) = classify_conditional_response(
                response.status,
                &response.headers,
                &response.body,
                validator_sent,
                expectation,
            ) else {
                let post_commit_fault = self.observe_delivery(&route, &response, call).err();
                drop(permit);
                return Ok(Attempted { response, post_commit_fault, delivery });
            };
            let verdict = self
                .observe_delivery(&route, &response, call)
                .map_err(|error| refused(error, delivery))?;
            drop(permit);
            let rate_limited = failure == ConnectionFailure::RateLimited
                || matches!(verdict.status, RateLimitStatus::Limited { .. });
            rate_limited_kind = match verdict.status {
                RateLimitStatus::Limited { kind, .. } => Some(kind),
                RateLimitStatus::Available { .. } => (failure == ConnectionFailure::RateLimited)
                    .then(|| response_limit_kind(&response)),
            };
            observed_reset_at = if rate_limited {
                cool_off_reset(&response.headers, &now, &verdict.status)
                    .map_err(|error| refused(error, delivery))?
            } else {
                None
            };
            if !failure.retryable() {
                return Ok(Attempted::clean(response, delivery));
            }
            let advice = match verdict.status {
                RateLimitStatus::Limited { retry_in_seconds, clamped, .. } => {
                    RetryAdvice::Wait { seconds: retry_in_seconds, clamped }
                }
                RateLimitStatus::Available { .. }
                    if failure == ConnectionFailure::ServerUnavailable =>
                {
                    retry_advice(&response.headers, &now)
                        .map_err(|error| refused(error, delivery))?
                }
                RateLimitStatus::Available { .. } => RetryAdvice::Absent,
            };
            let context = RetryContext {
                method: &plan.classify,
                failure,
                delivery: attempt_delivery,
                advice,
                budget,
            };
            match schedule.wait_for_retry(context).await {
                Err(error) => return Err(refused(error, delivery)),
                Ok(RetryDecision::Retry { .. }) => continue,
                Ok(RetryDecision::GiveUp { reason: RetryStop::UnsafeToRepeat }) => {
                    return Ok(Attempted::clean(response, delivery));
                }
                Ok(RetryDecision::GiveUp { reason }) => {
                    let mut detail = if failure == ConnectionFailure::EmptyResponse {
                        format!("{}; {}", failure.detail(), reason.detail())
                    } else {
                        reason.detail().to_string()
                    };
                    append_header_faults(&mut detail, &verdict.header_faults);
                    let error = exhaustion_error(
                        rate_limited_kind,
                        &provider,
                        &operation,
                        call,
                        detail,
                        observed_reset_at,
                    );
                    return Err(if rate_limited_kind.is_some() {
                        refused(error, delivery)
                    } else {
                        refused_after(error, delivery, failure)
                    });
                }
            }
        }
    }

    async fn github_permit(&self) -> Result<Option<tokio::sync::OwnedSemaphorePermit>> {
        if self.scope().instance().kind() != ProviderKind::GitHub {
            return Ok(None);
        }
        self.github_requests
            .clone()
            .acquire_owned()
            .await
            .map(Some)
            .map_err(|_| invalid(GITHUB_PERMIT_CLOSED))
    }

    fn call(&self, graphql_operation: Option<&'static str>) -> SpendCall {
        let caller = match self.caller {
            SpendCaller::ManualRefresh if in_background_pass() => SpendCaller::GuiPoll,
            caller => caller,
        };
        SpendCall { graphql_operation, source: self.credential_source, caller }
    }

    fn check_rate_limit(
        &self,
        route: &ApiRoute<'_>,
        call: SpendCall,
        now: &Timestamp,
    ) -> Result<()> {
        let verdict = self.rate_limits.verdict_for(self.scope(), route.resource(), now)?;
        if let RateLimitStatus::Limited { until, retry_in_seconds, kind, .. } = &verdict.status {
            let mut detail =
                format!("{RATE_LIMIT_COOLOFF_ACTIVE}; retry in {retry_in_seconds} seconds");
            append_header_faults(&mut detail, &verdict.header_faults);
            return Err(rate_limited_refusal(
                self.scope().instance().kind().label(),
                *kind,
                &route.endpoint_template(),
                Some(call),
                detail,
                Some(until.epoch_seconds()),
            ));
        }
        Ok(())
    }

    fn observe_delivery(
        &self,
        route: &ApiRoute<'_>,
        response: &HttpResponse,
        call: SpendCall,
    ) -> Result<RateLimitVerdict> {
        let observed_at = self.clock.now()?;
        let resource = budgeted_resource(&response.headers, route.resource());
        let remaining = read_first_numeric_header(&response.headers, &RATE_LIMIT_REMAINING_HEADERS);
        let reset = read_first_numeric_header(&response.headers, &RATE_LIMIT_RESET_HEADERS);
        let retry_after = retry_advice(&response.headers, &observed_at);
        tracing::info!(
            endpoint = %route.endpoint_template(),
            route = route.label(),
            graphql_operation = ?call.graphql_operation,
            credential_scope = call.source.label(),
            caller = call.caller.label(),
            status = response.status.as_u16(),
            resource,
            remaining = ?remaining,
            reset = ?reset,
            retry_after = ?retry_after,
            graphql_cost = ?graphql_cost(call, &response.body),
            "provider_rate_limit_observation"
        );
        if is_body_secondary_rate_limit(response.status, &response.headers, &response.body) {
            return self.rate_limits.observe_secondary_limit_for(
                self.scope(),
                route.resource(),
                &response.headers,
                &observed_at,
            );
        }
        self.rate_limits.observe_for(
            self.scope(),
            route.resource(),
            response.status,
            &response.headers,
            &observed_at,
        )
    }

    async fn signed_request(
        &self,
        method: &Method,
        url: &Url,
        body: Option<&Vec<u8>>,
        conditional: &HeaderMap,
    ) -> Result<Request> {
        let (name, value) = match &self.session {
            None => self.credential.authorize(url)?,
            Some(session) => {
                let token = session.access_token().await?;
                self.credential.authorize_with(url, &token)?
            }
        };
        let mut request = Request::new(method.clone(), url.clone());
        let headers = request.headers_mut();
        headers.insert(name, value);
        headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));
        match self.scope().instance().kind() {
            ProviderKind::GitHub => {
                headers.insert(ACCEPT, HeaderValue::from_static(GITHUB_ACCEPT));
                headers.insert("x-github-api-version", HeaderValue::from_static(GITHUB_VERSION));
            }
            ProviderKind::GitLab | ProviderKind::Forgejo => {
                headers.insert(ACCEPT, HeaderValue::from_static(JSON_CONTENT_TYPE));
            }
        }
        headers.extend(conditional.clone());
        if let Some(body) = body {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static(JSON_CONTENT_TYPE));
            *request.body_mut() = Some(body.clone().into());
        }
        Ok(request)
    }

    fn check_status(&self, url: &Url, response: &HttpResponse) -> Result<()> {
        self.check_status_as(url, response, self.call(None))
    }

    fn check_write_status(
        &self,
        url: &Url,
        response: &HttpResponse,
        call: SpendCall,
    ) -> Result<()> {
        let provider = self.scope().instance().kind().label().to_owned();
        match classify_response(response.status, &response.headers, &response.body) {
            Some(ConnectionFailure::Authorization) => {
                Err(Error::ProviderPermissionDenied { provider })
            }
            Some(failure) if is_write_refusal_status(response.status) => {
                Err(Error::ProviderRefused {
                    provider,
                    status_code: response.status.as_u16(),
                    detail: match provider_message(&response.body) {
                        Some(message) => message,
                        None => failure.detail().to_owned(),
                    },
                })
            }
            _ => self.check_status_as(url, response, call),
        }
    }

    fn check_status_as(&self, url: &Url, response: &HttpResponse, call: SpendCall) -> Result<()> {
        match classify_response(response.status, &response.headers, &response.body) {
            Some(failure) => Err(self.failure_error(call, url, response, failure)),
            None => Ok(()),
        }
    }

    fn response_reset_at(&self, headers: &HeaderMap) -> Result<Option<i64>> {
        reset_at(headers, &self.clock.now()?)
    }

    fn failure_error(
        &self,
        call: SpendCall,
        url: &Url,
        response: &HttpResponse,
        failure: ConnectionFailure,
    ) -> Error {
        let provider = self.scope().instance().kind();
        if failure != ConnectionFailure::RateLimited {
            let resource = match failure {
                ConnectionFailure::Moved => repository_noun(url),
                _ => resource_noun(url),
            };
            return Error::ProviderResponse {
                provider: provider.label().to_string(),
                status_code: response.status.as_u16(),
                detail: failure.detail_for(call.source, resource),
            };
        }
        let operation = match ApiRoute::parse(self.scope().instance(), url) {
            Ok(route) => route.endpoint_template(),
            Err(error) => return error,
        };
        match self.response_reset_at(&response.headers) {
            Ok(reset_at) => rate_limited_refusal(
                provider.label(),
                response_limit_kind(response),
                &operation,
                Some(call),
                failure.detail().to_string(),
                reset_at,
            ),
            Err(error) => error,
        }
    }
}

const GITHUB_STACK_GET_DOCUMENTATION_URL: &str =
    "https://docs.github.com/rest/pulls/stacks#get-a-pull-request-stack";

fn provider_message(body: &[u8]) -> Option<String> {
    if body.len() > MAX_RESPONSE_BYTES {
        return None;
    }
    let value = serde_json::from_slice::<Value>(body).ok()?;
    let field = value.get("message").or_else(|| value.get("error"))?;
    let text = match field.as_str() {
        Some(text) => text.to_owned(),
        None => field.to_string(),
    };
    Some(
        text.chars()
            .filter(|character| !character.is_control() && !is_bidi_control(*character))
            .take(WRITE_REFUSAL_DETAIL_MAX_CHARS)
            .collect(),
    )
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

pub(crate) const PROVIDER_CURSOR_PARAMETER: &str = "after";
pub(crate) const MAX_PROVIDER_CURSOR_TOKEN_BYTES: usize = 512;

fn numbered_page_url(endpoint: &Url, page: u32) -> Url {
    let mut url = endpoint.clone();
    url.query_pairs_mut().append_pair(PAGE_PARAMETER, &page.to_string());
    url
}

fn validate_page_path(endpoint: &Url, candidate: &Url, alternate_path: Option<&str>) -> Result<()> {
    if candidate.path() != endpoint.path() && Some(candidate.path()) != alternate_path {
        return Err(invalid("pagination cursor changed the provider endpoint"));
    }
    Ok(())
}

fn keeps_page_filters(endpoint: &Url, candidate: &Url) -> bool {
    let mut fixed: Vec<_> = endpoint.query_pairs().collect();
    fixed.sort();
    let mut actual: Vec<_> = candidate
        .query_pairs()
        .filter(|(key, _)| key != PAGE_PARAMETER && key != PROVIDER_CURSOR_PARAMETER)
        .collect();
    actual.sort();
    actual == fixed
}

fn validate_page_url(endpoint: &Url, candidate: &Url, alternate_path: Option<&str>) -> Result<()> {
    validate_page_path(endpoint, candidate, alternate_path)?;
    page_number(candidate)?;
    provider_cursor_token(candidate)?;
    if !keeps_page_filters(endpoint, candidate) {
        return Err(invalid("pagination cursor changed the provider query filters"));
    }
    Ok(())
}

fn provider_cursor_token(url: &Url) -> Result<()> {
    let mut tokens = url.query_pairs().filter(|(key, _)| key == PROVIDER_CURSOR_PARAMETER);
    match (tokens.next(), tokens.next()) {
        (None, _) => Ok(()),
        (Some((_, token)), None)
            if !token.is_empty() && token.len() <= MAX_PROVIDER_CURSOR_TOKEN_BYTES =>
        {
            Ok(())
        }
        _ => Err(invalid("pagination cursor has an invalid token")),
    }
}

fn page_number(url: &Url) -> Result<u32> {
    let mut page = None;
    for (key, value) in url.query_pairs() {
        if key == PAGE_PARAMETER {
            if page.is_some() {
                return Err(invalid("pagination cursor has an invalid page"));
            }
            let parsed = value
                .parse::<u32>()
                .map_err(|_| invalid("pagination cursor has an invalid page"))?;
            if parsed == 0 || parsed > MAX_PROVIDER_PAGE_NUMBER {
                return Err(invalid("pagination cursor has an invalid page"));
            }
            page = Some(parsed);
        }
    }
    match page {
        Some(page) => Ok(page),
        None => Ok(FIRST_PROVIDER_PAGE_NUMBER),
    }
}

struct RefusedCall {
    error: Error,
    delivery: WriteDelivery,
    exhausted_on: Option<ConnectionFailure>,
}

fn refused(error: Error, delivery: WriteDelivery) -> RefusedCall {
    RefusedCall { error, delivery, exhausted_on: None }
}

fn refused_after(error: Error, delivery: WriteDelivery, failure: ConnectionFailure) -> RefusedCall {
    RefusedCall { error, delivery, exhausted_on: Some(failure) }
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

fn write_outcome_for<T>(refused: RefusedCall) -> Result<WriteOutcome<T>> {
    match refused.delivery {
        WriteDelivery::Unconfirmed => {
            Ok(WriteOutcome::Uncertain { detail: format!("{UNCERTAIN_WRITE}: {}", refused.error) })
        }
        WriteDelivery::NeverSent => Err(refused.error.with_dispatch_phase(DispatchPhase::PreSend)),
        WriteDelivery::Rejected | WriteDelivery::Answered => {
            Err(refused.error.with_dispatch_phase(DispatchPhase::PostSend))
        }
    }
}

fn confirmed_outcome<T>(value: T, post_commit_fault: Option<Error>) -> WriteOutcome<T> {
    match post_commit_fault {
        Some(error) => WriteOutcome::ConfirmedWithFault { value, fault: error.to_string() },
        None => WriteOutcome::Confirmed(value),
    }
}

fn read_post_commit_fault(provider: &str, fault: &Error) -> Error {
    Error::Provider {
        provider: provider.to_string(),
        detail: format!("{READ_POST_COMMIT_FAULT}: {fault}"),
    }
}

fn uncertain_decode_detail(decode_error: &Error, post_commit_fault: Option<&Error>) -> String {
    let mut detail = format!("{UNCERTAIN_WRITE}: {decode_error}");
    if let Some(fault) = post_commit_fault {
        detail.push_str(POST_COMMIT_FAULT_PREFIX);
        detail.push_str(&fault.to_string());
    }
    detail
}

fn provider_error(failure: ConnectionFailure) -> Error {
    if failure == ConnectionFailure::RateLimited {
        rate_limited_refusal(
            TRANSPORT_PROVIDER,
            RateLimitKind::Primary,
            TRANSPORT_OPERATION,
            None,
            failure.detail().to_string(),
            None,
        )
    } else {
        Error::Provider {
            provider: TRANSPORT_PROVIDER.to_string(),
            detail: failure.detail().to_string(),
        }
    }
}

fn oversized_detail(bytes_read: u64) -> String {
    format!("{OVERSIZED_RESPONSE}: cap={MAX_RESPONSE_BYTES} bytes, read={bytes_read} bytes")
}

fn oversized_response(bytes_read: u64) -> TransportFault {
    let error = Error::ProviderResponseOversized { reason: oversized_detail(bytes_read) };
    TransportFault::with_error(ConnectionFailure::Protocol, error)
}

fn decode_body(response: &HttpResponse, context: &str) -> Result<Value> {
    if response.body.len() > MAX_RESPONSE_BYTES {
        return Err(invalid(&format!(
            "{context}: {}; status={}",
            oversized_detail(response.body.len() as u64),
            response.status
        )));
    }
    serde_json::from_slice(&response.body).map_err(|error| {
        invalid(&format!(
            "{context}: {INVALID_JSON_RESPONSE}; status={}; category={}; line={}; column={}; body_bytes={}",
            response.status,
            json_error_category(&error),
            error.line(),
            error.column(),
            response.body.len()
        ))
    })
}

fn json_error_category(error: &serde_json::Error) -> &'static str {
    match error.classify() {
        serde_json::error::Category::Io => JSON_CATEGORY_IO,
        serde_json::error::Category::Syntax => JSON_CATEGORY_SYNTAX,
        serde_json::error::Category::Data => JSON_CATEGORY_DATA,
        serde_json::error::Category::Eof => JSON_CATEGORY_EOF,
    }
}

fn transport_fault(error: &reqwest::Error, response_received: bool) -> TransportFault {
    let signature = ErrorSignature::from_transport_error(error);
    let failure = classify_transport(&signature);
    TransportFault::with_delivery(failure, signature.delivery(response_received))
}

fn transport_error(error: &reqwest::Error) -> Error {
    provider_error(classify_transport(&ErrorSignature::from_transport_error(error)))
}

fn endpoint_absent(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
    )
}

fn stack_absent(status: StatusCode) -> bool {
    endpoint_absent(status) || status == StatusCode::UNPROCESSABLE_ENTITY
}

fn encode_request(payload: &impl serde::Serialize) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(payload).map_err(|_| invalid(REQUEST_NOT_ENCODABLE))?;
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err(invalid(REQUEST_TOO_LARGE));
    }
    Ok(bytes)
}

fn exhaustion_error(
    rate_limited: Option<RateLimitKind>,
    provider: &str,
    operation: &str,
    call: SpendCall,
    detail: String,
    reset_at: Option<i64>,
) -> Error {
    if let Some(kind) = rate_limited {
        rate_limited_refusal(provider, kind, operation, Some(call), detail, reset_at)
    } else {
        Error::Provider { provider: provider.to_owned(), detail }
    }
}

fn response_limit_kind(response: &HttpResponse) -> RateLimitKind {
    if is_secondary_rate_limit(response.status, &response.headers)
        || is_body_secondary_rate_limit(response.status, &response.headers, &response.body)
    {
        RateLimitKind::Secondary
    } else {
        RateLimitKind::Primary
    }
}

fn rate_limited_refusal(
    provider: &str,
    kind: RateLimitKind,
    operation: &str,
    call: Option<SpendCall>,
    detail: String,
    reset_at: Option<i64>,
) -> Error {
    tracing::warn!(
        provider,
        operation,
        graphql_operation = ?call.and_then(|call| call.graphql_operation),
        credential_scope = call.map(|call| call.source.label()),
        caller = call.map(|call| call.caller.label()),
        category = GRAPHQL_ERROR_RATE_LIMITED,
        reset_at = ?reset_at,
        "provider_rate_limited"
    );
    Error::RateLimited { provider: provider.to_string(), kind, detail, reset_at }
}

fn cool_off_reset(
    headers: &HeaderMap,
    now: &Timestamp,
    status: &RateLimitStatus,
) -> Result<Option<i64>> {
    let from_headers = reset_at(headers, now)?;
    Ok(match status {
        RateLimitStatus::Limited { until, .. } => from_headers.or(Some(until.epoch_seconds())),
        RateLimitStatus::Available { .. } => from_headers,
    })
}

fn append_header_faults(detail: &mut String, faults: &[RateLimitHeaderFault]) {
    if faults.is_empty() {
        return;
    }
    detail.push_str(HEADER_DIAGNOSTICS_PREFIX);
    for (index, fault) in faults.iter().enumerate() {
        if index > 0 {
            detail.push_str(HEADER_DIAGNOSTICS_JOIN);
        }
        detail.push_str(fault.label());
    }
}

fn validate_graphql_envelope(
    value: &Value,
    operation: &'static str,
    call: SpendCall,
    provider: ProviderKind,
    now: &Timestamp,
    header_reset: impl FnOnce() -> Result<Option<i64>>,
) -> Result<()> {
    if !value.is_object() {
        return Err(invalid(MALFORMED_GRAPHQL_ENVELOPE));
    }
    if let Some(errors) = value.get("errors") {
        let errors_array = errors.as_array().ok_or_else(|| invalid(MALFORMED_GRAPHQL_ENVELOPE))?;
        if !errors_array.is_empty() {
            if errors_array
                .iter()
                .any(|error| graphql_error_category(error) == GRAPHQL_ERROR_RATE_LIMITED)
            {
                let mut detail = graphql_error_detail(operation, errors_array);
                let reset_at = match graphql_reset_at(value, now)? {
                    GraphQlReset::Bounded(reset) => Some(reset),
                    GraphQlReset::Absent => header_reset()?,
                    GraphQlReset::Malformed => {
                        detail.push_str(GRAPHQL_RESET_AT_MALFORMED);
                        header_reset()?
                    }
                };
                return Err(rate_limited_refusal(
                    provider.label(),
                    RateLimitKind::Primary,
                    operation,
                    Some(call),
                    detail,
                    reset_at,
                ));
            }
            return Err(Error::Provider {
                provider: provider.label().to_string(),
                detail: graphql_error_detail(operation, errors_array),
            });
        }
    }
    let data = value.get("data").ok_or_else(|| invalid(MALFORMED_GRAPHQL_ENVELOPE))?;
    if !data.is_object() {
        return Err(invalid(MALFORMED_GRAPHQL_ENVELOPE));
    }
    Ok(())
}

enum GraphQlReset {
    Absent,
    Malformed,
    Bounded(i64),
}

#[derive(Deserialize)]
struct CostEnvelope {
    data: Option<CostData>,
}

#[derive(Deserialize)]
struct CostData {
    #[serde(rename = "rateLimit")]
    rate_limit: Option<CostRateLimit>,
}

#[derive(Deserialize)]
struct CostRateLimit {
    cost: Option<Value>,
}

fn graphql_cost(call: SpendCall, body: &[u8]) -> HeaderReading {
    if call.graphql_operation.is_none() {
        return HeaderReading::Absent;
    }
    let envelope = match serde_json::from_slice::<CostEnvelope>(body) {
        Ok(envelope) => envelope,
        Err(error) if error.is_data() => return HeaderReading::Malformed,
        Err(_) => return HeaderReading::Absent,
    };
    let cost =
        envelope.data.and_then(|data| data.rate_limit).and_then(|rate_limit| rate_limit.cost);
    match cost {
        None | Some(Value::Null) => HeaderReading::Absent,
        Some(cost) => match cost.as_u64() {
            Some(points) => HeaderReading::Value(points),
            None => HeaderReading::Malformed,
        },
    }
}

fn graphql_reset_at(value: &Value, now: &Timestamp) -> Result<GraphQlReset> {
    let Some(rate_limit) = value.get("data").and_then(|data| data.get(GRAPHQL_RATE_LIMIT_FIELD))
    else {
        return Ok(GraphQlReset::Absent);
    };
    match rate_limit.get(GRAPHQL_RESET_AT_FIELD) {
        None | Some(Value::Null) => Ok(GraphQlReset::Absent),
        Some(Value::String(raw)) => match Timestamp::parse(raw, GRAPHQL_RESET_AT_FIELD) {
            Ok(reset) => bounded_reset(reset.seconds_since_epoch(), now).map(GraphQlReset::Bounded),
            Err(Error::Validation { .. }) => Ok(GraphQlReset::Malformed),
            Err(error) => Err(error),
        },
        Some(_) => Ok(GraphQlReset::Malformed),
    }
}

fn graphql_error_detail(operation: &'static str, errors: &[Value]) -> String {
    let count = errors.len().min(GRAPHQL_ERROR_DIAGNOSTICS_LIMIT);
    let suffix = if errors.len() > GRAPHQL_ERROR_DIAGNOSTICS_LIMIT { "+" } else { "" };
    let mut categories = Vec::new();
    let mut paths = Vec::new();
    let mut signals = Vec::new();
    for error in errors.iter().take(GRAPHQL_ERROR_DIAGNOSTICS_LIMIT) {
        let category = graphql_error_category(error);
        let path = graphql_error_path(operation, error);
        insert_graphql_diagnostic(&mut categories, category);
        insert_graphql_diagnostic(&mut paths, path);
        if category == GRAPHQL_ERROR_UNKNOWN || path == GRAPHQL_ERROR_UNKNOWN {
            insert_graphql_signal(&mut signals, graphql_error_signals(error));
        }
    }
    format!(
        "{GRAPHQL_ERRORS}; operation={operation}; errors={count}{suffix}; categories={}; paths={}; signals={}",
        categories.join("|"),
        paths.join("|"),
        if signals.is_empty() { "none".to_owned() } else { signals.join("|") }
    )
}

fn insert_graphql_diagnostic(values: &mut Vec<&'static str>, value: &'static str) {
    if !values.contains(&value) {
        values.push(value);
    }
}

fn insert_graphql_signal(values: &mut Vec<String>, value: String) {
    if !values.contains(&value) {
        values.push(value);
    }
}

fn envelope_exhaustion(value: &Value) -> Option<ConnectionFailure> {
    let errors = value.get("errors").and_then(Value::as_array)?;
    (!errors.is_empty()
        && errors
            .iter()
            .map(graphql_error_category)
            .all(|category| matches!(category, GRAPHQL_ERROR_INTERNAL | GRAPHQL_ERROR_COMPLEXITY)))
    .then_some(ConnectionFailure::Timeout)
}

fn envelope_refusal(value: &Value) -> Option<(StatusCode, ConnectionFailure)> {
    let mut refusals =
        value.get("errors")?.as_array()?.iter().map(|error| match graphql_error_category(error) {
            GRAPHQL_ERROR_NOT_FOUND => Some((StatusCode::NOT_FOUND, ConnectionFailure::NotFound)),
            GRAPHQL_ERROR_FORBIDDEN
            | GRAPHQL_ERROR_RESOURCE_ACCESS
            | GRAPHQL_ERROR_INSUFFICIENT_SCOPES => {
                Some((StatusCode::FORBIDDEN, ConnectionFailure::Authorization))
            }
            _ => None,
        });
    let first = refusals.next()??;
    refusals.all(|next| next == Some(first)).then_some(first)
}

fn graphql_error_category(error: &Value) -> &'static str {
    let error_type = error.get("type").and_then(Value::as_str);
    let error_code = error
        .get("extensions")
        .and_then(Value::as_object)
        .and_then(|extensions| extensions.get("code"))
        .and_then(Value::as_str);
    for value in [error_type, error_code].into_iter().flatten() {
        match value {
            "FORBIDDEN" => return GRAPHQL_ERROR_FORBIDDEN,
            "NOT_FOUND" => return GRAPHQL_ERROR_NOT_FOUND,
            "RATE_LIMITED" => return GRAPHQL_ERROR_RATE_LIMITED,
            "INVALID" => return GRAPHQL_ERROR_INVALID,
            "RESOURCE_NOT_ACCESSIBLE" => return GRAPHQL_ERROR_RESOURCE_ACCESS,
            "MAX_COMPLEXITY" | "MAX_NODE_LIMIT_EXCEEDED" => return GRAPHQL_ERROR_COMPLEXITY,
            "INTERNAL" | "INTERNAL_SERVER_ERROR" => return GRAPHQL_ERROR_INTERNAL,
            _ => {}
        }
    }
    let Some(message) = error.get("message").and_then(Value::as_str) else {
        return GRAPHQL_ERROR_UNKNOWN;
    };
    let message = message.to_ascii_lowercase();
    if message.contains(GRAPHQL_ERROR_REQUIRED_SCOPES_MESSAGE) {
        return GRAPHQL_ERROR_INSUFFICIENT_SCOPES;
    }
    if message.contains(GRAPHQL_ERROR_BAD_CREDENTIALS_MESSAGE)
        || message.contains(GRAPHQL_ERROR_REQUIRES_AUTHENTICATION_MESSAGE)
        || message.contains(GRAPHQL_ERROR_MUST_BE_AUTHENTICATED_MESSAGE)
        || message.contains(GRAPHQL_ERROR_NOT_AUTHORIZED_MESSAGE)
    {
        return GRAPHQL_ERROR_FORBIDDEN;
    }
    if message.contains(GRAPHQL_ERROR_RESOURCE_ACCESS_MESSAGE) {
        return GRAPHQL_ERROR_RESOURCE_ACCESS;
    }
    if message.contains(GRAPHQL_ERROR_VALIDATION_MESSAGE)
        || message.contains(GRAPHQL_ERROR_UNDEFINED_FIELD_MESSAGE)
    {
        return GRAPHQL_ERROR_INVALID;
    }
    if message.contains(GRAPHQL_ERROR_RATE_LIMIT_MESSAGE) {
        return GRAPHQL_ERROR_RATE_LIMITED;
    }
    if message.contains(GRAPHQL_ERROR_COMPLEXITY_MESSAGE)
        || message.contains(GRAPHQL_ERROR_NODE_LIMIT_MESSAGE)
        || message.contains(GRAPHQL_ERROR_RESOURCE_LIMIT_MESSAGE)
    {
        return GRAPHQL_ERROR_COMPLEXITY;
    }
    if message.contains(GRAPHQL_ERROR_INTERNAL_MESSAGE)
        || message.contains(GRAPHQL_ERROR_EXECUTION_MESSAGE)
    {
        return GRAPHQL_ERROR_INTERNAL;
    }
    GRAPHQL_ERROR_UNKNOWN
}

fn graphql_error_signals(error: &Value) -> String {
    let type_present = error.get("type").is_some_and(Value::is_string);
    let code_present = error
        .get("extensions")
        .and_then(Value::as_object)
        .and_then(|extensions| extensions.get("code"))
        .is_some_and(Value::is_string);
    let path_present = error.get("path").is_some_and(Value::is_array);
    let message_present = error.get("message").is_some_and(Value::is_string);
    format!(
        "type:{};code:{};path:{};message:{}",
        if type_present { "present" } else { "absent" },
        if code_present { "present" } else { "absent" },
        if path_present { "present" } else { "absent" },
        if message_present { "present" } else { "absent" }
    )
}

fn graphql_error_path(operation: &'static str, error: &Value) -> &'static str {
    let Some(path) = error.get("path").and_then(Value::as_array) else {
        return GRAPHQL_ERROR_UNKNOWN;
    };
    let fields: Vec<_> =
        path.iter().take(GRAPHQL_ERROR_PATH_SEGMENTS_LIMIT).filter_map(Value::as_str).collect();
    if operation == GRAPHQL_INBOX_OPERATION {
        if fields.starts_with(&["search", "nodes", "author"]) {
            return GRAPHQL_INBOX_AUTHOR_PATH;
        }
        if fields.starts_with(&["search", "nodes", "repository"]) {
            return GRAPHQL_INBOX_REPOSITORY_PATH;
        }
        if fields.starts_with(&["search", "nodes", "labels"]) {
            return GRAPHQL_INBOX_LABELS_PATH;
        }
        if fields.starts_with(&["search", "nodes", "reviewRequests"]) {
            return GRAPHQL_INBOX_REVIEW_REQUESTS_PATH;
        }
        if fields.starts_with(&["search", "nodes", "latestReviews"]) {
            return GRAPHQL_INBOX_LATEST_REVIEWS_PATH;
        }
        if fields.starts_with(&["search"]) {
            return GRAPHQL_INBOX_SEARCH_PATH;
        }
        return GRAPHQL_ERROR_UNKNOWN;
    }
    if operation == GRAPHQL_SYNC_OPERATION {
        if fields.starts_with(&["repository", "pullRequests", "nodes", "author"]) {
            return GRAPHQL_SYNC_AUTHOR_PATH;
        }
        if fields.starts_with(&["repository", "pullRequests", "nodes", "labels"]) {
            return GRAPHQL_SYNC_LABELS_PATH;
        }
        if fields.starts_with(&["repository", "pullRequests", "nodes", "reviewRequests"]) {
            return GRAPHQL_SYNC_REVIEW_REQUESTS_PATH;
        }
        if fields.starts_with(&["repository", "pullRequests", "nodes", "latestReviews"]) {
            return GRAPHQL_SYNC_LATEST_REVIEWS_PATH;
        }
        if fields.starts_with(&["repository"]) {
            return GRAPHQL_SYNC_REPOSITORY_PATH;
        }
        return GRAPHQL_ERROR_UNKNOWN;
    }
    GRAPHQL_ERROR_UNKNOWN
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
