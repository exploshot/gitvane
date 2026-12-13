use crate::provider::{
    ProviderIssueCommentRequest, ProviderPullRequestAction, ProviderPullRequestActionRequest,
    ProviderReplyRequest, ProviderResolveThreadRequest, ProviderReviewAction, ProviderReviewSubmit,
};

const HEAD_MOVED_LABEL: &str = "headMoved";
const OUTDATED_ANCHOR_LABEL: &str = "outdatedAnchor";
const FORCE_PUSHED_LABEL: &str = "forcePushed";
const CLOSED_LABEL: &str = "closed";
const DISCARDED_LABEL: &str = "discarded";
const REJECTED_LABEL: &str = "rejected";
const VALIDATION_LABEL: &str = "validation";
const QUEUED_LABEL: &str = "queued";
const SENDING_LABEL: &str = "sending";
const UNCERTAIN_LABEL: &str = "uncertain";
const SENT_LABEL: &str = "sent";
const CONFLICT_LABEL: &str = "conflict";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutboxConflictReason {
    HeadMoved,
    OutdatedAnchor,
    ForcePushed,
    Closed,
    Discarded,
    Rejected,
    Validation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutboxAnchorResolution {
    ReAnchor,
    SendAsGeneral,
}

const NOT_AN_ANCHORED_REPLY: &str = "only an anchored reply can be re-anchored or sent as general";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutboxState {
    Queued,
    Sending,
    Uncertain,
    Conflict(OutboxConflictReason),
    Sent,
}

impl std::fmt::Display for OutboxConflictReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::HeadMoved => HEAD_MOVED_LABEL,
            Self::OutdatedAnchor => OUTDATED_ANCHOR_LABEL,
            Self::ForcePushed => FORCE_PUSHED_LABEL,
            Self::Closed => CLOSED_LABEL,
            Self::Discarded => DISCARDED_LABEL,
            Self::Rejected => REJECTED_LABEL,
            Self::Validation => VALIDATION_LABEL,
        })
    }
}

impl std::fmt::Display for OutboxState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Queued => formatter.write_str(QUEUED_LABEL),
            Self::Sending => formatter.write_str(SENDING_LABEL),
            Self::Uncertain => formatter.write_str(UNCERTAIN_LABEL),
            Self::Conflict(reason) => write!(formatter, "{CONFLICT_LABEL}:{reason}"),
            Self::Sent => formatter.write_str(SENT_LABEL),
        }
    }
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
    ReviewDraft {
        #[serde(rename = "reviewDraftId")]
        review_draft_id: String,
    },
}

impl OutboxOperation {
    pub fn is_scheduled_merge(&self) -> bool {
        matches!(
            self,
            Self::PullRequestAction(ProviderPullRequestActionRequest {
                action: ProviderPullRequestAction::EnableAutoMerge { .. }
                    | ProviderPullRequestAction::DisableAutoMerge
                    | ProviderPullRequestAction::Enqueue
                    | ProviderPullRequestAction::Dequeue,
                ..
            })
        )
    }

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

    pub fn resolve_anchor(
        self,
        resolution: OutboxAnchorResolution,
        current_head: &str,
    ) -> shared_errors::Result<Self> {
        let request = match self {
            Self::Reply(request) => request,
            Self::Comment(_) if resolution == OutboxAnchorResolution::SendAsGeneral => {
                return Ok(self);
            }
            _ => {
                return Err(shared_errors::Error::Validation {
                    reason: NOT_AN_ANCHORED_REPLY.to_owned(),
                });
            }
        };
        Ok(match resolution {
            OutboxAnchorResolution::ReAnchor => Self::Reply(ProviderReplyRequest {
                expected_head: current_head.to_owned(),
                ..request
            }),
            OutboxAnchorResolution::SendAsGeneral => Self::Comment(ProviderIssueCommentRequest {
                repository: request.repository,
                number: request.number,
                body: request.body,
            }),
        })
    }

    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Reply(request) => Some(&request.thread_id),
            Self::ResolveThread(request) => Some(&request.thread_id),
            _ => None,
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
