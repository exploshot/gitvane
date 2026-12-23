use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use git_engine::RevisionBlobReader;
use serde_json::Value;
use shared_errors::{Error, Result};

use crate::tokens::{path_directory, path_extension};

const CONFIG_NAME: &str = "tsconfig.json";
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
const BLOB_TOO_LARGE: &str = "anchor source blob exceeds the reconciliation read budget";
const CONFIG_SKIPPED: &str = "Script aliases skipped: missing, invalid or bounded config";
const PATH_REJECTED: &str =
    "anchor source path is not a repository-relative path without traversal";
const LOOKUP_SKIPPED: &str = "Script import lookup limit reached";

fn skipped() -> Error {
    Error::CodeIndexSkipped { reason: CONFIG_SKIPPED.to_owned() }
}

fn join(base: &str, path: &str) -> Option<String> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains(['\\', ':', '%'])
        || base.contains(['\\', ':', '%'])
        || base.chars().any(char::is_control)
        || path.chars().any(char::is_control)
        || base.len() > MAX_PATH_BYTES
        || path.len() > MAX_PATH_BYTES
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

fn jsonc(source: &str) -> Result<Value> {
    let mut bytes = source.as_bytes().to_vec();
    let mut index = 0;
    let mut string = false;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if string => {
                index += 2;
                continue;
            }
            b'"' => string = !string,
            b'/' if !string && bytes.get(index + 1) == Some(&b'/') => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    bytes[index] = b' ';
                    index += 1;
                }
                continue;
            }
            b'/' if !string && bytes.get(index + 1) == Some(&b'*') => {
                bytes[index] = b' ';
                index += 1;
                bytes[index] = b' ';
                index += 1;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    bytes[index] = b' ';
                    index += 1;
                }
                if index + 1 >= bytes.len() {
                    return Err(skipped());
                }
                bytes[index] = b' ';
                bytes[index + 1] = b' ';
                index += 2;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    string = false;
    index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if string => {
                index += 2;
                continue;
            }
            b'"' => string = !string,
            b',' if !string => {
                let mut next = index + 1;
                while bytes.get(next).is_some_and(u8::is_ascii_whitespace) {
                    next += 1;
                }
                if matches!(bytes.get(next), Some(b'}' | b']')) {
                    bytes[index] = b' ';
                }
            }
            _ => {}
        }
        index += 1;
    }
    serde_json::from_slice(&bytes).map_err(|_| skipped())
}

type Patterns = BTreeMap<String, Vec<String>>;

#[derive(Clone, Default)]
struct Config {
    base: Option<String>,
    paths: Option<(String, Arc<Patterns>)>,
}

#[derive(Clone)]
enum ConfigRead {
    Missing,
    Invalid,
    Json(Arc<Value>),
}

#[derive(Default)]
pub(crate) struct ScriptPaths {
    configs: BTreeMap<String, ConfigRead>,
    lookups: usize,
    resolutions: usize,
    resolved: BTreeMap<String, Arc<Config>>,
}

impl ScriptPaths {
    fn read(&mut self, reader: &RevisionBlobReader<'_>, path: &str) -> Result<ConfigRead> {
        if let Some(config) = self.configs.get(path) {
            return Ok(config.clone());
        }
        if self.configs.len() >= MAX_CONFIG_READS || path.len() > MAX_PATH_BYTES {
            return Err(skipped());
        }
        let config = match reader.read_blob_text(path) {
            Ok(None) => {
                if reader.path_entry_exists(path)? {
                    ConfigRead::Invalid
                } else {
                    ConfigRead::Missing
                }
            }
            Ok(Some(text)) if text.len() <= MAX_CONFIG_BYTES => match jsonc(&text) {
                Ok(value) if value.is_object() => ConfigRead::Json(Arc::new(value)),
                Ok(_) | Err(Error::CodeIndexSkipped { .. }) => ConfigRead::Invalid,
                Err(error) => return Err(error),
            },
            Ok(Some(_)) => ConfigRead::Invalid,
            Err(Error::Validation { reason })
                if reason == BLOB_TOO_LARGE || reason == PATH_REJECTED =>
            {
                ConfigRead::Invalid
            }
            Err(error) => return Err(error),
        };
        self.configs.insert(path.to_owned(), config.clone());
        Ok(config)
    }

    fn load(
        &mut self,
        reader: &RevisionBlobReader<'_>,
        path: &str,
        active: &mut BTreeSet<String>,
        loaded: &mut BTreeMap<String, Config>,
    ) -> Result<Config> {
        if let Some(config) = loaded.get(path) {
            return Ok(config.clone());
        }
        if active.len() + loaded.len() >= MAX_CHAIN_CONFIGS || !active.insert(path.to_owned()) {
            return Err(skipped());
        }
        let ConfigRead::Json(value) = self.read(reader, path)? else {
            return Err(skipped());
        };
        let directory = path_directory(path);
        let mut config = Config::default();
        if let Some(extends) = value.get("extends") {
            let parents = match extends {
                Value::String(_) => std::slice::from_ref(extends),
                Value::Array(parents) if parents.len() <= MAX_CHAIN_CONFIGS => parents.as_slice(),
                _ => return Err(skipped()),
            };
            for parent in parents {
                let parent = parent.as_str().ok_or_else(skipped)?;
                if !parent.starts_with("./") && !parent.starts_with("../") {
                    return Err(skipped());
                }
                let mut parent = join(directory, parent).ok_or_else(skipped)?;
                if !parent.ends_with(".json") {
                    parent.push_str(".json");
                }
                let inherited = self.load(reader, &parent, active, loaded)?;
                if inherited.base.is_some() {
                    config.base = inherited.base;
                }
                if inherited.paths.is_some() {
                    config.paths = inherited.paths;
                }
            }
        }
        if let Some(options) = value.get("compilerOptions") {
            let options = options.as_object().ok_or_else(skipped)?;
            if let Some(base) = options.get("baseUrl") {
                config.base =
                    Some(join(directory, base.as_str().ok_or_else(skipped)?).ok_or_else(skipped)?);
            }
            if let Some(paths) = options.get("paths") {
                let paths = paths
                    .as_object()
                    .filter(|paths| paths.len() <= MAX_PATTERNS)
                    .ok_or_else(skipped)?;
                let mut patterns = BTreeMap::new();
                for (pattern, targets) in paths {
                    if pattern.matches('*').count() > 1 || join("", pattern).is_none() {
                        return Err(skipped());
                    }
                    let targets = targets
                        .as_array()
                        .filter(|targets| targets.len() <= MAX_TARGETS)
                        .ok_or_else(skipped)?;
                    let targets = targets
                        .iter()
                        .map(|target| {
                            let target = target.as_str().ok_or_else(skipped)?;
                            if target.matches('*').count() > pattern.matches('*').count() {
                                return Err(skipped());
                            }
                            if target.len() > MAX_PATH_BYTES
                                || target.starts_with('/')
                                || target.contains(['\\', ':', '%'])
                                || target.chars().any(char::is_control)
                            {
                                return Err(skipped());
                            }
                            Ok(target.to_owned())
                        })
                        .collect::<Result<Vec<_>>>()?;
                    patterns.insert(pattern.clone(), targets);
                }
                config.paths = Some((directory.to_owned(), Arc::new(patterns)));
            }
        }
        if let Some((directory, patterns)) = &config.paths {
            let base = match &config.base {
                Some(base) => base,
                None => directory,
            };
            if patterns.values().flatten().any(|target| join(base, target).is_none()) {
                return Err(skipped());
            }
        }
        active.remove(path);
        loaded.insert(path.to_owned(), config.clone());
        Ok(config)
    }

    fn nearest(
        &mut self,
        reader: &RevisionBlobReader<'_>,
        importer: &str,
    ) -> Result<Option<(String, bool)>> {
        let mut directory = path_directory(importer);
        loop {
            let path = join(directory, CONFIG_NAME).ok_or_else(skipped)?;
            match self.read(reader, &path)? {
                ConfigRead::Missing => {}
                ConfigRead::Invalid => return Err(skipped()),
                ConfigRead::Json(value) => {
                    if path != CONFIG_NAME {
                        return Ok(Some((path, false)));
                    }
                    let Some(references) = value.get("references") else {
                        return Ok(Some((path, false)));
                    };
                    let references = references
                        .as_array()
                        .filter(|references| references.len() <= MAX_CHAIN_CONFIGS)
                        .ok_or_else(skipped)?;
                    let mut selected = path;
                    let mut selected_depth = 0;
                    for reference in references {
                        let reference =
                            reference.get("path").and_then(Value::as_str).ok_or_else(skipped)?;
                        let mut reference = join("", reference).ok_or_else(skipped)?;
                        if !reference.ends_with(".json") {
                            reference = join(&reference, CONFIG_NAME).ok_or_else(skipped)?;
                        }
                        if reference == CONFIG_NAME {
                            return Err(skipped());
                        }
                        let folder = path_directory(&reference);
                        if !folder.is_empty()
                            && importer.starts_with(&format!("{folder}/"))
                            && folder.len() > selected_depth
                        {
                            selected_depth = folder.len();
                            selected = reference;
                        }
                    }
                    let referenced = selected != CONFIG_NAME;
                    return Ok(Some((selected, referenced)));
                }
            }
            if directory.is_empty() {
                return Ok(None);
            }
            directory = path_directory(directory);
        }
    }

    fn candidates(
        &mut self,
        reader: &RevisionBlobReader<'_>,
        importer: &str,
        specifier: &str,
    ) -> Result<Vec<String>> {
        if specifier.starts_with('.') {
            return Ok(join(path_directory(importer), specifier).into_iter().collect());
        }
        if join("", specifier).is_none() {
            return Err(skipped());
        }
        let Some((path, referenced)) = self.nearest(reader, importer)? else {
            return Ok(Vec::new());
        };
        let config = match self.resolved.get(&path) {
            Some(config) => Arc::clone(config),
            None => {
                let mut active = BTreeSet::new();
                if referenced {
                    active.insert(CONFIG_NAME.to_owned());
                }
                let config =
                    Arc::new(self.load(reader, &path, &mut active, &mut BTreeMap::new())?);
                self.resolved.insert(path, Arc::clone(&config));
                config
            }
        };
        if let Some((directory, paths)) = &config.paths {
            let base = match &config.base {
                Some(base) => base,
                None => directory,
            };
            if let Some(targets) = paths.get(specifier) {
                return targets
                    .iter()
                    .map(|target| join(base, target).ok_or_else(skipped))
                    .collect();
            }
            let matched = paths
                .iter()
                .filter_map(|(pattern, targets)| {
                    let (prefix, suffix) = pattern.split_once('*')?;
                    let capture = specifier.strip_prefix(prefix)?.strip_suffix(suffix)?;
                    Some((prefix.len(), suffix.len(), capture, targets))
                })
                .max_by_key(|(prefix, suffix, _, _)| (*prefix, *suffix));
            if let Some((_, _, capture, targets)) = matched {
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
        reader: &RevisionBlobReader<'_>,
        candidate: &str,
    ) -> Result<Option<String>> {
        if candidate.is_empty() {
            return Err(skipped());
        }
        let mut paths = vec![candidate.to_owned()];
        match path_extension(candidate) {
            extension
                if extension.is_none_or(|extension| !SCRIPT_EXTENSIONS.contains(&extension)) =>
            {
                paths.extend(
                    SCRIPT_EXTENSIONS.iter().map(|extension| format!("{candidate}.{extension}")),
                );
                paths.push(format!("{candidate}.d.ts"));
                if candidate.split('/').count() < MAX_PATH_DEPTH {
                    paths.extend(
                        SCRIPT_EXTENSIONS
                            .iter()
                            .map(|extension| format!("{candidate}/index.{extension}")),
                    );
                    paths.push(format!("{candidate}/index.d.ts"));
                }
            }
            Some("jsx") => {
                let Some(stem) = candidate.strip_suffix(".jsx") else {
                    return Ok(None);
                };
                paths.extend(["tsx", "ts"].iter().map(|extension| format!("{stem}.{extension}")));
            }
            Some("js" | "mjs" | "cjs") => {
                let Some((stem, _)) = candidate.rsplit_once('.') else {
                    return Ok(None);
                };
                paths.extend(
                    ["ts", "tsx", "mts", "cts", "d.ts"]
                        .iter()
                        .map(|extension| format!("{stem}.{extension}")),
                );
            }
            _ => {}
        }
        for path in paths {
            if path.len() > MAX_PATH_BYTES {
                return Err(skipped());
            }
            if self.lookups >= MAX_LOOKUPS {
                return Err(Error::CodeIndexSkipped { reason: LOOKUP_SKIPPED.to_owned() });
            }
            self.lookups += 1;
            if reader.path_entry_exists(&path)? && !reader.directory_exists(&path)? {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    pub(crate) fn resolve(
        &mut self,
        reader: &RevisionBlobReader<'_>,
        importer: &str,
        specifier: &str,
        notices: &mut Vec<String>,
    ) -> Result<Option<String>> {
        let resolution = if self.resolutions >= MAX_LOOKUPS {
            Err(Error::CodeIndexSkipped { reason: LOOKUP_SKIPPED.to_owned() })
        } else {
            self.resolutions += 1;
            self.candidates(reader, importer, specifier).and_then(|candidates| {
                for candidate in candidates {
                    if let Some(path) = self.lookup(reader, &candidate)? {
                        return Ok(Some(path));
                    }
                }
                Ok(None)
            })
        };
        match resolution {
            Err(Error::CodeIndexSkipped { reason }) => {
                if !notices.contains(&reason) {
                    notices.push(reason);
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
