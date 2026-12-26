use serde::{Deserialize, Serialize};

use crate::{DiffSide, LocalPullRequestId, LocalPullRequestRevisionOid, ReviewAnchor};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalReviewThread {
    pub id: String,
    pub anchor: ReviewAnchor,
    pub anchor_outcome: LocalReviewAnchorOutcome,
    pub comments: Vec<LocalReviewComment>,
    pub resolved: bool,
}

pub const UNREADABLE_PLACE: &str = "the place of this comment cannot be read";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum LocalReviewAnchorOutcome {
    Kept,
    Moved { previous: ReviewAnchor },
    Orphaned { reason: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalReviewComment {
    pub id: String,
    pub author: LocalReviewAuthor,
    pub body: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum LocalReviewAuthor {
    Human,
    Unverified,
    Agent { name: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateLocalReviewThreadRequest {
    pub repository_path: String,
    pub local_pull_request_id: LocalPullRequestId,
    pub expected_revision_oid: LocalPullRequestRevisionOid,
    pub thread_id: String,
    pub comment_id: String,
    pub author: LocalReviewAuthor,
    pub body: String,
    pub created_at: i64,
    pub file_path: String,
    pub side: DiffSide,
    pub line: u32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplyLocalReviewThreadRequest {
    pub repository_path: String,
    pub local_pull_request_id: LocalPullRequestId,
    pub expected_revision_oid: LocalPullRequestRevisionOid,
    pub thread_id: String,
    pub comment_id: String,
    pub author: LocalReviewAuthor,
    pub body: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolveLocalReviewThreadRequest {
    pub repository_path: String,
    pub local_pull_request_id: LocalPullRequestId,
    pub expected_revision_oid: LocalPullRequestRevisionOid,
    pub thread_id: String,
    pub resolved: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListLocalReviewThreadsRequest {
    pub repository_path: String,
    pub local_pull_request_id: LocalPullRequestId,
    pub expected_revision_oid: LocalPullRequestRevisionOid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalReviewThreadMutation {
    pub revision_oid: LocalPullRequestRevisionOid,
    pub thread: LocalReviewThread,
    pub projection_failure: Option<LocalReviewProjectionFailure>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalReviewProjectionFailure {
    pub operation: String,
    pub table: String,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalReviewThreadListing {
    pub revision_oid: LocalPullRequestRevisionOid,
    pub threads: Vec<LocalReviewThread>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum LocalReviewThreadMutationOutcome {
    Updated { result: Box<LocalReviewThreadMutation> },
    Refused { reason: LocalReviewThreadRefusal },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum LocalReviewThreadListOutcome {
    Listed { result: LocalReviewThreadListing },
    Refused { reason: LocalReviewThreadRefusal },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum LocalReviewThreadRefusal {
    Changed {
        #[serde(rename = "expectedRevisionOid")]
        expected_revision_oid: LocalPullRequestRevisionOid,
        #[serde(rename = "observedRevisionOid")]
        observed_revision_oid: Option<LocalPullRequestRevisionOid>,
    },
    PullRequestNotOpen,
    ThreadMissing,
    DuplicateThread,
    DuplicateComment,
    ThreadLimit {
        max: u64,
    },
    CommentLimit {
        max: u64,
    },
    BodyTooLarge {
        #[serde(rename = "maxBytes")]
        max_bytes: u64,
    },
    AnchorOutsideDiff,
}

impl From<&LocalReviewThreadRefusal> for shared_errors::LocalReviewRefusal {
    fn from(refusal: &LocalReviewThreadRefusal) -> Self {
        match refusal {
            LocalReviewThreadRefusal::Changed {
                expected_revision_oid,
                observed_revision_oid: Some(observed_revision_oid),
            } => Self::Changed {
                expected_revision_oid: expected_revision_oid.as_str().to_owned(),
                observed_revision_oid: observed_revision_oid.as_str().to_owned(),
            },
            LocalReviewThreadRefusal::Changed { expected_revision_oid, .. } => {
                Self::Removed { expected_revision_oid: expected_revision_oid.as_str().to_owned() }
            }
            LocalReviewThreadRefusal::PullRequestNotOpen => Self::PullRequestNotOpen,
            LocalReviewThreadRefusal::ThreadMissing => Self::ThreadMissing,
            LocalReviewThreadRefusal::DuplicateThread => Self::DuplicateThread,
            LocalReviewThreadRefusal::DuplicateComment => Self::DuplicateComment,
            LocalReviewThreadRefusal::ThreadLimit { max } => Self::ThreadLimit { max: *max },
            LocalReviewThreadRefusal::CommentLimit { max } => Self::CommentLimit { max: *max },
            LocalReviewThreadRefusal::BodyTooLarge { max_bytes } => {
                Self::BodyTooLarge { max_bytes: *max_bytes }
            }
            LocalReviewThreadRefusal::AnchorOutsideDiff => Self::AnchorOutsideDiff,
        }
    }
}
