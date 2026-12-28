use std::collections::HashSet;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git2::{Config, Index, IndexEntry, IndexEntryExtendedFlag, Repository};
use shared_errors::Error;

use super::{IGNORE_CASE_KEY, SPARSE_CHECKOUT_KEY, STATUS_CONFIG_OPERATION, file_error};
use crate::git_environment::optional_config;
use crate::wildmatch::{WildOptions, has_wildcard, same_bytes, wildmatch};

pub(super) const IGNORE_FILE: &[u8] = b".gitignore";
const REPOSITORY_EXCLUDES: &str = "info/exclude";
const SPARSE_PATTERNS: &str = "info/sparse-checkout";
const CONFIG_HOME: &str = "XDG_CONFIG_HOME";
const HOME: &str = "HOME";
const HOME_CONFIG: &str = ".config";
pub(super) const EXCLUDES: (&str, &str) = ("core.excludesFile", "git/ignore");
pub(super) const ATTRIBUTES: (&str, &str) = ("core.attributesFile", "git/attributes");
const BYTE_ORDER_MARK: &[u8] = b"\xef\xbb\xbf";
const MAX_RULES_BYTES: u64 = 100 * 1024 * 1024;
const COMMENT: u8 = b'#';
const NEGATION: u8 = b'!';
const SEPARATOR: u8 = b'/';
const ESCAPE: u8 = b'\\';

struct Rule {
    pattern: Vec<u8>,
    negated: bool,
    directories_only: bool,
    names_only: bool,
    literal: bool,
}

#[derive(Default)]
pub(super) struct Rules {
    base: usize,
    rules: Vec<Rule>,
}

pub(super) struct IgnoreLevel {
    parent: Option<Arc<IgnoreLevel>>,
    rules: Rules,
}

pub(super) struct SharedRules {
    lists: Vec<Rules>,
    fold_case: bool,
}

impl IgnoreLevel {
    pub(super) fn below(parent: Option<Arc<IgnoreLevel>>, rules: Rules) -> Arc<Self> {
        Arc::new(Self { parent, rules })
    }
}

impl SharedRules {
    pub(super) fn read(repo: &Repository, fold_case: bool) -> Result<Self, Error> {
        let config = repo
            .config()
            .map_err(|error| crate::repository::git_err(STATUS_CONFIG_OPERATION, error))?;
        let user = configured_file(&config, EXCLUDES)?;
        let mut lists = vec![read_rules(&repo.commondir().join(REPOSITORY_EXCLUDES), 0, true)?];
        if let Some(user) = user {
            lists.push(read_rules(&user, 0, true)?);
        }
        Ok(Self { lists, fold_case })
    }

    pub(super) fn ignores(
        &self,
        level: Option<&Arc<IgnoreLevel>>,
        path: &[u8],
        directory: bool,
    ) -> bool {
        let mut current = level;
        while let Some(level) = current {
            if let Some(ignored) = level.rules.decide(path, directory, self.fold_case) {
                return ignored;
            }
            current = level.parent.as_ref();
        }
        self.lists
            .iter()
            .find_map(|rules| rules.decide(path, directory, self.fold_case))
            .is_some_and(|ignored| ignored)
    }
}

pub(crate) struct SparsePatterns {
    patterns: Option<Rules>,
    hidden: HashSet<Vec<u8>>,
    fold_case: bool,
}

impl SparsePatterns {
    pub(crate) fn from_patterns(patterns: &[u8], fold_case: bool) -> Self {
        Self { patterns: Some(Rules::parse(patterns, 0)), hidden: HashSet::new(), fold_case }
    }

    pub(crate) fn read(repo: &Repository, index: &Index) -> Result<Self, Error> {
        let config = repo
            .config()
            .map_err(|error| crate::repository::git_err(STATUS_CONFIG_OPERATION, error))?;
        let flag = |key| optional_config(config.get_bool(key), STATUS_CONFIG_OPERATION);
        let file = repo.path().join(SPARSE_PATTERNS);
        let fold_case = flag(IGNORE_CASE_KEY)? == Some(true);
        if flag(SPARSE_CHECKOUT_KEY)? == Some(true) && file.is_file() {
            let patterns = Some(read_rules(&file, 0, true)?);
            return Ok(Self { patterns, hidden: HashSet::new(), fold_case });
        }
        let skipped = IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
        let hidden = index
            .iter()
            .filter(|entry| entry.flags_extended & skipped != 0)
            .map(|entry| entry.path)
            .collect();
        Ok(Self { patterns: None, hidden, fold_case })
    }

    pub(crate) fn is_configured(&self) -> bool {
        self.patterns.is_some()
    }

    pub(crate) fn restricts_worktree(&self) -> bool {
        self.patterns.is_some() || !self.hidden.is_empty()
    }

    pub(crate) fn hides(&self, entry: &IndexEntry, present: bool) -> bool {
        let is_skipped = entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0;
        (is_skipped && !(present && self.is_configured())) || !self.contains(&entry.path)
    }

    pub(crate) fn contains(&self, path: &[u8]) -> bool {
        let Some(patterns) = &self.patterns else {
            return !self.hidden.contains(path);
        };
        let mut contained = false;
        for (position, _) in path.iter().enumerate().filter(|(_, byte)| **byte == SEPARATOR) {
            if let Some(decided) = patterns.decide(&path[..position], true, self.fold_case) {
                contained = decided;
            }
        }
        match patterns.decide(path, false, self.fold_case) {
            Some(decided) => decided,
            None => contained,
        }
    }
}

pub(super) fn configured_file(
    config: &Config,
    (key, fallback): (&str, &str),
) -> Result<Option<PathBuf>, Error> {
    let configured = optional_config(config.get_path(key), STATUS_CONFIG_OPERATION)?;
    Ok(match configured {
        Some(path) if path.as_os_str().is_empty() => None,
        Some(path) => Some(path),
        None => match std::env::var_os(CONFIG_HOME).filter(|home| !home.is_empty()) {
            Some(home) => Some(PathBuf::from(home).join(fallback)),
            None => std::env::var_os(HOME)
                .map(|home| PathBuf::from(home).join(HOME_CONFIG).join(fallback)),
        },
    })
}

pub(super) fn read_rules(path: &Path, base: usize, follow: bool) -> Result<Rules, Error> {
    let no_follow = if follow { 0 } else { libc::O_NOFOLLOW };
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | no_follow)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if crate::validation::is_absent(&error) => return Ok(Rules::default()),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "ignore rules were not read");
            return Ok(Rules::default());
        }
    };
    let metadata = file.metadata().map_err(|error| file_error(path, error))?;
    if !metadata.is_file() || metadata.len() > MAX_RULES_BYTES {
        tracing::warn!(path = %path.display(), "ignore rules are not a readable file");
        return Ok(Rules::default());
    }
    let mut content = Vec::new();
    file.take(MAX_RULES_BYTES)
        .read_to_end(&mut content)
        .map_err(|error| file_error(path, error))?;
    Ok(Rules::parse(&content, base))
}

impl Rules {
    pub(super) fn parse(content: &[u8], base: usize) -> Self {
        let content = match content.strip_prefix(BYTE_ORDER_MARK) {
            Some(rest) => rest,
            None => content,
        };
        Self { base, rules: content.split(|byte| *byte == b'\n').filter_map(Rule::parse).collect() }
    }

    fn decide(&self, path: &[u8], directory: bool, fold_case: bool) -> Option<bool> {
        let relative = path.get(self.base..)?;
        let name = match relative.iter().rposition(|byte| *byte == SEPARATOR) {
            Some(position) => &relative[position + 1..],
            None => relative,
        };
        self.rules
            .iter()
            .rev()
            .find(|rule| {
                (directory || !rule.directories_only)
                    && rule.matches(if rule.names_only { name } else { relative }, fold_case)
            })
            .map(|rule| !rule.negated)
    }
}

impl Rule {
    fn parse(line: &[u8]) -> Option<Self> {
        let line = match line.strip_suffix(b"\r") {
            Some(rest) => rest,
            None => line,
        };
        if line.first() == Some(&COMMENT) {
            return None;
        }
        let line = without_trailing_spaces(line);
        let (negated, pattern) = match line.strip_prefix(&[NEGATION]) {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        let (directories_only, pattern) = match pattern.strip_suffix(&[SEPARATOR]) {
            Some(rest) => (true, rest),
            None => (false, pattern),
        };
        if pattern.is_empty() {
            return None;
        }
        let names_only = !pattern.contains(&SEPARATOR);
        let pattern = match pattern.strip_prefix(&[SEPARATOR]) {
            Some(rest) => rest,
            None => pattern,
        };
        Some(Self {
            pattern: pattern.to_vec(),
            negated,
            directories_only,
            names_only,
            literal: !has_wildcard(pattern),
        })
    }

    fn matches(&self, text: &[u8], fold_case: bool) -> bool {
        if self.literal {
            same_bytes(&self.pattern, text, fold_case)
        } else {
            wildmatch(&self.pattern, text, WildOptions { path_name: !self.names_only, fold_case })
        }
    }
}

fn without_trailing_spaces(line: &[u8]) -> &[u8] {
    let mut end = 0;
    let mut at = 0;
    while at < line.len() {
        if line[at] == ESCAPE {
            at += 2;
            end = at.min(line.len());
        } else {
            at += 1;
            if line[at - 1] != b' ' {
                end = at;
            }
        }
    }
    &line[..end]
}
