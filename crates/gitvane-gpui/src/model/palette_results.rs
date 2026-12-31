use shared_types::CommitNode;
use workspace_runtime::commit_query::CommitQuery;

use super::{Needle, PALETTE_RESULT_LIMIT, PaletteEntry, PaletteMatch, PaletteTarget, short_oid};
use crate::copy;

pub(super) struct Ranked<T>(Vec<(usize, T)>);

impl<T> Default for Ranked<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Ranked<T> {
    pub(super) fn keep(&mut self, errors: usize, value: impl FnOnce() -> T) {
        let at = self.0.partition_point(|(kept, _)| *kept <= errors);
        if at < PALETTE_RESULT_LIMIT {
            self.0.insert(at, (errors, value()));
            self.0.truncate(PALETTE_RESULT_LIMIT);
        }
    }

    fn full_within(&self, errors: usize) -> bool {
        self.0.len() == PALETTE_RESULT_LIMIT
            && self.0.last().is_some_and(|(kept, _)| *kept <= errors)
    }

    pub(super) fn is_full(&self) -> bool {
        self.full_within(0)
    }

    pub(super) fn wants_misspellings(&self) -> bool {
        !self.full_within(1)
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &T> {
        self.0.iter().map(|(_, value)| value)
    }
}

pub struct CommitRanking {
    needle: Needle,
    query: CommitQuery,
    best: Ranked<PaletteEntry>,
}

impl CommitRanking {
    pub fn new(term: &str) -> Self {
        Self { needle: Needle::new(term), query: CommitQuery::new(term), best: Ranked::default() }
    }

    fn matched(&self, node: &CommitNode) -> Option<PaletteMatch> {
        if self.query.matches(node) {
            let found = self.needle.exact(&node.summary);
            let ranges = found.into_iter().flat_map(|found| found.ranges).collect();
            return Some(PaletteMatch { errors: 0, ranges });
        }
        if !self.best.wants_misspellings() {
            return None;
        }
        self.needle.find(&node.summary).or_else(|| {
            self.needle
                .find(&node.author.name)
                .map(|found| PaletteMatch { errors: found.errors, ranges: Vec::new() })
        })
    }

    pub fn take(&mut self, nodes: &[CommitNode]) {
        for node in nodes {
            if self.is_full() {
                return;
            }
            if let Some(matched) = self.matched(node) {
                self.best.keep(matched.errors, || {
                    let mut found = PaletteEntry::new(
                        &format!("commit-{}", node.sha),
                        copy::PALETTE_SECTION_COMMITS.as_str(),
                        node.summary.clone(),
                        matched,
                        PaletteTarget::Commit(node.sha.clone()),
                    );
                    found.detail = Some(format!("{} {}", short_oid(&node.sha), node.author.name));
                    found
                });
            }
        }
    }

    pub fn is_full(&self) -> bool {
        self.best.is_full()
    }

    pub fn hits(&self) -> Vec<PaletteEntry> {
        self.best.values().cloned().collect()
    }
}

pub struct FileRanking {
    needle: Needle,
    best: Ranked<PaletteEntry>,
}

impl FileRanking {
    pub fn new(term: &str) -> Self {
        Self { needle: Needle::new(term), best: Ranked::default() }
    }

    pub fn take(&mut self, paths: &[String]) {
        for path in paths {
            if self.is_full() {
                return;
            }
            if let Some(matched) = self.needle.search(path, self.best.wants_misspellings()) {
                self.best.keep(matched.errors, || {
                    PaletteEntry::new(
                        &format!("file-{path}"),
                        copy::PALETTE_SECTION_FILES.as_str(),
                        path.clone(),
                        matched,
                        PaletteTarget::File(path.clone()),
                    )
                });
            }
        }
    }

    pub fn is_full(&self) -> bool {
        self.best.is_full()
    }

    pub fn hits(&self) -> Vec<PaletteEntry> {
        self.best.values().cloned().collect()
    }
}
