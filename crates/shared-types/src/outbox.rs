use crate::provider::{
    ProviderIssueCommentRequest, ProviderPullRequestActionRequest, ProviderReplyRequest,
    ProviderResolveThreadRequest, ProviderReviewSubmit,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutboxConflictReason {
    HeadMoved,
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
