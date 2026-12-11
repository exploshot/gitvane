use crate::provider::{
    ProviderIssueCommentRequest, ProviderPullRequestAction, ProviderPullRequestActionRequest,
    ProviderReplyRequest, ProviderResolveThreadRequest, ProviderReviewAction, ProviderReviewSubmit,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutboxConflictReason {
    HeadMoved,
    OutdatedAnchor,
    ForcePushed,
    Closed,
    Discarded,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutboxState {
    Queued,
    Sending,
    Uncertain,
    Conflict(OutboxConflictReason),
    Sent,
}

impl OutboxState {
    pub fn can_transition_to(self, next: Self) -> bool {
        match self {
            Self::Queued => matches!(next, Self::Sending | Self::Conflict(_)),
            Self::Sending => {
                matches!(next, Self::Sent | Self::Uncertain | Self::Conflict(_))
            }
            Self::Uncertain => {
                matches!(next, Self::Sent | Self::Queued | Self::Conflict(_))
            }
            Self::Conflict(OutboxConflictReason::Discarded) | Self::Sent => false,
            Self::Conflict(_) => {
                matches!(next, Self::Queued | Self::Conflict(OutboxConflictReason::Discarded))
            }
        }
    }

    pub fn is_finished(self) -> bool {
        matches!(self, Self::Sent | Self::Conflict(OutboxConflictReason::Discarded))
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum OutboxOperation {
    Comment(ProviderIssueCommentRequest),
    Reply(ProviderReplyRequest),
    ResolveThread(ProviderResolveThreadRequest),
    Review(ProviderReviewSubmit),
    PullRequestAction(ProviderPullRequestActionRequest),
    ReviewDraft { review_draft_id: String },
}

impl OutboxOperation {
    pub fn is_approval(&self) -> bool {
        match self {
            Self::Review(request) => request.action != ProviderReviewAction::Comment,
            Self::PullRequestAction(request) => {
                matches!(request.action, ProviderPullRequestAction::Merge { .. })
            }
            Self::Comment(_)
            | Self::Reply(_)
            | Self::ResolveThread(_)
            | Self::ReviewDraft { .. } => false,
        }
    }

    pub fn is_anchored(&self) -> bool {
        matches!(self, Self::Reply(_))
    }

    pub fn embedded_expected_head(&self) -> Option<&str> {
        match self {
            Self::Reply(request) => Some(&request.expected_head),
            Self::Review(request) => Some(&request.expected_head),
            Self::PullRequestAction(request) => Some(&request.expected_head),
            Self::Comment(_) | Self::ResolveThread(_) | Self::ReviewDraft { .. } => None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutboxEnqueue {
    pub idempotency_key: String,
    pub expected_head: String,
    pub operation: OutboxOperation,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutboxEntry {
    pub pull_request_id: String,
    pub idempotency_key: String,
    pub expected_head: String,
    pub operation: OutboxOperation,
    pub state: OutboxState,
    pub enqueued_at: i64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplayReport {
    pub sent: Vec<String>,
    pub conflicts: Vec<(String, OutboxConflictReason)>,
    pub uncertain: Vec<String>,
}

impl ReplayReport {
    pub fn absorb(&mut self, other: Self) {
        self.sent.extend(other.sent);
        self.conflicts.extend(other.conflicts);
        self.uncertain.extend(other.uncertain);
    }
}
