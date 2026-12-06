use crate::sql::types::{CommitOid, RecordId};

mod payload_bytes {
    use std::fmt;

    use serde::de::{Error, Visitor};
    use serde::{Deserializer, Serializer};

    struct PayloadVisitor;

    impl Visitor<'_> for PayloadVisitor {
        type Value = Vec<u8>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a review analysis payload byte string")
        }

        fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Vec<u8>, E> {
            Ok(bytes.to_vec())
        }

        fn visit_byte_buf<E: Error>(self, bytes: Vec<u8>) -> Result<Vec<u8>, E> {
            Ok(bytes)
        }
    }

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(bytes)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        deserializer.deserialize_bytes(PayloadVisitor)
    }
}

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
    #[serde(with = "payload_bytes")]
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
    #[serde(with = "payload_bytes")]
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
