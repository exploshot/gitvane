use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{LocalCommitOid, LocalPullRequestId, LocalReviewUnreadableCause};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LocalMergeStrategy {
    Merge,
    Squash,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct MergeLocalPullRequestRequest {
    pub repository_path: String,
    pub id: LocalPullRequestId,
    pub strategy: LocalMergeStrategy,
    pub expected_head_oid: LocalCommitOid,
    pub expected_base_oid: LocalCommitOid,
    pub target_branch: String,
    pub squash_message: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalMergeRefusal {
    ChecksRed { failed: Vec<String> },
    ChecksNotRun,
    UnresolvedThreads { count: u64 },
    ThreadStateUnavailable,
    CheckStateUnavailable,
    Missing,
    NotOpen,
    HeadChanged { expected: LocalCommitOid, observed: LocalCommitOid },
    BaseChanged { expected: LocalCommitOid, observed: LocalCommitOid },
    TargetMoved { expected: LocalCommitOid, observed: Option<LocalCommitOid> },
    Conflicts { paths: Vec<String>, truncated: bool },
    DirtyTargetWorktree { path: String },
    Busy,
    Corrupt { cause: LocalReviewUnreadableCause },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "PascalCase")]
pub enum LocalMergeProjection {
    Current,
    RebuildPending,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum MergeLocalPullRequestOutcome {
    Merged {
        #[serde(rename = "mergeOid")]
        merge_oid: LocalCommitOid,
        #[serde(rename = "targetBranch")]
        target_branch: String,
        projection: LocalMergeProjection,
    },
    Refused {
        reason: LocalMergeRefusal,
    },
}
