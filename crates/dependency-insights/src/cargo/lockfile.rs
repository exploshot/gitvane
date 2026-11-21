use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::Deserialize;
use shared_errors::Result;
use shared_types::dependency_insights::{
    MAX_DEPENDENCY_INSIGHTS, MAX_DEPENDENCY_PATH_BYTES, MAX_DEPENDENCY_VERSION_BYTES,
    PackageSource, ResolvedVersion,
};
use toml::Spanned;

use crate::inventory::{LockGraph, LockNode};

use super::{
    CargoLockfile, input,
    manifest::{self, Declaration, WorkspaceMembers},
};

const MIN_CARGO_LOCK_VERSION: i64 = 1;
const MAX_CARGO_LOCK_VERSION: i64 = 4;
const CRATES_IO_GIT_INDEX: &str = "registry+https://github.com/rust-lang/crates.io-index";
const CRATES_IO_SPARSE_INDEX: &str = "sparse+https://index.crates.io/";
const MASTER_BRANCH_QUERY: &str = "?branch=master";
const PRECISE_SEPARATOR: char = '#';
const INVALID_LOCKFILE: &str = "invalid Cargo lockfile structure";
const UNSUPPORTED_LOCK_VERSION: &str = "unsupported Cargo lockfile version";
const INVALID_LOCK_PACKAGE: &str = "invalid or duplicate Cargo lockfile package";
const INVALID_REQUIREMENT: &str = "invalid Cargo dependency requirement";

const _: () = assert!(MIN_CARGO_LOCK_VERSION <= MAX_CARGO_LOCK_VERSION);

#[derive(Deserialize)]
struct Lockfile {
    version: Option<i64>,
    package: Option<Vec<Package>>,
    root: Option<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: Spanned<String>,
    source: Option<String>,
    dependencies: Option<Vec<String>>,
}

pub(super) struct LockedPackage {
    pub package_source: PackageSource,
    pub resolved: ResolvedVersion,
    version: semver::Version,
    source: Option<String>,
    dependencies: Option<Vec<String>>,
}

pub(super) type LockedPackages = BTreeMap<String, Vec<LockedPackage>>;

pub(super) fn parse(input: CargoLockfile<'_>) -> Result<LockedPackages> {
    input::validate_document(input.text)
        .map_err(|detail| input::lockfile_error(input.path, detail))?;
    let lock: Lockfile = toml::from_str(input.text)
        .map_err(|_| input::lockfile_error(input.path, INVALID_LOCKFILE))?;
    if lock.version.is_some_and(|version| {
        !(MIN_CARGO_LOCK_VERSION..=MAX_CARGO_LOCK_VERSION).contains(&version)
    }) {
        return Err(input::lockfile_error(input.path, UNSUPPORTED_LOCK_VERSION));
    }
    if lock.package.is_none() && lock.root.is_none() {
        return Err(input::lockfile_error(input.path, INVALID_LOCKFILE));
    }
    let mut packages = BTreeMap::<String, Vec<LockedPackage>>::new();
    let mut seen = BTreeSet::new();
    let source_map = input::SourceMap::new(input.text);
    for package in lock.package.into_iter().flatten().chain(lock.root) {
        if seen.len() >= MAX_DEPENDENCY_INSIGHTS {
            return Err(input::lockfile_error(input.path, input::DEPENDENCY_LIMIT));
        }
        manifest::validate_name(&package.name, input.path)
            .map_err(|_| input::lockfile_error(input.path, INVALID_LOCK_PACKAGE))?;
        if package.version.get_ref().len() > MAX_DEPENDENCY_VERSION_BYTES
            || package.source.as_ref().is_some_and(|source| {
                source.len() > MAX_DEPENDENCY_PATH_BYTES || source.chars().any(char::is_control)
            })
        {
            return Err(input::lockfile_error(input.path, INVALID_LOCK_PACKAGE));
        }
        if package.dependencies.as_ref().is_some_and(|dependencies| {
            dependencies.len() > MAX_DEPENDENCY_INSIGHTS
                || dependencies.iter().any(|dependency| {
                    dependency.is_empty()
                        || dependency.len() > MAX_DEPENDENCY_PATH_BYTES
                        || dependency.chars().any(char::is_control)
                })
        }) {
            return Err(input::lockfile_error(input.path, INVALID_LOCK_PACKAGE));
        }
        let version = semver::Version::parse(package.version.get_ref())
            .map_err(|_| input::lockfile_error(input.path, INVALID_LOCK_PACKAGE))?;
        if !seen.insert((package.name.clone(), version.clone(), package.source.clone())) {
            return Err(input::lockfile_error(input.path, INVALID_LOCK_PACKAGE));
        }
        let span = source_map
            .span(package.version.span())
            .map_err(|detail| input::lockfile_error(input.path, detail))?;
        let resolved = ResolvedVersion {
            version: package.version.into_inner(),
            span: Some(span),
            lockfile_path: input.path.to_owned(),
        };
        packages.entry(package.name).or_default().push(LockedPackage {
            package_source: classify_source(package.source.as_deref()),
            resolved,
            version,
            source: package.source,
            dependencies: package.dependencies,
        });
    }
    Ok(packages)
}

pub(super) fn graph(path: &str, packages: &LockedPackages) -> Result<LockGraph> {
    let mut targets = BTreeMap::new();
    let mut loose = Vec::new();
    let mut nodes = Vec::new();
    for (name, candidates) in packages {
        let counts = version_counts(candidates);
        for package in candidates {
            let id: Arc<str> = node_id(name, package).into();
            let unique_version = counts.get(&package.version) == Some(&1);
            for key in exact_edge_keys(name, package, candidates.len() == 1, unique_version) {
                targets.insert(key, Arc::clone(&id));
            }
            loose.extend(default_branch_key(name, package).map(|key| (key, Arc::clone(&id))));
            nodes.push((name, package, id));
        }
    }
    for (key, id) in loose {
        targets.entry(key).or_insert(id);
    }
    let mut graph = LockGraph::new();
    for (name, package, id) in nodes {
        let mut dependencies = BTreeSet::new();
        for edge in package.dependencies.iter().flatten() {
            let target =
                targets.get(edge).ok_or_else(|| input::lockfile_error(path, INVALID_LOCKFILE))?;
            dependencies.insert(Arc::clone(target));
        }
        graph.insert(
            id,
            LockNode {
                name: name.clone(),
                version: package.resolved.version.clone(),
                source: package.package_source,
                dependencies: dependencies.into_iter().collect(),
            },
        );
    }
    Ok(graph)
}

fn node_id(name: &str, package: &LockedPackage) -> String {
    format!("{name} {} {:?}", package.resolved.version, package.source)
}

fn version_counts(candidates: &[LockedPackage]) -> BTreeMap<&semver::Version, usize> {
    let mut counts = BTreeMap::new();
    for candidate in candidates {
        *counts.entry(&candidate.version).or_insert(0) += 1;
    }
    counts
}

fn edge_keys(
    name: &str,
    package: &LockedPackage,
    sole: bool,
    unique_version: bool,
) -> impl Iterator<Item = String> {
    exact_edge_keys(name, package, sole, unique_version).chain(default_branch_key(name, package))
}

fn exact_edge_keys(
    name: &str,
    package: &LockedPackage,
    sole: bool,
    unique_version: bool,
) -> impl Iterator<Item = String> {
    let versioned = format!("{name} {}", package.version);
    let unsourced = package.source.is_none();
    let sourced = package
        .source
        .as_deref()
        .map(|source| format!("{versioned} ({})", without_precise(source)));
    sole.then(|| name.to_owned())
        .into_iter()
        .chain((unique_version || unsourced).then_some(versioned))
        .chain(sourced)
}

fn default_branch_key(name: &str, package: &LockedPackage) -> Option<String> {
    package
        .source
        .as_deref()
        .map(without_precise)
        .and_then(|source| source.strip_suffix(MASTER_BRANCH_QUERY))
        .map(|source| format!("{name} {} ({source})", package.version))
}

fn without_precise(source: &str) -> &str {
    match source.rsplit_once(PRECISE_SEPARATOR) {
        Some((url, _)) => url,
        None => source,
    }
}

fn classify_source(source: Option<&str>) -> PackageSource {
    match source {
        None => PackageSource::Path,
        Some(CRATES_IO_GIT_INDEX | CRATES_IO_SPARSE_INDEX) => PackageSource::Registry,
        Some(source) if source.starts_with("git+") => PackageSource::Git,
        Some(source) if source.starts_with("registry+") || source.starts_with("sparse+") => {
            PackageSource::PrivateRegistry
        }
        Some(_) => PackageSource::Unsupported,
    }
}

pub(super) fn resolve<'a>(
    declaration: &Declaration,
    packages: &'a LockedPackages,
    package_identity: Option<(&str, Option<&str>)>,
    workspace_members: Option<&WorkspaceMembers>,
    path: &str,
) -> Result<Vec<&'a LockedPackage>> {
    let requirement = semver::VersionReq::parse(&declaration.requirement)
        .map_err(|_| input::manifest_error(path, INVALID_REQUIREMENT))?;
    let Some(candidates) = packages.get(&declaration.name) else {
        return Ok(Vec::new());
    };
    let edges: BTreeSet<&str> = match package_identity {
        Some((package_name, package_version)) => {
            let Some(root_candidates) = packages.get(package_name) else {
                return Ok(Vec::new());
            };
            let mut roots = root_candidates.iter().filter(|package| {
                package.source.is_none()
                    && package_version.is_none_or(|version| package.resolved.version == version)
            });
            let Some(root) = roots.next() else {
                return Ok(Vec::new());
            };
            if roots.next().is_some() {
                return Ok(Vec::new());
            }
            let Some(dependencies) = root.dependencies.as_deref() else {
                return Ok(Vec::new());
            };
            dependencies.iter().map(String::as_str).collect()
        }
        None => match workspace_members {
            Some(members) => members
                .values()
                .filter(|(_, _, inherited)| inherited.contains(&declaration.alias))
                .filter_map(|(name, version, _)| {
                    packages.get(name).map(|packages| (version, packages))
                })
                .flat_map(|(version, packages)| {
                    packages.iter().filter(move |package| {
                        package.source.is_none() && package.resolved.version == version.as_str()
                    })
                })
                .filter_map(|package| package.dependencies.as_deref())
                .flatten()
                .map(String::as_str)
                .collect(),
            None => BTreeSet::new(),
        },
    };
    let counts = version_counts(candidates);
    let sole = candidates.len() == 1;
    Ok(candidates
        .iter()
        .filter(|package| {
            let unique_version = counts.get(&package.version) == Some(&1);
            requirement.matches(&package.version)
                && edge_keys(&declaration.name, package, sole, unique_version)
                    .any(|key| edges.contains(key.as_str()))
        })
        .collect())
}
