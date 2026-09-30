use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IssueSource {
    GitHub,
    GitLab,
    YouTrack,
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
