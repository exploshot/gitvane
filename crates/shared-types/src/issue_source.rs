use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IssueSource {
    GitHub,
    GitLab,
    YouTrack,
    Jira,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueComment {
    pub body: String,
    pub author: Option<String>,
    pub created_at_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueCustomField {
    pub name: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueRelation {
    pub source: IssueSource,
    pub id: String,
    pub title: String,
    pub relationship: String,
    pub web_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueDetails {
    pub description: Option<String>,
    pub comments: Option<Vec<IssueComment>>,
    pub custom_fields: Option<Vec<IssueCustomField>>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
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
