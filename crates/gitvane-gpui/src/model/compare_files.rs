use shared_errors::Result;
use shared_types::{DiffFileStats, DiffFileStatus, DiffFileSummary, DiffTarget};

use super::detail::{FileEntry, entry, stats_by_path};
use super::repository::LoadGate;

#[derive(Debug)]
pub struct RangeSummary {
    pub old_sha: String,
    pub new_sha: String,
    pub files: Vec<DiffFileSummary>,
    pub stats: Vec<DiffFileStats>,
}

#[derive(Debug, Default)]
pub struct CompareFiles {
    gate: LoadGate,
    subject: String,
    old_sha: String,
    new_sha: String,
    files: Vec<DiffFileSummary>,
    entries: Vec<FileEntry>,
    ready: bool,
}

impl CompareFiles {
    pub fn begin(&mut self, subject: &str) -> u64 {
        self.subject = subject.to_owned();
        self.files.clear();
        self.entries.clear();
        self.ready = false;
        self.gate.begin()
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<RangeSummary>) -> Option<Result<()>> {
        if !self.gate.admits(generation) {
            return None;
        }
        Some(outcome.map(|range| {
            let by_path = stats_by_path(&range.stats);
            self.entries = range
                .files
                .iter()
                .map(|file| {
                    let mut entry = entry(file);
                    let path = file.new_path.as_deref().or(file.old_path.as_deref());
                    if let Some((stats, reason)) = path.and_then(|path| by_path.get(path)) {
                        entry.stats = *stats;
                        entry.stats_reason = reason.clone();
                    }
                    entry
                })
                .collect();
            self.old_sha = range.old_sha;
            self.new_sha = range.new_sha;
            self.files = range.files;
            self.ready = true;
        }))
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn entries(&self) -> &[FileEntry] {
        &self.entries
    }

    pub fn position(&self, title: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.title.as_ref() == title)
    }

    pub fn new_path(&self, index: usize) -> Option<&str> {
        self.files.get(index)?.new_path.as_deref()
    }

    pub fn changed_paths(&self) -> Vec<String> {
        self.files
            .iter()
            .filter(|file| file.status != DiffFileStatus::Deleted)
            .filter_map(|file| file.new_path.clone())
            .collect()
    }

    pub fn request(&self, index: usize) -> Option<(DiffTarget, String)> {
        let file = self.files.get(index)?;
        let path = file.new_path.clone().or_else(|| file.old_path.clone())?;
        let target =
            DiffTarget::TreeToTree { old_sha: self.old_sha.clone(), new_sha: self.new_sha.clone() };
        Some((target, path))
    }
}
