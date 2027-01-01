use std::collections::{BTreeMap, BTreeSet};

use shared_errors::Result;
use shared_types::{
    DependencyInsight, DependencyInsightStatus, DependencyUnsupportedReason, PackageSource,
    ReleaseState, ResolutionState,
};
use text_sources::copy;

use super::invalid;

pub const MAX_CONFIG_BYTES: usize = 64 * 1024;
pub const MAX_CONFIG_ENTRIES: usize = 512;
pub const MAX_CONFIG_LINE_BYTES: usize = 4096;
pub const MAX_CONFIG_DEPTH: usize = 16;
pub const MAX_CONFIG_NODES: usize = 2048;
const NPM_REGISTRY: &str = "registry";
const NPM_SCOPE_SUFFIX: &str = ":registry";
const YARN_REGISTRY: &str = "npmRegistryServer";
const YARN_SCOPES: &str = "npmScopes";
const PUBLIC_NPM: [&str; 2] = ["https://registry.npmjs.org", "https://registry.npmjs.org/"];
const CRATES_IO: &str = "crates-io";
const PUBLIC_CARGO: [&str; 2] =
    ["https://github.com/rust-lang/crates.io-index", "sparse+https://index.crates.io/"];
const CONFIG_INCLUDE: &str = "include";
const MAX_SOURCE_LOCATION_COUNT: usize = 1;
const SOURCE_LOCATIONS: [&str; 4] = ["registry", "directory", "local-registry", "git"];
const SOURCE_KEYS: [&str; 8] =
    ["registry", "directory", "local-registry", "git", "replace-with", "branch", "tag", "rev"];
const NPM_INDIRECTION: [&str; 4] = ["userconfig", "globalconfig", "prefix", "include"];

const _: () = assert!(MAX_CONFIG_LINE_BYTES <= MAX_CONFIG_BYTES);
const _: () = assert!(MAX_CONFIG_DEPTH < MAX_CONFIG_NODES);
const _: () = assert!(MAX_CONFIG_ENTRIES <= crate::npm::MAX_NPM_REGISTRY_SCOPES);

pub enum Configuration<T> {
    Parsed(T),
    Invalid,
}

impl<T> Configuration<T> {
    pub fn from_result(result: Result<T>) -> Self {
        match result {
            Ok(value) => Self::Parsed(value),
            Err(_) => Self::Invalid,
        }
    }
}

#[derive(Default)]
pub struct NpmConfig {
    default: Option<bool>,
    scopes: BTreeMap<String, bool>,
}

impl NpmConfig {
    pub fn merge(&mut self, bytes: &[u8]) -> Result<()> {
        let text = bounded_text(bytes)?;
        let mut entries = 0;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            entries += 1;
            if entries > MAX_CONFIG_ENTRIES || line.len() > MAX_CONFIG_LINE_BYTES {
                return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))?;
            let key = key.trim();
            if key.is_empty()
                || key.contains(['[', ']', '\\', '"', '\'', '$'])
                || key.chars().any(char::is_whitespace)
            {
                return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
            }
            if NPM_INDIRECTION.contains(&key) {
                return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
            }
            if key == NPM_REGISTRY {
                self.default = Some(narrowed(self.default, npm_public(value)));
            } else if let Some(scope) = key.strip_suffix(NPM_SCOPE_SUFFIX) {
                if !valid_scope(scope) {
                    return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
                }
                let public = narrowed(self.scopes.get(scope).copied(), npm_public(value));
                self.scopes.insert(scope.to_owned(), public);
                if self.scopes.len() > MAX_CONFIG_ENTRIES {
                    return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
                }
            }
        }
        Ok(())
    }

    pub fn merge_yarn(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        let text = bounded_text(bytes)?;
        let root = crate::npm::yaml_object(path, text.as_bytes())?;
        if root.len() > MAX_CONFIG_ENTRIES {
            return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
        }
        if let Some(server) = root.get(YARN_REGISTRY) {
            self.default = Some(narrowed(self.default, npm_public(yarn_server(server)?)));
        }
        if let Some(scopes) = root.get(YARN_SCOPES) {
            let scopes = scopes
                .as_object()
                .ok_or_else(|| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))?;
            for (name, settings) in scopes {
                let scope = format!("@{name}");
                if !valid_scope(&scope) {
                    return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
                }
                let settings = settings
                    .as_object()
                    .ok_or_else(|| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))?;
                if let Some(server) = settings.get(YARN_REGISTRY) {
                    let public = narrowed(
                        self.scopes.get(&scope).copied(),
                        npm_public(yarn_server(server)?),
                    );
                    self.scopes.insert(scope, public);
                }
                if self.scopes.len() > MAX_CONFIG_ENTRIES {
                    return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
                }
            }
        }
        Ok(())
    }

    pub fn overlay(&mut self, nearer: Self) {
        if nearer.default.is_some() {
            self.default = nearer.default;
        }
        self.scopes.extend(nearer.scopes);
    }

    pub fn context(&self) -> crate::npm::RegistryContext {
        let provenance = |public: bool| {
            if public {
                crate::npm::RegistryProvenance::PublicNpm
            } else {
                crate::npm::RegistryProvenance::Unknown
            }
        };
        crate::npm::RegistryContext {
            default: match self.default {
                Some(public) => provenance(public),
                None => crate::npm::RegistryProvenance::Unknown,
            },
            scopes: self
                .scopes
                .iter()
                .map(|(scope, public)| (scope.clone(), provenance(*public)))
                .collect(),
        }
    }
}

fn narrowed(existing: Option<bool>, public: bool) -> bool {
    public && existing.is_none_or(|existing| existing)
}

fn yarn_server(value: &serde_json::Value) -> Result<&str> {
    let value = value.as_str().ok_or_else(|| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))?;
    if value.is_empty() || value.len() > MAX_CONFIG_LINE_BYTES {
        return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
    }
    Ok(value)
}

fn npm_public(value: &str) -> bool {
    let value = value.trim();
    let value = match value.strip_prefix('"').and_then(|text| text.strip_suffix('"')) {
        Some(value) => value,
        None => match value.strip_prefix('\'').and_then(|text| text.strip_suffix('\'')) {
            Some(value) => value,
            None => value,
        },
    };
    PUBLIC_NPM.contains(&value)
}

fn valid_scope(scope: &str) -> bool {
    scope.strip_prefix('@').is_some_and(|name| {
        !name.is_empty()
            && !name.starts_with(['.', '_'])
            && name.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')
            })
    })
}

#[derive(Default)]
struct CargoSource {
    replacement: Option<String>,
    location: Option<bool>,
    location_kind: Option<String>,
}

#[derive(Default)]
pub struct CargoConfig {
    sources: BTreeMap<String, CargoSource>,
    registries: BTreeMap<String, bool>,
    patches: BTreeSet<String>,
}

impl CargoConfig {
    pub fn merge(&mut self, bytes: &[u8]) -> Result<()> {
        let text = bounded_text(bytes)?;
        let value: toml::Value =
            toml::from_str(text).map_err(|_| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))?;
        bounded_structure(&value)?;
        let table =
            value.as_table().ok_or_else(|| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))?;
        if table.contains_key(CONFIG_INCLUDE) {
            return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
        }
        if let Some(paths) = table.get("paths") {
            let paths = paths
                .as_array()
                .ok_or_else(|| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))?;
            if !paths.is_empty() {
                return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
            }
        }
        if let Some(value) = table.get("source") {
            for (name, value) in as_table(value)? {
                let fields = as_table(value)?;
                if fields.keys().any(|key| !SOURCE_KEYS.contains(&key.as_str())) {
                    return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
                }
                let source = self.sources.entry(name.clone()).or_default();
                if let Some(replacement) = fields.get("replace-with") {
                    source.replacement = Some(as_string(replacement)?.to_owned());
                }
                let mut locations = 0;
                for key in SOURCE_LOCATIONS {
                    if let Some(location) = fields.get(key) {
                        locations += 1;
                        let location = as_string(location)?;
                        if source.location_kind.as_deref().is_some_and(|previous| previous != key) {
                            return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
                        }
                        source.location_kind = Some(key.to_owned());
                        source.location =
                            Some(key == "registry" && PUBLIC_CARGO.contains(&location));
                    }
                }
                if locations > MAX_SOURCE_LOCATION_COUNT {
                    return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
                }
            }
        }
        if let Some(value) = table.get("registries") {
            for (name, value) in as_table(value)? {
                if let Some(index) = as_table(value)?.get("index") {
                    self.registries.insert(name.clone(), PUBLIC_CARGO.contains(&as_string(index)?));
                }
            }
        }
        if let Some(value) = table.get("registry")
            && let Some(index) = as_table(value)?.get("index")
        {
            self.registries.insert(CRATES_IO.to_owned(), PUBLIC_CARGO.contains(&as_string(index)?));
        }
        if let Some(value) = table.get("patch") {
            for (registry, patches) in as_table(value)? {
                if registry == CRATES_IO || PUBLIC_CARGO.contains(&registry.as_str()) {
                    for (name, patch) in as_table(patches)? {
                        let fields = as_table(patch)?;
                        let package = match fields.get("package") {
                            Some(value) => as_string(value)?,
                            None => name,
                        };
                        self.patches.insert(package.to_owned());
                    }
                }
            }
        }
        if self.sources.len() > MAX_CONFIG_ENTRIES
            || self.registries.len() > MAX_CONFIG_ENTRIES
            || self.patches.len() > MAX_CONFIG_ENTRIES
        {
            return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
        }
        Ok(())
    }
}

pub trait Redirects {
    fn redirects(&self, name: &str) -> bool;
}

#[derive(Default)]
pub struct PrivateSource {
    pub private: bool,
}

impl Redirects for PrivateSource {
    fn redirects(&self, _name: &str) -> bool {
        self.private
    }
}

impl Redirects for NpmConfig {
    fn redirects(&self, name: &str) -> bool {
        let scoped = name.split_once('/').and_then(|(scope, _)| self.scopes.get(scope));
        matches!(scoped.copied().or(self.default), Some(false))
    }
}

impl Redirects for CargoConfig {
    fn redirects(&self, name: &str) -> bool {
        if self.patches.contains(name) || self.registries.get(CRATES_IO) == Some(&false) {
            return true;
        }
        let mut current = CRATES_IO;
        let mut visited = BTreeSet::new();
        loop {
            if !visited.insert(current) || visited.len() > MAX_CONFIG_ENTRIES {
                return true;
            }
            match self.sources.get(current) {
                Some(source) => {
                    if let Some(replacement) = &source.replacement {
                        current = replacement;
                    } else {
                        return match source.location {
                            Some(public) => !public,
                            None => current != CRATES_IO,
                        };
                    }
                }
                None => {
                    return match self.registries.get(current) {
                        Some(public) => !public,
                        None => current != CRATES_IO,
                    };
                }
            }
        }
    }
}

pub fn refuse_redirected<T: Redirects>(
    rows: &mut [DependencyInsight],
    configured: &Configuration<T>,
    workspace: &Configuration<T>,
) {
    let reason = match (configured, workspace) {
        (Configuration::Invalid, _) | (_, Configuration::Invalid) => {
            DependencyUnsupportedReason::RegistryConfigurationInvalid
        }
        _ => DependencyUnsupportedReason::RegistryRedirected,
    };
    for row in rows {
        if redirected(configured, workspace, &row.identity.name) {
            refuse(row, reason);
        }
    }
}

pub fn redirected<T: Redirects>(
    configured: &Configuration<T>,
    workspace: &Configuration<T>,
    name: &str,
) -> bool {
    match (configured, workspace) {
        (Configuration::Parsed(config), Configuration::Parsed(workspace)) => {
            config.redirects(name) || workspace.redirects(name)
        }
        _ => true,
    }
}

fn refuse(row: &mut DependencyInsight, reason: DependencyUnsupportedReason) {
    if matches!(row.identity.source, PackageSource::Registry | PackageSource::Unsupported) {
        row.identity.source = PackageSource::Unsupported;
        row.resolution_state = ResolutionState::UnsupportedSource;
        row.status = DependencyInsightStatus::Unsupported;
        row.resolved = None;
        row.releases.state = ReleaseState::Unsupported;
        row.unsupported_reason = Some(reason);
    }
}

fn bounded_text(bytes: &[u8]) -> Result<&str> {
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))?;
    if text
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
    }
    Ok(text)
}

fn as_table(value: &toml::Value) -> Result<&toml::map::Map<String, toml::Value>> {
    value.as_table().ok_or_else(|| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))
}

fn as_string(value: &toml::Value) -> Result<&str> {
    let value = value.as_str().ok_or_else(|| invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS))?;
    if value.is_empty() || value.len() > MAX_CONFIG_LINE_BYTES {
        return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
    }
    Ok(value)
}

fn bounded_structure(value: &toml::Value) -> Result<()> {
    let mut pending = vec![(value, 0)];
    let mut count = 0;
    while let Some((node, depth)) = pending.pop() {
        count += 1;
        if count > MAX_CONFIG_NODES || depth > MAX_CONFIG_DEPTH {
            return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
        }
        match node {
            toml::Value::Table(table) => {
                pending.extend(table.values().map(|value| (value, depth + 1)))
            }
            toml::Value::Array(array) => {
                pending.extend(array.iter().map(|value| (value, depth + 1)))
            }
            _ => {}
        }
        if pending.len() > MAX_CONFIG_NODES {
            return Err(invalid(copy::INVALID_CONFIG_DEPENDENCY_INSIGHTS));
        }
    }
    Ok(())
}
