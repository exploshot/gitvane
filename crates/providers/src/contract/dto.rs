use shared_errors::{Error, Result};

use crate::{
    contract::{identity::RemoteRepositoryId, time::Timestamp},
    transport::origin::InstanceOrigin,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeRequestState {
    Open,
    Merged,
    Closed,
    Locked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchAnchor {
    pub repository_id: Option<RemoteRepositoryId>,
    pub full_path: Option<String>,
    pub ref_name: String,
    pub commit_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeRequest {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: ChangeRequestState,
    pub draft: bool,
    pub author: String,
    pub source: BranchAnchor,
    pub target: BranchAnchor,
    pub from_fork: bool,
    pub head_oid: String,
    pub base_oid: Option<String>,
    pub web_url: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl ChangeRequest {
    pub fn anchors_to(&self, head_oid: &str) -> bool {
        self.head_oid == head_oid
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChangeKind {
    Added,
    Modified,
    Removed,
    Renamed,
    Copied,
    TypeChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub kind: FileChangeKind,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub binary: Option<bool>,
    pub patch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffVersion {
    pub head_oid: String,
    pub base_oid: Option<String>,
    pub start_oid: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSide {
    Original,
    Modified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentAnchor {
    pub path: String,
    pub side: DiffSide,
    pub line: Option<u64>,
    pub commit_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewComment {
    pub id: String,
    pub author: String,
    pub body: String,
    pub created_at: Timestamp,
    pub anchor: Option<CommentAnchor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    pub id: String,
    pub resolved: bool,
    pub anchor: Option<CommentAnchor>,
    pub comments: Vec<ReviewComment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewVerdict {
    Approved,
    ChangesRequested,
    Commented,
    Pending,
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSummary {
    pub id: String,
    pub author: String,
    pub verdict: ReviewVerdict,
    pub body: String,
    pub commit_oid: Option<String>,
    pub submitted_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalState {
    pub required: u64,
    pub granted: u64,
    pub approvers: Vec<String>,
    pub approved: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Queued,
    Running,
    Completed,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckConclusion {
    Success,
    Failure,
    Cancelled,
    Skipped,
    TimedOut,
    ActionRequired,
    Neutral,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRun {
    pub id: String,
    pub name: String,
    pub status: CheckStatus,
    pub conclusion: Option<CheckConclusion>,
    pub head_oid: String,
    pub web_url: Option<String>,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
}

impl CheckRun {
    pub fn is_fresh_for(&self, head_oid: &str) -> bool {
        self.head_oid == head_oid
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryPermissions {
    pub read: bool,
    pub write: bool,
    pub review: bool,
    pub administer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositorySummary {
    pub remote_id: RemoteRepositoryId,
    pub full_path: String,
    pub default_branch: Option<String>,
    pub is_fork: bool,
    pub upstream: Option<RemoteRepositoryId>,
    pub upstream_full_path: Option<String>,
    pub permissions: RepositoryPermissions,
    pub web_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOutcome<T> {
    Confirmed(T),
    ConfirmedWithFault { value: T, fault: String },
    Uncertain { detail: String },
}

pub const UNCERTAIN_WRITE: &str =
    "the provider did not confirm the submission; check the change request before retrying";

impl<T> WriteOutcome<T> {
    pub fn uncertain() -> Self {
        Self::Uncertain { detail: UNCERTAIN_WRITE.to_owned() }
    }

    pub fn confirmed(&self) -> Option<&T> {
        match self {
            Self::Confirmed(value) => Some(value),
            Self::ConfirmedWithFault { value, .. } => Some(value),
            Self::Uncertain { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDraft {
    pub body: String,
    pub verdict: ReviewVerdict,
    pub commit_oid: Option<String>,
    pub comments: Vec<DraftComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftComment {
    pub path: String,
    pub side: DiffSide,
    pub line: u64,
    pub body: String,
}

pub const MAX_DRAFT_COMMENTS: usize = 250;
pub const MAX_DRAFT_BODY_BYTES: usize = 65_536;

const EMPTY_DRAFT: &str = "a review submission needs a body or at least one comment";
const OVERSIZED_DRAFT: &str = "the review draft exceeds the provider submission limits";

impl ReviewDraft {
    pub fn validated(self) -> Result<Self> {
        if self.body.is_empty()
            && self.comments.is_empty()
            && self.verdict != ReviewVerdict::Approved
        {
            return Err(Error::Validation { reason: EMPTY_DRAFT.to_owned() });
        }
        let oversized = self.body.len() > MAX_DRAFT_BODY_BYTES
            || self.comments.len() > MAX_DRAFT_COMMENTS
            || self.comments.iter().any(|comment| comment.body.len() > MAX_DRAFT_BODY_BYTES);
        if oversized {
            return Err(Error::Validation { reason: OVERSIZED_DRAFT.to_owned() });
        }
        Ok(self)
    }
}

pub fn web_url_within(raw: &str, origin: &InstanceOrigin, field: &str) -> Result<String> {
    let url = reqwest::Url::parse(raw).map_err(|_| crate::wire::rejected(field))?;
    if !origin.contains(&url) {
        return Err(crate::wire::rejected(field));
    }
    Ok(url.to_string())
}
