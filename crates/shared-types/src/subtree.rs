#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeEntry {
    pub prefix: String,
    pub split_commit: Option<String>,
    pub mainline_commit: Option<String>,
    pub remote_hint: Option<String>,
    pub last_sync_commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeAddRequest {
    pub prefix: String,
    pub remote_url: String,
    pub git_ref: String,
    pub squash: bool,
    #[serde(default)]
    pub address_confirmed: bool,
    #[serde(skip)]
    pub configured_remote: Option<ConfiguredSubtreeRemote>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreePushRequest {
    pub prefix: String,
    pub remote_url: String,
    pub git_ref: String,
    #[serde(default)]
    pub lfs_allowed: Vec<crate::LfsAllowance>,
    #[serde(skip)]
    pub configured_remote: Option<ConfiguredSubtreeRemote>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreePullRequest {
    pub prefix: String,
    pub remote_url: String,
    pub git_ref: String,
    pub squash: bool,
    #[serde(default)]
    pub address_confirmed: bool,
    #[serde(skip)]
    pub configured_remote: Option<ConfiguredSubtreeRemote>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeProvenanceSkips {
    pub malformed_trailers: usize,
    pub missing_split_tips: usize,
    pub unpeelable_refs: usize,
}

const SKIPPED_MALFORMED_TRAILERS: &str = "commits with unreadable subtree metadata";
const SKIPPED_MISSING_SPLIT_TIPS: &str = "recorded upstream commits missing from this repository";
const SKIPPED_UNPEELABLE_REFS: &str = "refs that do not point at a commit";

impl SubtreeProvenanceSkips {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn lines(&self) -> Vec<String> {
        [
            (self.malformed_trailers, SKIPPED_MALFORMED_TRAILERS),
            (self.missing_split_tips, SKIPPED_MISSING_SPLIT_TIPS),
            (self.unpeelable_refs, SKIPPED_UNPEELABLE_REFS),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, label)| format!("{count} {label}"))
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreePushOutcome {
    pub split_commit: String,
    pub skipped: SubtreeProvenanceSkips,
    pub warnings: Vec<crate::PushWarning>,
}
