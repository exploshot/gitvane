use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IssueSource {
    GitHub,
    GitLab,
    YouTrack,
    Jira,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueComment {
    pub body: String,
    pub author: Option<String>,
    pub created_at_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueRelation {
    pub source: IssueSource,
    pub id: String,
    pub title: String,
    pub relationship: String,
    pub web_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JiraAttachment {
    pub id: String,
    pub filename: String,
    pub size: u64,
    pub thumbnail_png: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JiraFieldKind {
    #[serde(alias = "Parent")]
    Parent,
    #[serde(alias = "Components")]
    Components,
    #[serde(alias = "Fix versions")]
    FixVersions,
    #[serde(alias = "Sprint")]
    Sprint,
    #[serde(alias = "Original estimate")]
    OriginalEstimate,
    #[serde(alias = "Time tracking")]
    TimeTracking,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JiraDetails {
    #[serde(default)]
    pub rendering_version: u8,
    #[serde(default)]
    pub more_fields: Vec<(JiraFieldKind, String)>,
    pub story_points: Option<String>,
    pub attachments: Vec<JiraAttachment>,
}

impl JiraDetails {
    pub const CURRENT_RENDERING: u8 = 2;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira: Option<JiraDetails>,
    pub description: Option<String>,
    pub comments: Option<Vec<IssueComment>>,
    pub linked_issues: Option<Vec<IssueRelation>>,
    pub linked_pull_requests: Option<Vec<IssueRelation>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub partial: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl From<crate::provider::ProviderKind> for IssueSource {
    fn from(kind: crate::provider::ProviderKind) -> Self {
        match kind {
            crate::provider::ProviderKind::GitHub => Self::GitHub,
            crate::provider::ProviderKind::GitLab => Self::GitLab,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedIssue {
    pub id: String,
    pub title: String,
    pub state: String,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    pub url: String,
    pub source: IssueSource,
}
