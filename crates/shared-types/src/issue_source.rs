use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IssueSource {
    GitHub,
    GitLab,
    YouTrack,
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
