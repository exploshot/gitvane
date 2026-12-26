use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum CommitSuggestionRefusal {
    #[error("a merge is in progress; suggest a message once it is resolved")]
    MergeInProgress,
    #[error(
        "every changed file was left out because it is secret, ignored, binary or too large, so nothing was sent"
    )]
    EverythingLeftOut,
    #[error("the repository has no commit to amend")]
    NoCommitToAmend,
    #[error(
        "the staged change, branch or amend choice changed since the message was asked for; suggest again"
    )]
    StagedChangeMoved,
    #[error("the service answered with a title or body GitVane could not use")]
    AnswerMalformed,
    #[error("commit suggestions work only with a repository on this computer")]
    RemoteWorkspaceUnsupported,
    #[error("--suggest-previous needs a title, a blank line, then an optional body")]
    PreviousSuggestionMalformed,
    #[error("the service answered with a grouping GitVane could not use; nothing was changed")]
    SplitAnswerUnusable,
    #[error("the changes are different now than when the suggestion was asked for; suggest again")]
    SplitChangesMoved,
}
