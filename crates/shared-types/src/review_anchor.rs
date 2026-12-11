pub const ANCHOR_CONTEXT_LINES: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffSide {
    Old,
    New,
}

impl std::fmt::Display for DiffSide {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Old => "Old",
            Self::New => "New",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewAnchor {
    pub file_path: String,
    pub side: DiffSide,
    pub line_start: u32,
    pub line_end: u32,
    pub base_oid: String,
    pub head_oid: String,
    pub context_hash: String,
    pub target_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnchorPathMapping {
    pub previous_path: String,
    pub next_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HeadTransition {
    pub previous_base_oid: String,
    pub previous_head_oid: String,
    pub next_base_oid: String,
    pub next_head_oid: String,
    pub renames: Vec<AnchorPathMapping>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnchorConfidence {
    ContextExact,
    ContextDrifted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnchorOrphanReason {
    FileRemoved,
    TargetContentChanged,
    AmbiguousMatch,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnchorSnippet {
    pub leading_context: Vec<String>,
    pub target: Vec<String>,
    pub trailing_context: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum AnchorResolution {
    Exact {
        anchor: ReviewAnchor,
    },
    Relocated {
        anchor: ReviewAnchor,
        confidence: AnchorConfidence,
        #[serde(rename = "lineShift")]
        line_shift: i64,
    },
    Orphaned {
        previous: ReviewAnchor,
        reason: AnchorOrphanReason,
        snippet: AnchorSnippet,
    },
}
