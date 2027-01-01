use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::*;
use shared_types::license_within_cap;

use crate::revision::{
    ancestors, check_declaration, constrained, declared_row, directory, identified, invalid_at,
    join, resolved_row, text, unlocked_on_lock_failure,
};
use crate::sbom::public;

const MAX_CPP_BYTES: usize = 4 * 1024 * 1024;
const REQUIRE_SECTIONS: [&str; 4] =
    ["requires", "tool_requires", "build_requires", "test_requires"];
const LOCK_SECTIONS: [&str; 4] =
    ["requires", "build_requires", "python_requires", "config_requires"];
const VERSION_KEYS: [&str; 4] = ["version", "version-semver", "version-date", "version-string"];
const EMBEDDED_CONFIGURATION: [&str; 2] = ["vcpkg-configuration", "configuration"];
const MINIMUM_KEY: &str = "version>=";
const DEPENDENCIES: &str = "dependencies";
const OVERRIDES: &str = "overrides";
const OVERLAY_PORTS: &str = "overlay-ports";
const PORT_NAME: &str = "name";
const PORT_LICENSE: &str = "license";
const INDIRECT: &str = "indirect";
const RANGE_MARK: char = '[';
const INVALID_REFERENCE: &str = "invalid Conan reference";
const INVALID_NAME: &str = "C++ package name or version is invalid";
const INVALID_DOCUMENT: &str = "invalid or oversized C++ package file";
const UNREAD_RECIPE: &str = "conanfile.py is code and is not read; there is no conan.lock";

type Documents = BTreeMap<String, Vec<u8>>;
type Lock<'a> = Option<(&'a str, &'a [u8])>;

#[derive(Clone, Copy)]
pub(crate) enum Requirement<'a> {
    Pinned(&'a str),
    AtLeast(&'a str),
    Any,
}

impl Requirement<'_> {
    pub(crate) fn written(self) -> String {
        match self {
            Self::Pinned(version) => version.to_owned(),
            Self::AtLeast(minimum) => format!(">={minimum}"),
            Self::Any => String::new(),
        }
    }
}

struct Found<'a> {
    path: &'a str,
    rows: Vec<DependencyInsight>,
    seen: BTreeSet<(String, String, Option<String>)>,
}

impl<'a> Found<'a> {
    fn new(path: &'a str) -> Self {
        Self { path, rows: Vec::new(), seen: BTreeSet::new() }
    }

    fn push(
        &mut self,
        (ecosystem, name, source): (Ecosystem, &str, PackageSource),
        (raw, section): (&str, &str),
        version: Option<(&str, &str)>,
    ) -> Result<()> {
        check_declaration(self.path, (name, Some(raw)), self.rows.len(), INVALID_NAME)?;
        let pinned = version.map(|(version, _)| version.to_owned());
        if !self.seen.insert((name.to_owned(), section.to_owned(), pinned)) {
            return Ok(());
        }
        let row = declared_row(
            identified((ecosystem, name, source), self.path),
            constrained(raw, ConstraintKind::Range, section),
        );
        self.rows.push(match version {
            Some((version, file)) => {
                check_declaration(self.path, (name, Some(version)), 0, INVALID_NAME)?;
                resolved_row(row, version, file)
            }
            None => row,
        });
        Ok(())
    }
}

fn bounded<'a>(path: &str, bytes: &'a [u8]) -> Result<&'a str> {
    if bytes.len() > MAX_CPP_BYTES {
        return Err(invalid_at(path, INVALID_DOCUMENT));
    }
    text(path, bytes)
}

fn object(path: &str, bytes: &[u8]) -> Result<Value> {
    serde_json::from_str::<Value>(bounded(path, bytes)?.trim_start_matches('\u{feff}'))
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| invalid_at(path, INVALID_DOCUMENT))
}

fn reference(raw: &str) -> Option<(&str, &str)> {
    let package = raw.split(['#', '%', '@']).next()?;
    let (name, version) = package.split_once('/')?;
    (!name.is_empty() && !version.is_empty() && !version.contains('/')).then_some((name, version))
}

fn lock_references(path: &str, bytes: &[u8]) -> Result<Vec<String>> {
    let failed = || Error::DependencyInsights {
        reason: DependencyInsightsRejection::LockfileParseFailed {
            lockfile: path.to_owned(),
            detail: INVALID_DOCUMENT.to_owned(),
        },
    };
    let document = object(path, bytes).map_err(|_| failed())?;
    let nodes = document.pointer("/graph_lock/nodes").and_then(Value::as_object);
    let mut found = Vec::new();
    match nodes {
        Some(nodes) => {
            for node in nodes.values() {
                found.extend(node.get("ref").and_then(Value::as_str));
            }
        }
        None => {
            let mut sections = LOCK_SECTIONS.iter().filter_map(|key| document.get(key)).peekable();
            sections.peek().ok_or_else(failed)?;
            for section in sections {
                for entry in section.as_array().ok_or_else(failed)? {
                    found.push(entry.as_str().ok_or_else(failed)?);
                }
            }
        }
    }
    if found.iter().any(|raw| raw.contains('/') && reference(raw).is_none()) {
        return Err(failed());
    }
    Ok(found.into_iter().filter(|raw| raw.contains('/')).map(str::to_owned).collect())
}

fn required(source: &str) -> Vec<(&str, &str)> {
    let mut section = None;
    let mut found = Vec::new();
    let lines = source.trim_start_matches('\u{feff}').lines();
    for written in lines.filter_map(|line| line.split(" #").next()).map(str::trim) {
        if written.is_empty() || written.starts_with('#') {
            continue;
        }
        match written.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            Some(header) => section = REQUIRE_SECTIONS.into_iter().find(|name| *name == header),
            None => found.extend(section.map(|section| (written, section))),
        }
    }
    found
}

fn conan(documents: &Documents, path: &str, lock: Lock<'_>) -> Result<Vec<DependencyInsight>> {
    let name = path.rsplit('/').next();
    let locked = match lock {
        Some((file, bytes)) => {
            lock_references(file, bytes)?.into_iter().map(|raw| (file, raw)).collect()
        }
        None => Vec::new(),
    };
    let mut found = Found::new(path);
    let mut declared = BTreeSet::new();
    if name == Some(CONAN_MANIFEST) {
        let bytes = documents.get(path).ok_or_else(|| invalid_at(path, INVALID_DOCUMENT))?;
        for (raw, section) in required(bounded(path, bytes)?) {
            let (package, version) =
                reference(raw).ok_or_else(|| invalid_at(path, INVALID_REFERENCE))?;
            let identity = (Ecosystem::Conan, package, PackageSource::Registry);
            declared.insert(package);
            let mut resolved = false;
            for (file, entry) in &locked {
                if let Some((_, version)) = reference(entry).filter(|(name, _)| *name == package) {
                    found.push(identity, (raw, section), Some((version, *file)))?;
                    resolved = true;
                }
            }
            if !resolved {
                let exact = lock.is_none() && !version.starts_with(RANGE_MARK);
                found.push(identity, (raw, section), exact.then_some((version, path)))?;
            }
        }
    } else if name == Some(CONAN_RECIPE) && lock.is_none() {
        return Err(invalid_at(path, UNREAD_RECIPE));
    }
    for (file, entry) in &locked {
        let Some((package, version)) = reference(entry) else { continue };
        if !declared.contains(package) {
            let section = if name == Some(CONAN_MANIFEST) { INDIRECT } else { CONAN_LOCK };
            let identity = (Ecosystem::Conan, package, PackageSource::Registry);
            found.push(identity, (entry, section), Some((version, *file)))?;
        }
    }
    Ok(found.rows)
}

fn public_registry(registry: &Value) -> bool {
    let repository = registry.get("repository").and_then(Value::as_str);
    match registry.get("kind").and_then(Value::as_str) {
        Some("builtin") => true,
        Some("git") => repository.is_some_and(|url| public(Ecosystem::Vcpkg, url)),
        _ => false,
    }
}

fn source_of(configured: Option<&Result<Value>>, name: &str) -> PackageSource {
    let configuration = match configured {
        None => return PackageSource::Registry,
        Some(Err(_)) => return PackageSource::PrivateRegistry,
        Some(Ok(configuration)) => configuration,
    };
    let claims = |registry: &&Value| {
        registry.get("packages").and_then(Value::as_array).is_some_and(|patterns| {
            patterns.iter().filter_map(Value::as_str).any(|pattern| {
                match pattern.strip_suffix('*') {
                    Some(prefix) => name.starts_with(prefix),
                    None => name == pattern,
                }
            })
        })
    };
    let registry = configuration
        .get("registries")
        .and_then(Value::as_array)
        .and_then(|registries| registries.iter().find(claims))
        .or_else(|| configuration.get("default-registry"));
    if configuration.is_object() && registry.is_none_or(public_registry) {
        PackageSource::Registry
    } else {
        PackageSource::PrivateRegistry
    }
}

fn configuration<'a>(
    documents: &Documents,
    path: &'a str,
    manifest: &Value,
) -> Option<(&'a str, Result<Value>)> {
    match EMBEDDED_CONFIGURATION.iter().find_map(|key| manifest.get(key)) {
        Some(embedded) => Some((directory(path), Ok(embedded.clone()))),
        None => ancestors(path).into_iter().find_map(|root| {
            let file = join(root, VCPKG_CONFIGURATION);
            documents.get(&file).map(|bytes| (root, object(&file, bytes)))
        }),
    }
}

fn below(base: &str, relative: &str) -> Option<String> {
    if relative.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = base.split('/').filter(|part| !part.is_empty()).collect();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn overlay_port(documents: &Documents, base: &str, overlay: &str, name: &str) -> Option<Value> {
    let folder = below(base, overlay)?;
    [folder.clone(), join(&folder, name)].into_iter().find_map(|port| {
        let file = join(&port, VCPKG_MANIFEST);
        let manifest = object(&file, documents.get(&file)?).ok()?;
        (manifest.get(PORT_NAME).and_then(Value::as_str) == Some(name)).then_some(manifest)
    })
}

fn port_license(documents: &Documents, base: &str, config: &Value, name: &str) -> Option<String> {
    let overlays = config.get(OVERLAY_PORTS)?.as_array()?;
    let port = overlays
        .iter()
        .filter_map(Value::as_str)
        .find_map(|overlay| overlay_port(documents, base, overlay, name))?;
    let license = port.get(PORT_LICENSE)?.as_str()?;
    license_within_cap(license).then(|| license.to_owned())
}

fn list<'a>(path: &str, value: &'a Value, key: &str) -> Result<&'a [Value]> {
    match value.get(key) {
        None => Ok(&[]),
        Some(entries) => {
            entries.as_array().map(Vec::as_slice).ok_or_else(|| invalid_at(path, INVALID_DOCUMENT))
        }
    }
}

fn pinned(entry: &Value) -> Option<(&str, String)> {
    let name = entry.get("name")?.as_str()?;
    let version = VERSION_KEYS.iter().find_map(|key| entry.get(key)?.as_str())?;
    Some(match entry.get("port-version").and_then(Value::as_u64) {
        Some(port) if port > 0 && !version.contains('#') => (name, format!("{version}#{port}")),
        _ => (name, version.to_owned()),
    })
}

fn vcpkg(documents: &Documents, path: &str, bytes: &[u8]) -> Result<Vec<DependencyInsight>> {
    let manifest = object(path, bytes)?;
    let configured = configuration(documents, path, &manifest);
    let source = |name: &str| source_of(configured.as_ref().map(|(_, config)| config), name);
    let mut overrides = BTreeMap::new();
    for entry in list(path, &manifest, OVERRIDES)? {
        let (name, version) = pinned(entry).ok_or_else(|| invalid_at(path, INVALID_DOCUMENT))?;
        overrides.insert(name, version);
    }
    let mut groups = vec![(DEPENDENCIES.to_owned(), list(path, &manifest, DEPENDENCIES)?)];
    for (feature, body) in manifest.get("features").and_then(Value::as_object).into_iter().flatten()
    {
        groups.push((format!("feature:{feature}"), list(path, body, DEPENDENCIES)?));
    }
    let mut found = Found::new(path);
    let mut declared = BTreeSet::new();
    for (section, entries) in &groups {
        for entry in *entries {
            let name = entry
                .as_str()
                .or_else(|| entry.get("name").and_then(Value::as_str))
                .ok_or_else(|| invalid_at(path, INVALID_DOCUMENT))?;
            let pinned = overrides.get(name).map(String::as_str);
            let minimum = entry.get(MINIMUM_KEY).and_then(Value::as_str);
            let requirement = match (pinned, minimum) {
                (Some(version), _) => Requirement::Pinned(version),
                (None, Some(minimum)) => Requirement::AtLeast(minimum),
                (None, None) => Requirement::Any,
            };
            declared.insert(name);
            let identity = (Ecosystem::Vcpkg, name, source(name));
            let version = pinned.map(|version| (version, path));
            found.push(identity, (&requirement.written(), section), version)?;
        }
    }
    for (name, version) in overrides.iter().filter(|(name, _)| !declared.contains(*name)) {
        let identity = (Ecosystem::Vcpkg, *name, source(name));
        found.push(identity, (version, OVERRIDES), Some((version, path)))?;
    }
    if let Some((base, Ok(config))) = &configured {
        for row in &mut found.rows {
            row.releases.license = port_license(documents, base, config, &row.identity.name);
        }
    }
    Ok(found.rows)
}

pub(crate) fn rows(
    documents: &Documents,
    ecosystems: &[Ecosystem],
    path: &str,
    notices: &mut Vec<DependencyNotice>,
) -> Option<Result<Vec<DependencyInsight>>> {
    let name = path.rsplit('/').next()?;
    let root = directory(path);
    let beside = |file: &str| documents.contains_key(&join(root, file));
    if name == VCPKG_MANIFEST && ecosystems.contains(&Ecosystem::Vcpkg) {
        return documents.get(path).map(|bytes| vcpkg(documents, path, bytes));
    }
    let declares = match name {
        CONAN_MANIFEST => true,
        CONAN_RECIPE => !beside(CONAN_MANIFEST),
        CONAN_LOCK => !beside(CONAN_MANIFEST) && !beside(CONAN_RECIPE),
        _ => false,
    };
    if !declares || !ecosystems.contains(&Ecosystem::Conan) {
        return None;
    }
    let lock = documents
        .get_key_value(&join(root, CONAN_LOCK))
        .map(|(file, bytes)| (file.as_str(), bytes.as_slice()));
    Some(unlocked_on_lock_failure(conan(documents, path, lock), path, notices, || {
        conan(documents, path, None)
    }))
}
