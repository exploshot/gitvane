use serde::{Deserialize, Serialize};
use shared_errors::{DependencyInsightsRejection, Error, Result};

use crate::ProjectFileWrite;
use crate::dependency_insights::{
    DependencyIdentity, DependencyInsightStatus, DependencyRevision, MAX_DEPENDENCY_PATH_BYTES,
    MAX_DEPENDENCY_VERSION_BYTES,
};

pub const MAX_DEPENDENCY_LICENSE_BYTES: usize = 256;
pub const MAX_USAGE_ROOTS: usize = 64;
pub const MAX_USAGES: usize = 2_000;
pub const MAX_USAGE_TEXT_BYTES: usize = 512;
pub const MAX_TREE_NODES: usize = 20_000;
pub const MAX_PATHS_PER_PACKAGE: usize = 64;
pub const MAX_BUMP_CONTENT_BYTES: usize = 4 * 1024 * 1024;
const BUMP_EXCLUDED_DIRECTORIES: [&str; 3] = ["node_modules", "vendor", "target"];
const BUMP_MANIFEST_NAMES: [&str; 2] = ["Cargo.toml", "package.json"];
const USAGE_ROOTS_INVALID: &str = "usage roots are not bounded repository-relative paths";
const BUMP_SINGLE_FILE: &str = "a bump rewrites exactly one manifest file";
const BUMP_CONTENT_OVER_CAP: &str = "bumped manifest exceeds the content cap";
const BUMP_PREIMAGE_MISSING: &str = "bumped manifest carries no preimage";
const BUMP_VERSION_INVALID: &str = "bump versions are empty, oversized or unchanged";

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyUsageReport {
    pub usages: Vec<DependencyUsage>,
    pub truncated: bool,
    pub not_declared: bool,
    pub skipped_files: u32,
    pub version_unclear: bool,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyBumpPlan {
    pub identity: DependencyIdentity,
    pub from: String,
    pub to: String,
    pub files: Vec<ProjectFileWrite>,
    pub lockfile: LockRewriteBlocker,
}

fn usage_invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::UsageQueryInvalid { detail: detail.to_owned() },
    }
}

fn bump_invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::BumpPlanInvalid { detail: detail.to_owned() },
    }
}

fn path_refused(path: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::BumpPathNotAllowed { path: path.to_owned() },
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
            return Err(usage_invalid(USAGE_ROOTS_INVALID));
        }
        Ok(self)
    }
}

impl DependencyBumpPlan {
    pub fn validated(&self) -> Result<&Self> {
        let [file] = self.files.as_slice() else {
            return Err(bump_invalid(BUMP_SINGLE_FILE));
        };
        if !relative_path(&file.path)
            || file.path.split('/').any(|part| BUMP_EXCLUDED_DIRECTORIES.contains(&part))
            || file.path != self.identity.manifest_path
            || !BUMP_MANIFEST_NAMES.iter().any(|name| basename(&file.path) == *name)
        {
            return Err(path_refused(&file.path));
        }
        if file.content.len() > MAX_BUMP_CONTENT_BYTES
            || file.preimage.as_ref().is_some_and(|text| text.len() > MAX_BUMP_CONTENT_BYTES)
        {
            return Err(bump_invalid(BUMP_CONTENT_OVER_CAP));
        }
        if file.preimage.is_none() {
            return Err(bump_invalid(BUMP_PREIMAGE_MISSING));
        }
        if !version_within_cap(&self.from) || !version_within_cap(&self.to) || self.from == self.to
        {
            return Err(bump_invalid(BUMP_VERSION_INVALID));
        }
        Ok(self)
    }
}

fn basename(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn version_within_cap(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_DEPENDENCY_VERSION_BYTES
        && !value.chars().any(char::is_control)
}

pub fn license_within_cap(license: &str) -> bool {
    !license.is_empty()
        && license.len() <= MAX_DEPENDENCY_LICENSE_BYTES
        && !license.chars().any(char::is_control)
}
