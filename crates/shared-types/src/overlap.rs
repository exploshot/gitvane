#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChangedLineRange {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFileRanges {
    pub path: String,
    pub ranges: Vec<ChangedLineRange>,
    pub whole_file: bool,
    pub ranges_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeChangedRanges {
    pub files: Vec<ChangedFileRanges>,
    pub files_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeOverlap {
    pub left_owner: String,
    pub right_owner: String,
    pub path: String,
    pub left_ranges: Vec<ChangedLineRange>,
    pub right_ranges: Vec<ChangedLineRange>,
    pub whole_file: bool,
    pub relation: OverlapRelation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum OverlapRelation {
    Sibling,
    ParentChild,
    JoinParent,
    Unrelated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum OverlapUnavailableReason {
    Missing,
    CannotOpen,
    MissingBranch,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OverlapUnavailable {
    pub owner: String,
    pub reason: OverlapUnavailableReason,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OverlapTruncated {
    pub owner: String,
    pub files: bool,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeOverlapReport {
    pub generation: String,
    pub overlaps: Vec<WorktreeOverlap>,
    pub unavailable: Vec<OverlapUnavailable>,
    pub truncated: Vec<OverlapTruncated>,
}
