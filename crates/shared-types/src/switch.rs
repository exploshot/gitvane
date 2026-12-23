use crate::CheckoutOutcome;
use crate::stash::StashEntry;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct DirtySwitchAnalysisRequest {
    pub target: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirtySwitchBlockers {
    pub blocking_tracked_paths: Vec<String>,
    pub overwritten_untracked_paths: Vec<String>,
    pub carry_available: bool,
    pub checked_out_elsewhere: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SwitchChangesChoice {
    Carry,
    StashAndSwitch,
    StashAndReturn,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct SwitchWithChangesRequest {
    pub target: String,
    pub choice: SwitchChangesChoice,
    #[serde(default)]
    pub include_untracked: bool,
    pub expected_head_oid: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchWithChangesOutcome {
    pub checkout: CheckoutOutcome,
    pub stash: Option<StashEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SwitchReturnStatus {
    Applied,
    AppliedEntryKept,
    Kept,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchReturnOutcome {
    pub stash_oid: String,
    pub status: SwitchReturnStatus,
}
