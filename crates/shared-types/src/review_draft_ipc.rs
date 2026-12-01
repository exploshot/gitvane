use std::num::NonZeroU32;

use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnchorContextHashRequest {
    pub repo_path: String,
    pub file_path: String,
    pub side: crate::DiffSide,
    pub line_start: NonZeroU32,
    pub line_end: NonZeroU32,
    pub base_oid: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewDraftStateDto {
    Drafting,
    Submitting,
    Submitted,
    Discarded,
    Unconfirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewDraftVerdictDto {
    Approved,
    ChangesRequested,
    Commented,
    Pending,
    Dismissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AnchorStateDto {
    Fresh,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DraftCommentDto {
    pub id: String,
    pub review_draft_id: String,
    pub path: String,
    pub side: crate::DiffSide,
    pub subject: crate::provider::ProviderThreadSubject,
    pub line_start: i32,
    pub line_end: i32,
    pub context_hash: String,
    pub body: String,
    pub anchor_head_oid: String,
    pub anchor_state: AnchorStateDto,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewDraftDto {
    pub id: String,
    pub pull_request_id: String,
    pub local_repository_id: String,
    pub worktree_id: Option<String>,
    pub base_oid: String,
    pub head_oid: String,
    pub state: ReviewDraftStateDto,
    pub verdict: ReviewDraftVerdictDto,
    pub body: String,
    pub updated_at: i64,
    pub comments: Vec<DraftCommentDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveReviewDraftRequest {
    pub id: String,
    pub pull_request_id: String,
    pub local_repository_id: String,
    pub worktree_id: Option<String>,
    pub base_oid: String,
    pub head_oid: String,
    pub verdict: ReviewDraftVerdictDto,
    pub body: String,
    pub updated_at: i64,
    pub comments: Vec<DraftCommentDto>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitReviewDraftRequest {
    pub review_draft_id: String,
    pub repository: crate::provider::ProviderRepository,
    pub number: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitReviewDraftReceipt {
    pub confirmed: bool,
    pub receipt_id: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewDraftReconciliationStatus {
    Submitted,
    ReturnedToDraft,
    Partial,
    Staged,
    Undetermined,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReconcileReviewDraftSubmissionOutcome {
    pub status: ReviewDraftReconciliationStatus,
    pub posted: u32,
    pub expected: u32,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum DraftCommentAnchorOutcome {
    Unchanged {
        #[serde(rename = "commentId")]
        comment_id: String,
    },
    Relocated {
        #[serde(rename = "commentId")]
        comment_id: String,
        #[serde(rename = "lineStart")]
        line_start: i32,
        #[serde(rename = "lineEnd")]
        line_end: i32,
        #[serde(rename = "lineShift")]
        line_shift: i64,
    },
    Orphaned {
        #[serde(rename = "commentId")]
        comment_id: String,
        previous: crate::ReviewAnchor,
        reason: crate::AnchorOrphanReason,
        snippet: crate::AnchorSnippet,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReconcileReviewDraftAnchorsResponse {
    pub outcomes: Vec<DraftCommentAnchorOutcome>,
}
