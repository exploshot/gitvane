use std::time::Duration;

use reqwest::{
    Certificate, Client, Response, StatusCode, Url, header::AUTHORIZATION, redirect::Policy,
};
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::IssuePreviewDto;
use tokio::sync::Semaphore;

use crate::contract::auth::ApiToken;
use crate::feedback::FEEDBACK_ORIGIN as YOUTRACK_ORIGIN;
use crate::issue_retry_after;
use crate::wire;

pub const YOUTRACK_MAX_QUERY_BYTES: usize = 512;
pub const YOUTRACK_MAX_SEARCH_RESULTS: u32 = 50;
pub const YOUTRACK_MAX_PROJECT_KEY_BYTES: usize = 16;
pub const YOUTRACK_MAX_ISSUE_NUMBER_BYTES: usize = 10;
const MAX_RESPONSE_BYTES: usize = 65_536;
const TIMEOUT_SECONDS: u64 = 15;
const CONCURRENT_REQUEST_LIMIT: usize = 3;
const PROVIDER: &str = "YouTrack issues";
const KEYCHAIN_SERVICE: &str = "com.gitvane.provider.youtrack-token.v1";
const KEYCHAIN_ACCOUNT: &str = "default";
const ISSUE_ID_FIELD: &str = "idReadable";
const STATE_FIELD_NAME: &str = "State";
const PRIORITY_FIELD_NAME: &str = "Priority";
const ASSIGNEE_FIELD_NAME: &str = "Assignee";
const ISSUE_FIELDS: &str = "idReadable,summary,resolved,customFields(name,value(name,login))";
const CONNECTION_FAILED: &str = "Could not reach YouTrack. Check your connection and try again.";
const ISSUE_NOT_FOUND: &str = "The requested issue was not found.";
const TOKEN_MISSING: &str = "No YouTrack token is connected.";
const TOKEN_STORE_UNAVAILABLE: &str = "OS credential store is unavailable";
const TOKEN_READ_FAILED: &str = "OS credential store could not read the YouTrack token";
const TOKEN_SAVE_FAILED: &str = "OS credential store could not save the YouTrack token";
const TOKEN_REMOVE_FAILED: &str = "OS credential store could not remove the YouTrack token";

static REQUEST_LIMIT: Semaphore = Semaphore::const_new(CONCURRENT_REQUEST_LIMIT);

fn failure(detail: &str) -> Error {
    Error::Provider { provider: PROVIDER.into(), detail: detail.into() }
}

pub trait YoutrackCredentialStore: Send + Sync {
    fn load(&self) -> Result<ApiToken>;
    fn save(&self, token: &ApiToken) -> Result<()>;
    fn disconnect(&self) -> Result<()>;
}

pub struct OsYoutrackCredentialStore;

impl OsYoutrackCredentialStore {
    fn entry() -> Result<keyring::Entry> {
        keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)
            .map_err(|_| failure(TOKEN_STORE_UNAVAILABLE))
    }
}

impl YoutrackCredentialStore for OsYoutrackCredentialStore {
    fn load(&self) -> Result<ApiToken> {
        let bytes = Self::entry()?.get_secret().map_err(|error| match error {
            keyring::Error::NoEntry => failure(TOKEN_MISSING),
            _ => failure(TOKEN_READ_FAILED),
        })?;
        ApiToken::from_secret(bytes)
    }

    fn save(&self, token: &ApiToken) -> Result<()> {
        Self::entry()?.set_secret(token.expose_bytes()).map_err(|_| failure(TOKEN_SAVE_FAILED))
    }

    fn disconnect(&self) -> Result<()> {
        match Self::entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(failure(TOKEN_REMOVE_FAILED)),
        }
    }
}

pub struct IssueClient {
    token: ApiToken,
    client: Client,
    origin: Url,
}

impl IssueClient {
    pub fn new(token: ApiToken) -> Result<Self> {
        let origin = Url::parse(YOUTRACK_ORIGIN).map_err(|_| failure(CONNECTION_FAILED))?;
        Self::with_origin(token, origin, None)
    }

    pub fn with_origin(
        token: ApiToken,
        origin: Url,
        certificate: Option<Certificate>,
    ) -> Result<Self> {
        let origin = normalized_origin(origin)?;
        let mut builder = Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(TIMEOUT_SECONDS));
        if let Some(certificate) = certificate {
            builder = builder.add_root_certificate(certificate);
        }
        let client = builder.build().map_err(|_| failure(CONNECTION_FAILED))?;
        Ok(Self { token, client, origin })
    }

    pub fn with_client(token: ApiToken, client: Client) -> Result<Self> {
        let origin = Url::parse(YOUTRACK_ORIGIN).map_err(|_| failure(CONNECTION_FAILED))?;
        Self::with_client_and_origin(token, client, origin)
    }

    pub fn with_client_and_origin(token: ApiToken, client: Client, origin: Url) -> Result<Self> {
        Ok(Self { token, client, origin: normalized_origin(origin)? })
    }

    pub async fn issue_preview(&self, issue_id: &str) -> Result<IssuePreviewDto> {
        valid_issue_id(issue_id)?;
        let _permit = REQUEST_LIMIT.acquire().await.map_err(|_| failure(CONNECTION_FAILED))?;
        let response =
            self.get(&format!("api/issues/{issue_id}"), &[("fields", ISSUE_FIELDS)]).await?;
        let value = read_json(response, &self.origin).await?;
        parse_requested_issue_preview(issue_id, &value)
    }

    pub async fn search_issues(&self, query: &str, top: u32) -> Result<Vec<IssuePreviewDto>> {
        let query = valid_search_query(query)?;
        let top = bounded_top(top)?;
        let _permit = REQUEST_LIMIT.acquire().await.map_err(|_| failure(CONNECTION_FAILED))?;
        let response = self
            .get(
                "api/issues",
                &[("query", query), ("fields", ISSUE_FIELDS), ("$top", &top.to_string())],
            )
            .await?;
        let value = read_json(response, &self.origin).await?;
        parse_search_results(&value, top)
    }

    async fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<Response> {
        let header_value = self.token.bearer_header_value()?;
        let url = self.origin.join(url).map_err(|_| failure(CONNECTION_FAILED))?;
        self.client
            .get(url)
            .header(AUTHORIZATION, header_value)
            .query(query)
            .send()
            .await
            .map_err(|_| failure(CONNECTION_FAILED))
    }
}

fn normalized_origin(mut origin: Url) -> Result<Url> {
    if origin.scheme() != "https"
        || origin.host_str().is_none()
        || !origin.username().is_empty()
        || origin.password().is_some()
        || origin.query().is_some()
        || origin.fragment().is_some()
    {
        return Err(failure(CONNECTION_FAILED));
    }
    if !origin.path().ends_with('/') {
        let path = format!("{}/", origin.path());
        origin.set_path(&path);
    }
    Ok(origin)
}

async fn read_json(mut response: Response, origin: &Url) -> Result<Value> {
    match response.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(failure(ISSUE_NOT_FOUND)),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            let host = origin.host_str().ok_or_else(|| failure(CONNECTION_FAILED))?;
            return Err(Error::Authentication { host: host.to_owned(), username: None });
        }
        StatusCode::TOO_MANY_REQUESTS => {
            return Err(Error::YouTrackRateLimited {
                retry_after_seconds: issue_retry_after::cooldown(response.headers()),
            });
        }
        _ => return Err(failure(CONNECTION_FAILED)),
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| failure(CONNECTION_FAILED))? {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(failure(CONNECTION_FAILED));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| failure(CONNECTION_FAILED))
}

fn bounded_top(top: u32) -> Result<u32> {
    if top == 0 || top > YOUTRACK_MAX_SEARCH_RESULTS {
        return Err(Error::Validation {
            reason: format!("YouTrack search page size must be 1..={YOUTRACK_MAX_SEARCH_RESULTS}"),
        });
    }
    Ok(top)
}

pub fn parse_search_results(value: &Value, top: u32) -> Result<Vec<IssuePreviewDto>> {
    let top = bounded_top(top)?;
    let issues = wire::root_list(value, "issues")?;
    if issues.len() > top as usize {
        return Err(wire::rejected("issues"));
    }
    issues.iter().map(parse_issue_preview).collect()
}

fn valid_search_query(raw: &str) -> Result<&str> {
    let acceptable = !raw.is_empty()
        && raw.len() <= YOUTRACK_MAX_QUERY_BYTES
        && !raw.chars().any(char::is_control);
    if !acceptable {
        return Err(Error::Validation { reason: "invalid YouTrack search query".into() });
    }
    Ok(raw)
}

fn valid_issue_id(raw: &str) -> Result<()> {
    let (project, number) = raw.split_once('-').ok_or_else(|| wire::rejected(ISSUE_ID_FIELD))?;
    let acceptable = !project.is_empty()
        && project.len() <= YOUTRACK_MAX_PROJECT_KEY_BYTES
        && project.bytes().next().is_some_and(|byte| byte.is_ascii_uppercase())
        && project
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && !number.is_empty()
        && number.len() <= YOUTRACK_MAX_ISSUE_NUMBER_BYTES
        && number.bytes().all(|byte| byte.is_ascii_digit());
    if !acceptable {
        return Err(wire::rejected(ISSUE_ID_FIELD));
    }
    Ok(())
}

fn issue_url(id: &str) -> Result<String> {
    let url = reqwest::Url::parse(&format!("{YOUTRACK_ORIGIN}/issue/{id}"))
        .map_err(|_| wire::rejected(ISSUE_ID_FIELD))?;
    Ok(url.to_string())
}

pub fn parse_issue_preview(value: &Value) -> Result<IssuePreviewDto> {
    let id = wire::text(value, ISSUE_ID_FIELD)?;
    valid_issue_id(&id)?;
    let summary = wire::text(value, "summary")?;
    let resolved = match wire::present(value, "resolved")? {
        Value::Null => false,
        timestamp if timestamp.as_i64().is_some() => true,
        _ => return Err(wire::rejected("resolved")),
    };
    let custom_fields = wire::list(value, "customFields")?;
    let mut state = None;
    let mut priority = None;
    let mut assignee = None;
    for field in custom_fields {
        let name = wire::text(field, "name")?;
        match name.as_str() {
            STATE_FIELD_NAME if state.is_none() => {
                state = Some(wire::text(wire::object(field, "value")?, "name")?);
            }
            PRIORITY_FIELD_NAME if priority.is_none() => {
                priority = Some(wire::text(wire::object(field, "value")?, "name")?);
            }
            ASSIGNEE_FIELD_NAME if assignee.is_none() => {
                assignee = wire::optional_object(field, "value")?
                    .map(|value| wire::text(value, "login"))
                    .transpose()?;
            }
            STATE_FIELD_NAME | PRIORITY_FIELD_NAME | ASSIGNEE_FIELD_NAME => {
                return Err(wire::rejected("customFields"));
            }
            _ => {}
        }
    }
    let state = state.ok_or_else(|| wire::rejected(STATE_FIELD_NAME))?;
    let priority = priority.ok_or_else(|| wire::rejected(PRIORITY_FIELD_NAME))?;
    let url = issue_url(&id)?;
    Ok(IssuePreviewDto { id, summary, state, priority, assignee, url, resolved })
}

pub fn parse_requested_issue_preview(issue_id: &str, value: &Value) -> Result<IssuePreviewDto> {
    valid_issue_id(issue_id)?;
    let preview = parse_issue_preview(value)?;
    if preview.id != issue_id {
        return Err(wire::rejected(ISSUE_ID_FIELD));
    }
    Ok(preview)
}
