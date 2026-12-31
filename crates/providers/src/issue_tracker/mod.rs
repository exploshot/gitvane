mod assets;
mod cache;
mod config;
pub(crate) mod credentials;
mod parser;
mod writes;

const REQUEST_CAPACITY_UNAVAILABLE: &str = "issue tracker request capacity unavailable";

pub(crate) use assets::normalize as normalize_tracker_image;
pub use assets::{TrackerAssets, attachment_image_url};

pub use cache::{
    PREVIEW_BATCH_CAPACITY, PREVIEW_CACHE_CAPACITY, PREVIEW_CACHE_TTL, PREVIEW_CONNECTION_CAPACITY,
    PREVIEW_PENDING_CAPACITY, PreviewBatchFetch, PreviewCache, PreviewClock, PreviewFetch,
    PreviewFetcher, PreviewGeneration, PreviewResult,
};

pub use config::{
    MAX_PROJECT_KEY_BYTES, ValidatedTrackerConnection, validate_issue_id, validate_prefix,
};
pub(crate) use parser::is_on_hold;
pub use parser::parse_issue_preview;
pub use writes::{
    MAX_COMMENT_BYTES, MAX_WRITE_DESCRIPTION_BYTES, STATE_NOT_ADMITTED, WRITE_REJECTED,
    creation_body, parse_state_options, required_field_prompt, validate_comment,
};

use crate::contract::auth::ApiToken;
use crate::issue_retry_after;
use crate::transport::bounded::read_capped;
use crate::wire;
use reqwest::{Client, Response, StatusCode, header::AUTHORIZATION, redirect::Policy};
use serde_json::Value;
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::{
    TrackerConnection, TrackerIssueListFailure, TrackerIssueOutcome, TrackerIssuePreview,
    TrackerProject, TrackerUnavailableReason,
};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

const PROVIDER: &str = "YouTrack issue tracker";
const MAX_RESPONSE_BYTES: usize = 262_144;
const PROJECT_FIELDS: &str = "shortName,name";
const PROJECT_PAGE_SIZE: usize = 1_000;
const PROJECT_TOTAL_CAP: usize = 10_000;
const TIMEOUT_SECONDS: u64 = 15;
const MAX_TRUST_ROOT_BYTES: usize = 1024 * 1024;
const CONCURRENT_REQUEST_LIMIT: usize = 3;
const ISSUE_LIST_FIELDS: &str = "idReadable,summary,updated,resolved,project(shortName,name,iconUrl),tags(name),customFields(name,projectCustomField(defaultValues(id)),value(id,isResolved,name,login,fullName,avatarUrl,color(background),minutes))";
const ISSUE_PREVIEW_FIELDS: &str = "idReadable,summary,description,created,updated,resolved,reporter(login,fullName),project(shortName,name,iconUrl),tags(name),customFields(name,projectCustomField(defaultValues(id)),value(id,isResolved,name,login,fullName,avatarUrl,color(background),minutes)),links(direction,linkType(sourceToTarget,targetToSource,directed),issues(idReadable,summary,resolved,customFields(name,value(name,color(background))))),subtasks(issues(idReadable,resolved)),commentsCount,comments(text,created,author(login,fullName))";
const ISSUE_COMMENT_FIELDS: &str = "text,created,author(login,fullName)";
const ISSUE_COMMENT_PAGE_SIZE: usize = 42;
pub const ISSUE_PAGE_SIZE: usize = 20;
pub const ISSUE_MAX_OFFSET: u32 = 1_000;
static REQUEST_LIMIT: Semaphore = Semaphore::const_new(CONCURRENT_REQUEST_LIMIT);

pub struct TrackerClient {
    connection: ValidatedTrackerConnection,
    token: ApiToken,
    client: Client,
    assets: Arc<TrackerAssets>,
    asset_generation: assets::AssetGeneration,
}

pub struct TrackerTrustRoots {
    certificates: Vec<reqwest::Certificate>,
}

pub trait TrackerCredentialStore: Send + Sync {
    fn mutation_revision(&self, _: &ValidatedTrackerConnection) -> Result<Option<u64>> {
        Ok(Some(crate::credential_store::INITIAL_CREDENTIAL_MUTATION_REVISION))
    }
    fn load(&self, connection: &ValidatedTrackerConnection) -> Result<Option<ApiToken>>;
    fn save(&self, connection: &ValidatedTrackerConnection, token: &ApiToken) -> Result<()>;
    fn disconnect(&self, connection: &ValidatedTrackerConnection) -> Result<()>;
    fn save_guarded(
        &self,
        connection: &ValidatedTrackerConnection,
        token: &ApiToken,
        _guard: crate::credential_store::CredentialMutationGuard,
    ) -> Result<()> {
        self.save(connection, token)
    }
    fn disconnect_guarded(
        &self,
        connection: &ValidatedTrackerConnection,
        _guard: crate::credential_store::CredentialMutationGuard,
    ) -> Result<()> {
        self.disconnect(connection)
    }
}

pub fn credential_fingerprint(token: &ApiToken) -> [u8; 32] {
    Sha256::digest(token.expose_bytes()).into()
}

pub struct OsTrackerCredentialStore;

impl TrackerCredentialStore for OsTrackerCredentialStore {
    fn mutation_revision(&self, connection: &ValidatedTrackerConnection) -> Result<Option<u64>> {
        credentials::mutation_revision(connection)
    }

    fn load(&self, connection: &ValidatedTrackerConnection) -> Result<Option<ApiToken>> {
        credentials::load(connection)
    }

    fn save(&self, connection: &ValidatedTrackerConnection, token: &ApiToken) -> Result<()> {
        credentials::save(connection, token)
    }

    fn disconnect(&self, connection: &ValidatedTrackerConnection) -> Result<()> {
        credentials::disconnect(connection)
    }

    fn save_guarded(
        &self,
        connection: &ValidatedTrackerConnection,
        token: &ApiToken,
        guard: crate::credential_store::CredentialMutationGuard,
    ) -> Result<()> {
        credentials::save_guarded(connection, token, guard)
    }

    fn disconnect_guarded(
        &self,
        connection: &ValidatedTrackerConnection,
        guard: crate::credential_store::CredentialMutationGuard,
    ) -> Result<()> {
        credentials::disconnect_guarded(connection, guard)
    }
}

pub trait TrackerHttpClient: Send + Sync {
    fn client(
        &self,
        connection: ValidatedTrackerConnection,
        token: ApiToken,
    ) -> Result<TrackerClient>;
}

pub struct SystemTrackerHttpClient;

impl TrackerHttpClient for SystemTrackerHttpClient {
    fn client(
        &self,
        connection: ValidatedTrackerConnection,
        token: ApiToken,
    ) -> Result<TrackerClient> {
        TrackerClient::new(connection, token)
    }
}

impl TrackerTrustRoots {
    pub fn from_pem(certificates: Vec<Vec<u8>>) -> Result<Self> {
        let total = certificates.iter().try_fold(0_usize, |total, pem| {
            total
                .checked_add(pem.len())
                .ok_or_else(|| failure("issue tracker trust roots too large"))
        })?;
        if total > MAX_TRUST_ROOT_BYTES {
            return Err(failure("issue tracker trust roots too large"));
        }
        let certificates = certificates
            .iter()
            .map(|pem| {
                reqwest::Certificate::from_pem(pem)
                    .map_err(|_| failure("invalid issue tracker trust root"))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { certificates })
    }
}

pub enum TrackerIssueFetch {
    Page { issues: Vec<TrackerIssuePreview>, has_more: bool },
    Failed(TrackerIssueListFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackerIssueQuery {
    Assigned,
    Open,
}

impl TrackerIssueQuery {
    pub fn search(self, project_key: &str) -> Result<String> {
        validate_prefix(project_key)?;
        Ok(match self {
            Self::Assigned => format!("in: {project_key} for: me #Unresolved"),
            Self::Open => format!("in: {project_key} #Unresolved"),
        })
    }
}

impl TrackerClient {
    pub async fn list_project_short_names(
        &self,
    ) -> Result<std::result::Result<HashSet<String>, TrackerIssueListFailure>> {
        let listed = self.list_projects().await?;
        Ok(listed.map(|projects| projects.into_iter().map(|project| project.key).collect()))
    }

    pub async fn list_projects(
        &self,
    ) -> Result<std::result::Result<Vec<TrackerProject>, TrackerIssueListFailure>> {
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url = self.connection.endpoint("api/admin/projects")?;
        let mut keys = HashSet::new();
        let mut projects = Vec::new();
        let mut offset = 0;
        loop {
            let page_size = PROJECT_PAGE_SIZE.min(PROJECT_TOTAL_CAP - offset + 1);
            let top = page_size.to_string();
            let skip = offset.to_string();
            let response = self
                .client
                .get(url.clone())
                .header(AUTHORIZATION, self.token.bearer_header_value()?)
                .query(&[
                    ("fields", PROJECT_FIELDS),
                    ("$top", top.as_str()),
                    ("$skip", skip.as_str()),
                ])
                .send()
                .await;
            let response = match response {
                Ok(response) => response,
                Err(_) => return Ok(Err(TrackerIssueListFailure::Network)),
            };
            if let Some(reason) = list_response_failure(&response) {
                return Ok(Err(reason));
            }
            let value = match read_body(response).await {
                Ok(value) => value,
                Err(TrackerUnavailableReason::Network) => {
                    return Ok(Err(TrackerIssueListFailure::Network));
                }
                Err(_) => return Ok(Err(TrackerIssueListFailure::InvalidResponse)),
            };
            let page = (|| {
                let rows = wire::root_list(&value, "projects")?;
                if rows.len() > page_size || offset + rows.len() > PROJECT_TOTAL_CAP {
                    return Err(wire::rejected("projects"));
                }
                for row in rows {
                    let key = wire::text(row, "shortName")?;
                    validate_prefix(&key)?;
                    if !keys.insert(key.clone()) {
                        return Err(wire::rejected("projects"));
                    }
                    let name = wire::text(row, "name")?;
                    projects.push(TrackerProject { key, name, icon: None });
                }
                Ok::<_, Error>(rows.len())
            })();
            let count = match page {
                Ok(count) => count,
                Err(_) => return Ok(Err(TrackerIssueListFailure::InvalidResponse)),
            };
            if count < page_size {
                return Ok(Ok(projects));
            }
            offset += count;
        }
    }

    pub async fn assigned_open_issues(
        &self,
        project_key: &str,
        offset: u32,
    ) -> Result<TrackerIssueFetch> {
        self.query_issues(project_key, offset, TrackerIssueQuery::Assigned).await
    }

    pub async fn open_issues(&self, project_key: &str, offset: u32) -> Result<TrackerIssueFetch> {
        self.query_issues(project_key, offset, TrackerIssueQuery::Open).await
    }

    async fn query_issues(
        &self,
        project_key: &str,
        offset: u32,
        scope: TrackerIssueQuery,
    ) -> Result<TrackerIssueFetch> {
        validate_prefix(project_key)?;
        if offset > ISSUE_MAX_OFFSET || !offset.is_multiple_of(ISSUE_PAGE_SIZE as u32) {
            return Err(wire::invalid("invalid issue tracker page offset"));
        }
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url = self.connection.endpoint("api/issues")?;
        let query = scope.search(project_key)?;
        let top = (ISSUE_PAGE_SIZE + 1).to_string();
        let skip = offset.to_string();
        let response = match self
            .client
            .get(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .query(&[
                ("fields", ISSUE_LIST_FIELDS),
                ("query", query.as_str()),
                ("$top", top.as_str()),
                ("$skip", skip.as_str()),
            ])
            .send()
            .await
        {
            Ok(response) => response,
            Err(_) => return Ok(TrackerIssueFetch::Failed(TrackerIssueListFailure::Network)),
        };
        if let Some(reason) = list_response_failure(&response) {
            return Ok(TrackerIssueFetch::Failed(reason));
        }
        let value = match read_body(response).await {
            Ok(value) => value,
            Err(reason) => {
                return Ok(TrackerIssueFetch::Failed(match reason {
                    TrackerUnavailableReason::Network => TrackerIssueListFailure::Network,
                    _ => TrackerIssueListFailure::InvalidResponse,
                }));
            }
        };
        let parsed = (|| {
            let rows = wire::root_list(&value, "issues")?;
            if rows.len() > ISSUE_PAGE_SIZE + 1 {
                return Err(wire::rejected("issues"));
            }
            let mut seen = std::collections::HashSet::new();
            let mut issues = Vec::new();
            for row in rows.iter().take(ISSUE_PAGE_SIZE) {
                let issue_id = wire::text(row, "idReadable")?;
                let issue = parser::parse_issue_preview(&self.connection, &issue_id, row)?;
                if issue.project.key != project_key
                    || issue.resolved_at_millis.is_some()
                    || !seen.insert(issue_id)
                {
                    return Err(wire::rejected("issues"));
                }
                issues.push(issue);
            }
            Ok::<_, Error>((issues, rows.len() > ISSUE_PAGE_SIZE))
        })();
        match parsed {
            Ok((issues, has_more)) => Ok(TrackerIssueFetch::Page { issues, has_more }),
            Err(error) => Ok(TrackerIssueFetch::Failed(issue_list_failure(&error))),
        }
    }
    pub fn new(connection: ValidatedTrackerConnection, token: ApiToken) -> Result<Self> {
        Self::with_trust_roots(connection, token, TrackerTrustRoots { certificates: Vec::new() })
    }

    pub fn with_trust_roots(
        connection: ValidatedTrackerConnection,
        token: ApiToken,
        roots: TrackerTrustRoots,
    ) -> Result<Self> {
        let client = transport_builder()
            .tls_certs_merge(roots.certificates)
            .build()
            .map_err(|_| failure("could not initialize issue tracker transport"))?;
        let assets = Arc::new(TrackerAssets::default());
        let asset_generation = assets.snapshot(&connection, &token)?;
        Ok(Self { connection, token, client, assets, asset_generation })
    }

    pub fn trusting(mut self, roots: TrackerTrustRoots) -> Result<Self> {
        if !roots.certificates.is_empty() {
            self.client = transport_builder()
                .tls_certs_merge(roots.certificates)
                .build()
                .map_err(|_| failure("could not initialize issue tracker transport"))?;
        }
        Ok(self)
    }

    pub fn from_keychain(connection: &TrackerConnection) -> Result<Option<Self>> {
        let connection = ValidatedTrackerConnection::new(connection)?;
        OsTrackerCredentialStore
            .load(&connection)?
            .map(|token| SystemTrackerHttpClient.client(connection, token))
            .transpose()
    }

    pub async fn issue_preview(&self, issue_id: &str) -> Result<TrackerIssueOutcome> {
        validate_issue_id(issue_id)?;
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url = self.connection.endpoint(&format!("api/issues/{issue_id}"))?;
        let header = self.token.bearer_header_value()?;
        let response = match self
            .client
            .get(url)
            .header(AUTHORIZATION, header)
            .query(&[("fields", ISSUE_PREVIEW_FIELDS)])
            .send()
            .await
        {
            Ok(response) => response,
            Err(_) => return Ok(self.unavailable(issue_id, TrackerUnavailableReason::Network)),
        };
        match response.status() {
            StatusCode::NOT_FOUND => {
                return Ok(TrackerIssueOutcome::NotFound {
                    connection_id: self.connection.connection().connection_id.clone(),
                    issue_id: issue_id.to_owned(),
                });
            }
            StatusCode::UNAUTHORIZED => {
                return Ok(TrackerIssueOutcome::SignInRequired {
                    connection_id: self.connection.connection().connection_id.clone(),
                    issue_id: issue_id.to_owned(),
                });
            }
            StatusCode::FORBIDDEN => {
                return Ok(self.unavailable(issue_id, TrackerUnavailableReason::PermissionDenied));
            }
            StatusCode::TOO_MANY_REQUESTS => {
                return Ok(self.unavailable(
                    issue_id,
                    TrackerUnavailableReason::RateLimited {
                        retry_after_seconds: issue_retry_after::cooldown(response.headers()),
                    },
                ));
            }
            StatusCode::OK => {}
            _ => {
                return Ok(
                    self.unavailable(issue_id, TrackerUnavailableReason::ConnectionUnavailable)
                );
            }
        }
        let mut value = match read_body(response).await {
            Ok(value) => value,
            Err(reason) => return Ok(self.unavailable(issue_id, reason)),
        };
        if let Err(reason) = self.complete_comments(issue_id, &mut value).await {
            return Ok(self.unavailable(issue_id, reason));
        }
        match parse_issue_preview(&self.connection, issue_id, &value) {
            Ok(mut issue) => {
                self.assets.attach(&self.connection, &self.asset_generation, &mut issue, &value)?;
                Ok(TrackerIssueOutcome::Found { issue: Box::new(issue) })
            }
            Err(error) => Ok(self.unavailable(issue_id, issue_unavailable_reason(&error))),
        }
    }

    pub async fn issue_previews(&self, issue_ids: &[String]) -> Result<Vec<TrackerIssuePreview>> {
        if issue_ids.is_empty() || issue_ids.len() > PREVIEW_BATCH_CAPACITY {
            return Err(failure("invalid issue preview batch size"));
        }
        for issue_id in issue_ids {
            validate_issue_id(issue_id)?;
        }
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url = self.connection.endpoint("api/issues")?;
        let query = format!("issue ID: {}", issue_ids.join(", "));
        let top = issue_ids.len().to_string();
        let response = self
            .client
            .get(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .query(&[
                ("fields", ISSUE_PREVIEW_FIELDS),
                ("query", query.as_str()),
                ("$top", top.as_str()),
            ])
            .send()
            .await
            .map_err(|_| failure("issue preview batch request failed"))?;
        if response.status() != StatusCode::OK {
            return Err(failure("issue preview batch request failed"));
        }
        let value = read_body(response)
            .await
            .map_err(|_| failure("issue preview batch response invalid"))?;
        let rows = wire::root_list(&value, "issues")?;
        if rows.len() > issue_ids.len() {
            return Err(failure("issue preview batch response exceeded request"));
        }
        rows.iter()
            .map(|row| {
                let issue_id = wire::text(row, "idReadable")?;
                let mut issue = parser::parse_issue_preview(&self.connection, &issue_id, row)?;
                self.assets.attach(&self.connection, &self.asset_generation, &mut issue, row)?;
                Ok(issue)
            })
            .collect()
    }

    async fn complete_comments(
        &self,
        issue_id: &str,
        value: &mut Value,
    ) -> std::result::Result<(), TrackerUnavailableReason> {
        let Some(count) = value.get("commentsCount").and_then(Value::as_u64) else {
            return Ok(());
        };
        if count > parser::MAX_COMMENTS as u64 {
            return Ok(());
        }
        let supplied = match value.get("comments") {
            Some(Value::Array(rows)) => rows.len(),
            _ => 0,
        };
        if supplied as u64 >= count {
            return Ok(());
        }
        let url = self
            .connection
            .endpoint(&format!("api/issues/{issue_id}/comments"))
            .map_err(|_| TrackerUnavailableReason::ConnectionUnavailable)?;
        let header = self
            .token
            .bearer_header_value()
            .map_err(|_| TrackerUnavailableReason::ConnectionUnavailable)?;
        let mut comments = Vec::new();
        while comments.len() < count as usize {
            let top = (count as usize - comments.len()).min(ISSUE_COMMENT_PAGE_SIZE).to_string();
            let skip = comments.len().to_string();
            let response = self
                .client
                .get(url.clone())
                .header(AUTHORIZATION, header.clone())
                .query(&[
                    ("fields", ISSUE_COMMENT_FIELDS),
                    ("$top", top.as_str()),
                    ("$skip", skip.as_str()),
                ])
                .send()
                .await
                .map_err(|_| TrackerUnavailableReason::Network)?;
            match response.status() {
                StatusCode::OK => {}
                StatusCode::TOO_MANY_REQUESTS => {
                    return Err(TrackerUnavailableReason::RateLimited {
                        retry_after_seconds: issue_retry_after::cooldown(response.headers()),
                    });
                }
                _ => return Err(TrackerUnavailableReason::ConnectionUnavailable),
            }
            let body = read_body(response).await?;
            let rows = wire::root_list(&body, "comments")
                .map_err(|_| TrackerUnavailableReason::InvalidResponse)?;
            if rows.is_empty() || comments.len() + rows.len() > parser::MAX_COMMENTS {
                return set_issue_comments(value, Value::Null);
            }
            comments.extend(rows.iter().cloned());
        }
        set_issue_comments(value, Value::Array(comments))
    }

    fn unavailable(&self, issue_id: &str, reason: TrackerUnavailableReason) -> TrackerIssueOutcome {
        TrackerIssueOutcome::Unavailable {
            connection_id: self.connection.connection().connection_id.clone(),
            issue_id: issue_id.to_owned(),
            reason,
        }
    }

    pub async fn verify_account(&self) -> Result<()> {
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url = self.connection.endpoint("api/users/me")?;
        let response = self
            .client
            .get(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .query(&[("fields", "login")])
            .send()
            .await
            .map_err(|_| failure("could not reach issue tracker"))?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::FORBIDDEN => {
                return Err(Error::ProviderPermissionDenied { provider: PROVIDER.to_owned() });
            }
            StatusCode::UNAUTHORIZED => {
                return Err(Error::Authentication {
                    host: self.connection.host()?,
                    username: None,
                });
            }
            _ => return Err(failure("could not verify issue tracker account")),
        }
        let value = read_body(response)
            .await
            .map_err(|_| failure("invalid issue tracker account response"))?;
        wire::text(&value, "login")?;
        Ok(())
    }
}

fn set_issue_comments(
    value: &mut Value,
    comments: Value,
) -> std::result::Result<(), TrackerUnavailableReason> {
    let issue = value.as_object_mut().ok_or(TrackerUnavailableReason::InvalidResponse)?;
    issue.insert("comments".to_owned(), comments);
    Ok(())
}

fn list_response_failure(response: &Response) -> Option<TrackerIssueListFailure> {
    match response.status() {
        StatusCode::OK => None,
        StatusCode::UNAUTHORIZED => Some(TrackerIssueListFailure::SignInRequired),
        StatusCode::FORBIDDEN => Some(TrackerIssueListFailure::PermissionDenied),
        StatusCode::TOO_MANY_REQUESTS => Some(TrackerIssueListFailure::RateLimited {
            retry_after_seconds: issue_retry_after::cooldown(response.headers()),
        }),
        _ => Some(TrackerIssueListFailure::ConnectionUnavailable),
    }
}

fn issue_list_failure(error: &Error) -> TrackerIssueListFailure {
    match error {
        Error::ProviderResponseField { field_path } => {
            TrackerIssueListFailure::InvalidResponseField { field_path: field_path.clone() }
        }
        _ => TrackerIssueListFailure::InvalidResponse,
    }
}

fn issue_unavailable_reason(error: &Error) -> TrackerUnavailableReason {
    match error {
        Error::ProviderResponseField { field_path } => {
            TrackerUnavailableReason::InvalidResponseField { field_path: field_path.clone() }
        }
        _ => TrackerUnavailableReason::InvalidResponse,
    }
}

async fn read_body(mut response: Response) -> std::result::Result<Value, TrackerUnavailableReason> {
    if response.content_length().is_some_and(|length| length > MAX_RESPONSE_BYTES as u64) {
        return Err(TrackerUnavailableReason::InvalidResponse);
    }
    let bytes = read_capped(
        &mut response,
        MAX_RESPONSE_BYTES,
        |_| TrackerUnavailableReason::Network,
        || TrackerUnavailableReason::InvalidResponse,
    )
    .await?;
    serde_json::from_slice(&bytes).map_err(|_| TrackerUnavailableReason::InvalidResponse)
}

fn failure(detail: &str) -> Error {
    Error::Provider { provider: PROVIDER.to_owned(), detail: detail.to_owned() }
}

fn transport_builder() -> reqwest::ClientBuilder {
    Client::builder().redirect(Policy::none()).timeout(Duration::from_secs(TIMEOUT_SECONDS))
}
