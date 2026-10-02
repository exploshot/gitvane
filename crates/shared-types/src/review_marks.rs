use specta::Type;

use crate::{ReviewAnalysisScope, ReviewNodeId, WorkspaceReview};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewMark {
    pub head_oid: String,
    pub node_id: ReviewNodeId,
    pub content_anchor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewMarkSet {
    pub current: Vec<ReviewMark>,
    pub older_head: Vec<ReviewMark>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewMarkRequest {
    pub review: WorkspaceReview,
    pub scope: ReviewAnalysisScope,
    pub node_id: ReviewNodeId,
}
