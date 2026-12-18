use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use shared_errors::{DependencyInsightsRejection, Error, Result};

use crate::ProjectFileWrite;
use crate::dependency_insights::{
    DependencyIdentity, DependencyInsightStatus, DependencyRevision, MAX_DEPENDENCY_PATH_BYTES,
};

pub const MAX_DEPENDENCY_LICENSE_BYTES: usize = 256;
pub const MAX_USAGE_ROOTS: usize = 64;
pub const MAX_USAGES: usize = 2_000;
pub const MAX_USAGE_TEXT_BYTES: usize = 512;
pub const MAX_BUMP_FILES: usize = 4;
pub const MAX_TREE_NODES: usize = 20_000;
pub const MAX_PATHS_PER_PACKAGE: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RiskSeverity {
    Unrated,
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyPath {
    pub hops: Vec<DependencyIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyTreeNode {
    pub identity: DependencyIdentity,
    pub version: String,
    pub depth: u32,
    pub children: Vec<u32>,
    pub status: DependencyInsightStatus,
    pub advisory_count: u32,
    pub license: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyTreeView {
    pub manifest: String,
    pub nodes: Vec<DependencyTreeNode>,
    pub roots: Vec<u32>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyRiskSummary {
    pub vulnerable_direct: u32,
    pub vulnerable_transitive: u32,
    pub by_severity: BTreeMap<RiskSeverity, u32>,
    pub outdated_major: u32,
    pub licences: BTreeMap<String, u32>,
    pub unknown_licence: u32,
    pub stale_latest: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyLocation {
    pub path: String,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyLocations {
    pub manifest: Option<DependencyLocation>,
    pub lockfile: Option<DependencyLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyUsageQuery {
    pub revision: Option<String>,
    pub identity: DependencyIdentity,
    pub roots: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageKind {
    Import,
    Require,
    Path,
    Reexport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyUsage {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub text: String,
    pub kind: UsageKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyUsageReport {
    pub usages: Vec<DependencyUsage>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BumpTarget {
    Fixed(String),
    Latest,
    Wanted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LockRewriteBlocker {
    LockfileAbsent,
    FormatUnsupported,
    ResolutionChanges,
    TransitiveTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum LockRewrite {
    Rewritten,
    ManifestOnly { reason: LockRewriteBlocker },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyBumpPlan {
    pub identity: DependencyIdentity,
    pub from: String,
    pub to: String,
    pub files: Vec<ProjectFileWrite>,
    pub lockfile: LockRewrite,
}

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: detail.to_owned(),
            detail: detail.to_owned(),
        },
    }
}

fn relative_path(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_DEPENDENCY_PATH_BYTES
        && !value.chars().any(char::is_control)
        && !value.contains(['\\', ':'])
        && value.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

impl DependencyUsageQuery {
    pub fn validated(&self) -> Result<&Self> {
        if let Some(revision) = &self.revision {
            DependencyRevision::try_new(revision.clone())?;
        }
        if self.roots.len() > MAX_USAGE_ROOTS || !self.roots.iter().all(|root| relative_path(root))
        {
            return Err(invalid("invalid dependency usage roots"));
        }
        Ok(self)
    }
}

impl DependencyBumpPlan {
    pub fn validated(&self) -> Result<&Self> {
        if self.files.is_empty()
            || self.files.len() > MAX_BUMP_FILES
            || !self.files.iter().all(|file| relative_path(&file.path))
            || self.to.is_empty()
            || self.to.len() > crate::dependency_insights::MAX_DEPENDENCY_VERSION_BYTES
        {
            return Err(invalid("invalid dependency bump plan"));
        }
        Ok(self)
    }
}

pub fn license_within_cap(license: &str) -> bool {
    !license.is_empty()
        && license.len() <= MAX_DEPENDENCY_LICENSE_BYTES
        && !license.chars().any(char::is_control)
}
