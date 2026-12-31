use shared_errors::Result;
use shared_types::{DiffFileStats, DiffFileSummary, DiffTarget};

use super::detail::{FileEntry, FileStats, StatsTruncation, changed_paths, entry, merge_stats};
use super::repository::LoadGate;
use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareBasis {
    SinceSplit,
    Direct,
    Unrelated,
}

impl CompareBasis {
    pub fn label(self) -> ::texts::Text {
        match self {
            Self::SinceSplit => copy::COMPARE_SINCE_SPLIT,
            Self::Direct => copy::COMPARE_DIRECT,
            Self::Unrelated => copy::COMPARE_UNRELATED,
        }
    }

    pub fn other(self) -> Option<Self> {
        match self {
            Self::SinceSplit => Some(Self::Direct),
            Self::Direct => Some(Self::SinceSplit),
            Self::Unrelated => None,
        }
    }
}

#[derive(Debug)]
pub struct RangeSummary {
    pub basis: CompareBasis,
    pub target: DiffTarget,
    pub files: Vec<DiffFileSummary>,
    pub old_is_ancestor: Result<bool>,
}

#[derive(Debug, Default)]
pub struct CompareFiles {
    gate: LoadGate,
    subject: String,
    limited: bool,
    target: Option<DiffTarget>,
    basis: Option<CompareBasis>,
    old_is_ancestor: Option<bool>,
    ancestry_error: Option<shared_errors::Error>,
    entries: Vec<FileEntry>,
}

impl CompareFiles {
    pub fn begin(&mut self, subject: &str, limited: bool) -> u64 {
        self.cancel();
        self.subject = subject.to_owned();
        self.limited = limited;
        self.gate.begin()
    }

    pub fn cancel(&mut self) {
        self.target = None;
        self.basis = None;
        self.old_is_ancestor = None;
        self.ancestry_error = None;
        self.entries.clear();
        self.gate.begin();
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<RangeSummary>) -> Option<Result<()>> {
        if !self.gate.admits(generation) {
            return None;
        }
        Some(outcome.map(|range| {
            self.entries = range.files.iter().map(entry).collect();
            self.target = Some(range.target);
            self.basis = Some(range.basis);
            match range.old_is_ancestor {
                Ok(ancestor) => self.old_is_ancestor = Some(ancestor),
                Err(error) => self.ancestry_error = Some(error),
            }
        }))
    }

    pub fn apply_stats(
        &mut self,
        generation: u64,
        outcome: Result<Vec<DiffFileStats>>,
    ) -> Option<Result<()>> {
        if !self.gate.admits(generation) || self.target.is_none() {
            return None;
        }
        Some(outcome.map(|stats| {
            if let Some(StatsTruncation { shown, total }) = merge_stats(&mut self.entries, &stats) {
                let reason = copy::stats_truncated(shown, total);
                for file in self.entries.iter_mut().filter(|file| file.stats == FileStats::Pending)
                {
                    file.stats = FileStats::Unavailable;
                    file.stats_reason = Some(reason.clone().into());
                }
            }
        }))
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn old_is_ancestor(&self) -> Option<bool> {
        self.old_is_ancestor
    }

    pub fn basis(&self) -> Option<CompareBasis> {
        self.basis
    }

    pub fn take_ancestry_error(&mut self) -> Option<shared_errors::Error> {
        self.ancestry_error.take()
    }

    pub fn target(&self) -> Option<&DiffTarget> {
        self.target.as_ref()
    }

    pub fn entries(&self) -> &[FileEntry] {
        &self.entries
    }

    pub fn position(&self, path: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.path.as_ref() == path)
    }

    pub fn path(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(|entry| entry.path.as_ref())
    }

    pub fn limited_paths(&self) -> Vec<String> {
        if self.limited {
            self.entries.iter().map(|entry| entry.path.to_string()).collect()
        } else {
            Vec::new()
        }
    }

    pub fn changed_paths(&self) -> Vec<String> {
        changed_paths(&self.entries)
    }

    pub fn request(&self, index: usize) -> Option<(DiffTarget, String)> {
        Some((self.target.clone()?, self.path(index)?.to_owned()))
    }
}
