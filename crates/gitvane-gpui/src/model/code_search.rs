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
    pub fn line(self) -> &'static str {
        match self {
            Self::Idle => copy::CODE_SEARCH_IDLE,
            Self::Searching => copy::CODE_SEARCH_SEARCHING,
            Self::Empty => copy::CODE_SEARCH_EMPTY,
            Self::Found => copy::CODE_SEARCH_FOUND,
            Self::Truncated => copy::CODE_SEARCH_TRUNCATED,
            Self::Failed => copy::CODE_SEARCH_FAILED,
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
    open: bool,
    mode: HistorySearchMode,
    pattern: String,
    status: CodeSearchStatus,
    hits: Vec<HistorySearchHit>,
    gate: LoadGate,
}

impl Default for CodeSearchModel {
    fn default() -> Self {
        Self {
            open: false,
            mode: HistorySearchMode::Occurrences,
            pattern: String::new(),
            status: CodeSearchStatus::Idle,
            hits: Vec::new(),
            gate: LoadGate::default(),
        }
    }
}

impl CodeSearchModel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn mode(&self) -> HistorySearchMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: HistorySearchMode) {
        self.mode = mode;
    }

    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    pub fn edit(&mut self, pattern: String) {
        if pattern.len() <= theme::CODE_SEARCH_MAX_PATTERN_BYTES {
            self.pattern = pattern;
        }
    }

    pub fn can_search(&self) -> bool {
        !self.pattern.trim().is_empty() && self.status != CodeSearchStatus::Searching
    }

    pub fn status(&self) -> CodeSearchStatus {
        self.status
    }

    pub fn hits(&self) -> &[HistorySearchHit] {
        &self.hits
    }

    pub fn begin(&mut self) -> Option<(u64, HistorySearchRequest)> {
        if !self.can_search() {
            return None;
        }
        self.status = CodeSearchStatus::Searching;
        self.hits.clear();
        let request = HistorySearchRequest {
            mode: self.mode,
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
