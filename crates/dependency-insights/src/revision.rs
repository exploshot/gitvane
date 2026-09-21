use std::collections::BTreeMap;

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{
    DependencyInsight, DependencyInsightStatus, Ecosystem, PackageSource, ResolutionState,
    MAX_DEPENDENCY_INSIGHTS,
};

use crate::{cargo, npm};

pub const MANIFEST_NAMES: [&str; 2] = ["Cargo.toml", "package.json"];
pub const RELATED_NAMES: [&str; 7] = [
    "Cargo.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    ".npmrc",
    "config",
    "config.toml",
];
pub const MAX_REVISION_DOCUMENTS: usize = 128;
pub const MAX_REVISION_BYTES: usize = 32 * 1024 * 1024;
const MAX_REVISION_DEPTH: usize = 32;
const NPM_CONFIG: &str = ".npmrc";
const CARGO_MANIFEST: &str = "Cargo.toml";
const CARGO_LOCK: &str = "Cargo.lock";
const CARGO_CONFIG: [&str; 2] = [".cargo/config", ".cargo/config.toml"];
const INPUT_INVALID: &str = "revision documents exceed bounds or are not valid UTF-8";
const AMBIGUOUS_LOCK: &str = "multiple lockfiles apply to the same manifest";
const INPUT_ID: &str = "dependency revision";

pub fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::ManifestParseFailed {
            manifest: INPUT_ID.to_owned(),
            detail: detail.to_owned(),
        },
    }
}

pub fn analyze(
    documents: &BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
) -> Result<Vec<DependencyInsight>> {
    if documents.len() > MAX_REVISION_DOCUMENTS {
        return Err(invalid(INPUT_INVALID));
    }
    let mut bytes = 0usize;
    for (path, content) in documents {
        if path.len() > shared_types::MAX_DEPENDENCY_PATH_BYTES
            || path.split('/').count() > MAX_REVISION_DEPTH
            || path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
            || path.contains(['\\', ':'])
            || path.chars().any(char::is_control)
        {
            return Err(invalid(INPUT_INVALID));
        }
        bytes = bytes.checked_add(content.len()).ok_or_else(|| invalid(INPUT_INVALID))?;
        if bytes > MAX_REVISION_BYTES {
            return Err(invalid(INPUT_INVALID));
        }
    }
    let mut result = Vec::new();
    for (path, bytes) in documents {
        let name = path.rsplit('/').next();
        let mut rows = if name == Some(CARGO_MANIFEST) && ecosystems.contains(&Ecosystem::CratesIo)
        {
            let text = text(bytes)?;
            let mut root = directory(path);
            let mut workspace = None;
            for ancestor in ancestors(path) {
                let candidate = join(ancestor, CARGO_MANIFEST);
                if let Some(content) = documents.get(&candidate) {
                    let content = self::text(content)?;
                    if cargo::has_workspace(content, &candidate)? {
                        root = ancestor;
                        workspace = Some(content);
                        break;
                    }
                }
            }
            let lock_path = join(root, CARGO_LOCK);
            let lock = documents.get(&lock_path).map(|bytes| self::text(bytes)).transpose()?;
            let mut rows = cargo::analyze_cargo(cargo::CargoAnalysisInput {
                manifest_path: path,
                manifest_text: text,
                workspace_root: root,
                workspace_manifest: workspace,
                lockfile: lock.map(|text| cargo::CargoLockfile { path: &lock_path, text }),
            })?;
            let configured = ancestors(path).iter().any(|root| {
                CARGO_CONFIG.iter().any(|name| documents.contains_key(&join(root, name)))
            });
            if configured {
                for row in &mut rows {
                    if row.identity.source == PackageSource::Registry {
                        row.identity.source = PackageSource::Unsupported;
                        row.resolution_state = ResolutionState::UnsupportedSource;
                        row.status = DependencyInsightStatus::Unsupported;
                        row.resolved = None;
                    }
                }
            }
            rows
        } else if name == Some(npm::NPM_MANIFEST_NAME) && ecosystems.contains(&Ecosystem::Npm) {
            let mut lock = None;
            for ancestor in ancestors(path) {
                for name in npm::NPM_LOCKFILE_NAMES {
                    let candidate = join(ancestor, name);
                    if let Some((path, bytes)) = documents.get_key_value(&candidate) {
                        if lock.is_some() {
                            return Err(invalid(AMBIGUOUS_LOCK));
                        }
                        lock = Some(npm::NpmLockfile { path, bytes });
                    }
                }
                if lock.is_some() {
                    break;
                }
            }
            let mut rows =
                npm::parse_manifest(path, bytes, lock, &npm::RegistryContext::default())?;
            if ancestors(path).iter().any(|root| documents.contains_key(&join(root, NPM_CONFIG))) {
                for row in &mut rows {
                    if row.identity.source == PackageSource::Registry {
                        row.identity.source = PackageSource::Unsupported;
                        row.resolution_state = ResolutionState::UnsupportedSource;
                        row.status = DependencyInsightStatus::Unsupported;
                        row.resolved = None;
                    }
                }
            }
            rows
        } else {
            continue;
        };
        if rows.len() > MAX_DEPENDENCY_INSIGHTS.saturating_sub(result.len()) {
            return Err(invalid(INPUT_INVALID));
        }
        result.append(&mut rows);
    }
    Ok(result)
}

fn text(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| invalid(INPUT_INVALID))
}

fn directory(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

fn join(root: &str, name: &str) -> String {
    if root.is_empty() {
        name.to_owned()
    } else {
        format!("{root}/{name}")
    }
}

fn ancestors(path: &str) -> Vec<&str> {
    let mut current = directory(path);
    let mut result = vec![current];
    while !current.is_empty() {
        current = directory(current);
        result.push(current);
    }
    result
}
