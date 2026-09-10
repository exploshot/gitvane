#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackNodeStatus {
    Synced,
    NeedsRestack,
    Conflicted,
    Pushed,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackEntry {
    pub branch_name: String,
    pub pr_number: Option<u64>,
    pub base_branch: Option<String>,
    pub base_oid: String,
    pub tip_oid: String,
    pub status: StackNodeStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackDefinition {
    pub entries: Vec<StackEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum StackEntryOutcome {
    InSync,
    BaseMoved,
    TipMovedExternally,
    BaseMovedAndTipMovedExternally,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackReconciliation {
    pub branch_name: String,
    pub outcome: StackEntryOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedStackTip {
    pub branch_name: String,
    pub current_base_oid: String,
    pub current_tip_oid: String,
}
