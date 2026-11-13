#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeListing {
    pub entries: Vec<SubtreeEntry>,
    pub complete: bool,
    pub malformed_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredSubtreeRemote {
    pub name: String,
    pub url: String,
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeAddRequest {
    pub prefix: String,
    pub remote_url: String,
    pub git_ref: String,
    pub squash: bool,
    #[serde(skip)]
    #[specta(skip)]
    pub configured_remote: Option<ConfiguredSubtreeRemote>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SubtreePushRequest {
    pub prefix: String,
    pub remote_url: String,
    pub git_ref: String,
    #[serde(skip)]
    #[specta(skip)]
    pub configured_remote: Option<ConfiguredSubtreeRemote>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SubtreePullRequest {
    pub prefix: String,
    pub remote_url: String,
    pub git_ref: String,
    pub squash: bool,
    #[serde(skip)]
    #[specta(skip)]
    pub configured_remote: Option<ConfiguredSubtreeRemote>,
}
