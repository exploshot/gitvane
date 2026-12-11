use crate::sql::types::{CommitOid, RecordId};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredReviewAnalysis {
    pub(crate) id: RecordId,
    pub(crate) provider_account_id: RecordId,
    pub(crate) provider_repository_id: RecordId,
    pub(crate) pull_request_id: RecordId,
    pub(crate) effective_base_oid: CommitOid,
    pub(crate) head_oid: CommitOid,
    pub(crate) schema_version: String,
    pub(crate) generation: String,
    pub(crate) is_valid: bool,
    pub(crate) payload: Vec<u8>,
    pub(crate) reconciliation_digest: String,
    pub(crate) candidate_metadata: String,
    pub(crate) saved_at: i64,
    pub(crate) invalidated_at: Option<i64>,
    pub(crate) order_rule_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredReviewAnalysisChunk {
    pub(crate) stack_id: String,
    pub(crate) payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredReviewAnalysisSection {
    pub(crate) file_id: String,
    pub(crate) ordinal: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredReviewNodeExpansion {
    pub(crate) file_id: String,
    pub(crate) section_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredReviewComparison {
    pub(crate) pull_request_id: RecordId,
    pub(crate) provider_account_id: RecordId,
    pub(crate) provider_repository_id: RecordId,
    pub(crate) target_provider_repository_id: RecordId,
    pub(crate) target_ref: String,
    pub(crate) target_tip_oid: CommitOid,
    pub(crate) head_oid: CommitOid,
    pub(crate) effective_base_oid: CommitOid,
    pub(crate) reconciliation_digest: String,
    pub(crate) candidate_metadata: String,
    pub(crate) captured_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredReviewPublicationState {
    pub(crate) lifetime_epoch: i64,
    pub(crate) publication_generation: i64,
    pub(crate) projection_generation: i64,
}
