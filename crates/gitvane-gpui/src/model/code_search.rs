use std::ops::Range;

use engine_git::{LogFilter, MIN_OID_PREFIX_CHARS};
use shared_errors::Result;
use shared_types::{
    HistorySearchHit, HistorySearchMode, HistorySearchOutcome, HistorySearchRequest,
};
use workspace_runtime::code_index::{CodeSearchHit, CodeSearchReport};

use crate::copy;
use crate::model::LoadGate;
use crate::theme;

const RANGE_SEPARATOR: &str = "..";
const REVISION_PUNCTUATION: &str = "_-/~^@.";
const AUTHOR_PREFIX: &str = "author:";
const SINCE_PREFIX: &str = "since:";
const UNTIL_PREFIX: &str = "until:";
const PATH_PREFIX: &str = "path:";
const FILTER_PREFIXES: [&str; 4] = [AUTHOR_PREFIX, SINCE_PREFIX, UNTIL_PREFIX, PATH_PREFIX];

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CodeSearchStatus {
        Idle => (None,),
        Searching => (None,),
        Empty => (Some(copy::CODE_SEARCH_EMPTY),),
        Found => (Some(copy::COMMON_MATCHING_COMMITS),),
        Truncated => (Some(copy::CODE_SEARCH_TRUNCATED),),
        Unsearched => (Some(copy::CODE_SEARCH_UNSEARCHED),),
        TruncatedUnsearched => (Some(copy::CODE_SEARCH_TRUNCATED_UNSEARCHED),),
        Failed => (None,),
    }
    line: Option<::texts::Text> = 0;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FindScope {
    #[default]
    Commits,
    Files,
    History,
    Filtered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeFileMatch {
    pub path: String,
    pub line: u32,
    pub text: String,
    pub highlight: Option<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeSearchEffect {
    Stale,
    Applied,
    Unsearched { unread: u32, older_absent: bool },
    Failed(String),
}

#[derive(Debug)]
pub struct CodeSearchModel {
    scope: FindScope,
    status: CodeSearchStatus,
    hits: Vec<HistorySearchHit>,
    chips: Vec<String>,
    files: Vec<CodeFileMatch>,
    selected: usize,
    answered: Option<String>,
    complete: bool,
    words_only: bool,
    gate: LoadGate,
}

impl Default for CodeSearchModel {
    fn default() -> Self {
        Self {
            scope: FindScope::default(),
            status: CodeSearchStatus::Idle,
            hits: Vec::new(),
            chips: Vec::new(),
            files: Vec::new(),
            selected: 0,
            answered: None,
            complete: true,
            words_only: false,
            gate: LoadGate::default(),
        }
    }
}

fn revision_like(token: &str) -> bool {
    !token.is_empty()
        && !token.starts_with('.')
        && !token.contains(RANGE_SEPARATOR)
        && token.chars().all(|character| {
            character.is_ascii_alphanumeric() || REVISION_PUNCTUATION.contains(character)
        })
}

pub fn commit_range(pattern: &str) -> Option<(&str, &str)> {
    let (base, head) = pattern.split_once(RANGE_SEPARATOR)?;
    let (base, head) = (base.trim(), head.trim());
    (revision_like(base) && revision_like(head)).then_some((base, head))
}

fn filter_word(word: &str) -> Option<(&'static str, &str)> {
    FILTER_PREFIXES.iter().find_map(|prefix| Some((*prefix, word.strip_prefix(prefix)?)))
}

pub fn log_filter(query: &str) -> Option<LogFilter> {
    let mut parts: Vec<(&str, String)> = Vec::new();
    for word in query.split_whitespace() {
        match filter_word(word) {
            Some((prefix, rest)) => parts.push((prefix, rest.to_owned())),
            None => {
                let (_, value) = parts.last_mut()?;
                if !value.is_empty() {
                    value.push(' ');
                }
                value.push_str(word);
            }
        }
    }
    if parts.is_empty() || parts.iter().any(|(_, value)| value.is_empty()) {
        return None;
    }
    let mut filter = LogFilter::default();
    for (prefix, value) in parts {
        match prefix {
            AUTHOR_PREFIX => filter.author = Some(value),
            SINCE_PREFIX => filter.since = Some(value),
            UNTIL_PREFIX => filter.until = Some(value),
            _ => filter.paths.push(value),
        }
    }
    Some(filter)
}

fn filter_chips(filter: &LogFilter) -> Vec<String> {
    let single = [
        (AUTHOR_PREFIX, &filter.author),
        (SINCE_PREFIX, &filter.since),
        (UNTIL_PREFIX, &filter.until),
    ]
    .into_iter()
    .filter_map(|(prefix, value)| Some((prefix, value.as_ref()?)));
    single
        .chain(filter.paths.iter().map(|path| (PATH_PREFIX, path)))
        .map(|(prefix, value)| format!("{prefix} {value}"))
        .chain([copy::FILTER_ALL_BRANCHES.to_owned()])
        .collect()
}

fn query_terms(pattern: &str) -> Vec<String> {
    let mut terms: Vec<String> = pattern
        .split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .filter(|term| !term.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    terms.sort_by_key(|term| std::cmp::Reverse(term.len()));
    terms
}

fn matched_line(hit: CodeSearchHit, terms: &[String]) -> Option<CodeFileMatch> {
    let (_, offset, line) = (0_u32..)
        .zip(hit.text.lines())
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(offset, line)| {
            let lower = line.to_ascii_lowercase();
            (terms.iter().filter(|term| lower.contains(term.as_str())).count(), offset, line)
        })
        .max_by_key(|(found, offset, _)| (*found, std::cmp::Reverse(*offset)))?;
    let text = line.trim().to_owned();
    let lower = text.to_ascii_lowercase();
    let highlight = terms
        .iter()
        .find_map(|term| lower.find(term.as_str()).map(|start| start..start + term.len()));
    Some(CodeFileMatch {
        line: hit.first_line.saturating_add(offset),
        path: hit.path,
        text,
        highlight,
    })
}

fn file_matches(hits: Vec<CodeSearchHit>, pattern: &str) -> Vec<CodeFileMatch> {
    let terms = query_terms(pattern);
    let mut paths: Vec<String> = Vec::new();
    let mut ranked = Vec::with_capacity(hits.len());
    for found in hits.into_iter().filter_map(|hit| matched_line(hit, &terms)) {
        let group = match paths.iter().position(|path| *path == found.path) {
            Some(group) => group,
            None => {
                paths.push(found.path.clone());
                paths.len() - 1
            }
        };
        ranked.push((group, found));
    }
    ranked.sort_by_key(|(group, found)| (*group, found.line));
    ranked.dedup_by_key(|(group, found)| (*group, found.line));
    ranked.into_iter().map(|(_, found)| found).collect()
}

impl CodeSearchModel {
    pub fn scope(&self) -> FindScope {
        self.scope
    }

    pub fn shows_results(&self) -> bool {
        self.scope != FindScope::Commits
            && (!self.hits.is_empty()
                || !self.files.is_empty()
                || !self.chips.is_empty()
                || self.line().is_some())
    }

    pub fn line(&self) -> Option<::texts::Text> {
        if self.scope != FindScope::Files {
            return self.status.line();
        }
        match self.status {
            CodeSearchStatus::Empty | CodeSearchStatus::Found | CodeSearchStatus::Truncated
                if !self.complete =>
            {
                Some(copy::CODE_SEARCH_INCOMPLETE)
            }
            CodeSearchStatus::Empty | CodeSearchStatus::Found | CodeSearchStatus::Truncated
                if self.words_only =>
            {
                Some(copy::CODE_SEARCH_WORDS_ONLY)
            }
            CodeSearchStatus::Empty => Some(copy::CODE_SEARCH_NO_LINES),
            CodeSearchStatus::Truncated => Some(copy::CODE_SEARCH_FILES_TRUNCATED),
            CodeSearchStatus::Found
            | CodeSearchStatus::Unsearched
            | CodeSearchStatus::TruncatedUnsearched
            | CodeSearchStatus::Idle
            | CodeSearchStatus::Searching
            | CodeSearchStatus::Failed => None,
        }
    }

    pub fn set_scope(&mut self, scope: FindScope) {
        self.scope = scope;
        self.clear();
    }

    pub fn close(&mut self) {
        self.set_scope(FindScope::Commits);
    }

    pub fn clear(&mut self) {
        self.hits.clear();
        self.chips.clear();
        self.files.clear();
        self.selected = 0;
        self.answered = None;
        self.complete = true;
        self.words_only = false;
        self.status = CodeSearchStatus::Idle;
        self.gate.begin();
    }

    pub fn edit_files(&mut self, pattern: &str) -> bool {
        if pattern.trim().is_empty() {
            self.clear();
            return false;
        }
        self.status = CodeSearchStatus::Searching;
        self.gate.begin();
        true
    }

    pub fn begin_files(&mut self, pattern: &str) -> Option<u64> {
        if pattern.trim().is_empty() || pattern.len() > theme::CODE_SEARCH_MAX_PATTERN_BYTES {
            return None;
        }
        self.status = CodeSearchStatus::Searching;
        Some(self.gate.begin())
    }

    pub fn apply_files(
        &mut self,
        generation: u64,
        pattern: &str,
        outcome: Result<CodeSearchReport>,
    ) -> CodeSearchEffect {
        if !self.gate.admits(generation) {
            return CodeSearchEffect::Stale;
        }
        let kept = self.selected_match().filter(|_| self.answers(pattern)).cloned();
        match outcome {
            Ok(report) => {
                self.files = file_matches(report.hits, pattern);
                self.selected = 0;
                if let Some(position) =
                    kept.and_then(|kept| self.files.iter().position(|found| *found == kept))
                {
                    self.selected = position;
                }
                self.answered = Some(pattern.to_owned());
                self.complete = report.complete;
                self.words_only = report.words_only;
                self.status = if self.files.is_empty() {
                    CodeSearchStatus::Empty
                } else if report.truncated {
                    CodeSearchStatus::Truncated
                } else {
                    CodeSearchStatus::Found
                };
                CodeSearchEffect::Applied
            }
            Err(error) => {
                self.files.clear();
                self.selected = 0;
                self.answered = None;
                self.status = CodeSearchStatus::Failed;
                CodeSearchEffect::Failed(error.to_string())
            }
        }
    }

    pub fn answers(&self, pattern: &str) -> bool {
        self.answered.as_deref() == Some(pattern)
    }

    pub fn incomplete(&self) -> bool {
        self.scope == FindScope::Files && self.answered.is_some() && !self.complete
    }

    pub fn files(&self) -> &[CodeFileMatch] {
        &self.files
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn selected_match(&self) -> Option<&CodeFileMatch> {
        self.files.get(self.selected)
    }

    pub fn select(&mut self, position: usize) {
        if position < self.files.len() {
            self.selected = position;
        }
    }

    pub fn step(&mut self, forward: bool) {
        let count = self.files.len();
        if count == 0 {
            return;
        }
        let step = if forward { 1 } else { count - 1 };
        self.selected = (self.selected + step) % count;
    }

    pub fn selected_child(&self) -> usize {
        let headers = self
            .files
            .chunk_by(|left, right| left.path == right.path)
            .scan(0, |start, group| {
                let first = *start;
                *start += group.len();
                Some(first)
            })
            .take_while(|first| *first <= self.selected)
            .count();
        self.selected + headers
    }

    pub fn oid_hit(&self, pattern: &str) -> Option<&str> {
        let pattern = pattern.trim().to_ascii_lowercase();
        let first = self.hits.first()?;
        (pattern.len() >= MIN_OID_PREFIX_CHARS && first.sha.starts_with(&pattern))
            .then_some(first.sha.as_str())
    }

    pub fn can_search(&self, history_ready: bool, pattern: &str) -> bool {
        history_ready
            && !pattern.trim().is_empty()
            && pattern.len() <= theme::CODE_SEARCH_MAX_PATTERN_BYTES
    }

    pub fn status(&self) -> CodeSearchStatus {
        self.status
    }

    pub fn chips(&self) -> &[String] {
        &self.chips
    }

    pub fn begin_filter(&mut self, history_ready: bool, pattern: &str) -> Option<(u64, LogFilter)> {
        let filter = log_filter(pattern).filter(|_| self.can_search(history_ready, pattern))?;
        self.status = CodeSearchStatus::Searching;
        self.hits.clear();
        self.chips = filter_chips(&filter);
        Some((self.gate.begin(), filter))
    }

    pub fn hits(&self) -> &[HistorySearchHit] {
        &self.hits
    }

    pub fn begin(
        &mut self,
        history_ready: bool,
        pattern: &str,
    ) -> Option<(u64, HistorySearchRequest)> {
        let running = self.status == CodeSearchStatus::Searching
            && self.answered.as_deref() == Some(pattern.trim());
        if running || !self.can_search(history_ready, pattern) {
            return None;
        }
        self.status = CodeSearchStatus::Searching;
        self.answered = Some(pattern.trim().to_owned());
        self.hits.clear();
        let request = HistorySearchRequest {
            mode: HistorySearchMode::Occurrences,
            pattern: pattern.trim().to_owned(),
            path: None,
        };
        Some((self.gate.begin(), request))
    }

    pub fn add_hit(&mut self, generation: u64, hit: HistorySearchHit) {
        if self.gate.admits(generation) && self.status == CodeSearchStatus::Searching {
            self.hits.push(hit);
        }
    }

    pub fn apply(
        &mut self,
        generation: u64,
        outcome: Result<HistorySearchOutcome>,
    ) -> CodeSearchEffect {
        if !self.gate.admits(generation) {
            return CodeSearchEffect::Stale;
        }
        match outcome {
            Ok(found) => {
                let incomplete = found.unread > 0 || found.older_absent;
                self.status = match (incomplete, found.truncated) {
                    (true, true) => CodeSearchStatus::TruncatedUnsearched,
                    (true, false) => CodeSearchStatus::Unsearched,
                    (false, _) if found.hits.is_empty() => CodeSearchStatus::Empty,
                    (false, true) => CodeSearchStatus::Truncated,
                    (false, false) => CodeSearchStatus::Found,
                };
                self.hits = found.hits;
                match incomplete {
                    true => CodeSearchEffect::Unsearched {
                        unread: found.unread,
                        older_absent: found.older_absent,
                    },
                    false => CodeSearchEffect::Applied,
                }
            }
            Err(error) => {
                self.status = CodeSearchStatus::Failed;
                CodeSearchEffect::Failed(error.to_string())
            }
        }
    }
}
