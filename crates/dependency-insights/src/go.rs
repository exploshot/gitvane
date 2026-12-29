use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, Result};
use shared_types::dependency_insights::*;

use crate::inventory::{LockGraph, add_pinned};
use crate::python::include_target;
use crate::revision::{check_declaration, declared_row, directory, invalid_at, resolved_row, text};

const PRIVATE_SUFFIXES: [&str; 11] = [
    "arpa",
    "corp",
    "example",
    "home",
    "internal",
    "intranet",
    "invalid",
    "lan",
    "local",
    "localhost",
    "test",
];
const SELF_HOSTED_LABELS: [&str; 9] =
    ["corp", "forgejo", "gerrit", "git", "gitea", "gitlab", "internal", "intranet", "scm"];
const PUBLIC_FORGE: &str = "git.sr.ht";
const INDIRECT: &str = "indirect";
const REQUIRE: &str = "require";
const INVALID_DIRECTIVE: &str = "invalid Go module directive";
const INVALID_NAME: &str = "Go module path or version is invalid";

struct Directive<'a> {
    verb: &'a str,
    words: Vec<&'a str>,
    indirect: bool,
}

struct Requirement {
    name: String,
    version: String,
    indirect: bool,
}

enum Target {
    Directory,
    Module(String, String),
}

struct Replacement {
    name: String,
    version: Option<String>,
    target: Target,
}

#[derive(Default)]
struct GoFile {
    module: Option<String>,
    requirements: Vec<Requirement>,
    replacements: Vec<Replacement>,
    uses: Vec<String>,
}

fn directives<'a>(path: &str, source: &'a str) -> Result<Vec<Directive<'a>>> {
    let mut found = Vec::new();
    let mut block = None;
    for line in source.trim_start_matches('\u{feff}').lines() {
        let indirect =
            line.split_once("//").is_some_and(|(_, note)| note.trim_start().starts_with(INDIRECT));
        let words: Vec<&str> = line
            .split("//")
            .take(1)
            .flat_map(str::split_whitespace)
            .map(|word| word.trim_matches(['"', '`']))
            .collect();
        match (block, words.as_slice()) {
            (_, []) | (None, [_, "()"]) => {}
            (Some(_), [")"]) => block = None,
            (Some(verb), all) => found.push(Directive { verb, words: all.to_vec(), indirect }),
            (None, [verb, "("]) => block = Some(*verb),
            (None, [verb]) if verb.ends_with('(') => block = Some(verb.trim_end_matches('(')),
            (None, [verb, rest @ ..]) => {
                found.push(Directive { verb, words: rest.to_vec(), indirect });
            }
        }
    }
    if block.is_some() {
        return Err(invalid_at(path, INVALID_DIRECTIVE));
    }
    Ok(found)
}

fn module_version(path: &str, name: &str, version: &str, found: usize) -> Result<()> {
    if name.len() > MAX_DEPENDENCY_NAME_BYTES || Ecosystem::Go.version(version).is_none() {
        return Err(invalid_at(path, INVALID_NAME));
    }
    check_declaration(path, (name, Some(version)), found, INVALID_NAME)
}

fn replacement(path: &str, words: &[&str], found: usize) -> Result<Replacement> {
    let (name, version, target) = match words {
        [name, "=>", target @ ..] => (name, None, target),
        [name, version, "=>", target @ ..] => (name, Some((*version).to_owned()), target),
        _ => return Err(invalid_at(path, INVALID_DIRECTIVE)),
    };
    let target = match target {
        [local, ..] if local.starts_with(['.', '/']) => Target::Directory,
        [module, version] => {
            module_version(path, module, version, found)?;
            Target::Module((*module).to_owned(), (*version).to_owned())
        }
        _ => return Err(invalid_at(path, INVALID_DIRECTIVE)),
    };
    Ok(Replacement { name: (*name).to_owned(), version, target })
}

fn parse(path: &str, source: &str) -> Result<GoFile> {
    let mut file = GoFile::default();
    for directive in directives(path, source)? {
        match (directive.verb, directive.words.as_slice()) {
            ("module", [name]) => file.module = Some((*name).to_owned()),
            (REQUIRE, [name, version]) => {
                module_version(path, name, version, file.requirements.len())?;
                file.requirements.push(Requirement {
                    name: (*name).to_owned(),
                    version: (*version).to_owned(),
                    indirect: directive.indirect,
                });
            }
            (REQUIRE | "module", _) => return Err(invalid_at(path, INVALID_DIRECTIVE)),
            ("replace", words) => {
                let found = file.replacements.len();
                file.replacements.push(replacement(path, words, found)?);
            }
            ("use", [used]) => file.uses.push((*used).to_owned()),
            _ => {}
        }
    }
    Ok(file)
}

fn public_host(name: &str) -> bool {
    let host = name.split('/').take(1).collect::<String>().to_ascii_lowercase();
    match host.split('.').collect::<Vec<_>>().as_slice() {
        [inner @ .., _, last] => {
            !PRIVATE_SUFFIXES.contains(last)
                && !last.bytes().all(|byte| byte.is_ascii_digit())
                && (host == PUBLIC_FORGE
                    || !inner.iter().any(|label| SELF_HOSTED_LABELS.contains(label)))
        }
        _ => false,
    }
}

fn replacements(file: &GoFile) -> BTreeMap<(&str, Option<&str>), &Target> {
    file.replacements
        .iter()
        .map(|replaced| ((replaced.name.as_str(), replaced.version.as_deref()), &replaced.target))
        .collect()
}

fn ignored_by_go(path: &str) -> bool {
    path.rsplit('/')
        .skip(1)
        .any(|part| part == "testdata" || part == "vendor" || part.starts_with(['.', '_']))
}

#[derive(Default)]
pub(crate) struct GoFiles<'a> {
    parsed: BTreeMap<&'a str, GoFile>,
    failed: BTreeMap<&'a str, Error>,
    local: BTreeSet<String>,
    workspaces: Vec<(&'a str, BTreeSet<String>)>,
    closed: bool,
}

impl<'a> GoFiles<'a> {
    pub(crate) fn read(documents: &'a BTreeMap<String, Vec<u8>>) -> Self {
        let mut files = Self::default();
        for (path, bytes) in documents {
            let name = path.rsplit('/').next();
            if name != Some(GO_MANIFEST) && name != Some(GO_WORK_FILE) {
                continue;
            }
            match text(path, bytes).and_then(|source| parse(path, source)) {
                Ok(file) => {
                    files.local.extend(file.module.clone().filter(|_| !ignored_by_go(path)));
                    files.parsed.insert(path, file);
                }
                Err(error) => {
                    files.closed |= name == Some(GO_WORK_FILE);
                    files.failed.insert(path, error);
                }
            }
        }
        for (path, file) in files.parsed.iter().filter(|(_, file)| !file.uses.is_empty()) {
            let mut members = BTreeSet::new();
            for used in &file.uses {
                match include_target(path, &format!("{used}/{GO_MANIFEST}")) {
                    Some(member) if documents.contains_key(&member) => {
                        members.insert(member);
                    }
                    _ => files.closed = true,
                }
            }
            files.workspaces.push((*path, members));
        }
        files
    }

    fn source(&self, name: &str) -> PackageSource {
        if self.local.contains(name) {
            PackageSource::Path
        } else if self.closed || !public_host(name) {
            PackageSource::PrivateRegistry
        } else {
            PackageSource::Registry
        }
    }

    pub(crate) fn rows(
        &mut self,
        path: &str,
    ) -> Option<Result<(Vec<DependencyInsight>, LockGraph)>> {
        if let Some(error) = self.failed.remove(path) {
            return Some(Err(error));
        }
        let file = self.parsed.get(path)?;
        if path.rsplit('/').next() != Some(GO_MANIFEST) {
            return None;
        }
        let layers: Vec<_> = self
            .workspaces
            .iter()
            .filter(|(_, members)| members.contains(path))
            .filter_map(|(work, _)| self.parsed.get(work))
            .chain([file])
            .map(replacements)
            .collect();
        let mut graph = LockGraph::new();
        let rows = file
            .requirements
            .iter()
            .map(|requirement| {
                let (module, required) = (requirement.name.as_str(), requirement.version.as_str());
                let replaced = layers.iter().find_map(|layer| {
                    layer.get(&(module, Some(required))).or_else(|| layer.get(&(module, None)))
                });
                let (name, version, source) = match replaced {
                    Some(Target::Directory) => {
                        (&requirement.name, &requirement.version, PackageSource::Path)
                    }
                    Some(Target::Module(name, version)) => (name, version, self.source(name)),
                    None => {
                        let source = self.source(&requirement.name);
                        (&requirement.name, &requirement.version, source)
                    }
                };
                let identity = DependencyIdentity {
                    ecosystem: Ecosystem::Go,
                    name: name.clone(),
                    alias_of: None,
                    source,
                    version: None,
                    manifest_path: path.to_owned(),
                    workspace_root: directory(path).to_owned(),
                };
                let section = if requirement.indirect { INDIRECT } else { REQUIRE };
                let row = declared_row(
                    identity,
                    DeclaredConstraint {
                        raw: version.clone(),
                        span: None,
                        kind: ConstraintKind::Range,
                        section: Some(section.to_owned()),
                    },
                );
                if source == PackageSource::Path {
                    return row;
                }
                add_pinned(&mut graph, name, version, source);
                resolved_row(row, version, path)
            })
            .collect();
        Some(Ok((rows, graph)))
    }
}
