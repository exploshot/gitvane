use crate::{TrackerIssuePreview, outbox::OutboxState};
use serde::{Deserialize, Serialize};

pub const ASSIGNEE_SELF: &str = "me";
pub const ASSIGNEE_CLEAR: &str = "unassign";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JiraField {
    Priority,
    Assignee,
    Status,
    Comment,
}

impl JiraField {
    pub fn current(self, issue: &TrackerIssuePreview) -> String {
        match self {
            Self::Priority => {
                issue.priority.as_ref().map_or_else(String::new, |field| field.name.clone())
            }
            Self::Assignee => {
                issue.assignees.first().map_or_else(String::new, |person| person.login.clone())
            }
            Self::Status => {
                issue.state.as_ref().map_or_else(String::new, |field| field.name.clone())
            }
            Self::Comment => {
                issue.updated_at_millis.map_or_else(String::new, |stamp| stamp.to_string())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraEdit {
    pub key: String,
    pub field: JiraField,
    pub base: String,
    pub value: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JiraEntryError {
    InvalidEdit,
    Interrupted,
    CheckFailed,
    PreviewUnavailable,
    Rejected,
    Unconfirmed,
    TransitionUnavailable,
    FieldChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraEntry {
    pub id: u64,
    pub edit: JiraEdit,
    pub state: OutboxState,
    pub remote: Option<String>,
    pub error: Option<JiraEntryError>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraQueue {
    pub revision: u64,
    pub automatic: bool,
    pub entries: Vec<JiraEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JiraQueueAction {
    Load,
    Enqueue(JiraEdit),
    Discard(u64),
    KeepMine(u64),
    Retry(u64),
    ResendUnconfirmed(u64),
    Automatic(bool, u64),
    Publish(u64),
    Check,
}
