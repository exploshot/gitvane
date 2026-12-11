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

    pub fn resolve_anchor(
        self,
        resolution: OutboxAnchorResolution,
        current_head: &str,
    ) -> shared_errors::Result<Self> {
        let Self::Reply(request) = self else {
            return Err(shared_errors::Error::Validation {
                reason: NOT_AN_ANCHORED_REPLY.to_owned(),
            });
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
