use crate::CheckoutOutcome;
use crate::stash::StashEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SwitchChangesChoice {
    Unspecified,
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
    pub expected_branch: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchWithChangesOutcome {
    pub checkout: CheckoutOutcome,
    pub stash: Option<StashEntry>,
    pub switch_return: Option<SwitchReturnOutcome>,
    pub post_checkout_warning: Option<String>,
}

impl SwitchWithChangesOutcome {
    pub fn stash_left_aside(&self) -> Option<&StashEntry> {
        self.stash.as_ref().filter(|stash| {
            !self.switch_return.as_ref().is_some_and(|returned| returned.stash_oid == stash.oid)
        })
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl SwitchReturnOutcome {
    pub fn keeps_stash(&self) -> bool {
        !matches!(self.status, SwitchReturnStatus::Applied)
    }
}
