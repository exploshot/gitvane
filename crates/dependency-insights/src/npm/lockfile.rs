use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;
use shared_errors::Result;
use shared_types::dependency_insights::{
    MAX_DEPENDENCY_PATH_BYTES, MAX_DEPENDENCY_VERSION_BYTES, PackageSource,
};

use crate::inventory::{LockGraph, LockNode};

use super::{
    DEPENDENCIES, NpmLockfile, OPTIONAL_DEPENDENCIES, RegistryContext, document::Document,
    exact_version, source_from_specifier,
};

pub(crate) const PACKAGE_LOCK: &str = "package-lock.json";
pub(crate) const SHRINKWRAP_LOCK: &str = "npm-shrinkwrap.json";
pub(crate) const PNPM_LOCK: &str = "pnpm-lock.yaml";
const PNPM_SUPPORTED_MAJORS: [u64; 3] = [5, 6, 9];
const NPM_SUPPORTED_MAJORS: [u64; 3] = [1, 2, 3];
const NPM_LEGACY_MAJOR: u64 = 1;
const PNPM_LEGACY_MAJOR: u64 = 5;
const UNSUPPORTED_LOCKFILE: &str = "unsupported lockfile filename or version";
const INVALID_VERSION: &str = "lockfile dependency lacks a valid exact version";
const INVALID_ENTRY: &str = "invalid lockfile dependency entry";
const PACKAGES_KEY: &str = "packages";
const SNAPSHOTS_KEY: &str = "snapshots";
const PNPM_SNAPSHOT_MAJOR: u64 = 9;
const NPM_EDGE_SECTIONS: [&str; 2] = [DEPENDENCIES, OPTIONAL_DEPENDENCIES];
const NPM_LEGACY_EDGE_SECTIONS: [&str; 1] = ["requires"];
const NPM_ALIAS_PREFIX: &str = "npm:";
const NODE_MODULES: &str = "node_modules/";
const NESTED_NODE_MODULES: &str = "/node_modules/";
const PARENT_SEGMENT: &str = "..";
const PNPM_PEER_SEPARATOR: char = '(';
const PNPM_LEGACY_PEER_SEPARATOR: char = '_';
const PUBLIC_NPM_HOST: &str = "registry.npmjs.org";
const HTTPS_SCHEME: &str = "https";
const MAX_LEGACY_KEY_BYTES: usize = 16 * 1024 * 1024;
const MAX_LOCATE_BYTES: usize = 256 * 1024 * 1024;
const LOCK_LIMIT: &str = "lockfile dependency paths exceed the analysis limit";
const MAX_LOCKFILE_VERSION_COMPONENTS: usize = 2;
const PNPM_SETTINGS_KEY: &str = "settings";
const PNPM_IMPORTERS_KEY: &str = "importers";
const PNPM_ENV_IMPORTER_KEYS: [&str; 2] = ["configDependencies", "packageManagerDependencies"];
const PNPM_LINK_PREFIX: &str = "link:";
const NO_LOCKFILE_DOCUMENT: &str = "YAML stream holds no document";
const UNSELECTABLE_DOCUMENTS: &str =
    "multi-document lockfile needs exactly one environment and one project document";

#[derive(PartialEq, Eq)]
enum PnpmDocumentRole {
    Environment,
    Project,
}

pub(crate) struct ParsedLockfile<'a> {
    pub(super) document: Document<'a>,
    pub(super) root: &'a str,
    value: Value,
    kind: Kind,
}

enum Kind {
    Npm(u64),
    Pnpm(u64),
}

pub(super) struct Locked {
    pub name: String,
    pub version: Option<String>,
    pub source: PackageSource,
}

impl<'a> ParsedLockfile<'a> {
    pub(super) fn parse(input: NpmLockfile<'a>) -> Result<Self> {
        let document = Document { path: input.path, lockfile: true };
        let (root, file) = match input.path.rsplit_once('/') {
            Some((root, file)) => (root, file),
            None => ("", input.path),
        };
        let (value, pnpm) = match file {
            PACKAGE_LOCK | SHRINKWRAP_LOCK => (document.json(input.bytes)?, false),
            PNPM_LOCK => {
                (select_pnpm_document(document, document.yaml_documents(input.bytes)?)?, true)
            }
            _ => return Err(document.error(UNSUPPORTED_LOCKFILE)),
        };
        let object = document.object(&value)?;
        let version = document.required(object, "lockfileVersion")?;
        let text = match version {
            Value::String(value) => value.clone(),
            Value::Number(value) => value.to_string(),
            _ => return Err(document.error(UNSUPPORTED_LOCKFILE)),
        };
        if text.split('.').count() > MAX_LOCKFILE_VERSION_COMPONENTS
            || text
                .split('.')
                .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Err(document.error(UNSUPPORTED_LOCKFILE));
        }
        let major_text =
            text.split('.').next().ok_or_else(|| document.error(UNSUPPORTED_LOCKFILE))?;
        let major = major_text.parse::<u64>().map_err(|error| document.error(error))?;
        let kind = if pnpm && PNPM_SUPPORTED_MAJORS.contains(&major) {
            Kind::Pnpm(major)
        } else if !pnpm && NPM_SUPPORTED_MAJORS.contains(&major) && text == major.to_string() {
            Kind::Npm(major)
        } else {
            return Err(document.error(UNSUPPORTED_LOCKFILE));
        };
        let parsed = Self { document, root, value, kind };
        parsed.validate_shape()?;
        Ok(parsed)
    }

    fn validate_shape(&self) -> Result<()> {
        let object = self.document.object(&self.value)?;
        let required = match self.kind {
            Kind::Npm(NPM_LEGACY_MAJOR) => DEPENDENCIES,
            Kind::Npm(_) => PACKAGES_KEY,
            Kind::Pnpm(PNPM_LEGACY_MAJOR) if !object.contains_key(PNPM_IMPORTERS_KEY) => {
                return Ok(());
            }
            Kind::Pnpm(_) => PNPM_IMPORTERS_KEY,
        };
        self.document.object(self.document.required(object, required)?)?;
        Ok(())
    }

    pub(super) fn importer(&self, manifest_path: &str) -> Result<String> {
        let directory = match manifest_path.rsplit_once('/') {
            Some((directory, _)) => directory,
            None => "",
        };
        if directory == self.root {
            return Ok(String::new());
        }
        if self.root.is_empty() {
            return Ok(directory.to_owned());
        }
        directory
            .strip_prefix(self.root)
            .and_then(|suffix| suffix.strip_prefix('/'))
            .map(str::to_owned)
            .ok_or_else(|| self.document.error("manifest is outside the lockfile workspace"))
    }

    pub(crate) fn graph(
        &self,
        registry: &RegistryContext,
        truncated: &mut bool,
    ) -> Result<LockGraph> {
        let document = self.document;
        let object = document.object(&self.value)?;
        match self.kind {
            Kind::Npm(NPM_LEGACY_MAJOR) => self.npm_graph(
                self.legacy_entries(object)?,
                &NPM_LEGACY_EDGE_SECTIONS,
                registry,
                truncated,
            ),
            Kind::Npm(_) => {
                let packages = document.object(document.required(object, PACKAGES_KEY)?)?;
                let mut entries = Vec::with_capacity(packages.len());
                for (key, entry) in packages {
                    entries.push((key.clone(), document.object(entry)?));
                }
                self.npm_graph(entries, &NPM_EDGE_SECTIONS, registry, truncated)
            }
            Kind::Pnpm(major) => self.pnpm_graph(object, major, registry, truncated),
        }
    }

    fn legacy_entries<'v>(
        &self,
        object: &'v serde_json::Map<String, Value>,
    ) -> Result<Vec<(String, &'v serde_json::Map<String, Value>)>> {
        let document = self.document;
        let mut entries = Vec::new();
        let mut key_bytes = 0usize;
        let mut stack =
            vec![(String::new(), document.object(document.required(object, DEPENDENCIES)?)?)];
        while let Some((prefix, dependencies)) = stack.pop() {
            for (name, entry) in dependencies {
                let entry = document.object(entry)?;
                let key = format!("{prefix}{NODE_MODULES}{name}");
                key_bytes = key_bytes.saturating_add(key.len());
                if key.len() > MAX_DEPENDENCY_PATH_BYTES || key_bytes > MAX_LEGACY_KEY_BYTES {
                    return Err(document.error(LOCK_LIMIT));
                }
                if let Some(nested) = entry.get(DEPENDENCIES) {
                    stack.push((format!("{key}/"), document.object(nested)?));
                }
                entries.push((key, entry));
            }
        }
        Ok(entries)
    }

    fn npm_graph(
        &self,
        entries: Vec<(String, &serde_json::Map<String, Value>)>,
        sections: &[&str],
        registry: &RegistryContext,
        truncated: &mut bool,
    ) -> Result<LockGraph> {
        let document = self.document;
        let by_key: BTreeMap<&str, (Arc<str>, &serde_json::Map<String, Value>)> = entries
            .iter()
            .map(|(key, entry)| (key.as_str(), (Arc::from(key.as_str()), *entry)))
            .collect();
        if by_key.keys().any(|key| key.len() > MAX_DEPENDENCY_PATH_BYTES) {
            return Err(document.error(LOCK_LIMIT));
        }
        let mut probed = 0usize;
        let mut graph = LockGraph::new();
        for (key, (id, entry)) in &by_key {
            let Some((_, alias)) = key.rsplit_once(NODE_MODULES) else { continue };
            let (entry, origin, parent, linked): (_, &str, fn(&str) -> &str, bool) =
                match linked_target(document, entry)? {
                    Some(target) => match by_key.get(target) {
                        Some((_, target_entry)) => (*target_entry, target, importer_parent, true),
                        None => {
                            *truncated = true;
                            continue;
                        }
                    },
                    None => (*entry, *key, package_parent, false),
                };
            let Some(raw) = document.optional_string(entry, "version")? else { continue };
            let (alias_target, raw) = match raw.strip_prefix(NPM_ALIAS_PREFIX) {
                Some(spec) => {
                    let (target, version) =
                        spec.rsplit_once('@').ok_or_else(|| document.error(INVALID_VERSION))?;
                    (Some(target), version)
                }
                None => (None, raw),
            };
            let version = match exact_version(raw) {
                Some(version) => version,
                None if raw.len() <= MAX_DEPENDENCY_VERSION_BYTES => raw.to_owned(),
                None => {
                    *truncated = true;
                    continue;
                }
            };
            let name = match (document.optional_string(entry, "name")?, alias_target) {
                (Some(name), _) | (None, Some(name)) => name,
                (None, None) => alias,
            };
            let source = if linked {
                PackageSource::Path
            } else {
                match document.optional_string(entry, "resolved")? {
                    Some(resolved) => location_source(document, resolved)?,
                    None => match source_from_specifier(raw) {
                        Some(source) => source,
                        None => registry.source(name),
                    },
                }
            };
            let mut dependencies = Vec::new();
            for section in sections {
                if let Some(declared) = entry.get(*section) {
                    for dependency in document.object(declared)?.keys() {
                        let found = hoist(origin, dependency, parent, |candidate| {
                            probed = probed.saturating_add(candidate.len());
                            if probed > MAX_LOCATE_BYTES {
                                return Err(document.error(LOCK_LIMIT));
                            }
                            Ok(by_key.get(candidate.as_str()).map(|(found, _)| found.clone()))
                        })?;
                        *truncated |= found.is_none() && outside_root(origin);
                        dependencies.extend(found);
                    }
                }
            }
            graph.insert(
                id.clone(),
                LockNode { name: name.to_owned(), version, source, dependencies },
            );
        }
        Ok(graph)
    }

    fn pnpm_graph(
        &self,
        object: &serde_json::Map<String, Value>,
        major: u64,
        registry: &RegistryContext,
        truncated: &mut bool,
    ) -> Result<LockGraph> {
        let document = self.document;
        let section = if major == PNPM_SNAPSHOT_MAJOR { SNAPSHOTS_KEY } else { PACKAGES_KEY };
        let mut graph = LockGraph::new();
        let Some(snapshots) = object.get(section) else { return Ok(graph) };
        let snapshots = document.object(snapshots)?;
        let packages = object.get(PACKAGES_KEY).map(|value| document.object(value)).transpose()?;
        for (key, entry) in snapshots {
            let Some((name, version)) = pnpm_package(key, major) else {
                *truncated = true;
                continue;
            };
            let entry = document.object(entry)?;
            let mut dependencies: Vec<Arc<str>> = Vec::new();
            for section in NPM_EDGE_SECTIONS {
                let Some(declared) = entry.get(section) else { continue };
                for (alias, reference) in document.object(declared)? {
                    let reference = document.string(reference)?;
                    if reference.starts_with(PNPM_LINK_PREFIX) {
                        continue;
                    }
                    let named = match major {
                        PNPM_SNAPSHOT_MAJOR => format!("{alias}@{reference}"),
                        PNPM_LEGACY_MAJOR => format!("/{alias}/{reference}"),
                        _ => format!("/{alias}@{reference}"),
                    };
                    let target = [named.as_str(), reference]
                        .into_iter()
                        .find(|target| snapshots.contains_key(*target));
                    *truncated |= target.is_none();
                    dependencies.extend(target.map(Arc::from));
                }
            }
            let package = packages.and_then(|packages| packages.get(without_peers(key)));
            let package = match package {
                Some(package) => document.object(package)?,
                None => entry,
            };
            let source = pnpm_source(document, package, registry.source(&name))?;
            graph.insert(key.as_str().into(), LockNode { name, version, source, dependencies });
        }
        Ok(graph)
    }

    pub(super) fn resolve(
        &self,
        importer: &str,
        section: &str,
        alias: &str,
        name: &str,
        registry: &RegistryContext,
    ) -> Result<Option<Locked>> {
        match self.kind {
            Kind::Npm(major) => self.npm(importer, alias, name, major, registry),
            Kind::Pnpm(major) => self.pnpm(importer, section, alias, name, major, registry),
        }
    }

    fn npm(
        &self,
        importer: &str,
        alias: &str,
        name: &str,
        major: u64,
        registry: &RegistryContext,
    ) -> Result<Option<Locked>> {
        let document = self.document;
        let object = document.object(&self.value)?;
        let entry = if major == NPM_LEGACY_MAJOR {
            if !importer.is_empty() {
                return Ok(None);
            }
            document.object(document.required(object, DEPENDENCIES)?)?.get(alias)
        } else {
            let packages = document.object(document.required(object, PACKAGES_KEY)?)?;
            hoist(importer, alias, importer_parent, |key| Ok(packages.get(&key)))?
        };
        let Some(entry) = entry else { return Ok(None) };
        let entry = document.object(entry)?;
        if let Some(link) = entry.get("link") {
            let link = link.as_bool().ok_or_else(|| document.error(INVALID_ENTRY))?;
            if link {
                return Ok(Some(Locked {
                    name: name.to_owned(),
                    version: None,
                    source: PackageSource::Path,
                }));
            }
        }
        let resolved = document.optional_string(entry, "resolved")?;
        let raw = document.string(document.required(entry, "version")?)?;
        let raw = match raw.strip_prefix(NPM_ALIAS_PREFIX) {
            Some(alias_spec) => {
                let (target, version) =
                    alias_spec.rsplit_once('@').ok_or_else(|| document.error(INVALID_VERSION))?;
                if target != name {
                    return Err(document.error(INVALID_ENTRY));
                }
                version
            }
            None => raw,
        };
        let source = match resolved {
            Some(resolved) => location_source(document, resolved)?,
            None => match source_from_specifier(raw) {
                Some(source) => source,
                None => registry.source(name),
            },
        };
        let actual_name = match document.optional_string(entry, "name")? {
            Some(actual) => actual,
            None => name,
        };
        if actual_name != name {
            return Err(document.error("lockfile package name disagrees with manifest alias"));
        }
        let version = if matches!(source, PackageSource::Git | PackageSource::Path) {
            None
        } else {
            match (exact_version(raw), source_from_specifier(raw)) {
                (Some(version), _) => Some(version),
                (None, Some(_)) => None,
                (None, None) => return Err(document.error(INVALID_VERSION)),
            }
        };
        Ok(Some(Locked { name: actual_name.to_owned(), version, source }))
    }

    fn pnpm(
        &self,
        importer: &str,
        section: &str,
        alias: &str,
        name: &str,
        major: u64,
        registry: &RegistryContext,
    ) -> Result<Option<Locked>> {
        let document = self.document;
        let object = document.object(&self.value)?;
        let importer_object = match object.get(PNPM_IMPORTERS_KEY) {
            Some(importers) => {
                let key = if importer.is_empty() { "." } else { importer };
                let Some(value) = document.object(importers)?.get(key) else { return Ok(None) };
                document.object(value)?
            }
            None if major == PNPM_LEGACY_MAJOR && importer.is_empty() => object,
            None => return Ok(None),
        };
        let Some(dependencies) = importer_object.get(section) else { return Ok(None) };
        let Some(entry) = document.object(dependencies)?.get(alias) else { return Ok(None) };
        let raw = match entry {
            Value::String(raw) => raw.as_str(),
            Value::Object(entry) => document.string(document.required(entry, "version")?)?,
            _ => return Err(document.error(INVALID_ENTRY)),
        };
        if let Some(source) = source_from_specifier(raw).filter(|_| !raw.starts_with('/')) {
            return Ok(Some(Locked { name: name.to_owned(), version: None, source }));
        }
        let unprefixed = unprefixed(raw);
        let version_with_peers = if let Some(suffix) = unprefixed.strip_prefix(&format!("{name}@"))
        {
            suffix
        } else if let Some(suffix) = unprefixed.strip_prefix(&format!("{name}/")) {
            suffix
        } else {
            unprefixed
        };
        let version_text = version_with_peers
            .split([PNPM_PEER_SEPARATOR, PNPM_LEGACY_PEER_SEPARATOR])
            .next()
            .ok_or_else(|| document.error(INVALID_VERSION))?;
        let version = exact_version(version_text).ok_or_else(|| document.error(INVALID_VERSION))?;
        let mut source = registry.source(name);
        if let Some(packages) = object.get(PACKAGES_KEY) {
            let packages = document.object(packages)?;
            let candidates = [
                format!("{name}@{raw}"),
                format!("/{name}@{raw}"),
                format!("/{name}/{raw}"),
                raw.to_owned(),
                format!("{name}@{version}"),
                format!("/{name}@{version}"),
                format!("/{name}/{version}"),
            ];
            for key in candidates {
                if let Some(package) = packages.get(&key) {
                    source = pnpm_source(document, document.object(package)?, source)?;
                    if matches!(source, PackageSource::Git | PackageSource::Path) {
                        break;
                    }
                }
            }
        }
        Ok(Some(Locked { name: name.to_owned(), version: Some(version), source }))
    }
}

fn linked_target<'v>(
    document: Document<'_>,
    entry: &'v serde_json::Map<String, Value>,
) -> Result<Option<&'v str>> {
    match entry.get("link") {
        Some(Value::Bool(true)) => document
            .optional_string(entry, "resolved")?
            .map(Some)
            .ok_or_else(|| document.error(INVALID_ENTRY)),
        Some(Value::Bool(false)) | None => Ok(None),
        Some(_) => Err(document.error(INVALID_ENTRY)),
    }
}

fn hoist<T>(
    start: &str,
    alias: &str,
    parent: fn(&str) -> &str,
    mut find: impl FnMut(String) -> Result<Option<T>>,
) -> Result<Option<T>> {
    let mut directory = start;
    loop {
        let key = if directory.is_empty() {
            format!("{NODE_MODULES}{alias}")
        } else {
            format!("{directory}{NESTED_NODE_MODULES}{alias}")
        };
        if let Some(found) = find(key)? {
            return Ok(Some(found));
        }
        let next = parent(directory);
        if leaves_root(directory) || (outside_root(start) && next.is_empty()) {
            return Ok(None);
        }
        directory = next;
    }
}

fn outside_root(directory: &str) -> bool {
    directory.split('/').next() == Some(PARENT_SEGMENT)
}

fn leaves_root(directory: &str) -> bool {
    directory.split('/').all(|segment| segment.is_empty() || segment == PARENT_SEGMENT)
}

fn importer_parent(directory: &str) -> &str {
    match directory.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

fn package_parent(directory: &str) -> &str {
    match directory.rfind(NESTED_NODE_MODULES) {
        Some(index) => &directory[..index],
        None => "",
    }
}

fn unprefixed(key: &str) -> &str {
    match key.strip_prefix('/') {
        Some(rest) => rest,
        None => key,
    }
}

fn pnpm_package(key: &str, major: u64) -> Option<(String, String)> {
    let trimmed = unprefixed(key);
    let (name, version) = if major == PNPM_LEGACY_MAJOR {
        trimmed.rsplit_once('/')?
    } else {
        let named = without_peers(trimmed);
        let separator = named.get(1..)?.find('@')? + 1;
        (&named[..separator], &named[separator + 1..])
    };
    let version = if major == PNPM_LEGACY_MAJOR {
        exact_version(version.split(PNPM_LEGACY_PEER_SEPARATOR).next()?)?
    } else {
        exact_version(version).or_else(|| {
            (1..=MAX_DEPENDENCY_VERSION_BYTES).contains(&version.len()).then(|| version.to_owned())
        })?
    };
    Some((name.to_owned(), version))
}

fn without_peers(key: &str) -> &str {
    match key.split_once(PNPM_PEER_SEPARATOR) {
        Some((named, _)) => named,
        None => key,
    }
}

fn pnpm_source(
    document: Document<'_>,
    package: &serde_json::Map<String, Value>,
    declared: PackageSource,
) -> Result<PackageSource> {
    let Some(resolution) = package.get("resolution") else { return Ok(declared) };
    let resolution = document.object(resolution)?;
    if resolution.contains_key("repo") || resolution.contains_key("commit") {
        return Ok(PackageSource::Git);
    }
    if resolution.contains_key("directory") {
        return Ok(PackageSource::Path);
    }
    let mut source = declared;
    if let Some(tarball) = document.optional_string(resolution, "tarball")? {
        let observed = location_source(document, tarball)?;
        if source != PackageSource::PrivateRegistry || observed != PackageSource::Registry {
            source = observed;
        }
    }
    if let Some(registry) = document.optional_string(resolution, "registry")? {
        let observed = location_source(document, registry)?;
        if observed != PackageSource::Registry {
            source = observed;
        }
    }
    Ok(source)
}

fn select_pnpm_document(document: Document<'_>, mut documents: Vec<Value>) -> Result<Value> {
    if documents.len() <= 1 {
        return documents.pop().ok_or_else(|| document.error(NO_LOCKFILE_DOCUMENT));
    }
    let mut roles = Vec::with_capacity(documents.len());
    for candidate in &documents {
        roles.push(pnpm_document_role(document, candidate)?);
    }
    let environments = roles.iter().filter(|role| **role == PnpmDocumentRole::Environment).count();
    let projects = roles.iter().filter(|role| **role == PnpmDocumentRole::Project).count();
    if environments != 1 || projects != 1 {
        return Err(document.error(UNSELECTABLE_DOCUMENTS));
    }
    let index = roles
        .iter()
        .position(|role| *role == PnpmDocumentRole::Project)
        .ok_or_else(|| document.error(UNSELECTABLE_DOCUMENTS))?;
    Ok(documents.swap_remove(index))
}

fn pnpm_document_role(document: Document<'_>, candidate: &Value) -> Result<PnpmDocumentRole> {
    let object = document.object(candidate)?;
    document.required(object, "lockfileVersion")?;
    if object.contains_key(PNPM_SETTINGS_KEY) {
        return Ok(PnpmDocumentRole::Project);
    }
    let importers = document.object(document.required(object, PNPM_IMPORTERS_KEY)?)?;
    for importer in importers.values() {
        let importer = document.object(importer)?;
        if importer.keys().any(|key| !PNPM_ENV_IMPORTER_KEYS.contains(&key.as_str())) {
            return Err(document.error(UNSELECTABLE_DOCUMENTS));
        }
    }
    Ok(PnpmDocumentRole::Environment)
}

fn location_source(document: Document<'_>, raw: &str) -> Result<PackageSource> {
    if let Some(source) = source_from_specifier(raw)
        && !raw.starts_with("https://")
        && !raw.starts_with("http://")
    {
        return Ok(match source {
            PackageSource::Unsupported => PackageSource::PrivateRegistry,
            source => source,
        });
    }
    let url = url::Url::parse(raw).map_err(|error| document.error(error))?;
    if url.scheme() == HTTPS_SCHEME
        && url.host_str() == Some(PUBLIC_NPM_HOST)
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
    {
        Ok(PackageSource::Registry)
    } else {
        Ok(PackageSource::PrivateRegistry)
    }
}
