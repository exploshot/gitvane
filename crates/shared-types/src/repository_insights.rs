use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipGapFile {
    pub path: String,
    pub commit_count: u32,
    pub insertions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipGapDirectory {
    pub path: String,
    pub uncovered_hotspot_files: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OwnershipGaps {
    Available {
        since: i64,
        codeowners_path: Option<String>,
        files: Vec<OwnershipGapFile>,
        directories: Vec<OwnershipGapDirectory>,
    },
    IndexBuilding,
    SnapshotReplaced,
    Unavailable {
        reason: String,
    },
    RepositoryUnavailable {
        reason: String,
    },
}
