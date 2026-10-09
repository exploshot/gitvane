use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MessageAvailability {
    Available,
    Indexing,
    NoHistory,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MessageUnavailableReason {
    Repository,
    Worktree,
    RemoteSession,
    ReadFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TicketPosition {
    Prefix,
    Suffix,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MessageWarning {
    SubjectTooLong,
    ExpectedConventional,
    ExpectedTicketPrefix,
    ExpectedTicketSuffix,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MessageInsights {
    pub availability: MessageAvailability,
    pub unavailable_reason: Option<MessageUnavailableReason>,
    pub history_complete: bool,
    pub sampled_commits: usize,
    pub conventional_percent: usize,
    pub conventional: bool,
    pub scopes: Vec<String>,
    pub ticket_keys: Vec<String>,
    pub ticket_position: Option<TicketPosition>,
    pub subject_lengths: Vec<usize>,
    pub subject_limit: Option<usize>,
    pub suggested_type: Option<String>,
    pub suggested_scope: Option<String>,
    pub warnings: Vec<MessageWarning>,
}

impl MessageInsights {
    pub fn unavailable(reason: MessageUnavailableReason) -> Self {
        Self {
            availability: MessageAvailability::Unavailable,
            unavailable_reason: Some(reason),
            history_complete: false,
            sampled_commits: 0,
            conventional_percent: 0,
            conventional: false,
            scopes: Vec::new(),
            ticket_keys: Vec::new(),
            ticket_position: None,
            subject_lengths: Vec::new(),
            subject_limit: None,
            suggested_type: None,
            suggested_scope: None,
            warnings: Vec::new(),
        }
    }
}
