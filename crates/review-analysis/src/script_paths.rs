use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use git_engine::RevisionBlobReader as Reader;
use serde::Deserialize;
use shared_errors::CodeIndexSkip::{self, MalformedSyntax, NodeBudget, Oversize};
use shared_errors::{Error, Result};

use crate::tokens::{path_directory, path_extension};

const CONFIG_NAMES: [&str; 2] = ["tsconfig.json", "jsconfig.json"];
const MAX_JSON_DEPTH: usize = 128;
const MAX_CONFIG_BYTES: usize = 256 * 1024;
const MAX_CONFIG_READS: usize = 256;
const MAX_CHAIN_CONFIGS: usize = 16;
const MAX_PATTERNS: usize = 512;
const MAX_TARGETS: usize = 16;
const MAX_PATH_BYTES: usize = 4096;
const MAX_PATH_DEPTH: usize = 128;
const MAX_LOOKUPS: usize = 65_536;
const SCRIPT_EXTENSIONS: [&str; 10] =
    ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "json"];
const CONFIG_SKIPPED: &str = "Script aliases skipped: missing, invalid or bounded config";
const LOOKUP_SKIPPED: &str = "Script import lookup limit reached";

fn skipped() -> Error {
    Error::CodeIndexSkipped { reason: MalformedSyntax }
}

fn join(base: &str, path: &str) -> Option<String> {
    if path.is_empty()
        || path.starts_with('/')
        || [base, path].iter().any(|part| {
            part.contains(['\\', ':', '%'])
                || part.chars().any(char::is_control)
                || part.len() > MAX_PATH_BYTES
        })
    {
        return None;
    }
    let mut parts = base.split('/').filter(|part| !part.is_empty()).collect::<Vec<_>>();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
        if parts.len() > MAX_PATH_DEPTH {
            return None;
        }
    }
    let path = parts.join("/");
    (path.len() <= MAX_PATH_BYTES).then_some(path)
}

fn jsonc(source: &str) -> std::result::Result<ConfigJson, CodeIndexSkip> {
    let mut bytes = source.as_bytes().to_vec();
    let mut index = 0;
    let mut string = false;
    let mut comma = None;
    let mut depth = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if string => {
                index += 2;
                continue;
            }
            b'"' => {
                string = !string;
                comma = None;
            }
            b'/' if !string && matches!(bytes.get(index + 1), Some(b'/' | b'*')) => {
                let start = index;
                let block = bytes[index + 1] == b'*';
                index += 2;
                index += if block {
                    source[index..].find("*/").ok_or(MalformedSyntax)? + 2
                } else {
                    source[index..].find('\n').map_or(source.len() - index, |end| end)
                };
                bytes[start..index].fill(b' ');
                continue;
            }
            b',' if !string => comma = Some(index),
            b'{' | b'[' if !string => {
                depth += 1;
                if depth > MAX_JSON_DEPTH {
                    return Err(MalformedSyntax);
                }
                comma = None;
            }
            b'}' | b']' if !string => {
                depth = depth.checked_sub(1).ok_or(MalformedSyntax)?;
                if let Some(comma) = comma.take() {
                    bytes[comma] = b' ';
                }
            }
            byte if !string && !byte.is_ascii_whitespace() => comma = None,
            _ => {}
        }
        index += 1;
    }
    if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return Err(MalformedSyntax);
    }
    serde_json::from_slice(&bytes).map_err(|_| MalformedSyntax)
}

type Patterns = BTreeMap<String, Vec<String>>;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Options {
    base_url: Option<String>,
    paths: Option<Patterns>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Extends {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Reference {
    path: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigJson {
    extends: Option<Extends>,
    #[serde(default)]
    compiler_options: Options,
    #[serde(default)]
    references: Vec<Reference>,
    files: Option<Vec<String>>,
    include: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
}

#[derive(Clone, Default)]
struct Config {
    base: Option<String>,
    paths: Option<(String, Arc<Patterns>)>,
    chain: BTreeSet<String>,
}

type Json = Arc<ConfigJson>;
type ConfigRead = std::result::Result<Option<Json>, CodeIndexSkip>;

#[derive(Default)]
pub(crate) struct ScriptPaths {
    configs: BTreeMap<String, ConfigRead>,
    lookups: usize,
    resolved: BTreeMap<String, Option<Arc<Config>>>,
    imports: BTreeMap<(String, String, Option<String>), Option<String>>,
}

impl ScriptPaths {
    fn spend(&mut self) -> Result<()> {
        if self.lookups >= MAX_LOOKUPS {
            return Err(Error::CodeIndexSkipped { reason: NodeBudget });
        }
        self.lookups += 1;
        Ok(())
    }

    fn read(&mut self, reader: &Reader<'_>, path: &str) -> Result<Option<Json>> {
        if let Some(config) = self.configs.get(path) {
            return config.clone().map_err(|reason| Error::CodeIndexSkipped { reason });
        }
        if self.configs.len() >= MAX_CONFIG_READS {
            return Err(skipped());
        }
        let config = match reader.read_blob_text_bounded(path, MAX_CONFIG_BYTES) {
            Ok(None) if !reader.path_entry_exists(path)? => Ok(None),
            Ok(None) => Err(MalformedSyntax),
            Ok(Some(text)) => jsonc(&text).map(|value| Some(Arc::new(value))),
            Err(Error::CodeIndexSkipped { reason: Oversize { .. } }) => Err(MalformedSyntax),
            Err(error) => return Err(error),
        };
        self.configs.insert(path.to_owned(), config.clone());
        config.map_err(|reason| Error::CodeIndexSkipped { reason })
    }

    fn load(&mut self, reader: &Reader<'_>, path: &str) -> Result<Arc<Config>> {
        if let Some(config) = self.resolved.get(path) {
            return config.clone().ok_or_else(skipped);
        }
        self.spend()?;
        self.resolved.insert(path.to_owned(), None);
        let config = Arc::new(self.load_config(reader, path)?);
        self.resolved.insert(path.to_owned(), Some(Arc::clone(&config)));
        Ok(config)
    }

    fn load_config(&mut self, reader: &Reader<'_>, path: &str) -> Result<Config> {
        let value = self.read(reader, path)?.ok_or_else(skipped)?;
        let directory = path_directory(path);
        let mut config = Config::default();
        config.chain.insert(path.to_owned());
        let parents = match &value.extends {
            Some(Extends::One(parent)) => std::slice::from_ref(parent),
            Some(Extends::Many(parents)) => parents.as_slice(),
            None => &[],
        };
        if parents.len() > MAX_CHAIN_CONFIGS {
            return Err(skipped());
        }
        for parent in parents {
            if !parent.starts_with("./") && !parent.starts_with("../") {
                continue;
            }
            let mut parent = join(directory, parent).ok_or_else(skipped)?;
            if !parent.ends_with(".json") {
                parent.push_str(".json");
            }
            let inherited = self.load(reader, &parent)?;
            config.chain.extend(inherited.chain.iter().cloned());
            if config.chain.len() > MAX_CHAIN_CONFIGS {
                return Err(skipped());
            }
            config.base = inherited.base.clone().or(config.base);
            config.paths = inherited.paths.clone().or(config.paths);
        }
        if let Some(base) = &value.compiler_options.base_url {
            config.base = Some(join(directory, base).ok_or_else(skipped)?);
        }
        if let Some(paths) = &value.compiler_options.paths {
            if paths.len() > MAX_PATTERNS
                || paths.iter().any(|(pattern, targets)| {
                    pattern.matches('*').count() > 1
                        || join("", pattern).is_none()
                        || targets.len() > MAX_TARGETS
                        || targets.iter().any(|target| {
                            target.matches('*').count() > pattern.matches('*').count()
                        })
                })
            {
                return Err(skipped());
            }
            config.paths = Some((directory.to_owned(), Arc::new(paths.clone())));
        }
        if let Some((directory, patterns)) = &config.paths {
            let base = config.base.as_ref().map_or(directory.as_str(), String::as_str);
            if patterns.values().flatten().any(|target| join(base, target).is_none()) {
                return Err(skipped());
            }
        }
        Ok(config)
    }

    fn covers(value: &ConfigJson, directory: &str, importer: &str) -> Result<bool> {
        if [&value.files, &value.include, &value.exclude]
            .into_iter()
            .flatten()
            .any(|patterns| patterns.len() > MAX_PATTERNS)
        {
            return Err(skipped());
        }
        let matches = |patterns: &[String]| -> Result<bool> {
            patterns.iter().try_fold(false, |matched, pattern| {
                let mut pattern = join(directory, pattern).ok_or_else(skipped)?;
                if !pattern.contains(['*', '?']) && path_extension(&pattern).is_none() {
                    pattern.push_str("/**/*");
                }
                let options = glob::MatchOptions {
                    require_literal_separator: true,
                    ..glob::MatchOptions::new()
                };
                Ok(glob::Pattern::new(&pattern)
                    .map_err(|_| skipped())?
                    .matches_with(importer, options)
                    || matched)
            })
        };
        for file in value.files.iter().flatten() {
            if join(directory, file).ok_or_else(skipped)? == importer {
                return Ok(true);
            }
        }
        if let Some(exclude) = &value.exclude
            && matches(exclude)?
        {
            return Ok(false);
        }
        match &value.include {
            Some(include) => matches(include),
            None => Ok(value.files.is_none()),
        }
    }

    fn nearest(&mut self, reader: &Reader<'_>, importer: &str) -> Result<Option<String>> {
        let folders = std::iter::successors(Some(path_directory(importer)), |folder| {
            (!folder.is_empty()).then(|| path_directory(folder))
        });
        for directory in folders {
            for name in CONFIG_NAMES {
                let path = join(directory, name).ok_or_else(skipped)?;
                let Some(value) = self.read(reader, &path)? else {
                    continue;
                };
                if value.references.len() > MAX_CHAIN_CONFIGS {
                    return Err(skipped());
                }
                let mut selected = path.clone();
                for reference in &value.references {
                    let mut reference = join(directory, &reference.path).ok_or_else(skipped)?;
                    if !reference.ends_with(".json") {
                        reference = join(&reference, CONFIG_NAMES[0]).ok_or_else(skipped)?;
                    }
                    if reference == path {
                        return Err(skipped());
                    }
                    let folder = path_directory(&reference);
                    if (folder.is_empty() || importer.starts_with(&format!("{folder}/")))
                        && (selected == path || folder.len() > path_directory(&selected).len())
                    {
                        let referenced = self.read(reader, &reference)?.ok_or_else(skipped)?;
                        if Self::covers(&referenced, folder, importer)? {
                            selected = reference;
                        }
                    }
                }
                return Ok(Some(selected));
            }
        }
        Ok(None)
    }

    fn candidates(
        &mut self,
        reader: &Reader<'_>,
        path: &str,
        specifier: &str,
    ) -> Result<Vec<String>> {
        let config = self.load(reader, path)?;
        if let Some((directory, paths)) = &config.paths {
            let base = config.base.as_ref().map_or(directory.as_str(), String::as_str);
            let matched = paths.get(specifier).map(|targets| ("", targets)).or_else(|| {
                paths
                    .iter()
                    .filter_map(|(pattern, targets)| {
                        let (prefix, suffix) = pattern.split_once('*')?;
                        let capture = specifier.strip_prefix(prefix)?.strip_suffix(suffix)?;
                        Some((prefix.len(), suffix.len(), capture, targets))
                    })
                    .max_by_key(|(prefix, suffix, _, _)| (*prefix, *suffix))
                    .map(|(_, _, capture, targets)| (capture, targets))
            });
            if let Some((capture, targets)) = matched {
                return targets
                    .iter()
                    .map(|target| join(base, &target.replace('*', capture)).ok_or_else(skipped))
                    .collect();
            }
        }
        Ok(config.base.as_ref().and_then(|base| join(base, specifier)).into_iter().collect())
    }

    fn lookup(
        &mut self,
        reader: &Reader<'_>,
        candidate: &str,
        alias: bool,
    ) -> Result<Option<String>> {
        let mut paths = vec![candidate.to_owned()];
        match candidate.rsplit_once('.') {
            Some((stem, "jsx")) => paths.extend(["tsx", "ts"].map(|ext| format!("{stem}.{ext}"))),
            Some((stem, "js" | "mjs" | "cjs")) => {
                paths.extend(["ts", "tsx", "mts", "cts", "d.ts"].map(|ext| format!("{stem}.{ext}")))
            }
            _ if path_extension(candidate).is_none_or(|ext| !SCRIPT_EXTENSIONS.contains(&ext)) => {
                let index = format!("{candidate}/index");
                for stem in [candidate, index.trim_start_matches('/')] {
                    paths.extend(
                        SCRIPT_EXTENSIONS
                            .iter()
                            .chain(["d.ts"].iter())
                            .map(|ext| format!("{stem}.{ext}")),
                    );
                }
            }
            _ => {}
        }
        for path in paths {
            let Some(path) = join("", &path).filter(|path| !path.is_empty()) else {
                continue;
            };
            if alias {
                self.spend()?;
            }
            if reader.blob_oid(&path)?.is_some() {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    pub(crate) fn resolve(
        &mut self,
        reader: &Reader<'_>,
        importer: &str,
        specifier: &str,
        notices: &mut Vec<String>,
    ) -> Result<Option<String>> {
        let directory = path_directory(importer);
        let alias = !specifier.starts_with('.');
        let Some(candidate) = join(if alias { "" } else { directory }, specifier) else {
            return Ok(None);
        };
        let resolution = (|| {
            let config = if alias { self.nearest(reader, importer)? } else { None };
            let key = (directory.to_owned(), specifier.to_owned(), config.clone());
            if let Some(path) = self.imports.get(&key) {
                return Ok(path.clone());
            }
            let candidates = match config {
                Some(path) => self.candidates(reader, &path, specifier)?,
                None if !alias => vec![candidate],
                None => Vec::new(),
            };
            let mut path = None;
            for candidate in candidates {
                path = self.lookup(reader, &candidate, alias)?;
                if path.is_some() {
                    break;
                }
            }
            self.imports.insert(key, path.clone());
            Ok(path)
        })();
        match resolution {
            Err(Error::CodeIndexSkipped { reason }) => {
                let notice = if reason == NodeBudget { LOOKUP_SKIPPED } else { CONFIG_SKIPPED };
                if !notices.iter().any(|existing| existing == notice) {
                    notices.push(notice.to_owned());
                }
                Ok(None)
            }
            other => other,
        }
    }
}

pub(crate) fn supported(path: &str) -> bool {
    path_extension(path).is_some_and(|extension| {
        SCRIPT_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
    })
}
