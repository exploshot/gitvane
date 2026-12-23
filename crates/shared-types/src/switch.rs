use crate::CheckoutOutcome;
use crate::stash::StashEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DirtySwitchKind {
    Checkout,
    Merge,
    PullRebase,
    PullRequestCheckout,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct DirtySwitchAnalysisRequest {
    pub kind: DirtySwitchKind,
    pub target: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirtySwitchBlockers {
    pub kind: DirtySwitchKind,
    pub target: String,
    pub head_oid: String,
    pub blocking_tracked_paths: Vec<String>,
    pub overwritten_untracked_paths: Vec<String>,
    pub carry_available: bool,
    pub submodule_changes: bool,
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
    pub expected_head_oid: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchWithChangesOutcome {
    pub checkout: CheckoutOutcome,
    pub stash: Option<StashEntry>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchReturnOutcome {
    pub stash_oid: String,
    pub applied: bool,
}
