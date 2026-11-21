use std::collections::{BTreeMap, BTreeSet};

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
const INVALID_LOCKFILE: &str = "invalid Cargo lockfile structure";
const UNSUPPORTED_LOCK_VERSION: &str = "unsupported Cargo lockfile version";
const INVALID_LOCK_PACKAGE: &str = "invalid or duplicate Cargo lockfile package";
const EDGE_PARTS: usize = 3;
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

pub(crate) fn graph(input: CargoLockfile<'_>) -> Result<LockGraph> {
    let packages = parse(input)?;
    let mut graph = LockGraph::new();
    for (name, candidates) in &packages {
        for package in candidates {
            let dependencies = package
                .dependencies
                .iter()
                .flatten()
                .flat_map(|edge| edge_targets(&packages, edge))
                .collect();
            graph.insert(
                node_id(name, package),
                LockNode {
                    name: name.clone(),
                    version: package.resolved.version.clone(),
                    source: package.package_source,
                    dependencies,
                },
            );
        }
    }
    Ok(graph)
}

fn node_id(name: &str, package: &LockedPackage) -> String {
    format!("{name} {} {:?}", package.resolved.version, package.source)
}

fn edge_targets(packages: &LockedPackages, edge: &str) -> Vec<String> {
    let mut parts = edge.splitn(EDGE_PARTS, ' ');
    let (Some(name), version, source) = (parts.next(), parts.next(), parts.next()) else {
        return Vec::new();
    };
    let source = source.map(|source| source.trim_matches(['(', ')']));
    packages
        .get(name)
        .into_iter()
        .flatten()
        .filter(|package| {
            version.is_none_or(|version| package.resolved.version == version)
                && source.is_none_or(|source| package.source.as_deref() == Some(source))
        })
        .map(|package| node_id(name, package))
        .collect()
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
    let mut version_counts = BTreeMap::<&semver::Version, usize>::new();
    for candidate in candidates {
        *version_counts.entry(&candidate.version).or_insert(0) += 1;
    }
    Ok(candidates
        .iter()
        .filter(|package| {
            requirement.matches(&package.version)
                && (candidates.len() == 1 && edges.contains(declaration.name.as_str())
                    || version_counts.get(&package.version) == Some(&1)
                        && edges
                            .contains(format!("{} {}", declaration.name, package.version).as_str())
                    || package.source.as_ref().is_some_and(|source| {
                        edges.contains(
                            format!("{} {} ({source})", declaration.name, package.version).as_str(),
                        )
                    }))
        })
        .collect())
}
