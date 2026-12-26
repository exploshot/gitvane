use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use reqwest::{
    Client, Method, Response, StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE},
    redirect::Policy,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{Error, RateLimitKind, Result};
use shared_types::jira_outbox::ASSIGNEE_SELF;
use shared_types::{
    IssueComment, IssueDetails, IssueTransition, JiraAttachment, JiraDetails, JiraFieldKind,
    TrackerAssignee, TrackerConnection, TrackerField, TrackerIssueOutcome, TrackerIssuePreview,
    TrackerLinkType, TrackerLinkedIssue, TrackerProject, TrackerSource, TrackerStateCategory,
    TrackerSubtaskProgress, TrackerUnavailableReason,
};

use crate::contract::auth::ApiToken;
use crate::contract::time::Timestamp;
use crate::credential_store;
use crate::issue_retry_after;
use crate::issue_tracker::{
    TrackerTrustRoots, ValidatedTrackerConnection, validate_issue_id, validate_prefix,
};
use crate::transport::tracker;
use crate::wire;

const NOT_JIRA_CLOUD: &str = "connection is not Jira Cloud";
const INVALID_EMAIL: &str = "invalid Jira account email";
const INVALID_CREDENTIALS: &str = "invalid Jira credentials";
const INVALID_KEYCHAIN: &str = "invalid Jira keychain record";
const SETTING_FAULTS: [&str; 5] = [
    NOT_JIRA_CLOUD,
    INVALID_EMAIL,
    INVALID_CREDENTIALS,
    INVALID_KEYCHAIN,
    crate::contract::auth::MALFORMED_TOKEN,
];

pub fn is_setting_fault(reason: &str) -> bool {
    SETTING_FAULTS.contains(&reason)
}

const PROVIDER: &str = "Jira Cloud";
const REJECTED_REQUEST: &str = "Jira Cloud rejected the request";
const UNCONFIRMED_RESPONSE: &str = "Jira Cloud did not confirm the request";
const RATE_LIMIT_SCOPE: &str = "jira-cloud";
const KEYCHAIN_SERVICE: &str = "com.gitvane.issue-tracker.jira-cloud.v1";
const EMAIL_SEPARATOR: u8 = b'\n';
const MAX_EMAIL_BYTES: usize = 254;
const MAX_RESPONSE_BYTES: usize = 262_144;
const MAX_ISSUE_RESPONSE_BYTES: usize = 4_194_304;
const MAX_JQL_BYTES: usize = 512;
const MAX_SEARCH_RESULTS: u32 = 50;
const MAX_FIELD_CHARS: usize = 256;
const MAX_FIELD_OPTIONS: usize = 16;
const SPRINT_FIELD_NAME: &str = "Sprint";
const TRIAGE_INDEX: &str = "key,updated";
const TRIAGE_FIELDS: &str = "*all";
const ATTACHMENT_LIMIT: usize = 64;
const ATTACHMENT_CONTENT_PATH: &str = "rest/api/3/attachment/content/";
const ATTACHMENT_MAX_BYTES: usize = 64 * 1024 * 1024;
const ATTACHMENT_ACCEPT: &str = "*/*";
const BINARY_CONTENT_TYPE: &str = "application/octet-stream";
const THUMBNAIL_REQUEST_LIMIT: usize = 32;
const THUMBNAIL_VIEW_BYTES: usize = 4 * 1024 * 1024;
const THUMBNAIL_BYTES: usize = 256 * 1024;
const THUMBNAIL_PATH: &str = "rest/api/3/attachment/thumbnail/";
const THUMBNAIL_QUERY: &str = "redirect=false&fallbackToDefault=false&width=320&height=240";
const THUMBNAIL_ACCEPT: &str = "image/png,image/jpeg,application/octet-stream";
const MEDIA_PLACEHOLDER: &str = "[attachment]";
const MYSELF_ENDPOINT: &str = "rest/api/3/myself";
const PROJECT_PAGE_SIZE: usize = 1_000;
const PROJECT_TOTAL_CAP: usize = 10_000;
const COMMENT_PAGE_SIZE: usize = 100;
const COMMENT_TOTAL_CAP: usize = 500;
pub const JIRA_PAGE_SIZE: u32 = 20;
const TIMEOUT_SECONDS: u64 = 15;
const ISSUE_FIELDS: &str = "summary,description,status,priority,issuetype,assignee,reporter,labels,project,comment,issuelinks,subtasks,created,updated,resolutiondate,duedate";
const SEARCH_ENDPOINT: &str = "rest/api/3/search/jql";
const JSON_ACCEPT: &str = "application/json";
const ADF_BULLET_MARKER: &str = "- ";
const ADF_DEFAULT_ORDER: u64 = 1;
const BASIC_PREFIX: &[u8] = b"Basic ";
const MILLIS_PER_SECOND: i64 = 1_000;
const JIRA_TIMESTAMP_PREFIX_BYTES: usize = 19;
const JIRA_OFFSET_DIGITS: usize = 4;
const JIRA_FRACTION_DIGITS: usize = 3;
const JIRA_DATE_BYTES: usize = 10;
pub const JIRA_RELATION_LIMIT: usize = 64;
const EMPTY_ADF_DOCUMENT: &str = "[empty document]";

pub struct JiraCredential {
    email: String,
    token: ApiToken,
}

impl JiraCredential {
    pub fn new(email: &str, token: ApiToken) -> Result<Self> {
        if email.is_empty()
            || email.len() > MAX_EMAIL_BYTES
            || email.trim() != email
            || !email.is_ascii()
            || email.bytes().any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
            || !email.contains('@')
        {
            return Err(wire::invalid(INVALID_EMAIL));
        }
        Ok(Self { email: email.to_owned(), token })
    }

    pub fn email(&self) -> &str {
        &self.email
    }

    pub fn token(&self) -> &ApiToken {
        &self.token
    }

    pub fn fingerprint(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(self.email.len().to_be_bytes());
        digest.update(self.email.as_bytes());
        digest.update(self.token.expose_bytes());
        digest.finalize().into()
    }

    fn authorization(&self) -> Result<reqwest::header::HeaderValue> {
        let mut raw = Vec::with_capacity(self.email.len() + self.token.expose_bytes().len() + 1);
        raw.extend_from_slice(self.email.as_bytes());
        raw.push(b':');
        raw.extend_from_slice(self.token.expose_bytes());
        let mut encoded = base64::engine::general_purpose::STANDARD.encode(&raw).into_bytes();
        raw.fill(0);
        let mut header_bytes = Vec::with_capacity(BASIC_PREFIX.len() + encoded.len());
        header_bytes.extend_from_slice(BASIC_PREFIX);
        header_bytes.extend_from_slice(&encoded);
        encoded.fill(0);
        let header = reqwest::header::HeaderValue::from_bytes(&header_bytes);
        header_bytes.fill(0);
        let mut header = header.map_err(|_| wire::invalid(INVALID_CREDENTIALS))?;
        header.set_sensitive(true);
        Ok(header)
    }
}

pub struct OsJiraCredentialStore {
    keychain: Arc<dyn credential_store::Keychain>,
}

impl Default for OsJiraCredentialStore {
    fn default() -> Self {
        Self::with_keychain(credential_store::system())
    }
}

pub trait JiraCredentialBackend {
    fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>>;
    fn write(&self, service: &str, account: &str, bytes: &[u8]) -> Result<()>;
    fn delete(&self, service: &str, account: &str) -> Result<()>;
}

impl JiraCredentialBackend for OsJiraCredentialStore {
    fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>> {
        credential_store::read_fresh_with(service, account, Arc::clone(&self.keychain))
    }

    fn write(&self, service: &str, account: &str, bytes: &[u8]) -> Result<()> {
        credential_store::write_with(service, account, bytes, Arc::clone(&self.keychain))
    }

    fn delete(&self, service: &str, account: &str) -> Result<()> {
        credential_store::delete_with(service, account, Arc::clone(&self.keychain))
    }
}

pub fn load_credential(
    backend: &impl JiraCredentialBackend,
    connection: &ValidatedTrackerConnection,
) -> Result<Option<JiraCredential>> {
    let Some(mut bytes) = backend.read(KEYCHAIN_SERVICE, &connection.credential_account())? else {
        return Ok(None);
    };
    let parsed = (|| {
        let separator = bytes
            .iter()
            .position(|byte| *byte == EMAIL_SEPARATOR)
            .ok_or_else(|| wire::invalid(INVALID_KEYCHAIN))?;
        let email = std::str::from_utf8(&bytes[..separator])
            .map_err(|_| wire::invalid(INVALID_KEYCHAIN))?;
        let token = ApiToken::from_secret(bytes[separator + 1..].to_vec())?;
        JiraCredential::new(email, token)
    })();
    bytes.fill(0);
    parsed.map(Some)
}

pub fn save_credential(
    backend: &impl JiraCredentialBackend,
    connection: &ValidatedTrackerConnection,
    credential: &JiraCredential,
) -> Result<()> {
    save_credential_with(credential, |bytes| {
        backend.write(KEYCHAIN_SERVICE, &connection.credential_account(), bytes)
    })
}

fn save_credential_with(
    credential: &JiraCredential,
    write: impl FnOnce(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut bytes =
        Vec::with_capacity(credential.email.len() + credential.token.expose_bytes().len() + 1);
    bytes.extend_from_slice(credential.email.as_bytes());
    bytes.push(EMAIL_SEPARATOR);
    bytes.extend_from_slice(credential.token.expose_bytes());
    let result = write(&bytes);
    bytes.fill(0);
    result
}

pub fn delete_credential(
    backend: &impl JiraCredentialBackend,
    connection: &ValidatedTrackerConnection,
) -> Result<()> {
    backend.delete(KEYCHAIN_SERVICE, &connection.credential_account())
}

impl OsJiraCredentialStore {
    pub fn with_keychain(keychain: Arc<dyn credential_store::Keychain>) -> Self {
        Self { keychain }
    }

    pub fn mutation_revision(
        &self,
        connection: &ValidatedTrackerConnection,
    ) -> Result<Option<u64>> {
        credential_store::mutation_revision(KEYCHAIN_SERVICE, &connection.credential_account())
    }

    pub fn load(&self, connection: &ValidatedTrackerConnection) -> Result<Option<JiraCredential>> {
        load_credential(self, connection)
    }

    pub fn save(
        &self,
        connection: &ValidatedTrackerConnection,
        credential: &JiraCredential,
    ) -> Result<()> {
        save_credential(self, connection, credential)
    }

    pub fn disconnect(&self, connection: &ValidatedTrackerConnection) -> Result<()> {
        delete_credential(self, connection)
    }

    pub fn save_guarded(
        &self,
        connection: &ValidatedTrackerConnection,
        credential: &JiraCredential,
        guard: credential_store::CredentialMutationGuard,
    ) -> Result<()> {
        save_credential_with(credential, |bytes| {
            credential_store::write_guarded_with(
                KEYCHAIN_SERVICE,
                &connection.credential_account(),
                bytes,
                Arc::clone(&self.keychain),
                guard,
            )
        })
    }

    pub fn disconnect_guarded(
        &self,
        connection: &ValidatedTrackerConnection,
        guard: credential_store::CredentialMutationGuard,
    ) -> Result<()> {
        credential_store::delete_guarded_with(
            KEYCHAIN_SERVICE,
            &connection.credential_account(),
            Arc::clone(&self.keychain),
            guard,
        )
    }
}

pub struct JiraClient {
    connection: ValidatedTrackerConnection,
    credential: JiraCredential,
    client: Client,
}

#[derive(Clone)]
pub struct JiraSearchCursor {
    token: String,
    connection: TrackerConnection,
    credential: [u8; 32],
    jql: String,
    top: u32,
    offset: u32,
}

impl crate::issue_tracker::PreviewFetcher for JiraClient {
    fn connection(&self) -> &ValidatedTrackerConnection {
        &self.connection
    }

    fn fetch<'a>(&'a self, issue_id: &'a str) -> crate::issue_tracker::PreviewFetch<'a> {
        Box::pin(self.issue_preview(issue_id))
    }

    fn fetch_batch<'a>(
        &'a self,
        issue_ids: &'a [String],
    ) -> crate::issue_tracker::PreviewBatchFetch<'a> {
        Box::pin(async move {
            if issue_ids.is_empty()
                || issue_ids.len() > crate::issue_tracker::PREVIEW_BATCH_CAPACITY
            {
                return Err(wire::invalid("invalid Jira preview batch size"));
            }
            for issue_id in issue_ids {
                validate_issue_id(issue_id)?;
            }
            self.search_issues(
                &format!("key in ({})", issue_ids.join(", ")),
                issue_ids.len() as u32,
            )
            .await
        })
    }
}

fn transport(certificates: Vec<reqwest::Certificate>) -> Result<Client> {
    Client::builder()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(TIMEOUT_SECONDS))
        .tls_certs_merge(certificates)
        .build()
        .map_err(|_| failure("could not initialize Jira transport"))
}

impl JiraClient {
    pub fn new(connection: ValidatedTrackerConnection, credential: JiraCredential) -> Result<Self> {
        if connection.connection().source != TrackerSource::Jira {
            return Err(wire::invalid(NOT_JIRA_CLOUD));
        }
        let client = transport(Vec::new())?;
        Ok(Self { connection, credential, client })
    }

    pub fn with_client(
        connection: ValidatedTrackerConnection,
        credential: JiraCredential,
        client: Client,
    ) -> Result<Self> {
        if connection.connection().source != TrackerSource::Jira {
            return Err(wire::invalid(NOT_JIRA_CLOUD));
        }
        Ok(Self { connection, credential, client })
    }

    pub fn trusting(mut self, roots: TrackerTrustRoots) -> Result<Self> {
        if !roots.certificates.is_empty() {
            self.client = transport(roots.certificates)?;
        }
        Ok(self)
    }

    pub fn from_keychain(connection: &TrackerConnection) -> Result<Option<Self>> {
        let connection = ValidatedTrackerConnection::new(connection)?;
        OsJiraCredentialStore::default()
            .load(&connection)?
            .map(|credential| Self::new(connection, credential))
            .transpose()
    }

    async fn request(
        &self,
        method: Method,
        endpoint: &str,
        body: Option<Value>,
    ) -> Result<Response> {
        let retryable = method == Method::GET || endpoint == SEARCH_ENDPOINT;
        let url = self.connection.endpoint(endpoint)?;
        let mut request = self
            .client
            .request(method, url)
            .header(AUTHORIZATION, self.credential.authorization()?)
            .header(
                reqwest::header::ACCEPT,
                if endpoint.starts_with(ATTACHMENT_CONTENT_PATH) {
                    ATTACHMENT_ACCEPT
                } else if endpoint.starts_with(THUMBNAIL_PATH) {
                    THUMBNAIL_ACCEPT
                } else {
                    JSON_ACCEPT
                },
            );
        if let Some(body) = body {
            let body = serde_json::to_vec(&body).map_err(|_| failure("invalid Jira request"))?;
            request = request.header(CONTENT_TYPE, JSON_ACCEPT).body(body);
        }
        let request = request.build().map_err(|_| failure("invalid Jira request"))?;
        let key = format!("{RATE_LIMIT_SCOPE}:{}", self.connection.credential_account());
        tracker::send(&self.client, request, &key, retryable).await
    }

    pub async fn verify_account(&self) -> Result<()> {
        let response = self.request(Method::GET, MYSELF_ENDPOINT, None).await?;
        self.require_status(response, StatusCode::OK).await.map(|_| ())
    }

    pub async fn list_project_short_names(&self) -> Result<HashSet<String>> {
        let mut names = HashSet::new();
        let mut offset = 0;
        loop {
            let remaining = PROJECT_TOTAL_CAP - offset;
            if remaining == 0 {
                return Err(wire::rejected("projects"));
            }
            let page_size = PROJECT_PAGE_SIZE.min(remaining);
            let endpoint =
                format!("rest/api/3/project/search?startAt={offset}&maxResults={page_size}");
            let response = self.request(Method::GET, &endpoint, None).await?;
            let value = tracker::read_json(
                self.require_status(response, StatusCode::OK).await?,
                MAX_RESPONSE_BYTES,
            )
            .await?;
            let rows = wire::list(&value, "values")?;
            if rows.len() > page_size {
                return Err(wire::rejected("projects"));
            }
            for project in rows {
                let key = wire::text(project, "key")?;
                validate_prefix(&key)?;
                if !names.insert(key) {
                    return Err(wire::rejected("projects"));
                }
            }
            let is_last = value
                .get("isLast")
                .and_then(Value::as_bool)
                .ok_or_else(|| wire::rejected("isLast"))?;
            if is_last {
                return Ok(names);
            }
            if rows.is_empty() {
                return Err(wire::rejected("projects"));
            }
            offset += rows.len();
        }
    }

    pub async fn issue_preview(&self, issue_id: &str) -> Result<TrackerIssueOutcome> {
        validate_issue_id(issue_id)?;
        let connection_id = self.connection.connection().connection_id.clone();
        let endpoint = format!("rest/api/3/issue/{issue_id}?fields={ISSUE_FIELDS}");
        let response = match self.request(Method::GET, &endpoint, None).await {
            Ok(response) => response,
            Err(error) => {
                return preview_error_outcome(&error, connection_id, issue_id);
            }
        };
        let reason = match response.status() {
            StatusCode::OK => None,
            StatusCode::NOT_FOUND => {
                return Ok(TrackerIssueOutcome::NotFound {
                    connection_id,
                    issue_id: issue_id.to_owned(),
                });
            }
            StatusCode::UNAUTHORIZED => {
                return Ok(TrackerIssueOutcome::SignInRequired {
                    connection_id,
                    issue_id: issue_id.to_owned(),
                });
            }
            StatusCode::FORBIDDEN => Some(TrackerUnavailableReason::PermissionDenied),
            StatusCode::TOO_MANY_REQUESTS => Some(TrackerUnavailableReason::RateLimited {
                retry_after_seconds: issue_retry_after::cooldown(response.headers()),
            }),
            _ => Some(TrackerUnavailableReason::ConnectionUnavailable),
        };
        if let Some(reason) = reason {
            return Ok(TrackerIssueOutcome::Unavailable {
                connection_id,
                issue_id: issue_id.to_owned(),
                reason,
            });
        }
        let mut value = match tracker::read_json(response, MAX_ISSUE_RESPONSE_BYTES).await {
            Ok(value) => value,
            Err(_) => {
                return Ok(TrackerIssueOutcome::Unavailable {
                    connection_id,
                    issue_id: issue_id.to_owned(),
                    reason: TrackerUnavailableReason::InvalidResponse,
                });
            }
        };
        if let Err(error) = self.complete_comments(issue_id, &mut value).await {
            return preview_error_outcome(&error, connection_id, issue_id);
        }
        let issue = match parse_issue_preview(self.connection.connection(), issue_id, &value) {
            Ok(issue) => issue,
            Err(_) => {
                return Ok(TrackerIssueOutcome::Unavailable {
                    connection_id,
                    issue_id: issue_id.to_owned(),
                    reason: TrackerUnavailableReason::InvalidResponse,
                });
            }
        };
        Ok(TrackerIssueOutcome::Found { issue: Box::new(issue) })
    }

    async fn complete_comments(&self, issue_id: &str, issue: &mut Value) -> Result<()> {
        let comment = issue.get("fields").and_then(|fields| fields.get("comment"));
        let Some(comment @ Value::Object(_)) = comment else {
            return Ok(());
        };
        let total = comment
            .get("total")
            .and_then(Value::as_u64)
            .ok_or_else(|| wire::rejected("comment.total"))?;
        let total = usize::try_from(total).map_err(|_| wire::rejected("comment.total"))?;
        let supplied = comment
            .get("comments")
            .and_then(Value::as_array)
            .ok_or_else(|| wire::rejected("comment.comments"))?;
        let limit = total.min(COMMENT_TOTAL_CAP);
        if supplied.len() == limit {
            return Ok(());
        }
        let mut rows = Vec::with_capacity(limit);
        let mut offset = 0;
        while offset < limit {
            let page_size = COMMENT_PAGE_SIZE.min(limit - offset);
            let endpoint = format!(
                "rest/api/3/issue/{issue_id}/comment?startAt={offset}&maxResults={page_size}"
            );
            let response = self.request(Method::GET, &endpoint, None).await?;
            let page = tracker::read_json(
                self.require_status(response, StatusCode::OK).await?,
                MAX_ISSUE_RESPONSE_BYTES,
            )
            .await?;
            if page.get("total").and_then(Value::as_u64) != Some(total as u64) {
                return Err(wire::rejected("comment.total"));
            }
            let found = wire::list(&page, "comments")?;
            if found.is_empty() || found.len() > page_size {
                return Err(wire::rejected("comments"));
            }
            rows.extend(found.iter().cloned());
            offset += found.len();
        }
        let comments = issue
            .get_mut("fields")
            .and_then(Value::as_object_mut)
            .and_then(|fields| fields.get_mut("comment"))
            .and_then(Value::as_object_mut)
            .ok_or_else(|| wire::rejected("comment"))?;
        comments.insert("comments".to_owned(), Value::Array(rows));
        Ok(())
    }

    pub async fn search_issues(&self, jql: &str, top: u32) -> Result<Vec<TrackerIssuePreview>> {
        self.search_issues_page(jql, top, 0).await.map(|(issues, _)| issues)
    }

    pub async fn search_issues_page(
        &self,
        jql: &str,
        top: u32,
        offset: u32,
    ) -> Result<(Vec<TrackerIssuePreview>, bool)> {
        self.search_issues_from_cursor(jql, top, offset, None)
            .await
            .map(|(issues, next)| (issues, next.is_some()))
    }

    pub async fn search_issues_from_cursor(
        &self,
        jql: &str,
        top: u32,
        offset: u32,
        cursor: Option<JiraSearchCursor>,
    ) -> Result<(Vec<TrackerIssuePreview>, Option<JiraSearchCursor>)> {
        if jql.is_empty()
            || jql.len() > MAX_JQL_BYTES
            || jql.chars().any(char::is_control)
            || top == 0
            || top > MAX_SEARCH_RESULTS
            || offset > crate::issue_tracker::ISSUE_MAX_OFFSET
            || !offset.is_multiple_of(top)
        {
            return Err(wire::invalid("invalid Jira JQL search"));
        }
        let connection = self.connection.connection();
        let credential = self.credential.fingerprint();
        let mut next_token = cursor
            .filter(|cursor| {
                cursor.connection == *connection
                    && cursor.credential == credential
                    && cursor.jql == jql
                    && cursor.top == top
                    && cursor.offset == offset
            })
            .map(|cursor| cursor.token);
        let mut resumed = next_token.is_some();
        let mut position = if resumed { offset } else { 0 };
        loop {
            let result = self
                .search_page(jql, top, ISSUE_FIELDS, next_token.as_deref(), MAX_RESPONSE_BYTES)
                .await;
            if resumed
                && matches!(result, Err(Error::ProviderResponse { status_code: 400 | 410, .. }))
            {
                resumed = false;
                next_token = None;
                position = 0;
                continue;
            }
            let (value, token) = result?;
            if token.is_some() && token == next_token {
                return Err(wire::rejected("nextPageToken"));
            }
            let issues = parse_search_results(connection, &value, top)?;
            if position == offset {
                let next = token.map(|token| JiraSearchCursor {
                    token,
                    connection: connection.clone(),
                    credential,
                    jql: jql.to_owned(),
                    top,
                    offset: offset + top,
                });
                return Ok((issues, next));
            }
            if issues.len() != top as usize {
                return Err(wire::rejected("issues"));
            }
            next_token = Some(token.ok_or_else(|| wire::rejected("nextPageToken"))?);
            position += top;
        }
    }

    async fn search_page(
        &self,
        jql: &str,
        top: u32,
        fields: &str,
        token: Option<&str>,
        byte_limit: usize,
    ) -> Result<(Value, Option<String>)> {
        let mut body = json!({
            "jql": jql, "maxResults": top, "fields": fields.split(',').collect::<Vec<_>>()
        });
        if fields == TRIAGE_FIELDS {
            body["expand"] = json!("names");
        }
        if let Some(token) = token {
            body["nextPageToken"] = json!(token);
        }
        let response = self.request(Method::POST, SEARCH_ENDPOINT, Some(body)).await?;
        let value =
            tracker::read_json(self.require_status(response, StatusCode::OK).await?, byte_limit)
                .await?;
        let next = wire::optional_text(&value, "nextPageToken")?;
        Ok((value, next))
    }

    async fn triage_rows<T>(
        &self,
        jql: &str,
        fields: &str,
        limit: usize,
        parse: impl Fn(&Value, &Value) -> Result<T>,
    ) -> Result<(Vec<T>, bool)> {
        let mut rows = Vec::new();
        let mut tokens = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            let size = (limit - rows.len()).min(MAX_SEARCH_RESULTS as usize);
            let byte_limit =
                if fields == TRIAGE_INDEX { MAX_RESPONSE_BYTES } else { MAX_RESPONSE_BYTES * size };
            let (page, next) =
                self.search_page(jql, size as u32, fields, cursor.as_deref(), byte_limit).await?;
            let found = wire::list(&page, "issues")?;
            if found.len() > size {
                return Err(failure("Jira triage result exceeds its limit"));
            }
            for row in found {
                rows.push(parse(row, &page)?);
            }
            if page.get("isLast").is_some_and(|last| last.as_bool() != Some(next.is_none())) {
                return Err(wire::rejected("isLast"));
            }
            let Some(token) = next else {
                return Ok((rows, false));
            };
            if found.is_empty() || !tokens.insert(token.clone()) {
                return Err(wire::rejected("nextPageToken"));
            }
            if rows.len() == limit {
                return Ok((rows, true));
            }
            cursor = Some(token);
        }
    }

    pub async fn triage_window(
        &self,
        jql: &str,
        previous: &[TrackerIssuePreview],
        limit: usize,
    ) -> Result<(Vec<TrackerIssuePreview>, bool)> {
        if limit == 0 {
            return Err(wire::invalid("invalid Jira triage window"));
        }
        if jql.trim().is_empty() || jql.len() > MAX_JQL_BYTES || jql.chars().any(char::is_control) {
            return Err(wire::invalid("invalid Jira JQL search"));
        }
        let connection = self.connection.connection();
        let cached: HashMap<_, _> = previous
            .iter()
            .filter(|issue| issue.connection_id == connection.connection_id)
            .map(|issue| (issue.issue_id.as_str(), issue))
            .collect();
        let mut ordered = Vec::new();
        let mut changed = Vec::new();
        let mut issues = HashMap::new();
        let mut seen = HashSet::new();
        let (index, has_more) = self
            .triage_rows(jql, TRIAGE_INDEX, limit, |row, _| {
                let key = wire::text(row, "key")?;
                validate_issue_id(&key)?;
                let updated =
                    jira_timestamp(&wire::text(wire::object(row, "fields")?, "updated")?)?;
                Ok((key, updated))
            })
            .await?;
        for (key, updated) in index {
            if !seen.insert(key.clone()) {
                return Err(wire::rejected("duplicate Jira issue"));
            }
            match cached.get(key.as_str()).copied() {
                Some(issue)
                    if issue.updated_at_millis == Some(updated)
                        && issue
                            .details
                            .as_ref()
                            .and_then(|details| details.jira.as_ref())
                            .is_some_and(|jira| {
                                jira.rendering_version == JiraDetails::CURRENT_RENDERING
                            }) =>
                {
                    issues.insert(key.clone(), issue.clone());
                }
                _ => changed.push(key.clone()),
            }
            ordered.push(key);
        }
        let retained: usize = issues
            .values()
            .filter_map(|issue| issue.details.as_ref()?.jira.as_ref())
            .flat_map(|jira| &jira.attachments)
            .filter_map(|attachment| attachment.thumbnail_png.as_ref())
            .map(Vec::len)
            .sum();
        let mut budget = ThumbnailBudget {
            bytes: THUMBNAIL_VIEW_BYTES.saturating_sub(retained),
            requests: THUMBNAIL_REQUEST_LIMIT,
        };
        for batch in changed.chunks(crate::issue_tracker::PREVIEW_BATCH_CAPACITY) {
            let query = format!("key in ({})", batch.join(", "));
            let (rows, extra) = self
                .triage_rows(&query, TRIAGE_FIELDS, batch.len(), |row, page| {
                    Ok((row.clone(), triage_metadata(row, page)?))
                })
                .await?;
            if extra {
                return Err(wire::rejected("unexpected Jira detail page"));
            }
            for (mut row, mut jira) in rows {
                let key = wire::text(&row, "key")?;
                if !batch.contains(&key) || issues.contains_key(&key) {
                    return Err(wire::rejected("unexpected Jira issue"));
                }
                self.complete_comments(&key, &mut row).await?;
                let mut issue = parse_issue_preview(connection, &key, &row)?;
                if issue.updated_at_millis.is_none() {
                    return Err(wire::rejected("fields.updated"));
                }
                let details = issue.details.as_mut().ok_or_else(|| wire::rejected("details"))?;
                jira.attachments =
                    self.attachments(&row, &mut budget, &mut details.partial).await?;
                details.jira = Some(jira);
                issues.insert(key, issue);
            }
        }
        let ordered = ordered
            .into_iter()
            .map(|key| issues.remove(&key).ok_or_else(|| wire::rejected("missing Jira issue")))
            .collect::<Result<Vec<_>>>()?;
        Ok((ordered, has_more))
    }

    async fn attachments(
        &self,
        row: &Value,
        budget: &mut ThumbnailBudget,
        partial: &mut bool,
    ) -> Result<Vec<JiraAttachment>> {
        let fields = wire::object(row, "fields")?;
        if fields.get("attachment").is_none_or(Value::is_null) {
            return Ok(Vec::new());
        }
        let rows = wire::list(fields, "attachment")?;
        *partial |= rows.len() > ATTACHMENT_LIMIT;
        let mut attachments = Vec::new();
        for file in rows.iter().take(ATTACHMENT_LIMIT) {
            let id = wire::text(file, "id")?;
            validate_attachment_id(&id)?;
            let filename = wire::text(file, "filename")?;
            let size = wire::count(file, "size")?;
            let mut thumbnail_png = None;
            if wire::optional_text(file, "mimeType")?.is_some_and(|mime| mime.starts_with("image/"))
            {
                if budget.requests > 0 && budget.bytes > 0 {
                    budget.requests -= 1;
                    match self.thumbnail(&id).await {
                        Ok(bytes) if bytes.len() <= budget.bytes => {
                            budget.bytes -= bytes.len();
                            thumbnail_png = Some(bytes);
                        }
                        Ok(_) | Err(_) => *partial = true,
                    }
                } else {
                    *partial = true;
                }
            }
            attachments.push(JiraAttachment { id, filename, size, thumbnail_png });
        }
        Ok(attachments)
    }

    pub async fn attachment_content(&self, id: &str, limit: usize) -> Result<Vec<u8>> {
        validate_attachment_id(id)?;
        let endpoint = format!("{ATTACHMENT_CONTENT_PATH}{id}?redirect=false");
        let response = self.request(Method::GET, &endpoint, None).await?;
        let response = self.require_status(response, StatusCode::OK).await?;
        tracker::read_bytes(response, limit.min(ATTACHMENT_MAX_BYTES)).await
    }

    async fn thumbnail(&self, id: &str) -> Result<Vec<u8>> {
        let endpoint = format!("{THUMBNAIL_PATH}{id}?{THUMBNAIL_QUERY}");
        let response = self.request(Method::GET, &endpoint, None).await?;
        let response = self.require_status(response, StatusCode::OK).await?;
        let mime = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .map(str::trim);
        let image = if mime == Some(BINARY_CONTENT_TYPE) {
            let bytes = tracker::read_bytes(response, THUMBNAIL_BYTES).await?;
            let format = match image::guess_format(&bytes) {
                Ok(format @ (image::ImageFormat::Png | image::ImageFormat::Jpeg)) => format,
                _ => return Err(wire::rejected("attachment.thumbnail")),
            };
            crate::image_download::DownloadedImage { bytes, format }
        } else {
            crate::image_download::download_image(
                response,
                THUMBNAIL_BYTES,
                "Jira thumbnail",
                failure,
            )
            .await
            .map_err(crate::image_download::DownloadError::into_error)?
        };
        tokio::task::spawn_blocking(move || {
            crate::issue_tracker::normalize_tracker_image(&image.bytes, image.format)
        })
        .await
        .map_err(|_| failure("Jira thumbnail worker failed"))?
    }

    pub async fn set_priority(&self, key: &str, name: &str) -> Result<()> {
        validate_issue_id(key)?;
        let name = wire::bounded_text(name.trim(), "priority")?;
        let body = json!({"fields": {"priority": {"name": name}}});
        let endpoint = format!("rest/api/3/issue/{key}");
        let response = self.request(Method::PUT, &endpoint, Some(body)).await?;
        self.require_status(response, StatusCode::NO_CONTENT).await.map(|_| ())
    }

    pub async fn myself_account_id(&self) -> Result<String> {
        let response = self.request(Method::GET, MYSELF_ENDPOINT, None).await?;
        let user = tracker::read_json(
            self.require_status(response, StatusCode::OK).await?,
            MAX_RESPONSE_BYTES,
        )
        .await?;
        wire::text(&user, "accountId")
    }

    pub async fn set_assignee(&self, key: &str, account_id: &str) -> Result<()> {
        validate_issue_id(key)?;
        let account = match account_id {
            "" => None,
            ASSIGNEE_SELF => Some(self.myself_account_id().await?),
            id => Some(wire::bounded_text(id.trim(), "accountId")?),
        };
        let endpoint = format!("rest/api/3/issue/{key}/assignee");
        let response =
            self.request(Method::PUT, &endpoint, Some(json!({"accountId": account}))).await?;
        self.require_status(response, StatusCode::NO_CONTENT).await.map(|_| ())
    }

    pub async fn transitions(&self, issue_id: &str) -> Result<Vec<IssueTransition>> {
        validate_issue_id(issue_id)?;
        let endpoint = format!("rest/api/3/issue/{issue_id}/transitions");
        let response = self.request(Method::GET, &endpoint, None).await?;
        let value = tracker::read_json(
            self.require_status(response, StatusCode::OK).await?,
            MAX_RESPONSE_BYTES,
        )
        .await?;
        value
            .get("transitions")
            .and_then(Value::as_array)
            .ok_or_else(|| wire::rejected("transitions"))?
            .iter()
            .map(|row| {
                let id = wire::text(row, "id")?;
                if !id.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(wire::rejected("transitions.id"));
                }
                Ok(IssueTransition { id, name: wire::text(row, "name")? })
            })
            .collect()
    }

    pub async fn transition(&self, issue_id: &str, transition_id: &str) -> Result<()> {
        validate_issue_id(issue_id)?;
        if transition_id.is_empty()
            || transition_id.len() > wire::MAX_TEXT_BYTES
            || !transition_id.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(wire::invalid("invalid Jira transition"));
        }
        let endpoint = format!("rest/api/3/issue/{issue_id}/transitions");
        let response = self
            .request(Method::POST, &endpoint, Some(json!({"transition": {"id": transition_id}})))
            .await?;
        self.require_status(response, StatusCode::NO_CONTENT).await.map(|_| ())
    }

    pub async fn comment(&self, issue_id: &str, body: &str) -> Result<()> {
        validate_issue_id(issue_id)?;
        let body = wire::prose_str(body, "comment")?;
        let endpoint = format!("rest/api/3/issue/{issue_id}/comment");
        let response =
            self.request(Method::POST, &endpoint, Some(json!({"body": adf_text(&body)}))).await?;
        self.require_status(response, StatusCode::CREATED).await.map(|_| ())
    }

    pub async fn remote_pr_link(&self, issue_id: &str, url: &str, title: &str) -> Result<()> {
        validate_issue_id(issue_id)?;
        let target =
            reqwest::Url::parse(url).map_err(|_| wire::invalid("invalid pull request URL"))?;
        if target.scheme() != "https"
            || target.host_str().is_none()
            || !target.username().is_empty()
            || target.password().is_some()
            || target.fragment().is_some()
        {
            return Err(wire::invalid("invalid pull request URL"));
        }
        let title = wire::bounded_text(title, "pull request title")?;
        let endpoint = format!("rest/api/3/issue/{issue_id}/remotelink");
        let response = self.request(Method::POST, &endpoint, Some(json!({
            "globalId": format!("gitvane:pr:{target}"), "object": {"url": target.as_str(), "title": title}
        }))).await?;
        if response.status() == StatusCode::OK {
            return Ok(());
        }
        self.require_status(response, StatusCode::CREATED).await.map(|_| ())
    }

    async fn require_status(&self, response: Response, expected: StatusCode) -> Result<Response> {
        if response.status() == expected {
            return Ok(response);
        }
        let error = match response.status() {
            StatusCode::UNAUTHORIZED => Error::Authentication {
                host: self.connection.host()?,
                username: Some(self.credential.email.clone()),
            },
            StatusCode::FORBIDDEN => {
                Error::ProviderPermissionDenied { provider: PROVIDER.to_owned() }
            }
            StatusCode::TOO_MANY_REQUESTS => Error::RateLimited {
                provider: PROVIDER.to_owned(),
                kind: RateLimitKind::Primary,
                detail: format!(
                    "retry after {} seconds",
                    issue_retry_after::cooldown(response.headers())
                ),
                reset_at: None,
            },
            status
                if status.is_client_error()
                    && status != StatusCode::REQUEST_TIMEOUT
                    && status.canonical_reason().is_some() =>
            {
                Error::ProviderResponse {
                    provider: PROVIDER.to_owned(),
                    status_code: status.as_u16(),
                    detail: REJECTED_REQUEST.to_owned(),
                }
            }
            _ => failure(UNCONFIRMED_RESPONSE),
        };
        Err(error)
    }
}

fn validate_attachment_id(id: &str) -> Result<()> {
    if !id.bytes().all(|byte| byte.is_ascii_digit()) || id.parse::<u64>().is_err() {
        return Err(wire::rejected("attachment.id"));
    }
    Ok(())
}

pub fn attachment_url(connection: &TrackerConnection, id: &str) -> Result<String> {
    validate_attachment_id(id)?;
    if connection.source != shared_types::TrackerSource::Jira {
        return Err(wire::invalid("Jira connection required"));
    }
    Ok(ValidatedTrackerConnection::new(connection)?
        .endpoint(&format!("{ATTACHMENT_CONTENT_PATH}{id}"))?
        .to_string())
}

struct ThumbnailBudget {
    requests: usize,
    bytes: usize,
}

fn display_field(value: &Value) -> Option<String> {
    let option = |item: &Value| {
        let option =
            if item.is_object() { item.get("name").or_else(|| item.get("value"))? } else { item };
        match option {
            Value::String(raw) => Some(
                raw.chars()
                    .take(MAX_FIELD_CHARS)
                    .filter(|c| !c.is_control())
                    .collect::<String>()
                    .trim()
                    .to_owned(),
            ),
            Value::Number(_) | Value::Bool(_) => Some(option.to_string()),
            _ => None,
        }
    };
    let values = value.as_array().map_or_else(|| std::slice::from_ref(value), Vec::as_slice);
    let text = values
        .iter()
        .take(MAX_FIELD_OPTIONS)
        .filter_map(option)
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    (!text.is_empty()).then(|| text.chars().take(MAX_FIELD_CHARS).collect())
}

fn triage_metadata(row: &Value, page: &Value) -> Result<JiraDetails> {
    let fields = wire::object(row, "fields")?;
    let names = wire::optional_object(row, "names")?.or(wire::optional_object(page, "names")?);
    let custom = |label: &str| {
        names.and_then(Value::as_object)?.iter().find_map(|(id, name)| {
            if id.starts_with("customfield_") && name.as_str()?.trim().eq_ignore_ascii_case(label) {
                fields.get(id).and_then(display_field)
            } else {
                None
            }
        })
    };
    let story_points = custom("Story Points").or_else(|| custom("Story point estimate"));
    let mut more_fields = Vec::new();
    let mut add = |kind: JiraFieldKind, value: Option<String>| {
        if let Some(value) = value {
            more_fields.push((kind, value.chars().take(MAX_FIELD_CHARS).collect()));
        }
    };
    if let Some(parent) = wire::optional_object(fields, "parent")? {
        let key = wire::text(parent, "key")?;
        validate_issue_id(&key)?;
        let summary = parent.pointer("/fields/summary").and_then(display_field);
        add(
            JiraFieldKind::Parent,
            Some(match summary {
                Some(summary) => format!("{key} · {summary}"),
                None => key,
            }),
        );
    }
    add(JiraFieldKind::Components, fields.get("components").and_then(display_field));
    add(JiraFieldKind::FixVersions, fields.get("fixVersions").and_then(display_field));
    add(JiraFieldKind::Sprint, custom(SPRINT_FIELD_NAME));
    let duration = |text: &str, seconds: &str| {
        fields.get("timetracking").and_then(|time| time.get(text)).and_then(display_field).or_else(
            || fields.get(seconds).and_then(Value::as_u64).map(|seconds| format!("{seconds}s")),
        )
    };
    add(JiraFieldKind::OriginalEstimate, duration("originalEstimate", "timeoriginalestimate"));
    let spent = duration("timeSpent", "timespent");
    let remaining = duration("remainingEstimate", "timeestimate");
    add(
        JiraFieldKind::TimeTracking,
        match (spent, remaining) {
            (Some(spent), Some(remaining)) => {
                Some(format!("{spent} logged · {remaining} remaining"))
            }
            (Some(spent), None) => Some(format!("{spent} logged")),
            (None, Some(remaining)) => Some(format!("{remaining} remaining")),
            (None, None) => None,
        },
    );
    Ok(JiraDetails {
        rendering_version: JiraDetails::CURRENT_RENDERING,
        story_points,
        more_fields,
        attachments: Vec::new(),
    })
}

fn list_item(line: &str) -> Option<(&'static str, &str)> {
    let line = line.trim_start();
    if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some(("bulletList", item));
    }
    let (number, item) = line.split_once(". ")?;
    (!number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(("orderedList", item))
}

fn inline_text(lines: &[&str]) -> Vec<Value> {
    let mut content = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            content.push(json!({"type": "hardBreak"}));
        }
        if !line.is_empty() {
            content.push(json!({"type": "text", "text": line}));
        }
    }
    content
}

pub fn adf_text(text: &str) -> Value {
    let mut blocks = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(language) = line.trim_start().strip_prefix("```") {
            let code: Vec<&str> = lines.by_ref().take_while(|line| line.trim() != "```").collect();
            let code = code.join("\n");
            let mut block = json!({"type": "codeBlock", "attrs": {"language": language.trim()}});
            if !code.is_empty() {
                block["content"] = json!([{"type": "text", "text": code}]);
            }
            blocks.push(block);
        } else if let Some((kind, first)) = list_item(line) {
            let mut items = vec![first];
            while let Some((_, item)) =
                lines.peek().copied().and_then(list_item).filter(|(next, _)| *next == kind)
            {
                items.push(item);
                lines.next();
            }
            let items: Vec<Value> = items
                .into_iter()
                .map(|item| {
                    let paragraph = json!({"type": "paragraph", "content": inline_text(&[item])});
                    json!({"type": "listItem", "content": [paragraph]})
                })
                .collect();
            blocks.push(json!({"type": kind, "content": items}));
        } else if !line.trim().is_empty() {
            let mut paragraph = vec![line];
            while let Some(line) = lines.next_if(|line| {
                !line.trim().is_empty()
                    && !line.trim_start().starts_with("```")
                    && list_item(line).is_none()
            }) {
                paragraph.push(line);
            }
            blocks.push(json!({"type": "paragraph", "content": inline_text(&paragraph)}));
        }
    }
    json!({"type": "doc", "version": 1, "content": blocks})
}

const ADF_BUDGET_BYTES: usize = wire::MAX_PROSE_BYTES - 1024;
const ADF_SHORTENED_NOTE: &str = "\n\n_Shortened by GitVane._";

fn code_language(node: &Value) -> &str {
    let Some(language) = node.pointer("/attrs/language").and_then(Value::as_str) else {
        return "";
    };
    match language.trim().to_ascii_lowercase().as_str() {
        "javascript" | "js" => "javascript",
        "typescript" | "ts" => "typescript",
        "python" | "py" => "python",
        "json" | "jsonc" => "json",
        "yaml" | "yml" => "yaml",
        "bash" | "shell" | "shellscript" | "sh" | "zsh" => "bash",
        "c++" | "cpp" => "cpp",
        "rust" | "rs" => "rust",
        "markdown" | "md" => "markdown",
        "c" | "go" | "toml" | "css" | "html" | "tsx" => language.trim(),
        _ => "",
    }
}

fn render_code(
    node: &Value,
    marker: Option<&str>,
    output: &mut String,
    cut: &mut bool,
) -> Result<()> {
    const MIN_FENCE: usize = 3;
    let mut code = String::new();
    if node.get("content").is_some() {
        for child in wire::list(node, "content")? {
            match child.get("type").and_then(Value::as_str) {
                Some("text") => code.push_str(
                    child
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| wire::rejected("ADF.text"))?,
                ),
                Some("hardBreak") => code.push('\n'),
                _ => return Err(wire::rejected("ADF.codeBlock")),
            }
            if code.len() > ADF_BUDGET_BYTES {
                *cut = true;
                break;
            }
        }
    }
    let longest =
        code.split(|c| c != '`').map(str::len).max().map_or(MIN_FENCE, |n| MIN_FENCE.max(n + 1));
    let fence = "`".repeat(longest);
    let indent = " ".repeat(marker.map_or(0, str::len));
    if !marker.is_some_and(|prefix| output.ends_with(prefix)) {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&indent);
    }
    output.push_str(&fence);
    output.push_str(code_language(node));
    output.push('\n');
    for line in code.lines() {
        output.push_str(&indent);
        output.push_str(line);
        output.push('\n');
        if output.len() > ADF_BUDGET_BYTES {
            *cut = true;
            break;
        }
    }
    output.push_str(&indent);
    output.push_str(&fence);
    output.push('\n');
    Ok(())
}

fn linked(label: &str, href: Option<&str>) -> Option<String> {
    let url = reqwest::Url::parse(href?).ok().filter(|url| url.scheme() == "https")?;
    let target = url.as_str().replace('(', "%28").replace(')', "%29");
    Some(format!("[{label}]({target})"))
}

fn inline_node(node: &Value, kind: &str) -> Option<String> {
    let attribute = |name: &str| node.get("attrs")?.get(name)?.as_str();
    match kind {
        "mention" | "status" => attribute("text").map(str::to_owned),
        "emoji" => attribute("text").or_else(|| attribute("shortName")).map(str::to_owned),
        "date" => attribute("timestamp")
            .and_then(|millis| millis.parse::<i64>().ok())
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|date| date.format("%Y-%m-%d").to_string()),
        _ => None,
    }
}

pub fn adf_to_markdown(value: &Value) -> Result<String> {
    let (mut text, cut) = adf_document(value)?;
    if cut {
        text.push_str(ADF_SHORTENED_NOTE);
    }
    Ok(text)
}

fn adf_document(value: &Value) -> Result<(String, bool)> {
    fn escape_markdown(text: &str) -> String {
        let mut escaped = String::with_capacity(text.len());
        for character in text.chars() {
            if character.is_ascii_punctuation() {
                escaped.push('\\');
            }
            escaped.push(character);
        }
        escaped
    }

    fn render(
        node: &Value,
        depth: usize,
        marker: Option<&str>,
        output: &mut String,
        cut: &mut bool,
    ) -> Result<()> {
        if depth > wire::MAX_PATH_SEGMENTS {
            return Err(wire::rejected("ADF"));
        }
        if output.len() > ADF_BUDGET_BYTES {
            *cut = true;
            return Ok(());
        }
        let kind = node.get("type").and_then(Value::as_str);
        match kind {
            Some("codeBlock") => return render_code(node, marker, output, cut),
            Some("tableRow") => {
                let cells = wire::list(node, "content")?;
                let mut row = String::from("|");
                for cell in cells {
                    let mut text = String::new();
                    render(cell, depth + 1, None, &mut text, cut)?;
                    row.push_str(&format!(" {} |", text.trim().replace('\n', " ")));
                }
                let header = cells
                    .iter()
                    .any(|cell| cell.get("type").and_then(Value::as_str) == Some("tableHeader"));
                if header {
                    row.push_str("\n|");
                    row.push_str(&" --- |".repeat(cells.len()));
                }
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
                output.push_str(&row);
                output.push('\n');
                return Ok(());
            }
            Some("taskItem" | "decisionItem") => {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
                let done = node.pointer("/attrs/state").and_then(Value::as_str) == Some("DONE");
                output.push_str(match (kind, done) {
                    (Some("taskItem"), true) => "- [x] ",
                    (Some("taskItem"), false) => "- [ ] ",
                    _ => "- ",
                });
            }
            Some("rule") => output.push_str("\n---\n"),
            Some("inlineCard" | "blockCard" | "embedCard") => {
                let href = node.pointer("/attrs/url").and_then(Value::as_str);
                if let Some(link) = href.and_then(|url| linked(&escape_markdown(url), href)) {
                    output.push_str(&link);
                }
            }
            Some(other) => {
                if let Some(text) = inline_node(node, other) {
                    output.push_str(&escape_markdown(&text));
                }
            }
            None => {}
        }
        if let Some(text) = node.get("text") {
            let text = text.as_str().ok_or_else(|| wire::rejected("ADF.text"))?;
            let marks = match node.get("marks") {
                None => &[][..],
                Some(Value::Array(marks)) => marks.as_slice(),
                Some(_) => return Err(wire::rejected("ADF.marks")),
            };
            let mut rendered = escape_markdown(text);
            for mark in marks {
                rendered = match mark.get("type").and_then(Value::as_str) {
                    Some("strong") => format!("**{rendered}**"),
                    Some("em") => format!("*{rendered}*"),
                    Some("code") if !text.contains('`') => format!("`{text}`"),
                    Some("code") => rendered,
                    Some("link") => {
                        match mark
                            .pointer("/attrs/href")
                            .and_then(Value::as_str)
                            .map(reqwest::Url::parse)
                        {
                            Some(Ok(url)) if url.scheme() == "https" => {
                                let safe_url = url.as_str().replace('(', "%28").replace(')', "%29");
                                format!("[{rendered}]({safe_url})")
                            }
                            Some(Ok(_)) => rendered,
                            Some(Err(_)) | None => {
                                tracing::debug!("Rendering malformed Jira link as text");
                                rendered
                            }
                        }
                    }
                    _ => rendered,
                };
            }
            output.push_str(&rendered);
        }
        match kind {
            Some("media" | "mediaInline") => {
                match node.get("attrs").and_then(|attrs| attrs.get("alt")).and_then(Value::as_str) {
                    Some(alt) if !alt.trim().is_empty() => output.push_str(&escape_markdown(alt)),
                    _ => output.push_str(MEDIA_PLACEHOLDER),
                }
            }
            Some("hardBreak") => output.push('\n'),
            Some("paragraph" | "heading") => {
                if !output.is_empty()
                    && !output.ends_with('\n')
                    && !marker.is_some_and(|marker| output.ends_with(marker))
                {
                    output.push('\n');
                }
            }
            Some("listItem") => {
                output.push_str(marker.ok_or_else(|| wire::rejected("ADF.listItem"))?)
            }
            _ => {}
        }
        if let Some(content) = node.get("content") {
            let content = content.as_array().ok_or_else(|| wire::rejected("ADF.content"))?;
            *cut |= content.len() > wire::MAX_LIST_ITEMS;
            let list_type = node.get("type").and_then(Value::as_str);
            let first_number = if list_type == Some("orderedList") {
                match node.get("attrs") {
                    None => ADF_DEFAULT_ORDER,
                    Some(attrs) => {
                        let order = wire::count(attrs, "order")?;
                        if order == 0 {
                            return Err(wire::rejected("ADF.attrs.order"));
                        }
                        order
                    }
                }
            } else {
                ADF_DEFAULT_ORDER
            };
            let list_indent = " ".repeat(marker.map_or(0, str::len));
            for (index, child) in content.iter().take(wire::MAX_LIST_ITEMS).enumerate() {
                if list_type == Some("orderedList") {
                    let number = first_number
                        .checked_add(index as u64)
                        .ok_or_else(|| wire::rejected("ADF.attrs.order"))?;
                    let item_marker = format!("{list_indent}{number}. ");
                    render(child, depth + 1, Some(&item_marker), output, cut)?;
                } else if list_type == Some("bulletList") {
                    let item_marker = format!("{list_indent}{ADF_BULLET_MARKER}");
                    render(child, depth + 1, Some(&item_marker), output, cut)?;
                } else {
                    render(child, depth + 1, marker, output, cut)?;
                }
            }
        }
        if matches!(
            node.get("type").and_then(Value::as_str),
            Some("paragraph" | "heading" | "listItem" | "taskItem" | "decisionItem")
        ) && !output.ends_with('\n')
        {
            output.push('\n');
        }
        Ok(())
    }
    if value.get("type").and_then(Value::as_str) != Some("doc") {
        return Err(wire::rejected("ADF.type"));
    }
    let mut output = String::new();
    let mut cut = false;
    render(value, 0, None, &mut output, &mut cut)?;
    if output.len() > ADF_BUDGET_BYTES {
        let end = (0..=ADF_BUDGET_BYTES).rev().find(|end| output.is_char_boundary(*end));
        output.truncate(end.ok_or_else(|| wire::rejected("ADF"))?);
        cut = true;
    }
    if output.trim().is_empty() {
        return Ok((EMPTY_ADF_DOCUMENT.to_owned(), cut));
    }
    Ok((wire::prose_str(output.trim(), "ADF")?, cut))
}

pub fn parse_search_results(
    connection: &TrackerConnection,
    value: &Value,
    top: u32,
) -> Result<Vec<TrackerIssuePreview>> {
    let rows = wire::list(value, "issues")?;
    if rows.len() > top as usize {
        return Err(wire::rejected("issues"));
    }
    rows.iter()
        .map(|row| {
            let key = wire::text(row, "key")?;
            parse_issue_preview(connection, &key, row)
        })
        .collect()
}

pub fn parse_issue_preview(
    connection: &TrackerConnection,
    requested: &str,
    value: &Value,
) -> Result<TrackerIssuePreview> {
    validate_issue_id(requested)?;
    let key = wire::text(value, "key")?;
    if key != requested {
        return Err(wire::rejected("key"));
    }
    let page = format!("{}/browse/{key}", connection.base_url.trim_end_matches('/'));
    let adf_with_link = |value: &Value| -> Result<String> {
        let (mut text, cut) = adf_document(value)?;
        if cut {
            text.push_str(ADF_SHORTENED_NOTE);
            text.extend(linked("Open in Jira", Some(&page)).map(|link| format!(" {link}")));
        }
        Ok(text)
    };
    let fields = wire::object(value, "fields")?;
    let project = wire::object(fields, "project")?;
    let project_key = wire::text(project, "key")?;
    validate_prefix(&project_key)?;
    if !key.starts_with(&format!("{project_key}-")) {
        return Err(wire::rejected("project.key"));
    }
    let status = wire::object(fields, "status")?;
    let status_name = wire::text(status, "name")?;
    let category =
        status.get("statusCategory").and_then(|value| value.get("key")).and_then(Value::as_str);
    let state_category = match category {
        Some("done") => TrackerStateCategory::Closed,
        Some("indeterminate") => TrackerStateCategory::InProgress,
        Some("new") => TrackerStateCategory::Open,
        _ => return Err(wire::rejected("status.statusCategory.key")),
    };
    let description = match fields.get("description") {
        None | Some(Value::Null) => None,
        Some(value) => Some(adf_with_link(value)?),
    };
    let comment_total = match fields.get("comment") {
        None | Some(Value::Null) => None,
        Some(comment) => Some(wire::count(comment, "total")?),
    };
    let mut comments_partial = comment_total.is_some_and(|total| total > COMMENT_TOTAL_CAP as u64);
    let comments = match fields.get("comment").and_then(|value| value.get("comments")) {
        Some(Value::Array(rows)) => {
            comments_partial |= rows.len() > COMMENT_TOTAL_CAP;
            Some(
                rows.iter()
                    .take(COMMENT_TOTAL_CAP)
                    .map(|row| {
                        let body = adf_with_link(wire::present(row, "body")?)?;
                        let author = match row.get("author") {
                            None | Some(Value::Null) => None,
                            Some(value @ Value::Object(_)) => {
                                wire::optional_text(value, "displayName")?
                            }
                            Some(_) => return Err(wire::rejected("comment.author")),
                        };
                        let created_at_millis =
                            jira_timestamp(wire::text(row, "created")?.as_str())?;
                        Ok(IssueComment { body, author, created_at_millis })
                    })
                    .collect::<Result<Vec<_>>>()?,
            )
        }
        Some(_) => return Err(wire::rejected("comment.comments")),
        None => None,
    };
    let comments = match (comment_total, comments) {
        (Some(total), Some(rows))
            if total != rows.len() as u64
                && !(total > COMMENT_TOTAL_CAP as u64 && rows.len() == COMMENT_TOTAL_CAP) =>
        {
            comments_partial = true;
            None
        }
        (_, rows) => rows,
    };
    let mut partial = comments_partial;
    let labels = match fields.get("labels") {
        Some(Value::Array(rows)) => {
            partial |= rows.len() > wire::MAX_LIST_ITEMS;
            rows.iter()
                .take(wire::MAX_LIST_ITEMS)
                .map(|row| {
                    row.as_str()
                        .ok_or_else(|| wire::rejected("labels"))
                        .and_then(|label| wire::bounded_text(label, "labels"))
                })
                .collect::<Result<Vec<_>>>()?
        }
        None | Some(Value::Null) => Vec::new(),
        Some(_) => return Err(wire::rejected("labels")),
    };
    let assignees = match fields.get("assignee") {
        Some(value @ Value::Object(_)) => vec![TrackerAssignee {
            login: wire::text(value, "accountId")?,
            name: wire::optional_text(value, "displayName")?,
            avatar: None,
        }],
        None | Some(Value::Null) => Vec::new(),
        Some(_) => return Err(wire::rejected("assignee")),
    };
    let priority = optional_tracker_field(fields, "priority")?;
    let issue_type = optional_tracker_field(fields, "issuetype")?;
    let reporter = match fields.get("reporter") {
        None | Some(Value::Null) => None,
        Some(value) => Some(TrackerAssignee {
            login: wire::text(value, "accountId")?,
            name: wire::optional_text(value, "displayName")?,
            avatar: None,
        }),
    };
    ValidatedTrackerConnection::new(connection)?;
    let (base_links, links_partial) = jira_linked_issues(fields)?;
    partial |= links_partial;
    let (subtasks, subtask_progress, subtasks_partial) = jira_subtasks(fields)?;
    partial |= subtasks_partial;
    let mut linked_issues = base_links;
    linked_issues.extend(subtasks);
    Ok(TrackerIssuePreview {
        connection_id: connection.connection_id.clone(),
        issue_id: key,
        summary: wire::text(fields, "summary")?,
        project: TrackerProject {
            key: project_key,
            name: wire::text(project, "name")?,
            icon: None,
        },
        issue_type,
        state: Some(TrackerField { name: status_name, color: None }),
        state_category,
        priority,
        assignees,
        labels,
        due_date_millis: jira_due_date(fields)?,
        resolved_at_millis: optional_timestamp(fields, "resolutiondate")?,
        description_excerpt: description
            .as_ref()
            .map(|text| text.chars().take(wire::MAX_TEXT_BYTES / 2).collect()),
        reporter,
        created_at_millis: optional_timestamp(fields, "created")?,
        updated_at_millis: optional_timestamp(fields, "updated")?,
        linked_issues,
        subtask_progress,
        estimate_minutes: None,
        spent_minutes: None,
        comment_count: comment_total.or_else(|| comments.as_ref().map(|rows| rows.len() as u64)),
        latest_comment: None,
        details: Some(IssueDetails {
            jira: None,
            description,
            comments,
            linked_issues: None,
            linked_pull_requests: None,
            partial,
        }),
    })
}

fn failure(detail: &str) -> Error {
    Error::Provider { provider: PROVIDER.to_owned(), detail: detail.to_owned() }
}

fn preview_error_outcome(
    error: &Error,
    connection_id: String,
    issue_id: &str,
) -> Result<TrackerIssueOutcome> {
    if matches!(error, Error::Authentication { .. } | Error::MissingCredential { .. }) {
        return Ok(TrackerIssueOutcome::SignInRequired {
            connection_id,
            issue_id: issue_id.to_owned(),
        });
    }
    if let Some(seconds) = tracker::rate_limit_seconds(error)? {
        return Ok(TrackerIssueOutcome::Unavailable {
            connection_id,
            issue_id: issue_id.to_owned(),
            reason: TrackerUnavailableReason::RateLimited { retry_after_seconds: seconds },
        });
    }
    let reason = match error {
        Error::Validation { .. } | Error::ProviderResponseField { .. } => {
            TrackerUnavailableReason::InvalidResponse
        }
        Error::ProviderPermissionDenied { .. } => TrackerUnavailableReason::PermissionDenied,
        _ => TrackerUnavailableReason::Network,
    };
    Ok(TrackerIssueOutcome::Unavailable { connection_id, issue_id: issue_id.to_owned(), reason })
}

fn jira_due_date(fields: &Value) -> Result<Option<i64>> {
    match fields.get("duedate") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(date)) => {
            if date.len() != JIRA_DATE_BYTES {
                return Err(wire::rejected("duedate"));
            }
            let timestamp = format!("{date}T00:00:00Z");
            jira_timestamp(&timestamp).map(Some).map_err(|_| wire::rejected("duedate"))
        }
        Some(_) => Err(wire::rejected("duedate")),
    }
}

fn jira_linked_issues(fields: &Value) -> Result<(Vec<TrackerLinkedIssue>, bool)> {
    let rows = match fields.get("issuelinks") {
        None | Some(Value::Null) => return Ok((Vec::new(), false)),
        Some(Value::Array(rows)) => rows,
        Some(_) => return Err(wire::rejected("issuelinks")),
    };
    let links = rows
        .iter()
        .take(JIRA_RELATION_LIMIT)
        .map(|row| {
            let link_type = wire::object(row, "type")?;
            let (linked, direction) = match (row.get("outwardIssue"), row.get("inwardIssue")) {
                (Some(linked), None) => (linked, "outward"),
                (None, Some(linked)) => (linked, "inward"),
                _ => return Err(wire::rejected("issuelinks.issue")),
            };
            let issue_id = wire::text(linked, "key")?;
            validate_issue_id(&issue_id)?;
            let linked_fields = wire::object(linked, "fields")?;
            let state = optional_tracker_field(linked_fields, "status")?;
            Ok(TrackerLinkedIssue {
                issue_id,
                summary: wire::text(linked_fields, "summary")?,
                link_type: wire::text(link_type, direction)?,
                state,
                resolved_at_millis: optional_timestamp(linked_fields, "resolutiondate")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((links, rows.len() > JIRA_RELATION_LIMIT))
}

fn jira_subtasks(
    fields: &Value,
) -> Result<(Vec<TrackerLinkedIssue>, Option<TrackerSubtaskProgress>, bool)> {
    let rows = match fields.get("subtasks") {
        None | Some(Value::Null) => return Ok((Vec::new(), None, false)),
        Some(Value::Array(rows)) => rows,
        Some(_) => return Err(wire::rejected("subtasks")),
    };
    if rows.is_empty() {
        return Ok((Vec::new(), None, false));
    }
    if rows.len() > JIRA_RELATION_LIMIT {
        return Ok((Vec::new(), None, true));
    }
    let mut resolved = 0;
    let mut linked = Vec::with_capacity(rows.len());
    for row in rows {
        let issue_id = wire::text(row, "key")?;
        validate_issue_id(&issue_id)?;
        let subtask_fields = wire::object(row, "fields")?;
        let status = wire::object(subtask_fields, "status")?;
        let category = wire::object(status, "statusCategory")?;
        let done = match wire::text(category, "key")?.as_str() {
            "done" => true,
            "new" | "indeterminate" => false,
            _ => return Err(wire::rejected("subtasks.status.statusCategory.key")),
        };
        resolved += u32::from(done);
        linked.push(TrackerLinkedIssue {
            issue_id,
            summary: wire::text(subtask_fields, "summary")?,
            link_type: TrackerLinkType::ParentFor.command().to_owned(),
            state: optional_tracker_field(subtask_fields, "status")?,
            resolved_at_millis: None,
        });
    }
    let progress = Some(TrackerSubtaskProgress { resolved, total: rows.len() as u32 });
    Ok((linked, progress, false))
}

fn optional_timestamp(fields: &Value, name: &str) -> Result<Option<i64>> {
    match fields.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => jira_timestamp(raw).map(Some),
        Some(_) => Err(wire::rejected(name)),
    }
}

fn optional_tracker_field(fields: &Value, name: &str) -> Result<Option<TrackerField>> {
    match fields.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => Ok(Some(TrackerField { name: wire::text(value, "name")?, color: None })),
    }
}

fn jira_timestamp(raw: &str) -> Result<i64> {
    let invalid = || wire::rejected("Jira timestamp");
    let tail = raw.get(JIRA_TIMESTAMP_PREFIX_BYTES..).ok_or_else(invalid)?;
    let zone_position = tail.find(['+', '-']);
    let fraction_end = zone_position
        .map(|position| JIRA_TIMESTAMP_PREFIX_BYTES + position)
        .or_else(|| raw.strip_suffix('Z').map(str::len))
        .ok_or_else(invalid)?;
    let fraction = raw.get(JIRA_TIMESTAMP_PREFIX_BYTES..fraction_end).ok_or_else(invalid)?;
    let millis = if fraction.is_empty() {
        0
    } else {
        let digits = fraction.strip_prefix('.').ok_or_else(invalid)?;
        if digits.len() != JIRA_FRACTION_DIGITS || !digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(invalid());
        }
        digits.parse::<i64>().map_err(|_| invalid())?
    };
    let normalized = match zone_position {
        None => raw.to_owned(),
        Some(position) => {
            let position = JIRA_TIMESTAMP_PREFIX_BYTES + position;
            let zone = raw.get(position + 1..).ok_or_else(invalid)?;
            if zone.len() == JIRA_OFFSET_DIGITS && zone.bytes().all(|byte| byte.is_ascii_digit()) {
                format!(
                    "{}:{}",
                    raw.get(..position + 3).ok_or_else(invalid)?,
                    raw.get(position + 3..).ok_or_else(invalid)?
                )
            } else {
                raw.to_owned()
            }
        }
    };
    let seconds = Timestamp::parse(&normalized, "Jira timestamp")?.epoch_seconds();
    seconds
        .checked_mul(MILLIS_PER_SECOND)
        .and_then(|base| base.checked_add(millis))
        .ok_or_else(invalid)
}
