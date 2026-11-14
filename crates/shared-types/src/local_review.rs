use serde::{Deserialize, Serialize};
use specta::Type;

use crate::DiffFile;

macro_rules! opaque_id {
    ($name:ident) => {
        #[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize, Type)]
        #[serde(transparent)]
        pub struct $name(String);
        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

opaque_id!(LocalRepositoryIdentity);
opaque_id!(LocalPullRequestId);
opaque_id!(LocalCommitOid);
opaque_id!(LocalPullRequestRevisionOid);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct LocalPullRequestRecord {
    pub repository_identity: LocalRepositoryIdentity,
    pub id: LocalPullRequestId,
    pub title: String,
    pub state: LocalPullRequestState,
    pub base_oid: LocalCommitOid,
    pub head_oid: LocalCommitOid,
    pub revision: u64,
    pub revision_oid: LocalPullRequestRevisionOid,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LocalPullRequestState {
    Open,
    Closed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalPullRequestSource {
    Commit { oid: LocalCommitOid },
    Branch { name: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct CreateLocalPullRequestRequest {
    pub repository_path: String,
    pub id: LocalPullRequestId,
    pub title: String,
    pub base: LocalPullRequestSource,
    pub head: LocalPullRequestSource,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AdvanceLocalPullRequestHeadRequest {
    pub repository_path: String,
    pub id: LocalPullRequestId,
    pub expected_revision_oid: LocalPullRequestRevisionOid,
    pub head: LocalPullRequestSource,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct OpenLocalPullRequestRequest {
    pub repository_path: String,
    pub id: LocalPullRequestId,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ListLocalPullRequestsRequest {
    pub repository_path: String,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ReadLocalPullRequestDiffRequest {
    pub repository_path: String,
    pub id: LocalPullRequestId,
    pub expected_revision_oid: LocalPullRequestRevisionOid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum LocalPullRequestProjection {
    Current,
    RebuildPending {
        #[serde(rename = "authoritativeRevisionOid")]
        authoritative_revision_oid: LocalPullRequestRevisionOid,
    },
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalPullRequestCreateOutcome {
    Created { record: LocalPullRequestRecord, projection: LocalPullRequestProjection },
    Refused { reason: LocalPullRequestCreateRefusal },
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalPullRequestOpenOutcome {
    Found { record: LocalPullRequestRecord },
    Missing,
    Refused { reason: LocalPullRequestReadRefusal },
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalPullRequestListOutcome {
    Listed { records: Vec<LocalPullRequestRecord> },
    Refused { reason: LocalPullRequestReadRefusal },
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalPullRequestAdvanceOutcome {
    Advanced { record: LocalPullRequestRecord, projection: LocalPullRequestProjection },
    Refused { reason: LocalPullRequestAdvanceRefusal },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum LocalPullRequestCreateRefusal {
    AlreadyExists {
        #[serde(rename = "observedRevisionOid")]
        observed_revision_oid: Option<LocalPullRequestRevisionOid>,
    },
    Busy,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum LocalPullRequestAdvanceRefusal {
    Changed {
        #[serde(rename = "expectedRevisionOid")]
        expected_revision_oid: LocalPullRequestRevisionOid,
        #[serde(rename = "observedRevisionOid")]
        observed_revision_oid: Option<LocalPullRequestRevisionOid>,
    },
    Busy,
    Missing,
    Corrupt {
        cause: LocalReviewUnreadableCause,
    },
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum LocalPullRequestReadRefusal {
    NamespaceLimit {
        #[serde(rename = "observedAtLeast")]
        observed_at_least: u64,
        max: u64,
    },
    Corrupt {
        cause: LocalReviewUnreadableCause,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LocalReviewUnreadableCause {
    NamespaceLimit,
    Reference,
    Object,
    Manifest,
    Revision,
    ComparisonCommit,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct LocalPullRequestDiff {
    pub record: LocalPullRequestRecord,
    pub files: Vec<DiffFile>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum ReadLocalPullRequestDiffOutcome {
    Found { diff: LocalPullRequestDiff },
    Refused { reason: LocalPullRequestDiffRefusal },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum LocalPullRequestDiffRefusal {
    Changed {
        #[serde(rename = "expectedRevisionOid")]
        expected_revision_oid: LocalPullRequestRevisionOid,
        #[serde(rename = "observedRevisionOid")]
        observed_revision_oid: Option<LocalPullRequestRevisionOid>,
    },
    Missing,
    Corrupt {
        cause: LocalReviewUnreadableCause,
    },
}
