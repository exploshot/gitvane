use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::dependency_insights::*;
use shared_types::package_versions::{PythonSpecifiers, python_version};
use toml::Value;

use crate::cargo::validate_document;
use crate::input::{check_name_length, validate_dependency_path};
use crate::inventory::{LockGraph, LockNode};
use crate::npm::document::Document;
use crate::revision::{declared_row, invalid_at, lock_text, text};

pub(crate) const UV_LOCK: &str = "uv.lock";
pub(crate) const POETRY_LOCK: &str = "poetry.lock";
pub(crate) const LOCKS: [&str; 2] = [UV_LOCK, POETRY_LOCK];
const MAX_INCLUDED_FILES: usize = 64;
const PUBLIC_INDEXES: [&str; 4] = [
    "https://pypi.org/simple",
    "https://pypi.org/simple/",
    "https://pypi.python.org/simple",
    "https://pypi.python.org/simple/",
];
const INDEX_OPTIONS: [(&str, Option<&str>); 3] =
    [("--index-url", Some("-i")), ("--extra-index-url", None), ("--find-links", Some("-f"))];
const INCLUDE_OPTION: (&str, &str) = ("--requirement", "-r");
const NO_INDEX_OPTION: &str = "--no-index";
const ARCHIVE_SUFFIXES: [&str; 3] = [".whl", ".tar.gz", ".zip"];
const OPERATOR_STARTS: [char; 5] = ['<', '>', '=', '!', '~'];
const INTERPRETER_ENTRY: &str = "python";
const PUBLIC_SOURCE_NAME: &str = "pypi";
const PROJECT_SECTION: &str = "project.dependencies";
const OPTIONAL_SECTION: &str = "project.optional-dependencies";
const GROUPS_SECTION: &str = "dependency-groups";
const POETRY_SECTION: &str = "tool.poetry.dependencies";
const POETRY_DEV_SECTION: &str = "tool.poetry.dev-dependencies";
const POETRY_GROUP_SECTION: &str = "tool.poetry.group";
const INVALID_NAME: &str = "invalid Python requirement";
const INVALID_LOCK: &str = "invalid locked Python package";
const DEPENDENCY_BUDGET: &str = "dependency count exceeds budget";

struct Declared {
    name: String,
    raw: String,
    section: Option<String>,
    source: PackageSource,
    conditional: bool,
}

#[derive(Default)]
pub(crate) struct PythonDocument {
    declared: Vec<Declared>,
    pub(crate) private: bool,
}

impl PythonDocument {
    fn declare(
        &mut self,
        path: &str,
        section: Option<&str>,
        (name, raw): (&str, &str),
        source: PackageSource,
    ) -> Result<()> {
        check_name_length(name)?;
        if name.is_empty()
            || name.chars().any(char::is_control)
            || raw.len() > MAX_DEPENDENCY_VERSION_BYTES
            || raw.chars().any(char::is_control)
        {
            return Err(invalid_at(path, INVALID_NAME));
        }
        if self.declared.len() >= MAX_DEPENDENCY_INSIGHTS {
            return Err(invalid_at(path, DEPENDENCY_BUDGET));
        }
        self.declared.push(Declared {
            name: name.to_owned(),
            raw: raw.to_owned(),
            section: section.map(str::to_owned),
            source,
            conditional: false,
        });
        Ok(())
    }

    fn merged(&self) -> Vec<Declared> {
        let mut merged: BTreeMap<(Option<&str>, String), Declared> = BTreeMap::new();
        for item in &self.declared {
            let key = (item.section.as_deref(), Ecosystem::PyPi.package_key(&item.name));
            let known = merged.entry(key).or_insert_with(|| Declared {
                name: item.name.clone(),
                raw: item.raw.clone(),
                section: item.section.clone(),
                source: item.source,
                conditional: false,
            });
            known.conditional |= known.raw != item.raw;
        }
        merged.into_values().collect()
    }
}

fn requirement(line: &str) -> Option<(&str, &str)> {
    let line = line.split(';').next()?.trim();
    let name = line
        .split(|next: char| !(next.is_ascii_alphanumeric() || matches!(next, '-' | '_' | '.')))
        .next()?;
    if !name.starts_with(|first: char| first.is_ascii_alphanumeric())
        || ARCHIVE_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
    {
        return None;
    }
    let mut rest = line.get(name.len()..)?.trim_start();
    if let Some(extras) = rest.strip_prefix('[') {
        rest = extras.split_once(']')?.1.trim_start();
    }
    let rest = rest.trim_start_matches('(').trim_end_matches(')').trim();
    (rest.is_empty() || rest.starts_with(OPERATOR_STARTS)).then_some((name, rest))
}

fn logical_lines(source: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut joined = String::new();
    for line in source.trim_start_matches('\u{feff}').lines() {
        if let Some(head) = line.trim_end().strip_suffix('\\') {
            joined.push_str(head);
            continue;
        }
        joined.push_str(line);
        lines.push(std::mem::take(&mut joined));
    }
    lines.push(joined);
    lines
}

fn without_comment(line: &str) -> &str {
    let line = line.trim();
    if line.starts_with('#') {
        return "";
    }
    let mut head = line;
    for marker in [" #", "\t#"] {
        if let Some((before, _)) = head.split_once(marker) {
            head = before;
        }
    }
    head.trim_end()
}

fn option<'a>(line: &'a str, long: &str, short: Option<&str>) -> Option<&'a str> {
    line.strip_prefix(long)
        .and_then(|rest| rest.strip_prefix(['=', ' ', '\t']))
        .or_else(|| short.and_then(|short| line.strip_prefix(short)))
        .map(str::trim)
}

fn include_target(from: &str, target: &str) -> Option<String> {
    if target.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop()?;
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    let joined = parts.join("/");
    validate_dependency_path(&joined, false).then_some(joined)
}

fn includes(path: &str, source: &str) -> Vec<String> {
    let (long, short) = INCLUDE_OPTION;
    logical_lines(source)
        .iter()
        .filter_map(|line| option(without_comment(line), long, Some(short)))
        .filter_map(|target| include_target(path, target))
        .collect()
}

pub(crate) fn included(
    roots: &[String],
    mut read: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
) -> Result<Vec<String>> {
    let mut seen: BTreeSet<String> = roots.iter().cloned().collect();
    let mut queue: Vec<String> =
        roots.iter().filter(|path| path.ends_with(PYTHON_REQUIREMENTS_SUFFIX)).cloned().collect();
    let mut found = Vec::new();
    while let Some(path) = queue.pop() {
        let bytes = match read(&path) {
            Ok(Some(bytes)) => bytes,
            Ok(None) | Err(Error::Validation { .. }) => continue,
            Err(error) => return Err(error),
        };
        for target in includes(&path, &String::from_utf8_lossy(&bytes)) {
            if found.len() < MAX_INCLUDED_FILES && seen.insert(target.clone()) {
                found.push(target.clone());
                queue.push(target);
            }
        }
    }
    Ok(found)
}

fn requirements(path: &str, source: &str) -> Result<PythonDocument> {
    let mut document = PythonDocument::default();
    for line in logical_lines(source) {
        let line = without_comment(&line);
        if line.starts_with('-') {
            document.private |= line.starts_with(NO_INDEX_OPTION)
                || INDEX_OPTIONS
                    .iter()
                    .filter_map(|(long, short)| option(line, long, *short))
                    .any(|index| !PUBLIC_INDEXES.contains(&index));
            continue;
        }
        let Some(line) = line.split(" --").next() else { continue };
        if let Some(found) = requirement(line) {
            document.declare(path, None, found, PackageSource::Registry)?;
        }
    }
    Ok(document)
}

fn source_of(table: &Value) -> PackageSource {
    let has = |key: &str| table.get(key).is_some();
    let index = table.get("source").or_else(|| table.get("index")).and_then(Value::as_str);
    if has("git") {
        PackageSource::Git
    } else if has("path") || has("url") || has("file") || has("workspace") {
        PackageSource::Path
    } else if index.is_some_and(|name| !name.eq_ignore_ascii_case(PUBLIC_SOURCE_NAME)) {
        PackageSource::PrivateRegistry
    } else {
        PackageSource::Registry
    }
}

fn alternatives(value: &Value) -> &[Value] {
    if let Value::Array(values) = value { values } else { std::slice::from_ref(value) }
}

fn private_index(tool: &Value) -> bool {
    let public = |url: &Value| url.as_str().is_some_and(|url| PUBLIC_INDEXES.contains(&url));
    let uv = tool.get("uv");
    let listed = ["index-url", "extra-index-url", "find-links"]
        .iter()
        .filter_map(|key| uv?.get(*key))
        .flat_map(alternatives)
        .any(|url| !public(url));
    let declared =
        [uv.and_then(|uv| uv.get("index")), tool.get("poetry").and_then(|own| own.get("source"))]
            .into_iter()
            .flatten()
            .flat_map(alternatives)
            .filter_map(|index| index.get("url"))
            .any(|url| !public(url));
    listed || declared
}

struct Pyproject<'a> {
    path: &'a str,
    overrides: BTreeMap<String, PackageSource>,
    document: PythonDocument,
}

impl Pyproject<'_> {
    fn strings(&mut self, section: &str, values: Option<&Value>) -> Result<()> {
        let values = values.and_then(Value::as_array).into_iter().flatten();
        for (name, raw) in values.filter_map(Value::as_str).filter_map(requirement) {
            let source = match self.overrides.get(&Ecosystem::PyPi.package_key(name)) {
                Some(source) => *source,
                None => PackageSource::Registry,
            };
            self.document.declare(self.path, Some(section), (name, raw), source)?;
        }
        Ok(())
    }

    fn groups(&mut self, section: &str, groups: Option<&Value>) -> Result<()> {
        for (group, values) in groups.and_then(Value::as_table).into_iter().flatten() {
            self.strings(&format!("{section}.{group}"), Some(values))?;
        }
        Ok(())
    }

    fn poetry(&mut self, section: &str, table: Option<&Value>) -> Result<()> {
        for (name, value) in table.and_then(Value::as_table).into_iter().flatten() {
            if name == INTERPRETER_ENTRY {
                continue;
            }
            for entry in alternatives(value) {
                let written =
                    entry.as_str().or_else(|| entry.get("version").and_then(Value::as_str));
                let raw = match written {
                    Some(written) => written.trim(),
                    None => "",
                };
                let source = source_of(entry);
                self.document.declare(self.path, Some(section), (name, raw), source)?;
            }
        }
        Ok(())
    }
}

fn pyproject(path: &str, source: &str) -> Result<PythonDocument> {
    let root = validate_document(source).map_err(|detail| invalid_at(path, detail))?;
    let tool = root.get("tool");
    let sources = tool.and_then(|tool| tool.get("uv")?.get("sources")?.as_table());
    let overrides = sources
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| {
            let source = alternatives(value)
                .iter()
                .map(source_of)
                .find(|source| !source.is_public_registry())?;
            Some((Ecosystem::PyPi.package_key(name), source))
        })
        .collect();
    let mut reader = Pyproject { path, overrides, document: PythonDocument::default() };
    reader.document.private = tool.is_some_and(private_index);
    let project = root.get("project");
    reader.strings(PROJECT_SECTION, project.and_then(|project| project.get("dependencies")))?;
    let optional = project.and_then(|project| project.get("optional-dependencies"));
    reader.groups(OPTIONAL_SECTION, optional)?;
    reader.groups(GROUPS_SECTION, root.get("dependency-groups"))?;
    let poetry = tool.and_then(|tool| tool.get("poetry"));
    reader.poetry(POETRY_SECTION, poetry.and_then(|own| own.get("dependencies")))?;
    reader.poetry(POETRY_DEV_SECTION, poetry.and_then(|own| own.get("dev-dependencies")))?;
    let groups = poetry.and_then(|own| own.get("group")?.as_table());
    for (group, value) in groups.into_iter().flatten() {
        let section = format!("{POETRY_GROUP_SECTION}.{group}");
        reader.poetry(&section, value.get("dependencies"))?;
    }
    Ok(reader.document)
}

pub(crate) fn document(path: &str, bytes: &[u8]) -> Result<PythonDocument> {
    let source = text(path, bytes)?;
    if path.ends_with(PYTHON_REQUIREMENTS_SUFFIX) {
        requirements(path, source)
    } else {
        pyproject(path, source)
    }
}

pub(crate) fn private_documents(documents: &BTreeMap<String, Vec<u8>>) -> BTreeSet<&str> {
    documents
        .iter()
        .filter(|(path, _)| {
            path.ends_with(PYTHON_REQUIREMENTS_SUFFIX)
                || path.rsplit('/').next() == Some(PYTHON_PROJECT_FILE)
        })
        .filter(|(path, bytes)| !matches!(document(path, bytes), Ok(read) if !read.private))
        .map(|(path, _)| path.as_str())
        .collect()
}

struct Locked {
    name: String,
    version: String,
    source: PackageSource,
    dependencies: Vec<(String, Option<String>)>,
}

#[derive(Default)]
struct PythonLock {
    packages: Vec<(String, Locked)>,
    members: BTreeSet<String>,
}

fn public_or_private(url: Option<&str>) -> PackageSource {
    if url.is_some_and(|url| PUBLIC_INDEXES.contains(&url)) {
        PackageSource::Registry
    } else {
        PackageSource::PrivateRegistry
    }
}

fn uv_source(source: Option<&Value>) -> PackageSource {
    let has = |key: &str| source.and_then(|source| source.get(key)).is_some();
    if has("registry") {
        public_or_private(source.and_then(|source| source.get("registry")?.as_str()))
    } else if has("git") {
        PackageSource::Git
    } else if has("directory") || has("path") {
        PackageSource::Path
    } else {
        PackageSource::Unsupported
    }
}

fn poetry_source(source: Option<&Value>) -> PackageSource {
    let Some(source) = source else { return PackageSource::Registry };
    match source.get("type").and_then(Value::as_str) {
        Some("git") => PackageSource::Git,
        Some("directory" | "file") => PackageSource::Path,
        Some("legacy") => public_or_private(source.get("url").and_then(Value::as_str)),
        _ => PackageSource::Unsupported,
    }
}

fn uv_edges(package: &Value) -> Vec<(String, Option<String>)> {
    let optional = package.get("optional-dependencies").and_then(Value::as_table);
    package
        .get("dependencies")
        .into_iter()
        .chain(optional.into_iter().flat_map(|groups| groups.values()))
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|edge| {
            let name = Ecosystem::PyPi.package_key(edge.get("name")?.as_str()?);
            Some((name, edge.get("version").and_then(Value::as_str).map(str::to_owned)))
        })
        .collect()
}

impl PythonLock {
    fn parse(path: &str, bytes: &[u8]) -> Result<Self> {
        let failed = Document { path, lockfile: true };
        let uv = path.rsplit('/').next() == Some(UV_LOCK);
        let root =
            validate_document(lock_text(path, bytes)?).map_err(|detail| failed.error(detail))?;
        let mut lock = Self::default();
        for package in root.get("package").and_then(Value::as_array).into_iter().flatten() {
            let source = package.get("source");
            let local = source.and_then(|source| {
                source.get("virtual").or_else(|| source.get("editable"))?.as_str()
            });
            if let Some(directory) = local.filter(|_| uv) {
                let directory = directory.trim_start_matches("./").trim_start_matches('.');
                lock.members.insert(directory.to_owned());
                continue;
            }
            let field = |key: &str| package.get(key).and_then(Value::as_str);
            let (Some(name), Some(version)) = (field("name"), field("version")) else {
                return Err(failed.error(INVALID_LOCK));
            };
            check_name_length(name)?;
            if version.len() > MAX_DEPENDENCY_VERSION_BYTES || python_version(version).is_none() {
                return Err(failed.error(INVALID_LOCK));
            }
            let (source, dependencies) = if uv {
                (uv_source(source), uv_edges(package))
            } else {
                let table = package.get("dependencies").and_then(Value::as_table);
                let names = table.into_iter().flat_map(|table| table.keys());
                let edges = names.map(|name| (Ecosystem::PyPi.package_key(name), None));
                (poetry_source(source), edges.collect())
            };
            let locked =
                Locked { name: name.to_owned(), version: version.to_owned(), source, dependencies };
            lock.packages.push((Ecosystem::PyPi.package_key(name), locked));
        }
        Ok(lock)
    }

    fn graph(&self) -> LockGraph {
        let id = |key: &str, version: &str| -> Arc<str> { format!("{key}@{version}").into() };
        let mut versions: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (key, locked) in &self.packages {
            versions.entry(key).or_default().push(&locked.version);
        }
        let mut graph = LockGraph::new();
        for (key, locked) in &self.packages {
            let dependencies = locked
                .dependencies
                .iter()
                .flat_map(|(name, wanted)| {
                    let known = versions.get(name.as_str()).into_iter().flatten();
                    known
                        .filter(|version| wanted.as_deref().is_none_or(|only| only == **version))
                        .map(|version| id(name, version))
                })
                .collect();
            let node = LockNode {
                name: locked.name.clone(),
                version: locked.version.clone(),
                source: locked.source,
                dependencies,
            };
            graph.insert(id(key, &locked.version), node);
        }
        graph
    }
}

fn constraint_kind(raw: &str, specifiers: Option<&PythonSpecifiers>) -> ConstraintKind {
    match specifiers {
        None => ConstraintKind::Unparsed,
        Some(specifiers) if specifiers.pinned().is_some() => ConstraintKind::Exact,
        Some(_) if raw.is_empty() || raw.contains('*') => ConstraintKind::Wildcard,
        Some(_) if raw.starts_with('^') => ConstraintKind::Caret,
        Some(_) if raw.starts_with('~') => ConstraintKind::Tilde,
        Some(_) => ConstraintKind::Range,
    }
}

pub(crate) fn analyze(
    path: &str,
    document: &PythonDocument,
    lockfile: Option<(&str, &[u8])>,
    member: Option<&str>,
) -> Result<(Vec<DependencyInsight>, LockGraph)> {
    let lock = match lockfile {
        Some((lock_path, bytes)) => {
            let lock = PythonLock::parse(lock_path, bytes)?;
            let owns = member.is_none_or(|member| lock.members.contains(member));
            owns.then_some((lock_path, lock))
        }
        None => None,
    };
    let workspace_root = path.rsplit_once('/').map_or("", |(directory, _)| directory);
    let mut graph = match &lock {
        Some((_, lock)) => lock.graph(),
        None => LockGraph::new(),
    };
    let mut rows = Vec::new();
    for declared in document.merged() {
        let parsed = PythonSpecifiers::parse(&declared.raw);
        let kind = constraint_kind(&declared.raw, parsed.as_ref());
        let specifiers = parsed.filter(|_| !declared.conditional);
        let identity = DependencyIdentity {
            ecosystem: Ecosystem::PyPi,
            name: declared.name.clone(),
            alias_of: None,
            source: declared.source,
            version: None,
            manifest_path: path.to_owned(),
            workspace_root: workspace_root.to_owned(),
        };
        let constraint = DeclaredConstraint {
            raw: declared.raw.clone(),
            span: None,
            kind,
            section: declared.section.clone(),
        };
        let base = declared_row(identity, constraint);
        if !declared.source.is_public_registry() {
            rows.push(base);
            continue;
        }
        let key = Ecosystem::PyPi.package_key(&declared.name);
        let resolved = |mut row: DependencyInsight, version: &str, lockfile: &str| {
            row.resolution_state = ResolutionState::Resolved;
            row.resolved = Some(ResolvedVersion {
                version: version.to_owned(),
                span: None,
                lockfile_path: lockfile.to_owned(),
            });
            row
        };
        match &lock {
            Some((lock_path, lock)) => {
                let admitted = lock.packages.iter().filter(|(name, locked)| {
                    *name == key
                        && specifiers.as_ref().is_none_or(|specifiers| {
                            python_version(&locked.version)
                                .is_some_and(|version| specifiers.matches(&version))
                        })
                });
                let before = rows.len();
                for (_, locked) in admitted {
                    let mut identity = base.identity.clone();
                    identity.name = locked.name.clone();
                    identity.source = locked.source;
                    let row = declared_row(identity, base.declared.clone());
                    rows.push(if locked.source.is_public_registry() {
                        resolved(row, &locked.version, lock_path)
                    } else {
                        row
                    });
                }
                if rows.len() == before {
                    rows.push(base);
                }
            }
            None => match specifiers.as_ref().and_then(PythonSpecifiers::pinned) {
                Some(version) => {
                    let node = LockNode {
                        name: declared.name.clone(),
                        version: version.to_owned(),
                        source: PackageSource::Registry,
                        dependencies: Vec::new(),
                    };
                    graph.insert(format!("{key}@{version}").into(), node);
                    rows.push(resolved(base, version, path));
                }
                None => rows.push(DependencyInsight {
                    resolution_state: ResolutionState::LockfileMissing,
                    ..base
                }),
            },
        }
        if rows.len() > MAX_DEPENDENCY_INSIGHTS {
            return Err(invalid_at(path, DEPENDENCY_BUDGET));
        }
    }
    Ok((rows, graph))
}
