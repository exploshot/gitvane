use git_engine::MIN_OID_PREFIX_CHARS;
use shared_errors::Result;
use shared_types::{
    HistorySearchHit, HistorySearchMode, HistorySearchOutcome, HistorySearchRequest,
};

use crate::copy;
use crate::model::LoadGate;
use crate::theme;

const RANGE_SEPARATOR: &str = "..";
const REVISION_PUNCTUATION: &str = "_-/~^@.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeSearchStatus {
    Idle,
    Searching,
    Empty,
    Found,
    Truncated,
    Failed,
}

impl CodeSearchStatus {
    pub fn line(self) -> Option<&'static str> {
        match self {
            Self::Empty => Some(copy::CODE_SEARCH_EMPTY),
            Self::Found => Some(copy::CODE_SEARCH_FOUND),
            Self::Truncated => Some(copy::CODE_SEARCH_TRUNCATED),
            Self::Idle | Self::Searching | Self::Failed => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeSearchEffect {
    Stale,
    Applied,
    Failed(String),
}

#[derive(Debug)]
pub struct CodeSearchModel {
    scoped: bool,
    status: CodeSearchStatus,
    hits: Vec<HistorySearchHit>,
    gate: LoadGate,
}

impl Default for CodeSearchModel {
    fn default() -> Self {
        Self {
            scoped: false,
            status: CodeSearchStatus::Idle,
            hits: Vec::new(),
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

impl CodeSearchModel {
    pub fn is_scoped(&self) -> bool {
        self.scoped
    }

    pub fn has_output(&self) -> bool {
        self.scoped && (self.status.line().is_some() || !self.hits.is_empty())
    }

    pub fn toggle_scope(&mut self) {
        self.scoped = !self.scoped;
        self.clear();
    }

    pub fn close(&mut self) {
        self.scoped = false;
        self.clear();
    }

    pub fn clear(&mut self) {
        self.hits.clear();
        self.status = CodeSearchStatus::Idle;
        self.gate.begin();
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
            && self.status != CodeSearchStatus::Searching
    }

    pub fn status(&self) -> CodeSearchStatus {
        self.status
    }

    pub fn hits(&self) -> &[HistorySearchHit] {
        &self.hits
    }

    pub fn begin(
        &mut self,
        history_ready: bool,
        pattern: &str,
    ) -> Option<(u64, HistorySearchRequest)> {
        if !self.can_search(history_ready, pattern) {
            return None;
        }
        self.status = CodeSearchStatus::Searching;
        self.hits.clear();
        let request = HistorySearchRequest {
            mode: HistorySearchMode::Occurrences,
            pattern: pattern.trim().to_owned(),
            path: None,
        };
        Some((self.gate.begin(), request))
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
                self.status = if found.hits.is_empty() {
                    CodeSearchStatus::Empty
                } else if found.truncated {
                    CodeSearchStatus::Truncated
                } else {
                    CodeSearchStatus::Found
                };
                self.hits = found.hits;
                CodeSearchEffect::Applied
            }
            Err(error) => {
                self.status = CodeSearchStatus::Failed;
                CodeSearchEffect::Failed(error.to_string())
            }
        }
    }
}
