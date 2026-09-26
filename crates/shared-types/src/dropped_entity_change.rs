use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DroppedEntityChange {
    pub id: i64,
    pub repository_identity: String,
    pub stack_id: String,
    pub operation_id: String,
    pub branch_name: String,
    pub entity_kind: String,
    pub qualified_name: String,
    pub file_path: String,
    pub trunk_commit_oid: String,
    pub resolved_commit_oid: String,
    pub content_sha256: String,
    pub dropped_text: String,
    pub recorded_at_unix_ms: i64,
    pub reviewed_at_unix_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDroppedEntityChange {
    pub repository_identity: String,
    pub stack_id: String,
    pub operation_id: String,
    pub branch_name: String,
    pub entity_kind: String,
    pub qualified_name: String,
    pub file_path: String,
    pub trunk_commit_oid: String,
    pub resolved_commit_oid: String,
    pub content_sha256: String,
    pub dropped_text: String,
    pub recorded_at_unix_ms: i64,
}
