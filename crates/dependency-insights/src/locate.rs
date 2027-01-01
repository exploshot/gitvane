use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rustix::fs::{Dir, FileType, Mode, OFlags, open, openat};
use rustix::io::Errno;
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_actions::{DependencyLocation, license_within_cap};
use shared_types::dependency_insights::{
    DependencyIdentity, DependencyInsight, DependencyInventory, DependencyNode, DependencyNotice,
    Ecosystem, GO_MANIFEST, MAX_DEPENDENCY_INSIGHTS, MAX_DEPENDENCY_VERSION_BYTES, PackageSource,
    SourceSpan,
};

use crate::npm::SHRINKWRAP_LOCK;
use crate::python::{POETRY_LOCK, UV_LOCK};
use crate::revision::directory;

const CARGO_LOCKFILE: &str = "Cargo.lock";
const NPM_LOCKFILE: &str = "package-lock.json";
const PNPM_LOCKFILE: &str = "pnpm-lock.yaml";
const NODE_MODULES: &str = "node_modules/";
const MODULES_FOLDER: &str = "node_modules";
const PNPM_STORE: &str = ".pnpm";
const PACKAGE_MANIFEST: &str = "package.json";
const MAX_PACKAGE_NAME_PARTS: usize = 2;
const MAX_INSTALLED_MANIFESTS: usize = 10_000;
const MAX_INSTALLED_BYTES: usize = 64 * 1024 * 1024;
const INSTALLED_LIMIT: &str = "installed package read limit exceeded";
const NUGET_LOCKFILE: &str = "packages.lock.json";
const NPM_PACKAGES: &str = "packages";
const NPM_VERSION_LOOKAHEAD: usize = 6;
const FIRST_POSITION: u32 = 1;
const MAX_REGISTRY_ENTRIES: usize = 32;
const MAX_CRATE_NAME_BYTES: usize = 64;
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

pub type LicenseKey = (String, String, String);

type CargoLicenses = BTreeMap<(String, String), String>;

static CARGO_LICENSES: Mutex<CargoLicenses> = Mutex::new(BTreeMap::new());

fn cargo_licenses() -> Result<MutexGuard<'static, CargoLicenses>> {
    CARGO_LICENSES.lock().map_err(|error| Error::Validation { reason: error.to_string() })
}

type LicenseSlot<'a> = (&'a DependencyIdentity, &'a str, &'a mut Option<String>);

pub fn local_cargo_licenses(
    inventory: &mut DependencyInventory,
    cargo_home: &Path,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Option<DependencyNotice>> {
    let slots = inventory
        .nodes
        .iter_mut()
        .map(|node| (&node.identity, node.resolved_version.as_str(), &mut node.license));
    fill_cargo_licenses(slots, cargo_home, checkpoint)
}

pub fn local_cargo_row_licenses(
    rows: &mut [DependencyInsight],
    cargo_home: &Path,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Option<DependencyNotice>> {
    let slots = rows.iter_mut().filter_map(|row| {
        let version = row.resolved.as_ref()?.version.as_str();
        Some((&row.identity, version, &mut row.releases.license))
    });
    fill_cargo_licenses(slots, cargo_home, checkpoint)
}

fn fill_cargo_licenses<'a>(
    slots: impl Iterator<Item = LicenseSlot<'a>>,
    cargo_home: &Path,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Option<DependencyNotice>> {
    let registries = cargo_registries(cargo_home);
    let (mut failed, mut detail) = (0, String::new());
    for (identity, version, slot) in slots {
        if identity.ecosystem != Ecosystem::CratesIo
            || identity.source != PackageSource::Registry
            || slot.is_some()
        {
            continue;
        }
        checkpoint()?;
        let key = (identity.name.clone(), version.to_owned());
        *slot = cargo_licenses()?.get(&key).cloned();
        if slot.is_some() {
            continue;
        }
        let found = registries.as_ref().map_err(|error| io::Error::from(error.kind())).and_then(
            |registries| {
                registries
                    .iter()
                    .find_map(|registry| match cargo_license(registry, &key.0, &key.1) {
                        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                        result => Some(result),
                    })
                    .transpose()
            },
        );
        match found {
            Ok(Some(license)) => {
                let mut licenses = cargo_licenses()?;
                if licenses.len() >= MAX_DEPENDENCY_INSIGHTS {
                    licenses.pop_first();
                }
                licenses.insert(key, license.clone());
                *slot = Some(license);
            }
            Ok(None) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                failed += 1;
                detail = error.to_string();
            }
        }
    }
    Ok((failed > 0).then_some(DependencyNotice::UnreadableLicenses { packages: failed, detail }))
}

fn cargo_registries(cargo_home: &Path) -> io::Result<Vec<OwnedFd>> {
    let root =
        open(cargo_home.canonicalize()?.join("registry/src"), DIRECTORY_FLAGS, Mode::empty())?;
    let mut entries = Dir::read_from(&root)?.collect::<rustix::io::Result<Vec<_>>>()?;
    entries.retain(|entry| {
        matches!(entry.file_type(), FileType::Directory | FileType::Unknown) && {
            let name = entry.file_name().to_bytes();
            name.starts_with(b"index.crates.io-") || name.starts_with(b"github.com-")
        }
    });
    entries.sort_by(|left, right| left.file_name().cmp(right.file_name()));
    entries
        .into_iter()
        .take(MAX_REGISTRY_ENTRIES)
        .map(|entry| Ok(openat(&root, entry.file_name(), DIRECTORY_FLAGS, Mode::empty())?))
        .collect()
}

fn cargo_license(registry: &OwnedFd, name: &str, version: &str) -> io::Result<String> {
    if name.len() > MAX_CRATE_NAME_BYTES
        || !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        || version.len() > MAX_DEPENDENCY_VERSION_BYTES
        || semver::Version::parse(version).is_err()
    {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let package = openat(registry, format!("{name}-{version}"), DIRECTORY_FLAGS, Mode::empty())?;
    let text = read_document(&package, "Cargo.toml")?;
    let document: toml::Value =
        toml::from_str(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    match document.get("package").and_then(|package| package.get("license")) {
        None => Err(io::Error::from(io::ErrorKind::NotFound)),
        Some(toml::Value::String(license)) if license_within_cap(license) => Ok(license.clone()),
        _ => Err(io::Error::from(io::ErrorKind::InvalidData)),
    }
}

fn read_document(folder: &OwnedFd, name: &str) -> io::Result<String> {
    let manifest = openat(
        folder,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let file = File::from(manifest);
    let metadata = file.metadata()?;
    let limit = crate::cargo::MAX_CARGO_DOCUMENT_BYTES as u64;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(text)
}

struct Budget {
    manifests: usize,
    bytes: usize,
}

fn over_limit() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, INSTALLED_LIMIT)
}

struct InstalledModules {
    modules: OwnedFd,
    store: Option<(OwnedFd, BTreeSet<String>)>,
}

fn descend<'a>(
    from: &OwnedFd,
    names: impl Iterator<Item = &'a str>,
) -> io::Result<Option<OwnedFd>> {
    let mut current = from.try_clone()?;
    for name in names {
        current = match openat(&current, name, DIRECTORY_FLAGS, Mode::empty()) {
            Ok(next) => next,
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
    }
    Ok(Some(current))
}

impl InstalledModules {
    fn open(repository: &Path, folder: &str) -> io::Result<Option<Self>> {
        let root = open(repository, DIRECTORY_FLAGS, Mode::empty())?;
        let below = folder.split('/').filter(|part| !part.is_empty()).chain([MODULES_FOLDER]);
        let Some(modules) = descend(&root, below)? else { return Ok(None) };
        let store = match descend(&modules, std::iter::once(PNPM_STORE))? {
            Some(store) => {
                let mut folders = BTreeSet::new();
                for entry in Dir::read_from(&store)? {
                    if folders.len() >= MAX_DEPENDENCY_INSIGHTS {
                        return Err(over_limit());
                    }
                    folders.insert(entry?.file_name().to_string_lossy().into_owned());
                }
                Some((store, folders))
            }
            None => None,
        };
        Ok(Some(Self { modules, store }))
    }

    fn package(&self, name: &str, version: &str) -> io::Result<Option<OwnedFd>> {
        if let Some((store, folders)) = &self.store {
            let exact = format!("{}@{version}", name.replace('/', "+"));
            let peers = format!("{exact}_");
            let folder = folders.get(&exact).or_else(|| {
                folders.range(peers.clone()..).next().filter(|found| found.starts_with(&peers))
            });
            if let Some(folder) = folder {
                let below = [folder.as_str(), MODULES_FOLDER].into_iter().chain(name.split('/'));
                if let Some(package) = descend(store, below)? {
                    return Ok(Some(package));
                }
            }
        }
        descend(&self.modules, name.split('/'))
    }

    fn license(
        &self,
        name: &str,
        version: &str,
        budget: &mut Budget,
    ) -> io::Result<Option<String>> {
        if name.split('/').count() > MAX_PACKAGE_NAME_PARTS
            || name.split('/').any(|part| part.is_empty() || part.starts_with('.'))
            || semver::Version::parse(version).is_err()
        {
            return Ok(None);
        }
        let Some(package) = self.package(name, version)? else { return Ok(None) };
        budget.manifests = budget.manifests.checked_sub(1).ok_or_else(over_limit)?;
        let text = read_document(&package, PACKAGE_MANIFEST)?;
        let Some(bytes) = budget.bytes.checked_sub(text.len()) else {
            budget.manifests = 0;
            return Err(over_limit());
        };
        budget.bytes = bytes;
        let manifest: serde_json::Value = serde_json::from_str(&text)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let field = |key: &str| manifest.get(key).and_then(serde_json::Value::as_str);
        if field("name") != Some(name) || field("version") != Some(version) {
            return Ok(None);
        }
        match field("license") {
            Some(license) if !license_within_cap(license) => {
                Err(io::Error::from(io::ErrorKind::InvalidData))
            }
            license => Ok(license.map(str::to_owned)),
        }
    }
}

pub fn awaits_installed_license(node: &DependencyNode) -> bool {
    node.license.is_none()
        && node.lockfile.is_some()
        && node.identity.ecosystem == Ecosystem::Npm
        && node.identity.source == PackageSource::Registry
}

pub fn local_node_licenses(
    inventory: &mut DependencyInventory,
    repository: &Path,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Option<DependencyNotice>> {
    let mut installed = BTreeMap::new();
    let mut budget = Budget { manifests: MAX_INSTALLED_MANIFESTS, bytes: MAX_INSTALLED_BYTES };
    let (mut failed, mut detail) = (0, String::new());
    for node in &mut inventory.nodes {
        let Some(lockfile) = node.lockfile.as_ref().filter(|_| awaits_installed_license(node))
        else {
            continue;
        };
        checkpoint()?;
        let folder = directory(lockfile);
        let modules = match installed.entry(folder.to_owned()) {
            Entry::Occupied(slot) => slot.into_mut(),
            Entry::Vacant(slot) => slot.insert(InstalledModules::open(repository, folder)),
        };
        let found = match modules {
            Ok(Some(modules)) => {
                modules.license(&node.identity.name, &node.resolved_version, &mut budget)
            }
            Ok(None) => Ok(None),
            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
        };
        match found {
            Ok(license) => node.license = license,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                failed += 1;
                detail = error.to_string();
            }
        }
    }
    Ok((failed > 0).then_some(DependencyNotice::UnreadableLicenses { packages: failed, detail }))
}

fn basename(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

pub(crate) fn parse_failed(manifest: &str, detail: String) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::ManifestParseFailed {
            manifest: manifest.to_owned(),
            detail,
        },
    }
}

pub fn lockfile_licenses(
    documents: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<LicenseKey, String>> {
    let mut licences = BTreeMap::new();
    let npm_locks = [NPM_LOCKFILE, SHRINKWRAP_LOCK];
    let locks = documents.iter().filter(|(path, _)| npm_locks.contains(&basename(path)));
    for (path, bytes) in locks {
        let document: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|error| parse_failed(path, error.to_string()))?;
        let Some(packages) = document.get(NPM_PACKAGES).and_then(serde_json::Value::as_object)
        else {
            continue;
        };
        for (key, entry) in packages {
            let Some((_, name)) = key.rsplit_once(NODE_MODULES) else { continue };
            let (Some(version), Some(license)) = (
                entry.get("version").and_then(serde_json::Value::as_str),
                entry.get("license").and_then(serde_json::Value::as_str),
            ) else {
                continue;
            };
            if !license_within_cap(license) {
                return Err(Error::DependencyInsights {
                    reason: DependencyInsightsRejection::LicenseExpressionInvalid {
                        package: name.to_owned(),
                    },
                });
            }
            licences
                .insert((path.clone(), name.to_owned(), version.to_owned()), license.to_owned());
        }
    }
    Ok(licences)
}

pub fn apply_lockfile_licenses(
    inventory: &mut DependencyInventory,
    documents: &BTreeMap<String, Vec<u8>>,
) -> Option<DependencyNotice> {
    let licences = match lockfile_licenses(documents) {
        Ok(licences) => licences,
        Err(error) => {
            return Some(DependencyNotice::UnreadableLicenses {
                packages: inventory.nodes.len(),
                detail: error.to_string(),
            });
        }
    };
    for node in inventory.nodes.iter_mut().filter(|node| node.license.is_none()) {
        let Some(lockfile) = &node.lockfile else { continue };
        let key = (lockfile.clone(), node.identity.name.clone(), node.resolved_version.clone());
        node.license = licences.get(&key).cloned();
    }
    None
}

pub fn span_location(path: &str, span: &SourceSpan) -> DependencyLocation {
    DependencyLocation { path: path.to_owned(), line: span.line, column: span.column }
}

fn position(line_index: usize, column: usize) -> Option<(u32, u32)> {
    let line = u32::try_from(line_index).ok()?.checked_add(FIRST_POSITION)?;
    let column = u32::try_from(column).ok()?.checked_add(FIRST_POSITION)?;
    Some((line, column))
}

fn cargo_position(text: &str, name: &str, version: &str) -> Option<(u32, u32)> {
    let lines: Vec<&str> = text.lines().collect();
    let names = [format!("name = \"{name}\""), format!("name = '{name}'")];
    let versions = [format!("version = \"{version}\""), format!("version = '{version}'")];
    lines.iter().enumerate().find_map(|(index, line)| {
        let declared = names.iter().any(|expected| line.trim() == expected);
        let next = lines.get(index + 1)?.trim();
        (declared && versions.iter().any(|expected| next == expected))
            .then(|| position(index, line.len() - line.trim_start().len()))
            .flatten()
    })
}

fn npm_position(text: &str, name: &str, version: &str) -> Option<(u32, u32)> {
    let key = format!("{NODE_MODULES}{name}\"");
    let declared = format!("\"version\": \"{version}\"");
    let lines: Vec<&str> = text.lines().collect();
    lines.iter().enumerate().find_map(|(index, line)| {
        let column = line.find(&key)?.checked_sub(1)?;
        let window = lines.get(index + 1..)?.iter().take(NPM_VERSION_LOOKAHEAD);
        let versioned = window.into_iter().any(|next| next.contains(&declared));
        versioned.then(|| position(index, column)).flatten()
    })
}

fn nuget_position(text: &str, name: &str, version: &str) -> Option<(u32, u32)> {
    let key = format!("\"{name}\": {{");
    let resolved = format!("\"resolved\": \"{version}\"");
    let lines: Vec<&str> = text.lines().collect();
    lines.iter().enumerate().find_map(|(index, line)| {
        let column = line.find(&key)?;
        let window = lines.get(index + 1..)?.iter().take(NPM_VERSION_LOOKAHEAD);
        let versioned = window.into_iter().any(|next| next.contains(&resolved));
        versioned.then(|| position(index, column)).flatten()
    })
}

fn pnpm_position(text: &str, name: &str, version: &str) -> Option<(u32, u32)> {
    let needle = format!("{name}@{version}");
    text.lines().enumerate().find_map(|(index, line)| {
        let trimmed = line.trim_end();
        let column = line.find(&needle)?;
        let closes = trimmed.ends_with(':') || trimmed.ends_with("':") || trimmed.ends_with("\":");
        closes.then(|| position(index, column)).flatten()
    })
}

pub fn lockfile_location(
    path: &str,
    bytes: &[u8],
    name: &str,
    version: &str,
) -> Option<DependencyLocation> {
    let text = std::str::from_utf8(bytes).ok()?;
    let found = match basename(path) {
        CARGO_LOCKFILE | UV_LOCK | POETRY_LOCK => cargo_position(text, name, version),
        NPM_LOCKFILE => npm_position(text, name, version),
        PNPM_LOCKFILE => pnpm_position(text, name, version),
        NUGET_LOCKFILE => nuget_position(text, name, version),
        GO_MANIFEST => {
            let needle = format!("{name} {version}");
            let mut lines = text.lines().enumerate();
            lines.find_map(|(index, line)| position(index, line.find(&needle)?))
        }
        _ => None,
    }?;
    Some(DependencyLocation { path: path.to_owned(), line: found.0, column: found.1 })
}
