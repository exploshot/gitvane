use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use specta::Type;
use url::Url;

pub const MAX_REPOSITORY_ISSUE_PREFIXES: usize = 16;
const TRACKER_CONNECTION_ID_LIMIT: usize = 64;
const TRACKER_CONNECTION_LABEL_LIMIT: usize = 128;
const TRACKER_CONNECTION_URL_LIMIT: usize = 2048;
const JIRA_CLOUD_HOST_SUFFIX: &str = ".atlassian.net";
const INVALID_TRACKER_CONNECTION: &str = "invalid issue tracker connection";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TrackerSource {
    #[default]
    YouTrack,
    Jira,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JiraTransition {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerConnection {
    pub connection_id: String,
    pub base_url: String,
    pub label: String,
    #[serde(default)]
    pub source: TrackerSource,
}

pub fn validate_tracker_connection(connection: &TrackerConnection) -> Result<Url> {
    let id = &connection.connection_id;
    if id.is_empty()
        || id.len() > TRACKER_CONNECTION_ID_LIMIT
        || !id.bytes().next().is_some_and(|byte| byte.is_ascii_alphanumeric())
        || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        || connection.label.is_empty()
        || connection.label.len() > TRACKER_CONNECTION_LABEL_LIMIT
        || connection.label.trim() != connection.label
        || connection.label.chars().any(char::is_control)
    {
        return Err(invalid_tracker_connection());
    }
    let raw = &connection.base_url;
    if raw.is_empty()
        || raw.chars().any(|character| character.is_control() || character.is_whitespace())
        || raw.contains(['\\', '%'])
    {
        return Err(invalid_tracker_connection());
    }
    let mut base = Url::parse(raw).map_err(|_| invalid_tracker_connection())?;
    if base.scheme() != "https"
        || base.host_str().is_none()
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return Err(invalid_tracker_connection());
    }
    let authority_end = raw.find("://").ok_or_else(invalid_tracker_connection)? + 3;
    let path = match raw[authority_end..].find('/') {
        Some(offset) => &raw[authority_end + offset..],
        None => "",
    };
    if path.split('/').any(|segment| matches!(segment, "." | ".."))
        || path.contains("//")
        || !path.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte))
    {
        return Err(invalid_tracker_connection());
    }
    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }
    if base.as_str().len() > TRACKER_CONNECTION_URL_LIMIT
        || connection.source == TrackerSource::Jira
            && !base.host_str().is_some_and(|host| host.ends_with(JIRA_CLOUD_HOST_SUFFIX))
    {
        return Err(invalid_tracker_connection());
    }
    Ok(base)
}

fn invalid_tracker_connection() -> Error {
    Error::Validation { reason: INVALID_TRACKER_CONNECTION.to_owned() }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryTrackerBinding {
    pub repository_path: String,
    pub connection_id: String,
    pub prefixes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryTrackerBindingsOutcome {
    pub bindings: Vec<RepositoryTrackerBinding>,
    pub lookup_failures: Vec<TrackerProjectLookupFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerColor {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerAsset {
    pub asset_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerProject {
    pub key: String,
    pub name: String,
    pub icon: Option<TrackerAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerField {
    pub name: String,
    pub color: Option<TrackerColor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerAssignee {
    pub login: String,
    pub name: Option<String>,
    pub avatar: Option<TrackerAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerLinkedIssue {
    pub issue_id: String,
    pub summary: String,
    pub link_type: String,
    pub state: Option<TrackerField>,
    pub resolved_at_millis: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerSubtaskProgress {
    pub resolved: u32,
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerLatestComment {
    pub author: Option<TrackerAssignee>,
    pub created_at_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerIssuePreview {
    pub connection_id: String,
    pub issue_id: String,
    pub summary: String,
    pub project: TrackerProject,
    pub issue_type: Option<TrackerField>,
    pub state: Option<TrackerField>,
    pub state_category: TrackerStateCategory,
    pub priority: Option<TrackerField>,
    pub assignees: Vec<TrackerAssignee>,
    pub labels: Vec<String>,
    pub due_date_millis: Option<i64>,
    pub resolved_at_millis: Option<i64>,
    pub description_excerpt: Option<String>,
    pub reporter: Option<TrackerAssignee>,
    pub created_at_millis: Option<i64>,
    pub updated_at_millis: Option<i64>,
    pub linked_issues: Vec<TrackerLinkedIssue>,
    pub subtask_progress: Option<TrackerSubtaskProgress>,
    pub estimate_minutes: Option<u64>,
    pub spent_minutes: Option<u64>,
    pub comment_count: Option<u64>,
    pub latest_comment: Option<TrackerLatestComment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub details: Option<crate::IssueDetails>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TrackerStateCategory {
    Open,
    InProgress,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TrackerUnavailableReason {
    ConnectionUnavailable,
    PermissionDenied,
    Network,
    RateLimited {
        #[serde(rename = "retryAfterSeconds")]
        retry_after_seconds: u64,
    },
    InvalidResponse,
    InvalidResponseField {
        #[serde(rename = "fieldPath")]
        field_path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TrackerIssueOutcome {
    Found {
        issue: Box<TrackerIssuePreview>,
    },
    NotFound {
        #[serde(rename = "connectionId")]
        connection_id: String,
        #[serde(rename = "issueId")]
        issue_id: String,
    },
    SignInRequired {
        #[serde(rename = "connectionId")]
        connection_id: String,
        #[serde(rename = "issueId")]
        issue_id: String,
    },
    Unavailable {
        #[serde(rename = "connectionId")]
        connection_id: String,
        #[serde(rename = "issueId")]
        issue_id: String,
        reason: TrackerUnavailableReason,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TrackerIssueListFailure {
    SignInRequired,
    PermissionDenied,
    Network,
    RateLimited {
        #[serde(rename = "retryAfterSeconds")]
        retry_after_seconds: u64,
    },
    InvalidResponse,
    InvalidResponseField {
        #[serde(rename = "fieldPath")]
        field_path: String,
    },
    ConnectionUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackerProjectLookupFailure {
    pub connection_id: String,
    pub project_key: String,
    pub reason: TrackerIssueListFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TrackerIssueListOutcome {
    Fresh {
        issues: Vec<TrackerIssuePreview>,
        records: Vec<crate::ConnectedIssue>,
        #[serde(rename = "lookupFailures")]
        lookup_failures: Vec<TrackerProjectLookupFailure>,
        #[serde(rename = "nextOffset")]
        next_offset: Option<u32>,
        #[serde(rename = "fetchedAtMillis")]
        fetched_at_millis: u64,
    },
    Stale {
        issues: Vec<TrackerIssuePreview>,
        records: Vec<crate::ConnectedIssue>,
        #[serde(rename = "lookupFailures")]
        lookup_failures: Vec<TrackerProjectLookupFailure>,
        #[serde(rename = "nextOffset")]
        next_offset: Option<u32>,
        #[serde(rename = "fetchedAtMillis")]
        fetched_at_millis: u64,
        reason: TrackerIssueListFailure,
    },
    Unavailable {
        reason: TrackerIssueListFailure,
        #[serde(rename = "lookupFailures")]
        lookup_failures: Vec<TrackerProjectLookupFailure>,
    },
    MissingMapping {
        #[serde(rename = "lookupFailures")]
        lookup_failures: Vec<TrackerProjectLookupFailure>,
    },
}
