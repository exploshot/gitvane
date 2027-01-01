use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use engine_git::RevisionBlobReader as Reader;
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

pub fn jsonc<T: serde::de::DeserializeOwned>(
    source: &str,
) -> std::result::Result<T, CodeIndexSkip> {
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
                    bytes[index..].iter().take_while(|byte| **byte != b'\n').count()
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
    tsconfig: Option<String>,
    #[serde(default)]
    compiler_options: Options,
    #[serde(default)]
    references: Vec<Reference>,
}

#[derive(Clone, Default)]
struct Config {
    base: Option<String>,
    paths: Option<(String, Arc<Patterns>)>,
    chain: BTreeSet<String>,
}

type Json = Arc<ConfigJson>;
type ConfigRead = std::result::Result<Json, CodeIndexSkip>;

#[derive(Default)]
pub(crate) struct ScriptPaths {
    configs: BTreeMap<String, ConfigRead>,
    lookups: usize,
    resolved: BTreeMap<String, Option<Arc<Config>>>,
    folders: BTreeMap<String, Option<String>>,
    imports: BTreeMap<(String, String), Option<String>>,
}

impl ScriptPaths {
    fn spend(&mut self) -> Result<()> {
        if self.lookups >= MAX_LOOKUPS {
            return Err(Error::CodeIndexSkipped { reason: NodeBudget });
        }
        self.lookups += 1;
        Ok(())
    }

    fn read(&mut self, reader: &Reader<'_>, path: &str) -> Result<Json> {
        if let Some(config) = self.configs.get(path) {
            return config.clone().map_err(|reason| Error::CodeIndexSkipped { reason });
        }
        if reader.blob_oid(path)?.is_none() {
            return Err(skipped());
        }
        if self.configs.len() >= MAX_CONFIG_READS {
            return Err(skipped());
        }
        let config = match reader.read_blob_text_bounded(path, MAX_CONFIG_BYTES) {
            Ok(None) => Err(MalformedSyntax),
            Ok(Some(text)) => jsonc(&text).map(Arc::new),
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
        let value = self.read(reader, path)?;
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
            let Some(parent) = self.parent_config(reader, directory, parent)? else {
                continue;
            };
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
            let base = config.base.as_ref().map_or(directory, String::as_str);
            if paths.values().flatten().any(|target| join(base, target).is_none()) {
                return Err(skipped());
            }
            config.paths = Some((directory.to_owned(), Arc::new(paths.clone())));
        }
        Ok(config)
    }

    fn config_file(&mut self, reader: &Reader<'_>, path: &str) -> Result<Option<String>> {
        let mut candidates = vec![path.to_owned()];
        if !path.ends_with(".json") {
            candidates.push(format!("{path}.json"));
        }
        for candidate in candidates {
            self.spend()?;
            let candidate = join("", &candidate).ok_or_else(skipped)?;
            if reader.blob_oid(&candidate)?.is_some() {
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }

    fn parent_config(
        &mut self,
        reader: &Reader<'_>,
        directory: &str,
        parent: &str,
    ) -> Result<Option<String>> {
        if parent.starts_with("./") || parent.starts_with("../") {
            let mut path = join(directory, parent).ok_or_else(skipped)?;
            if !path.ends_with(".json") {
                path.push_str(".json");
            }
            return Ok(Some(path));
        }
        let parts = parent.split('/').collect::<Vec<_>>();
        let package_parts = if parent.starts_with('@') { 2 } else { 1 };
        if parts.len() < package_parts
            || parts.iter().any(|part| part.is_empty() || matches!(*part, "." | ".."))
            || parts[0] == "@"
        {
            return Err(skipped());
        }
        let package = parts[..package_parts].join("/");
        let mut folder = directory;
        loop {
            let modules = join(folder, "node_modules").ok_or_else(skipped)?;
            let root = join(&modules, &package).ok_or_else(skipped)?;
            let path = join(&modules, parent).ok_or_else(skipped)?;
            if let Some(path) = self.config_file(reader, &path)? {
                return Ok(Some(path));
            }
            self.spend()?;
            if reader.directory_exists(&root)? {
                if parts.len() == package_parts {
                    let manifest = join(&root, "package.json").ok_or_else(skipped)?;
                    if reader.path_entry_exists(&manifest)? {
                        let value = self.read(reader, &manifest)?;
                        if let Some(target) = &value.tsconfig {
                            let path = join(&root, target).ok_or_else(skipped)?;
                            return self.config_file(reader, &path)?.map(Some).ok_or_else(skipped);
                        }
                    }
                }
                let path = join(&path, CONFIG_NAMES[0]).ok_or_else(skipped)?;
                return self.config_file(reader, &path)?.map(Some).ok_or_else(skipped);
            }
            if folder.is_empty() {
                return Ok(None);
            }
            folder = path_directory(folder);
        }
    }

    fn nearest(&mut self, reader: &Reader<'_>, directory: &str) -> Result<Option<String>> {
        let mut visited = Vec::new();
        let mut folder = directory;
        let selected = 'search: loop {
            if let Some(config) = self.folders.get(folder) {
                break config.clone();
            }
            visited.push(folder.to_owned());
            for name in CONFIG_NAMES {
                self.spend()?;
                let path = join(folder, name).ok_or_else(skipped)?;
                if reader.path_entry_exists(&path)? {
                    break 'search Some(path);
                }
            }
            if folder.is_empty() {
                break None;
            }
            folder = path_directory(folder);
        };
        for folder in visited {
            self.folders.insert(folder, selected.clone());
        }
        Ok(selected)
    }

    fn resolve_config(
        &mut self,
        reader: &Reader<'_>,
        path: &str,
        specifier: &str,
    ) -> Result<Option<String>> {
        self.spend()?;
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
                for target in targets {
                    self.spend()?;
                    let Some(candidate) = join(base, &target.replace('*', capture)) else {
                        continue;
                    };
                    if let Some(path) = self.lookup(reader, &candidate, true)? {
                        return Ok(Some(path));
                    }
                }
                return Ok(None);
            }
        }
        match config.base.as_ref().and_then(|base| join(base, specifier)) {
            Some(candidate) => self.lookup(reader, &candidate, true),
            None => Ok(None),
        }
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
            if alias {
                self.spend()?;
            }
            let Some(path) = join("", &path).filter(|path| !path.is_empty()) else {
                continue;
            };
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
            let key = (directory.to_owned(), specifier.to_owned());
            if let Some(path) = self.imports.get(&key) {
                return Ok(path.clone());
            }
            let mut path = None;
            if alias {
                self.spend()?;
                if let Some(config) = self.nearest(reader, directory)? {
                    path = self.resolve_config(reader, &config, specifier)?;
                    if path.is_none() {
                        let value = self.read(reader, &config)?;
                        for reference in value.references.iter().take(MAX_CHAIN_CONFIGS) {
                            self.spend()?;
                            let mut reference = join(path_directory(&config), &reference.path)
                                .ok_or_else(skipped)?;
                            if !reference.ends_with(".json") {
                                reference =
                                    join(&reference, CONFIG_NAMES[0]).ok_or_else(skipped)?;
                            }
                            path = self.resolve_config(reader, &reference, specifier)?;
                            if path.is_some() {
                                break;
                            }
                        }
                        if path.is_none() && value.references.len() > MAX_CHAIN_CONFIGS {
                            return Err(skipped());
                        }
                    }
                }
            } else {
                path = self.lookup(reader, &candidate, false)?;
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
