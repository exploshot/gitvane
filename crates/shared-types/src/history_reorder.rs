use crate::RebasePlan;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HistoryReorderRefusal {
    NoUpstream,
    BehindUpstream,
    NoRange,
    MergeCommit {
        #[serde(rename = "mergeOid")]
        merge_oid: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum HistoryReorderRowRefusal {
    Published,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HistoryReorderRow {
    pub commit_oid: String,
    pub refusal: Option<HistoryReorderRowRefusal>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HistoryReorderPreflight {
    Refused { reason: HistoryReorderRefusal },
    Reorderable { plan: RebasePlan, rows: Vec<HistoryReorderRow> },
}
