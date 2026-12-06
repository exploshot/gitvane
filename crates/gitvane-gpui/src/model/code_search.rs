use git_engine::MIN_OID_PREFIX_CHARS;
use shared_errors::Result;
use shared_types::{
    HistorySearchHit, HistorySearchMode, HistorySearchOutcome, HistorySearchRequest,
};

use crate::copy;
use crate::model::LoadGate;
use crate::theme;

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
    pattern: String,
    status: CodeSearchStatus,
    hits: Vec<HistorySearchHit>,
    gate: LoadGate,
}

impl Default for CodeSearchModel {
    fn default() -> Self {
        Self {
            scoped: false,
            pattern: String::new(),
            status: CodeSearchStatus::Idle,
            hits: Vec::new(),
            gate: LoadGate::default(),
        }
    }
}

impl CodeSearchModel {
    pub fn is_scoped(&self) -> bool {
        self.scoped
    }

    pub fn toggle_scope(&mut self) {
        self.scoped = !self.scoped;
        self.reset_results();
    }

    pub fn close(&mut self) {
        self.scoped = false;
        self.reset_results();
    }

    pub fn edit(&mut self, pattern: String) {
        if pattern.len() <= theme::CODE_SEARCH_MAX_PATTERN_BYTES {
            self.pattern = pattern;
            if self.pattern.is_empty() {
                self.reset_results();
            }
        }
    }

    fn reset_results(&mut self) {
        self.hits.clear();
        self.status = CodeSearchStatus::Idle;
        self.gate.begin();
    }

    pub fn oid_hit(&self) -> Option<&str> {
        let pattern = self.pattern.trim().to_ascii_lowercase();
        let first = self.hits.first()?;
        (pattern.len() >= MIN_OID_PREFIX_CHARS && first.sha.starts_with(&pattern))
            .then_some(first.sha.as_str())
    }

    pub fn can_search(&self, history_ready: bool) -> bool {
        history_ready
            && !self.pattern.trim().is_empty()
            && self.status != CodeSearchStatus::Searching
    }

    pub fn status(&self) -> CodeSearchStatus {
        self.status
    }

    pub fn hits(&self) -> &[HistorySearchHit] {
        &self.hits
    }

    pub fn begin(&mut self, history_ready: bool) -> Option<(u64, HistorySearchRequest)> {
        if !self.can_search(history_ready) {
            return None;
        }
        self.status = CodeSearchStatus::Searching;
        self.hits.clear();
        let request = HistorySearchRequest {
            mode: HistorySearchMode::Occurrences,
            pattern: self.pattern.trim().to_owned(),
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
