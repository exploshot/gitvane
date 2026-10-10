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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogEntry {
    pub oid: String,
    pub subject: String,
    pub breaking: bool,
    pub breaking_note: Option<String>,
    pub ticket_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogGroup {
    pub kind: String,
    pub scope: Option<String>,
    pub commits: Vec<ChangelogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogReport {
    pub from_ref: String,
    pub to_ref: String,
    pub groups: Vec<ChangelogGroup>,
    pub breaking_changes: Vec<ChangelogEntry>,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CouplingCommit {
    pub oid: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CouplingSnapshot {
    pub head: String,
    pub commits: Vec<CouplingCommit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct CouplingRelation {
    pub path: String,
    pub companion: String,
    pub support: u32,
    pub path_commits: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CouplingReport {
    Ready {
        #[serde(rename = "windowCommits")]
        window_commits: u32,
        #[serde(rename = "eligibleCommits")]
        eligible_commits: u32,
        #[serde(rename = "observedPaths")]
        observed_paths: Vec<String>,
        #[serde(rename = "unobservedPaths")]
        unobserved_paths: Vec<String>,
        relations: Vec<CouplingRelation>,
        missing: Vec<CouplingRelation>,
    },
    Unavailable {
        reason: CouplingUnavailableReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CouplingUnavailableReason {
    Repository,
    Cache,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum GraphHeatMetric {
    Churn,
    FilesChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphHeatPoint {
    pub position: u64,
    pub value: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphHeatRange {
    pub snapshot: String,
    pub start: u64,
    pub metric: GraphHeatMetric,
    pub points: Vec<GraphHeatPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateBin {
    pub start_timestamp: i64,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateMap {
    pub snapshot: String,
    pub indexed_count: u64,
    pub earliest_timestamp: i64,
    pub latest_timestamp: i64,
    pub bins: Vec<GraphDateBin>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateSelection {
    pub snapshot: String,
    pub indexed_count: u64,
    pub from_timestamp: i64,
    pub to_timestamp: i64,
    pub first_position: Option<u64>,
    pub last_position: Option<u64>,
}
