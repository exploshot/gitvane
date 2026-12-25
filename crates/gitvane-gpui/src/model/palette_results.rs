use git_engine::MIN_OID_PREFIX_CHARS;
use shared_types::CommitNode;

use super::{Needle, PALETTE_RESULT_LIMIT, PaletteMatch};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteCommit {
    pub sha: String,
    pub summary: String,
    pub author: String,
    pub matched: PaletteMatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteFile {
    pub path: String,
    pub matched: PaletteMatch,
}

fn keep_best<T>(best: &mut Vec<T>, found: T, errors: impl Fn(&T) -> usize) {
    let rank = errors(&found);
    let at = best.partition_point(|kept| errors(kept) <= rank);
    if at < PALETTE_RESULT_LIMIT {
        best.insert(at, found);
        best.truncate(PALETTE_RESULT_LIMIT);
    }
}

fn full_of_exact<T>(best: &[T], errors: impl Fn(&T) -> usize) -> bool {
    best.len() == PALETTE_RESULT_LIMIT && best.last().is_some_and(|last| errors(last) == 0)
}

pub struct CommitRanking {
    needle: Needle,
    id_prefix: Option<String>,
    best: Vec<PaletteCommit>,
}

impl CommitRanking {
    pub fn new(term: &str) -> Self {
        let term = term.trim();
        let id_prefix = (term.len() >= MIN_OID_PREFIX_CHARS
            && term.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| term.to_ascii_lowercase());
        Self { needle: Needle::new(term), id_prefix, best: Vec::new() }
    }

    fn matched(&self, node: &CommitNode) -> Option<PaletteMatch> {
        let unmarked = || PaletteMatch::default();
        let by_id = self.id_prefix.as_deref().is_some_and(|prefix| node.sha.starts_with(prefix));
        if let Some(found) = self.needle.exact(&node.summary) {
            return Some(found);
        }
        let elsewhere = by_id
            || [&node.author.name, &node.author.email]
                .into_iter()
                .chain(node.body.as_ref())
                .any(|value| self.needle.exact(value).is_some());
        if elsewhere {
            return Some(unmarked());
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
                let found = PaletteCommit {
                    sha: node.sha.clone(),
                    summary: node.summary.clone(),
                    author: node.author.name.clone(),
                    matched,
                };
                keep_best(&mut self.best, found, |commit| commit.matched.errors);
            }
        }
    }

    pub fn is_full(&self) -> bool {
        full_of_exact(&self.best, |commit| commit.matched.errors)
    }

    pub fn hits(&self) -> Vec<PaletteCommit> {
        self.best.clone()
    }
}

pub fn palette_files(paths: &[String], term: &str) -> Vec<PaletteFile> {
    let needle = Needle::new(term);
    let mut best = Vec::new();
    for path in paths {
        if let Some(matched) = needle.exact(path) {
            let found = PaletteFile { path: path.clone(), matched };
            keep_best(&mut best, found, |file: &PaletteFile| file.matched.errors);
        }
        if best.len() == PALETTE_RESULT_LIMIT {
            return best;
        }
    }
    for path in paths {
        if let Some(matched) = needle.find(path).filter(|found| found.errors > 0) {
            let found = PaletteFile { path: path.clone(), matched };
            keep_best(&mut best, found, |file: &PaletteFile| file.matched.errors);
        }
    }
    best
}
