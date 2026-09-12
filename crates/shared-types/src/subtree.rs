#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeListing {
    pub entries: Vec<SubtreeEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeEntry {
    pub prefix: String,
    pub split_commit: Option<String>,
    pub mainline_commit: Option<String>,
    pub remote_hint: Option<String>,
    pub last_sync_commit: String,
}
