mod registry;

use std::collections::BTreeMap;

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{DependencyInsight, Ecosystem, MAX_DEPENDENCY_INSIGHTS};

use crate::inventory::LockGraphs;
use crate::{cargo, npm};
use registry::{CargoConfig, Configuration, NpmConfig};

pub use registry::{
    MAX_CONFIG_BYTES, MAX_CONFIG_DEPTH, MAX_CONFIG_ENTRIES, MAX_CONFIG_LINE_BYTES, MAX_CONFIG_NODES,
};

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
    analyze_with_cargo_parser(documents, ecosystems, &mut cargo::StandardCargoDocumentParser)
}

pub(crate) fn analyze_recording(
    documents: &BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
    graphs: &mut LockGraphs,
) -> Result<Vec<DependencyInsight>> {
    collect(documents, ecosystems, &mut cargo::StandardCargoDocumentParser, Some(graphs))
}

pub fn analyze_with_cargo_parser(
    documents: &BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
    parser: &mut impl cargo::CargoDocumentParser,
) -> Result<Vec<DependencyInsight>> {
    collect(documents, ecosystems, parser, None)
}

fn collect(
    documents: &BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
    parser: &mut impl cargo::CargoDocumentParser,
    mut graphs: Option<&mut LockGraphs>,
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
    let mut cargo_cache = cargo::CargoDocumentCache::default();
    for (path, bytes) in documents {
        let name = path.rsplit('/').next();
        let mut rows = if name == Some(CARGO_MANIFEST) && ecosystems.contains(&Ecosystem::CratesIo)
        {
            if cargo_cache.unreadable_member(path) {
                continue;
            }
            let text = text(bytes)?;
            let mut root = directory(path);
            let mut workspace = None;
            for ancestor in ancestors(path) {
                let candidate = join(ancestor, CARGO_MANIFEST);
                if let Some(content) = documents.get(&candidate) {
                    let content = self::text(content)?;
                    if cargo_cache.has_workspace(content, &candidate, parser)? {
                        root = ancestor;
                        workspace = Some(content);
                        break;
                    }
                }
            }
            let lock_path = join(root, CARGO_LOCK);
            let lock = documents.get(&lock_path).map(|bytes| self::text(bytes)).transpose()?;
            let mut rows = cargo::analyze_cargo_cached(
                cargo::CargoAnalysisInput {
                    manifest_path: path,
                    manifest_text: text,
                    workspace_root: root,
                    workspace_manifest: workspace,
                    lockfile: lock.map(|text| cargo::CargoLockfile { path: &lock_path, text }),
                },
                &mut cargo_cache,
                parser,
                Some(documents),
            )?;
            if let Some(graphs) = graphs.as_deref_mut() {
                cargo_cache.record_graphs(&rows, graphs)?;
            }
            let configured = Configuration::from_result(cargo_configuration(documents, path));
            let workspace_configured = Configuration::from_result(cargo_configuration(
                documents,
                &join(root, CARGO_MANIFEST),
            ));
            for row in &mut rows {
                let redirected = match (&configured, &workspace_configured) {
                    (Configuration::Parsed(config), Configuration::Parsed(workspace)) => {
                        config.redirects(&row.identity.name)
                            || workspace.redirects(&row.identity.name)
                    }
                    _ => true,
                };
                let reason = match (&configured, &workspace_configured) {
                    (Configuration::Invalid(error), _) => Some(error.to_string()),
                    (_, Configuration::Invalid(error)) => Some(error.to_string()),
                    _ => None,
                };
                if redirected {
                    registry::refuse(row, reason);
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
            let configured = Configuration::from_result(npm_configuration(documents, path));
            let context = registry_context(&configured);
            let workspace_path = match lock {
                Some(lock) => join(directory(lock.path), npm::NPM_MANIFEST_NAME),
                None => path.to_owned(),
            };
            let workspace_configured =
                Configuration::from_result(npm_configuration(documents, &workspace_path));
            let mut rows =
                npm::parse_manifest_recording(path, bytes, lock, &context, graphs.as_deref_mut())?;
            for row in &mut rows {
                let redirected = match (&configured, &workspace_configured) {
                    (Configuration::Parsed(config), Configuration::Parsed(workspace)) => {
                        config.redirects(&row.identity.name)
                            || workspace.redirects(&row.identity.name)
                    }
                    _ => true,
                };
                let reason = match (&configured, &workspace_configured) {
                    (Configuration::Invalid(error), _) => Some(error.to_string()),
                    (_, Configuration::Invalid(error)) => Some(error.to_string()),
                    _ => None,
                };
                if redirected {
                    registry::refuse(row, reason);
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

pub(crate) fn text(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| invalid(INPUT_INVALID))
}

fn directory(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

fn join(root: &str, name: &str) -> String {
    if root.is_empty() { name.to_owned() } else { format!("{root}/{name}") }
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

fn npm_configuration(documents: &BTreeMap<String, Vec<u8>>, path: &str) -> Result<NpmConfig> {
    let mut config = NpmConfig::default();
    for root in ancestors(path).into_iter().rev() {
        if let Some(bytes) = documents.get(&join(root, NPM_CONFIG)) {
            config.merge(bytes)?;
        }
    }
    Ok(config)
}

fn cargo_configuration(documents: &BTreeMap<String, Vec<u8>>, path: &str) -> Result<CargoConfig> {
    let mut config = CargoConfig::default();
    for root in ancestors(path).into_iter().rev() {
        for name in CARGO_CONFIG {
            if let Some(bytes) = documents.get(&join(root, name)) {
                config.merge(bytes)?;
                break;
            }
        }
    }
    Ok(config)
}

fn registry_context(configured: &Configuration<NpmConfig>) -> npm::RegistryContext {
    match configured {
        Configuration::Parsed(config) => config.context(),
        Configuration::Invalid(_) => npm::RegistryContext::default(),
    }
}
