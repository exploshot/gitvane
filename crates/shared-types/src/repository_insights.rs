use serde::{Deserialize, Serialize};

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
#[serde(tag = "status", rename_all = "camelCase")]
pub enum CouplingReport {
    Ready {
        window_commits: u32,
        eligible_commits: u32,
        observed_paths: Vec<String>,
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
