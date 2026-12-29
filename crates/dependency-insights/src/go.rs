use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use shared_errors::{Error, Result};
use shared_types::dependency_insights::*;

use crate::inventory::{LockGraph, add_pinned};
use crate::python::include_target;
use crate::revision::{check_declaration, declared_row, directory, invalid_at, resolved_row, text};

pub(crate) const SETTINGS: [&str; 5] = ["go.env", ".env", ".envrc", "Makefile", "Dockerfile"];
const PATTERN_KEYS: [&str; 3] = ["GOPRIVATE", "GONOPROXY", "GONOSUMDB"];
const PROXY_KEY: &str = "GOPROXY";
const PUBLIC_PROXY: &str = "https://proxy.golang.org";
const PROXY_FALLBACKS: [&str; 2] = ["direct", "off"];
const UNREADABLE_VALUES: [char; 4] = ['$', '(', '[', '\\'];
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

fn assigned<'a>(line: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    let word = |next: char| next.is_ascii_alphanumeric() || next == '_';
    line.match_indices(key).filter_map(move |(at, _)| {
        let (before, rest) = (&line[..at], &line[at + key.len()..]);
        if before.ends_with(|last: char| word(last) || matches!(last, '$' | '{' | '('))
            || rest.starts_with(word)
        {
            return None;
        }
        rest.trim_start_matches([' ', '\t', ':', '?', '+', '=', '"', '\''])
            .split(|next: char| next.is_whitespace() || matches!(next, '"' | '\'' | ';'))
            .next()
            .filter(|value| !value.is_empty())
    })
}

fn public_proxy(value: &str) -> bool {
    let entries = || {
        value
            .split([',', '|'])
            .map(|entry| entry.trim_end_matches('/'))
            .filter(|entry| !entry.is_empty())
    };
    entries().any(|entry| entry == PUBLIC_PROXY)
        && entries().all(|entry| entry == PUBLIC_PROXY || PROXY_FALLBACKS.contains(&entry))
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

#[derive(Default)]
pub(crate) struct GoFiles<'a> {
    parsed: BTreeMap<&'a str, GoFile>,
    failed: BTreeMap<&'a str, Error>,
    local: BTreeSet<String>,
    private: Vec<Regex>,
    closed: bool,
}

impl<'a> GoFiles<'a> {
    pub(crate) fn read(documents: &'a BTreeMap<String, Vec<u8>>) -> Self {
        let mut files = Self::default();
        for (path, bytes) in documents {
            let name = path.rsplit('/').next();
            if name.is_some_and(|name| SETTINGS.contains(&name)) {
                files.settings(&String::from_utf8_lossy(bytes));
            } else if name == Some(GO_MANIFEST) || name == Some(GO_WORK_FILE) {
                match text(path, bytes).and_then(|source| parse(path, source)) {
                    Ok(file) => {
                        files.local.extend(file.module.clone());
                        files.parsed.insert(path, file);
                    }
                    Err(error) => {
                        files.closed |= name == Some(GO_WORK_FILE);
                        files.failed.insert(path, error);
                    }
                }
            }
        }
        let unread = files.parsed.iter().any(|(path, file)| {
            file.uses.iter().any(|used| {
                include_target(path, &format!("{used}/{GO_MANIFEST}"))
                    .is_none_or(|module| !documents.contains_key(&module))
            })
        });
        files.closed |= unread;
        files
    }

    fn settings(&mut self, source: &str) {
        for line in source.lines().filter(|line| !line.trim_start().starts_with('#')) {
            self.closed |= assigned(line, PROXY_KEY).any(|value| !public_proxy(value));
            for value in PATTERN_KEYS.into_iter().flat_map(|key| assigned(line, key)) {
                self.closed |= value.ends_with(',') || value.contains(UNREADABLE_VALUES);
                for pattern in value.split(',').filter(|pattern| !pattern.is_empty()) {
                    let glob = regex::escape(pattern.trim_end_matches('/'))
                        .replace(r"\*", "[^/]*")
                        .replace(r"\?", "[^/]");
                    match Regex::new(&format!("^{glob}(?:/|$)")) {
                        Ok(pattern) => self.private.push(pattern),
                        Err(_) => self.closed = true,
                    }
                }
            }
        }
    }

    fn source(&self, name: &str) -> PackageSource {
        if self.local.contains(name) {
            PackageSource::Path
        } else if self.closed
            || !public_host(name)
            || self.private.iter().any(|pattern| pattern.is_match(name))
        {
            PackageSource::PrivateRegistry
        } else {
            PackageSource::Registry
        }
    }

    fn workspaces(&self, manifest: &str) -> impl Iterator<Item = &GoFile> {
        self.parsed
            .iter()
            .filter(move |(path, file)| {
                file.uses.iter().any(|used| {
                    include_target(path, &format!("{used}/{GO_MANIFEST}"))
                        .is_some_and(|module| module == manifest)
                })
            })
            .map(|(_, file)| file)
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
        let mut graph = LockGraph::new();
        let rows = file
            .requirements
            .iter()
            .map(|requirement| {
                let replaced = self.workspaces(path).chain([file]).find_map(|file| {
                    let found = |version: Option<&str>| {
                        file.replacements.iter().find(|replacement| {
                            replacement.name == requirement.name
                                && replacement.version.as_deref() == version
                        })
                    };
                    found(Some(&requirement.version)).or_else(|| found(None))
                });
                let (name, version, source) = match replaced.map(|replaced| &replaced.target) {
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
                if !source.is_public_registry() {
                    return row;
                }
                add_pinned(&mut graph, name, version);
                resolved_row(row, version, path)
            })
            .collect();
        Some(Ok((rows, graph)))
    }
}
