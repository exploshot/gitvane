use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;
use shared_errors::{Error, Result};
use shared_types::dependency_insights::*;
use shared_types::package_versions::{maven_coordinates, maven_exact};
use toml::Value;

use crate::cargo::validate_document;
use crate::nuget::document;
use crate::python::include_target;
use crate::revision::{
    ancestors, check_declaration, declared_row, directory, invalid_at, join, resolved_row, text,
};
use crate::sbom::public;

const PARENT_PATH: &str = "../pom.xml";
const CATALOG_DIRECTORY: &str = "gradle";
const DEPENDENCIES: &str = "dependencies";
const PROFILE_SECTION: &str = "profile";
const CATALOG_SECTION: &str = "libraries";
const LOCKED_SECTION: &str = "locked";
const IMPORT_SCOPE: &str = "import";
const SYSTEM_SCOPE: &str = "system";
const PROPERTY_START: &str = "${";
const REPOSITORY_TAGS: [&str; 4] =
    ["repository", "snapshotRepository", "pluginRepository", "mirror"];
const SCRIPT_REPOSITORIES: [&str; 2] = ["maven", "ivy"];
const PUBLICATION_TYPE: &str = "MavenPublication";
const VERSION_KEYS: [&str; 3] = ["strictly", "require", "prefer"];
const STRICT_MARK: &str = "!!";
const MAX_PARENTS: usize = 16;
const MAX_SUBSTITUTIONS: usize = 32;
const INVALID_NAME: &str = "Maven package name or version is invalid";
const INVALID_CATALOG: &str = "invalid Gradle version catalog";
const INVALID_LOCK: &str = "invalid Gradle lock file";
const UNREAD_SCRIPT: &str = "Gradle build scripts are code and are not read; there is no version \
                             catalog or lock file";

struct Entry {
    group: String,
    artifact: String,
    version: Option<String>,
    scope: Option<String>,
    profile: bool,
}

struct Parent {
    group: String,
    artifact: String,
    version: Option<String>,
    path: String,
}

#[derive(Default)]
struct Pom {
    group: Option<String>,
    artifact: Option<String>,
    version: Option<String>,
    parent: Option<Parent>,
    properties: BTreeMap<String, String>,
    overridden: BTreeSet<String>,
    managed: Vec<Entry>,
    dependencies: Vec<Entry>,
}

type Library = (String, Option<String>);

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|child| child.tag_name().name() == name)
}

fn value(node: Node<'_, '_>, name: &str) -> Option<String> {
    let text = child(node, name)?.text()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn entries<'a, 'input>(
    scope: Node<'a, 'input>,
    profile: bool,
) -> impl Iterator<Item = Entry> + use<'a, 'input> {
    let list = child(scope, DEPENDENCIES).into_iter().flat_map(|list| list.children());
    list.filter_map(move |node| {
        Some(Entry {
            group: value(node, "groupId")?,
            artifact: value(node, "artifactId")?,
            version: value(node, "version"),
            scope: value(node, "scope"),
            profile,
        })
    })
}

fn properties<'a, 'input>(
    scope: Node<'a, 'input>,
) -> impl Iterator<Item = (String, String)> + use<'a, 'input> {
    let list = child(scope, "properties").into_iter().flat_map(|list| list.children());
    list.filter(Node::is_element).filter_map(|node| {
        Some((node.tag_name().name().to_owned(), node.text()?.trim().to_owned()))
    })
}

fn pom(path: &str, root: Node<'_, '_>) -> Pom {
    let parent = child(root, "parent").and_then(|node| {
        let relative = match child(node, "relativePath") {
            Some(written) => written.text()?.trim(),
            None => PARENT_PATH,
        };
        let target = include_target(path, relative)?;
        Some(Parent {
            group: value(node, "groupId")?,
            artifact: value(node, "artifactId")?,
            version: value(node, "version"),
            path: if target.ends_with(".xml") { target } else { join(&target, MAVEN_MANIFEST) },
        })
    });
    let mut pom = Pom {
        group: value(root, "groupId").or_else(|| value(child(root, "parent")?, "groupId")),
        artifact: value(root, "artifactId"),
        version: value(root, "version").or_else(|| value(child(root, "parent")?, "version")),
        parent,
        properties: properties(root).collect(),
        ..Pom::default()
    };
    let profiles = child(root, "profiles").into_iter().flat_map(|list| list.children());
    for (scope, profile) in std::iter::once((root, false)).chain(profiles.map(|node| (node, true)))
    {
        if profile {
            pom.overridden.extend(properties(scope).map(|(name, _)| name));
        }
        if let Some(managed) = child(scope, "dependencyManagement").filter(|_| !profile) {
            pom.managed.extend(entries(managed, profile));
        }
        pom.dependencies.extend(entries(scope, profile));
    }
    pom
}

fn names_private_repository(parsed: &roxmltree::Document<'_>) -> bool {
    parsed
        .descendants()
        .filter(|node| REPOSITORY_TAGS.contains(&node.tag_name().name()))
        .filter_map(|node| value(node, "url"))
        .any(|url| !public(Ecosystem::Maven, &url))
}

fn script_names_private_repository(source: &str) -> bool {
    let code: Vec<&str> =
        source.lines().filter(|line| !line.trim_start().starts_with("//")).collect();
    let code = code.join("\n");
    SCRIPT_REPOSITORIES.iter().any(|marker| {
        code.match_indices(marker).any(|(at, _)| {
            let after = code[at + marker.len()..].trim_start();
            let Some(body) = after.strip_prefix(['{', '(']) else { return false };
            let url = body.split(['"', '\'']).nth(1);
            !body.trim_start().starts_with(PUBLICATION_TYPE)
                && !url.is_some_and(|url| public(Ecosystem::Maven, url))
        })
    })
}

fn lock_entries(path: &str, source: &str) -> Result<Vec<(String, String)>> {
    let lines = source.lines().map(str::trim);
    lines
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("empty="))
        .map(|line| {
            let written = line.split_once('=').map(|(coordinates, _)| coordinates);
            let (name, version) = written
                .and_then(|written| written.rsplit_once(':'))
                .filter(|(name, _)| maven_coordinates(name).is_some())
                .ok_or_else(|| invalid_at(path, INVALID_LOCK))?;
            Ok((name.to_owned(), version.to_owned()))
        })
        .collect()
}

fn rich_version(written: &Value, versions: Option<&Value>) -> Option<String> {
    if let Some(reference) = written.get("ref").and_then(Value::as_str) {
        return rich_version(versions?.get(reference)?, None);
    }
    let text =
        written.as_str().or_else(|| VERSION_KEYS.iter().find_map(|key| written.get(key)?.as_str()));
    text.map(|text| text.split(STRICT_MARK).take(1).collect())
}

fn library(entry: &Value, versions: Option<&Value>) -> Option<Library> {
    let part = |key: &str| entry.get(key).and_then(Value::as_str);
    if let Some(written) = entry.as_str() {
        let mut parts = written.splitn(3, ':');
        let name = format!("{}:{}", parts.next()?, parts.next()?);
        return Some((name, parts.next().map(str::to_owned)));
    }
    let name = match part("module") {
        Some(module) => module.to_owned(),
        None => format!("{}:{}", part("group")?, part("name")?),
    };
    let version = entry.get("version").and_then(|written| rich_version(written, versions));
    Some((name, version))
}

fn catalog(path: &str, source: &str) -> Result<Vec<Library>> {
    let root = validate_document(source).map_err(|detail| invalid_at(path, detail))?;
    let versions = root.get("versions");
    let libraries = root.get(CATALOG_SECTION).and_then(Value::as_table);
    libraries
        .into_iter()
        .flatten()
        .map(|(_, entry)| library(entry, versions).ok_or_else(|| invalid_at(path, INVALID_CATALOG)))
        .collect()
}

fn project_root(catalog: &str) -> &str {
    let own = directory(catalog);
    match own.rsplit('/').next() {
        Some(CATALOG_DIRECTORY) => directory(own),
        _ => own,
    }
}

fn interpolate(raw: &str, known: &BTreeMap<String, String>, budget: &mut usize) -> String {
    let property = raw
        .split_once(PROPERTY_START)
        .and_then(|(before, rest)| Some((before, rest.split_once('}')?)));
    let Some((before, (name, after))) = property else { return raw.to_owned() };
    let value = match known.get(name) {
        Some(value) if *budget > 0 && value.len() <= MAX_DEPENDENCY_NAME_BYTES => {
            *budget -= 1;
            interpolate(value, known, budget)
        }
        _ => format!("{PROPERTY_START}{name}}}"),
    };
    format!("{before}{value}{}", interpolate(after, known, budget))
}

fn expanded(raw: &str, known: &BTreeMap<String, String>) -> String {
    let mut budget = MAX_SUBSTITUTIONS;
    interpolate(raw, known, &mut budget)
}

fn coordinates(entry: &Entry, known: &BTreeMap<String, String>) -> String {
    format!("{}:{}", expanded(&entry.group, known), expanded(&entry.artifact, known))
}

struct Rows<'a> {
    path: &'a str,
    rows: Vec<DependencyInsight>,
    seen: BTreeSet<(String, String, String, Option<String>)>,
}

impl<'a> Rows<'a> {
    fn new(path: &'a str) -> Self {
        Self { path, rows: Vec::new(), seen: BTreeSet::new() }
    }
}

#[derive(Default)]
pub(crate) struct MavenFiles<'a> {
    poms: BTreeMap<&'a str, Pom>,
    catalogs: BTreeMap<&'a str, Vec<Library>>,
    locks: BTreeMap<&'a str, Vec<(String, String)>>,
    failed: BTreeMap<&'a str, Error>,
    modules: BTreeSet<String>,
    builds: BTreeSet<&'a str>,
    private: bool,
}

impl<'a> MavenFiles<'a> {
    pub(crate) fn read(documents: &'a BTreeMap<String, Vec<u8>>) -> Self {
        let mut files = Self::default();
        for (path, bytes) in documents {
            let name = path.rsplit('/').next();
            if !name.is_some_and(|name| Ecosystem::Maven.owns_file(name)) {
                continue;
            }
            if let Err(error) = files.add(path, bytes) {
                files.private = true;
                files.failed.insert(path, error);
            }
        }
        for (path, pom) in &files.poms {
            let counted = !path.split('/').any(|part| UNCOUNTED_SBOM_DIRECTORIES.contains(&part));
            if let (true, Some(group), Some(artifact)) = (counted, &pom.group, &pom.artifact) {
                files.modules.insert(format!("{group}:{artifact}"));
            }
        }
        files
    }

    fn add(&mut self, path: &'a str, bytes: &'a [u8]) -> Result<()> {
        match path.rsplit('/').next() {
            Some(name @ (MAVEN_MANIFEST | MAVEN_SETTINGS)) => {
                let parsed = document(path, bytes)?;
                self.private |= names_private_repository(&parsed);
                if name == MAVEN_MANIFEST {
                    self.poms.insert(path, pom(path, parsed.root_element()));
                }
            }
            Some(GRADLE_CATALOG) => {
                self.catalogs.insert(path, catalog(path, text(path, bytes)?)?);
            }
            Some(name) if GRADLE_LOCKS.contains(&name) => {
                self.locks.insert(path, lock_entries(path, text(path, bytes)?)?);
            }
            Some(name) => {
                if GRADLE_BUILDS.contains(&name) {
                    self.builds.insert(path);
                }
                self.private |= script_names_private_repository(text(path, bytes)?);
            }
            None => {}
        }
        Ok(())
    }

    fn push(
        &self,
        found: &mut Rows<'_>,
        (name, section): (&str, &str),
        written: Option<&str>,
        version: Option<(&str, &str)>,
    ) -> Result<()> {
        if name.len() > MAX_DEPENDENCY_NAME_BYTES {
            return Err(invalid_at(found.path, INVALID_NAME));
        }
        check_declaration(found.path, (name, written), found.rows.len(), INVALID_NAME)?;
        let key = (
            name.to_owned(),
            section.to_owned(),
            written.into_iter().collect(),
            version.map(|(version, _)| version.to_owned()),
        );
        if !found.seen.insert(key) {
            return Ok(());
        }
        let source = if maven_coordinates(name).is_none() {
            PackageSource::Unsupported
        } else if self.modules.contains(name) || section == SYSTEM_SCOPE {
            PackageSource::Path
        } else if self.private {
            PackageSource::PrivateRegistry
        } else {
            PackageSource::Registry
        };
        let identity = DependencyIdentity {
            ecosystem: Ecosystem::Maven,
            name: name.to_owned(),
            alias_of: None,
            source,
            version: None,
            manifest_path: found.path.to_owned(),
            workspace_root: directory(found.path).to_owned(),
        };
        let section = Some(section.to_owned());
        let declared = match written {
            Some(raw) => DeclaredConstraint {
                kind: if raw.contains(PROPERTY_START) {
                    ConstraintKind::Unparsed
                } else if raw.starts_with(['[', '(']) {
                    ConstraintKind::Range
                } else if raw.ends_with('+') {
                    ConstraintKind::Wildcard
                } else {
                    ConstraintKind::Exact
                },
                raw: raw.to_owned(),
                span: None,
                section,
            },
            None => DeclaredConstraint {
                kind: ConstraintKind::Unparsed,
                raw: String::new(),
                span: None,
                section,
            },
        };
        let row = declared_row(identity, declared);
        found.rows.push(match version {
            Some((version, file)) if source != PackageSource::Unsupported => {
                resolved_row(row, version, file)
            }
            _ => row,
        });
        Ok(())
    }

    fn lineage<'s>(&'s self, pom: &'s Pom) -> Vec<&'s Pom> {
        let mut lineage = vec![pom];
        let mut next = pom.parent.as_ref();
        while let Some(parent) = next.filter(|_| lineage.len() < MAX_PARENTS) {
            let Some(found) = self.poms.get(parent.path.as_str()).filter(|found| {
                found.group.as_ref() == Some(&parent.group)
                    && found.artifact.as_ref() == Some(&parent.artifact)
            }) else {
                break;
            };
            lineage.push(found);
            next = found.parent.as_ref();
        }
        lineage
    }

    fn pom_rows(&self, path: &str, pom: &Pom) -> Result<Vec<DependencyInsight>> {
        let lineage = self.lineage(pom);
        let mut known = BTreeMap::new();
        for ancestor in lineage.iter().rev() {
            known.extend(ancestor.properties.clone());
        }
        let own = [
            ("project.groupId", &pom.group),
            ("project.artifactId", &pom.artifact),
            ("project.version", &pom.version),
            ("pom.version", &pom.version),
        ];
        let parent = pom.parent.as_ref().map(|parent| &parent.version);
        for (name, written) in own.into_iter().chain(parent.map(|v| ("project.parent.version", v)))
        {
            if let Some(written) = written {
                known.insert(name.to_owned(), written.clone());
            }
        }
        for name in lineage.iter().flat_map(|ancestor| &ancestor.overridden) {
            known.remove(name);
        }
        let mut managed = BTreeMap::new();
        for entry in lineage.iter().rev().flat_map(|ancestor| &ancestor.managed) {
            if entry.scope.as_deref() != Some(IMPORT_SCOPE) {
                managed.insert(coordinates(entry, &known), entry);
            }
        }
        let mut found = Rows::new(path);
        for entry in &pom.dependencies {
            let name = coordinates(entry, &known);
            let central = managed.get(&name);
            let written = entry.version.as_ref().or_else(|| central?.version.as_ref());
            let read = written.map(|raw| expanded(raw, &known));
            let scope = entry.scope.as_ref().or_else(|| central?.scope.as_ref());
            let section = match scope {
                Some(scope) => scope.as_str(),
                None if entry.profile => PROFILE_SECTION,
                None => DEPENDENCIES,
            };
            let version = read.as_deref().and_then(maven_exact).map(|version| (version, path));
            self.push(&mut found, (name.as_str(), section), read.as_deref(), version)?;
        }
        Ok(found.rows)
    }

    fn catalog_rows(&self, path: &str, libraries: &[Library]) -> Result<Vec<DependencyInsight>> {
        let root = project_root(path);
        let locks: Vec<_> =
            self.locks.iter().filter(|(lock, _)| ancestors(lock).contains(&root)).collect();
        let mut found = Rows::new(path);
        for (name, written) in libraries {
            let locked: BTreeMap<&str, &str> = locks
                .iter()
                .flat_map(|(lock, entries)| {
                    let lock: &str = lock;
                    let own = entries.iter().filter(|(locked, _)| locked == name);
                    own.map(move |(_, version)| (version.as_str(), lock))
                })
                .collect();
            let declared = (name.as_str(), CATALOG_SECTION);
            let written = written.as_deref();
            if locked.is_empty() {
                let exact = written.and_then(maven_exact).filter(|_| locks.is_empty());
                let version = exact.map(|version| (version, path));
                self.push(&mut found, declared, written, version)?;
            }
            for (version, lock) in locked {
                let version = maven_exact(version).map(|version| (version, lock));
                self.push(&mut found, declared, written, version)?;
            }
        }
        Ok(found.rows)
    }

    fn lock_rows(
        &self,
        path: &str,
        entries: &[(String, String)],
    ) -> Result<Vec<DependencyInsight>> {
        let declared: BTreeSet<&str> = self
            .catalogs
            .iter()
            .filter(|(catalog, _)| ancestors(path).contains(&project_root(catalog)))
            .flat_map(|(_, libraries)| libraries.iter().map(|(name, _)| name.as_str()))
            .collect();
        let mut found = Rows::new(path);
        for (name, written) in entries.iter().filter(|(name, _)| !declared.contains(name.as_str()))
        {
            let version = maven_exact(written).map(|version| (version, path));
            let declared = (name.as_str(), LOCKED_SECTION);
            self.push(&mut found, declared, Some(written.as_str()), version)?;
        }
        Ok(found.rows)
    }

    fn covered(&self, script: &str) -> bool {
        let root = directory(script);
        let locked = |name: &&str| {
            let lock = join(root, name);
            self.locks.contains_key(lock.as_str()) || self.failed.contains_key(lock.as_str())
        };
        GRADLE_LOCKS.iter().any(locked)
            || self
                .catalogs
                .keys()
                .any(|catalog| ancestors(script).contains(&project_root(catalog)))
    }

    pub(crate) fn rows(&mut self, path: &str) -> Option<Result<Vec<DependencyInsight>>> {
        if let Some(error) = self.failed.remove(path) {
            return Some(Err(error));
        }
        if let Some(pom) = self.poms.get(path) {
            return Some(self.pom_rows(path, pom));
        }
        if let Some(libraries) = self.catalogs.get(path) {
            return Some(self.catalog_rows(path, libraries));
        }
        if let Some(entries) = self.locks.get(path) {
            return Some(self.lock_rows(path, entries));
        }
        (self.builds.contains(path) && !self.covered(path))
            .then(|| Err(invalid_at(path, UNREAD_SCRIPT)))
    }
}
