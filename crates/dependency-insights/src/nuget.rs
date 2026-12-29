use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use roxmltree::{Node, ParsingOptions};
use shared_errors::Result;
use shared_types::dependency_insights::*;
use shared_types::package_versions::{NugetRange, nuget_version};

use crate::cargo::{MAX_CARGO_DOCUMENT_BYTES, MAX_CARGO_TOML_DEPTH, MAX_CARGO_TOML_NODES};
use crate::inventory::{LockGraph, LockNode};
use crate::npm::document::Document;
use crate::revision::{invalid_at, lock_text, text};

pub(crate) const NUGET_LOCK: &str = "packages.lock.json";
pub(crate) const NUGET_CONFIGS: [&str; 3] = ["NuGet.config", "NuGet.Config", "nuget.config"];
const PUBLIC_SOURCES: [&str; 3] = [
    "https://api.nuget.org/v3/index.json",
    "https://www.nuget.org/api/v2",
    "https://www.nuget.org/api/v2/",
];
const PACKAGE_REFERENCE: &str = "PackageReference";
const PACKAGE_VERSION: &str = "PackageVersion";
const PACKAGE_SOURCES: &str = "packageSources";
const SOURCE_ENTRY: &str = "add";
const INCLUDE: &str = "Include";
const VERSION: &str = "Version";
const VERSION_OVERRIDE: &str = "VersionOverride";
const CONDITION: &str = "Condition";
const OTHERWISE: &str = "Otherwise";
const PROJECT_TYPE: &str = "Project";
const BYTE_ORDER_MARK: char = '\u{feff}';
const MAX_PACKAGE_ID_BYTES: usize = 100;
const XML_LIMIT: &str = "XML document exceeds the byte, depth or node limit";
const INVALID_NAME: &str = "invalid NuGet package name";
const INVALID_LOCKED_VERSION: &str = "invalid locked NuGet version";
const DEPENDENCY_BUDGET: &str = "dependency count exceeds budget";

fn document<'a>(path: &str, bytes: &'a [u8]) -> Result<roxmltree::Document<'a>> {
    if bytes.len() > MAX_CARGO_DOCUMENT_BYTES {
        return Err(invalid_at(path, XML_LIMIT));
    }
    let nodes_limit =
        u32::try_from(MAX_CARGO_TOML_NODES).map_err(|_| invalid_at(path, XML_LIMIT))?;
    let options = ParsingOptions { allow_dtd: false, nodes_limit, ..ParsingOptions::default() };
    let source = text(path, bytes)?.trim_start_matches(BYTE_ORDER_MARK);
    let parsed = roxmltree::Document::parse_with_options(source, options)
        .map_err(|error| invalid_at(path, &error.to_string()))?;
    let too_deep = parsed
        .descendants()
        .any(|node| node.ancestors().take(MAX_CARGO_TOML_DEPTH + 1).count() > MAX_CARGO_TOML_DEPTH);
    if too_deep {
        return Err(invalid_at(path, XML_LIMIT));
    }
    Ok(parsed)
}

#[derive(Clone)]
struct Written {
    raw: String,
    span: Option<SourceSpan>,
}

struct Declared {
    name: String,
    version: Option<Written>,
    conditional: bool,
}

impl Declared {
    fn raw(&self) -> Option<&str> {
        self.version.as_ref().map(|written| written.raw.as_str())
    }

    fn constraint(&self, range: Option<&NugetRange>) -> DeclaredConstraint {
        let section = Some(PACKAGE_REFERENCE.to_owned());
        match &self.version {
            Some(Written { raw, span }) => DeclaredConstraint {
                kind: constraint_kind(raw, range),
                raw: raw.clone(),
                span: *span,
                section,
            },
            None => DeclaredConstraint {
                kind: ConstraintKind::Unparsed,
                raw: String::new(),
                span: None,
                section,
            },
        }
    }
}

fn span(node: Node<'_, '_>, range: std::ops::Range<usize>) -> Option<SourceSpan> {
    let position = node.document().text_pos_at(range.start);
    Some(SourceSpan {
        byte_start: u32::try_from(range.start).ok()?,
        byte_end: u32::try_from(range.end).ok()?,
        line: position.row,
        column: position.col,
    })
}

fn written_version<'a>(node: Node<'a, '_>, key: &str) -> Option<(&'a str, Option<SourceSpan>)> {
    if let Some(attribute) = node.attribute_node(key) {
        return Some((attribute.value().trim(), span(node, attribute.range_value())));
    }
    let child = node.children().find(|child| child.tag_name().name() == key)?;
    child.text().map(|value| (value.trim(), span(child, child.range())))
}

fn items(path: &str, bytes: &[u8], tag: &str) -> Result<Vec<Declared>> {
    let parsed = document(path, bytes)?;
    let mut found = Vec::new();
    for node in parsed.descendants().filter(|node| node.tag_name().name() == tag) {
        let Some(name) = node.attribute(INCLUDE).map(str::trim) else { continue };
        crate::input::check_name_length(name)?;
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(invalid_at(path, INVALID_NAME));
        }
        let written =
            written_version(node, VERSION_OVERRIDE).or_else(|| written_version(node, VERSION));
        if written.is_some_and(|(raw, _)| {
            raw.len() > MAX_DEPENDENCY_VERSION_BYTES || raw.chars().any(char::is_control)
        }) {
            return Err(invalid_at(path, INVALID_NAME));
        }
        let version = written.map(|(raw, span)| Written { raw: raw.to_owned(), span });
        let conditional = node
            .ancestors()
            .chain(node.children())
            .any(|near| near.has_attribute(CONDITION) || near.tag_name().name() == OTHERWISE);
        if found.len() >= MAX_DEPENDENCY_INSIGHTS {
            return Err(invalid_at(path, DEPENDENCY_BUDGET));
        }
        found.push(Declared { name: name.to_owned(), version, conditional });
    }
    Ok(found)
}

fn merged(items: Vec<Declared>) -> BTreeMap<String, Declared> {
    let mut merged: BTreeMap<String, Declared> = BTreeMap::new();
    for item in items {
        match merged.entry(Ecosystem::NuGet.package_key(&item.name)) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(item);
            }
            std::collections::btree_map::Entry::Occupied(slot) => {
                let known = slot.into_mut();
                known.conditional |= item.conditional || known.raw() != item.raw();
            }
        }
    }
    merged
}

fn declarations(
    (path, bytes): (&str, &[u8]),
    central: Option<(&str, &[u8])>,
) -> Result<Vec<Declared>> {
    let versions = match central {
        Some((path, bytes)) => merged(items(path, bytes, PACKAGE_VERSION)?),
        None => BTreeMap::new(),
    };
    Ok(merged(items(path, bytes, PACKAGE_REFERENCE)?)
        .into_iter()
        .map(|(key, mut item)| {
            if item.version.is_none()
                && let Some(central) = versions.get(&key)
            {
                item.version =
                    central.version.clone().map(|written| Written { span: None, ..written });
                item.conditional |= central.conditional;
            }
            if item.conditional {
                item.version = None;
            }
            item
        })
        .collect())
}

struct Locked {
    name: String,
    version: Option<String>,
    dependencies: Vec<String>,
}

pub(crate) struct NugetLock {
    path: String,
    frameworks: BTreeMap<String, BTreeMap<String, Locked>>,
}

impl NugetLock {
    fn parse(path: &str, bytes: &[u8]) -> Result<Self> {
        let document = Document { path, lockfile: true };
        let source = lock_text(path, bytes)?.trim_start_matches(BYTE_ORDER_MARK);
        let value = document.json(source.as_bytes())?;
        let root = document.object(&value)?;
        let mut frameworks = BTreeMap::new();
        for (framework, packages) in document.object(document.required(root, "dependencies")?)? {
            let mut locked = BTreeMap::new();
            for (name, entry) in document.object(packages)? {
                crate::input::check_name_length(name)?;
                let entry = document.object(entry)?;
                let project = document.optional_string(entry, "type")? == Some(PROJECT_TYPE);
                let version = match document.optional_string(entry, "resolved")? {
                    Some(version) if !project => {
                        if version.len() > MAX_DEPENDENCY_VERSION_BYTES
                            || nuget_version(version).is_none()
                        {
                            return Err(document.error(INVALID_LOCKED_VERSION));
                        }
                        Some(version.to_owned())
                    }
                    _ => None,
                };
                let dependencies = match entry.get("dependencies") {
                    Some(value) => document
                        .object(value)?
                        .keys()
                        .map(|name| Ecosystem::NuGet.package_key(name))
                        .collect(),
                    None => Vec::new(),
                };
                locked.insert(
                    Ecosystem::NuGet.package_key(name),
                    Locked { name: name.clone(), version, dependencies },
                );
            }
            frameworks.insert(framework.clone(), locked);
        }
        Ok(Self { path: path.to_owned(), frameworks })
    }

    fn resolved(&self, key: &str, range: Option<&NugetRange>) -> (Option<&str>, BTreeSet<&str>) {
        let mut spelling = None;
        let mut versions = BTreeSet::new();
        for locked in self.frameworks.values().filter_map(|packages| packages.get(key)) {
            let Some(version) = locked.version.as_deref() else { continue };
            let admitted = range.is_none_or(|range| {
                nuget_version(version).is_some_and(|version| range.matches(&version))
            });
            if admitted {
                spelling = Some(locked.name.as_str());
                versions.insert(version);
            }
        }
        (spelling, versions)
    }

    pub(crate) fn graph(&self) -> LockGraph {
        let id = |framework: &str, key: &str| -> Arc<str> { format!("{framework}/{key}").into() };
        let mut graph = LockGraph::new();
        for (framework, packages) in &self.frameworks {
            for (key, locked) in packages {
                let Some(version) = &locked.version else { continue };
                let node = LockNode {
                    name: locked.name.clone(),
                    version: version.clone(),
                    source: PackageSource::Registry,
                    dependencies: locked
                        .dependencies
                        .iter()
                        .map(|dependency| id(framework, dependency))
                        .collect(),
                };
                graph.insert(id(framework, key), node);
            }
        }
        graph
    }
}

fn valid_package_id(name: &str) -> bool {
    name.len() <= MAX_PACKAGE_ID_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn constraint_kind(raw: &str, range: Option<&NugetRange>) -> ConstraintKind {
    match range {
        None => ConstraintKind::Unparsed,
        Some(range) if range.is_exact() => ConstraintKind::Exact,
        Some(_) if raw.contains('*') => ConstraintKind::Wildcard,
        Some(_) => ConstraintKind::Range,
    }
}

pub(crate) fn analyze(
    project: (&str, &[u8]),
    central: Option<(&str, &[u8])>,
    lockfile: Option<(&str, &[u8])>,
) -> Result<(Vec<DependencyInsight>, Option<NugetLock>)> {
    let path = project.0;
    let lock = lockfile.map(|(path, bytes)| NugetLock::parse(path, bytes)).transpose()?;
    let workspace_root = path.rsplit_once('/').map_or("", |(directory, _)| directory);
    let mut rows = Vec::new();
    for declared in declarations(project, central)? {
        let range = declared.raw().and_then(NugetRange::parse);
        let public = valid_package_id(&declared.name);
        let base = DependencyInsight {
            identity: DependencyIdentity {
                ecosystem: Ecosystem::NuGet,
                name: declared.name.clone(),
                alias_of: None,
                source: if public { PackageSource::Registry } else { PackageSource::Unsupported },
                version: None,
                manifest_path: path.to_owned(),
                workspace_root: workspace_root.to_owned(),
            },
            declared: declared.constraint(range.as_ref()),
            resolved: None,
            resolution_state: ResolutionState::Unresolved,
            unsupported_reason: None,
            failure_reason: None,
            findings: Vec::new(),
            releases: ReleaseAvailability::default(),
            provenance: AdvisoryProvenance::default(),
            status: DependencyInsightStatus::Unknown,
        };
        if !public {
            rows.push(DependencyInsight {
                resolution_state: ResolutionState::UnsupportedSource,
                status: DependencyInsightStatus::Unsupported,
                ..base
            });
            continue;
        }
        let Some(lock) = &lock else {
            rows.push(DependencyInsight {
                resolution_state: ResolutionState::LockfileMissing,
                ..base
            });
            continue;
        };
        let key = Ecosystem::NuGet.package_key(&declared.name);
        let (spelling, versions) = lock.resolved(&key, range.as_ref());
        let Some(spelling) = spelling else {
            rows.push(base);
            continue;
        };
        for version in versions {
            let mut row = base.clone();
            row.identity.name = spelling.to_owned();
            row.resolution_state = ResolutionState::Resolved;
            row.resolved = Some(ResolvedVersion {
                version: version.to_owned(),
                span: None,
                lockfile_path: lock.path.clone(),
            });
            rows.push(row);
        }
        if rows.len() > MAX_DEPENDENCY_INSIGHTS {
            return Err(invalid_at(path, DEPENDENCY_BUDGET));
        }
    }
    Ok((rows, lock))
}

pub(crate) fn names_private_source(path: &str, bytes: &[u8]) -> Result<bool> {
    Ok(document(path, bytes)?
        .descendants()
        .filter(|node| node.tag_name().name() == PACKAGE_SOURCES)
        .flat_map(|sources| sources.children())
        .filter(|entry| entry.tag_name().name() == SOURCE_ENTRY)
        .any(|entry| {
            !entry.attribute("value").is_some_and(|value| PUBLIC_SOURCES.contains(&value))
        }))
}
