use serde::{Deserialize, Serialize};

pub const COMMIT_SUGGESTION_MAX_HINT_BYTES: usize = 2_048;
pub const COMMIT_SUGGESTION_MAX_TITLE_CHARS: usize = 120;
pub const COMMIT_SUGGESTION_MAX_BODY_BYTES: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommitSuggestionHintKind {
    New,
    Shorter,
    MoreDetail,
    Again,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SuggestedCommitMessage {
    pub title: String,
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitSuggestionHint {
    pub kind: CommitSuggestionHintKind,
    pub typed_text: Option<String>,
    pub previous: Option<SuggestedCommitMessage>,
}
