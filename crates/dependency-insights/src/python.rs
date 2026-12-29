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
use crate::revision::{
    DEPENDENCY_BUDGET, MAX_REVISION_DEPTH, ancestors, check_declaration, declared_row, directory,
    invalid_at, lock_text, resolved_row, text,
};

pub(crate) const UV_LOCK: &str = "uv.lock";
pub(crate) const POETRY_LOCK: &str = "poetry.lock";
pub(crate) const CONFIGS: [&str; 4] = ["uv.toml", "pdm.toml", "pip.conf", "pip.ini"];
const PIP_CONFIGS: [&str; 2] = ["pip.conf", "pip.ini"];
const UV_CONFIG: &str = "uv.toml";
const PDM_CONFIG: &str = "pdm.toml";
const SOURCE_TABLES: [(&str, &str); 3] =
    [("poetry", "source"), ("pdm", "source"), ("rye", "sources")];
const VARIABLE_TOOLS: [&str; 2] = ["hatch", "pdm"];
const INDEX_VARIABLES: [&str; 3] = ["_index", "find_links", "pypi_url"];
const PIP_KEYS: [&str; 2] = ["index", "find-links"];
pub(crate) const LOCKS: [&str; 2] = [UV_LOCK, POETRY_LOCK];
const MAX_INCLUDED_FILES: usize = 64;
const PUBLIC_INDEXES: [&str; 4] = [
    "https://pypi.org/simple",
    "https://pypi.org/simple/",
    "https://pypi.python.org/simple",
    "https://pypi.python.org/simple/",
];
const INDEX_OPTIONS: [(&str, &str); 4] =
    [("--index-url", "-i"), ("--extra-index-url", ""), ("--find-links", "-f"), ("--no-index", "")];
const INCLUDE_OPTIONS: [(&str, &str, bool); 2] =
    [("--requirement", "-r", true), ("--constraint", "-c", false)];
const URL_KEYS: [&str; 4] = ["index-url", "extra-index-url", "extra-index-urls", "find-links"];
const ANY_VERSION: &str = "";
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
    private: bool,
    sources: BTreeMap<String, PackageSource>,
}

impl PythonDocument {
    fn declare(
        &mut self,
        path: &str,
        section: Option<&str>,
        (name, raw): (&str, &str),
        source: PackageSource,
    ) -> Result<()> {
        check_declaration(path, (name, Some(raw)), self.declared.len(), INVALID_NAME)?;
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

fn options(line: &str) -> Vec<(&str, Option<&str>)> {
    let mut words = line.split_whitespace().peekable();
    let mut found = Vec::new();
    while let Some(word) = words.next() {
        if !word.starts_with('-') {
            continue;
        }
        let (name, attached) = if word.starts_with("--") {
            match word.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (word, None),
            }
        } else {
            match word.split_at_checked(2) {
                Some((name, rest)) => (name, Some(rest.trim_start_matches('='))),
                None => (word, None),
            }
        };
        let attached = attached.filter(|value| !value.is_empty());
        let value = attached.or_else(|| words.next_if(|next| !next.starts_with('-')));
        found.push((name, value));
    }
    found
}

fn named(name: &str, long: &str, short: &str) -> bool {
    name == short || (name.len() > 2 && long.starts_with(name))
}

fn public_index(url: &str) -> bool {
    PUBLIC_INDEXES.contains(&url)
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
    (parts.len() <= MAX_REVISION_DEPTH && validate_dependency_path(&joined, false))
        .then_some(joined)
}

struct Include {
    target: Option<String>,
    declares: bool,
}

fn includes(path: &str, source: &str) -> Vec<Include> {
    let mut found = Vec::new();
    for line in logical_lines(source) {
        for (name, value) in options(without_comment(&line)) {
            let option = INCLUDE_OPTIONS.iter().find(|(long, short, _)| named(name, long, short));
            if let Some((_, _, declares)) = option {
                let target = value.and_then(|value| include_target(path, value));
                found.push(Include { target, declares: *declares });
            }
        }
    }
    found
}

fn readable(
    read: &mut impl FnMut(&str) -> Result<Option<Vec<u8>>>,
    path: &str,
) -> Result<Option<Vec<u8>>> {
    match read(path) {
        Err(Error::Validation { .. }) => Ok(None),
        other => other,
    }
}

pub fn included(
    roots: &[String],
    mut read: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
) -> Result<(Vec<String>, bool)> {
    let mut tried: BTreeSet<String> = roots.iter().cloned().collect();
    let mut queue = Vec::new();
    for root in roots.iter().filter(|path| path.ends_with(PYTHON_REQUIREMENTS_SUFFIX)) {
        if let Some(bytes) = readable(&mut read, root)? {
            queue.push((root.clone(), bytes));
        }
    }
    let mut found = Vec::new();
    let mut complete = true;
    let mut followed = 0;
    while let Some((path, bytes)) = queue.pop() {
        for include in includes(&path, &String::from_utf8_lossy(&bytes)) {
            let Some(target) = include.target else {
                complete = false;
                continue;
            };
            if !tried.insert(target.clone()) {
                continue;
            }
            followed += 1;
            let bytes =
                if followed <= MAX_INCLUDED_FILES { readable(&mut read, &target)? } else { None };
            match bytes {
                Some(bytes) => {
                    found.push(target.clone());
                    queue.push((target, bytes));
                }
                None => complete = false,
            }
        }
    }
    Ok((found, complete))
}

fn requirements(path: &str, source: &str) -> Result<PythonDocument> {
    let mut document = PythonDocument::default();
    for line in logical_lines(source) {
        let line = without_comment(&line);
        document.private |= options(line).into_iter().any(|(name, value)| {
            INDEX_OPTIONS.iter().any(|(long, short)| named(name, long, short))
                && value.is_none_or(|url| !public_index(url))
        });
        if line.starts_with('-') {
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

fn private_url(url: &Value) -> bool {
    url.as_str().is_none_or(|url| !public_index(url))
}

fn private_entry(entry: &Value) -> bool {
    let name = entry.get("name").and_then(Value::as_str);
    match entry.get("url") {
        Some(url) => private_url(url),
        None => !name.is_some_and(|name| name.eq_ignore_ascii_case(PUBLIC_SOURCE_NAME)),
    }
}

fn private_settings(table: &Value) -> bool {
    let indexes = table.get("index").into_iter().flat_map(alternatives);
    table.get("no-index").and_then(Value::as_bool) == Some(true)
        || URL_KEYS.iter().filter_map(|key| table.get(*key)).flat_map(alternatives).any(private_url)
        || indexes.filter_map(|index| index.get("url")).any(private_url)
}

fn private_uv(uv: &Value) -> bool {
    private_settings(uv) || uv.get("pip").is_some_and(private_settings)
}

fn names_index_variable(value: &Value) -> bool {
    match value {
        Value::Table(table) => table.iter().any(|(key, value)| {
            let key = key.to_ascii_lowercase();
            INDEX_VARIABLES.iter().any(|marker| key.contains(marker)) || names_index_variable(value)
        }),
        Value::Array(values) => values.iter().any(names_index_variable),
        _ => false,
    }
}

fn private_index(tool: &Value) -> bool {
    let uv = tool.get("uv");
    let pixi = tool.get("pixi");
    let features = pixi.and_then(|pixi| pixi.get("feature")?.as_table());
    let options = features.into_iter().flat_map(|features| features.values()).chain(pixi);
    let sources = SOURCE_TABLES.iter().filter_map(|(name, key)| tool.get(*name)?.get(*key));
    uv.is_some_and(private_uv)
        || options.filter_map(|table| table.get("pypi-options")).any(private_settings)
        || sources.flat_map(alternatives).any(private_entry)
        || VARIABLE_TOOLS.iter().filter_map(|name| tool.get(*name)).any(names_index_variable)
}

fn private_pdm_config(root: &Value) -> bool {
    let pypi = root.get("pypi").and_then(Value::as_table);
    pypi.into_iter().flatten().any(|(key, value)| match key.as_str() {
        "url" => private_url(value),
        "verify_ssl" | "ignore_stored_index" => false,
        _ => true,
    })
}

fn private_pip_config(source: &str) -> bool {
    let settings = source.lines().map(str::trim).filter(|line| !line.starts_with(['#', ';']));
    settings.filter_map(|line| line.split_once(['=', ':'])).any(|(key, value)| {
        let key = key.to_ascii_lowercase();
        PIP_KEYS.iter().any(|marker| key.contains(marker)) && !public_index(value.trim())
    })
}

fn poetry_constraint<'a>(path: &str, entry: &'a Value) -> Result<&'a str> {
    let written = match entry {
        Value::Table(table) => table.get("version"),
        other => Some(other),
    };
    match written {
        None => Ok(ANY_VERSION),
        Some(Value::String(written)) => Ok(written.trim()),
        Some(_) => Err(invalid_at(path, INVALID_NAME)),
    }
}

struct Pyproject<'a> {
    path: &'a str,
    document: PythonDocument,
}

impl Pyproject<'_> {
    fn strings(&mut self, section: &str, values: Option<&Value>) -> Result<()> {
        let values = values.and_then(Value::as_array).into_iter().flatten();
        for found in values.filter_map(Value::as_str).filter_map(requirement) {
            self.document.declare(self.path, Some(section), found, PackageSource::Registry)?;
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
                let raw = poetry_constraint(self.path, entry)?;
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
    let mut reader = Pyproject { path, document: PythonDocument::default() };
    reader.document.sources = sources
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
    let poetry = tool.and_then(|tool| tool.get("poetry"));
    reader.document.private = tool.is_some_and(private_index);
    let project = root.get("project");
    reader.strings(PROJECT_SECTION, project.and_then(|project| project.get("dependencies")))?;
    let optional = project.and_then(|project| project.get("optional-dependencies"));
    reader.groups(OPTIONAL_SECTION, optional)?;
    reader.groups(GROUPS_SECTION, root.get("dependency-groups"))?;
    reader.poetry(POETRY_SECTION, poetry.and_then(|own| own.get("dependencies")))?;
    reader.poetry(POETRY_DEV_SECTION, poetry.and_then(|own| own.get("dev-dependencies")))?;
    let groups = poetry.and_then(|own| own.get("group")?.as_table());
    for (group, value) in groups.into_iter().flatten() {
        let section = format!("{POETRY_GROUP_SECTION}.{group}");
        reader.poetry(&section, value.get("dependencies"))?;
    }
    Ok(reader.document)
}

fn named_in(path: &str, names: &[&str]) -> bool {
    path.rsplit('/').next().is_some_and(|name| names.contains(&name))
}

fn document(path: &str, bytes: &[u8]) -> Result<PythonDocument> {
    let source = text(path, bytes)?;
    let table = || validate_document(source).map_err(|detail| invalid_at(path, detail));
    let private = match path.rsplit('/').next() {
        Some(PYTHON_PROJECT_FILE) => return pyproject(path, source),
        Some(UV_CONFIG) => private_uv(&table()?),
        Some(PDM_CONFIG) => private_pdm_config(&table()?),
        Some(name) if PIP_CONFIGS.contains(&name) => private_pip_config(source),
        _ => return requirements(path, source),
    };
    Ok(PythonDocument { private, ..PythonDocument::default() })
}

#[derive(Default)]
pub(crate) struct PythonFiles<'a> {
    pub(crate) parsed: BTreeMap<&'a str, PythonDocument>,
    pub(crate) failed: BTreeMap<&'a str, Error>,
    pub(crate) declaring: BTreeSet<&'a str>,
    pub(crate) private: BTreeSet<&'a str>,
}

impl<'a> PythonFiles<'a> {
    pub(crate) fn read(documents: &'a BTreeMap<String, Vec<u8>>) -> Self {
        let mut files = Self::default();
        let mut edges: Vec<(&str, &str)> = Vec::new();
        let mut unread = BTreeSet::new();
        let mut queue = Vec::new();
        for path in documents.keys().map(String::as_str) {
            if path.rsplit('/').next().is_some_and(|name| Ecosystem::PyPi.is_manifest(name)) {
                files.declaring.insert(path);
                queue.push(path);
            } else if named_in(path, &CONFIGS) {
                queue.push(path);
            }
        }
        while let Some(path) = queue.pop() {
            if files.parsed.contains_key(path) || files.failed.contains_key(path) {
                continue;
            }
            let Some(bytes) = documents.get(path) else { continue };
            match document(path, bytes) {
                Ok(read) => {
                    files.parsed.insert(path, read);
                }
                Err(error) => {
                    files.failed.insert(path, error);
                }
            }
            if named_in(path, &[PYTHON_PROJECT_FILE]) || named_in(path, &CONFIGS) {
                continue;
            }
            for include in includes(path, &String::from_utf8_lossy(bytes)) {
                let Some((target, _)) =
                    include.target.and_then(|target| documents.get_key_value(&target))
                else {
                    unread.insert(path);
                    continue;
                };
                if include.declares {
                    files.declaring.insert(target);
                }
                edges.push((path, target.as_str()));
                queue.push(target);
            }
        }
        files.spread_privacy(&edges, &unread);
        files
    }

    fn spread_privacy(&mut self, edges: &[(&'a str, &'a str)], unread: &BTreeSet<&str>) {
        let own = self.parsed.iter().filter(|(_, read)| read.private).map(|(path, _)| *path);
        let direct: BTreeSet<&str> = self
            .failed
            .keys()
            .copied()
            .chain(own)
            .map(|path| if named_in(path, &PIP_CONFIGS) { "" } else { directory(path) })
            .collect();
        let mut reached: Vec<&'a str> = self
            .parsed
            .keys()
            .chain(self.failed.keys())
            .copied()
            .filter(|path| {
                unread.contains(path) || ancestors(path).iter().any(|above| direct.contains(above))
            })
            .collect();
        while let Some(path) = reached.pop() {
            if self.private.insert(path) {
                reached.extend(edges.iter().filter_map(|&(from, to)| {
                    (from == path).then_some(to).or_else(|| (to == path).then_some(from))
                }));
            }
        }
    }

    pub(crate) fn sources(&self, path: &str) -> BTreeMap<String, PackageSource> {
        let mut sources = BTreeMap::new();
        for above in ancestors(path).into_iter().rev() {
            let project = if above.is_empty() {
                PYTHON_PROJECT_FILE.to_owned()
            } else {
                format!("{above}/{PYTHON_PROJECT_FILE}")
            };
            if let Some(read) = self.parsed.get(project.as_str()) {
                sources.extend(read.sources.clone());
            }
        }
        sources
    }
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
    sources: &BTreeMap<String, PackageSource>,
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
    for mut declared in document.merged() {
        let key = Ecosystem::PyPi.package_key(&declared.name);
        if let Some(overridden) = sources.get(&key) {
            declared.source = *overridden;
        }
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
                        resolved_row(row, &locked.version, lock_path)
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
                    rows.push(resolved_row(base, version, path));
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
