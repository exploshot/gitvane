use std::ops::Range;

use git2::{ObjectType, Oid, Repository, Tree};
use shared_errors::Error;

use super::STATUS_INDEX_OPERATION;
use super::index_file::{CachedTree, Entry, IndexFile, MAX_TREE_DEPTH, too_deep};
use crate::diff::head_tree;
use crate::repository::git_err;

const SEPARATOR: u8 = b'/';

pub(super) type Version = (u32, Oid);

pub(super) struct HeadChange {
    pub(super) path: Vec<u8>,
    pub(super) old: Option<Version>,
    pub(super) new: Option<Version>,
}

struct Comparison<'a> {
    repo: &'a Repository,
    index: &'a IndexFile,
    changes: Vec<HeadChange>,
    waiting: Vec<Directory<'a>>,
}

struct Directory<'a> {
    tree: Option<Oid>,
    path: Vec<u8>,
    within: Range<usize>,
    cached: Option<&'a CachedTree>,
    depth: usize,
}

impl<'a> Directory<'a> {
    fn below(
        &self,
        tree: Option<Oid>,
        path: Vec<u8>,
        within: Range<usize>,
        cached: Option<&'a CachedTree>,
    ) -> Self {
        Self { tree, path, within, cached, depth: self.depth + 1 }
    }
}

struct TreeItem {
    key: Vec<u8>,
    directory: bool,
    version: Version,
}

pub(super) fn head_changes(
    repo: &Repository,
    index: &IndexFile,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<HeadChange>, Error> {
    let root = Directory {
        tree: head_tree(repo)?.map(|tree| tree.id()),
        path: Vec::new(),
        within: 0..index.entries.len(),
        cached: index.cached_tree.as_ref(),
        depth: 0,
    };
    let mut comparison = Comparison { repo, index, changes: Vec::new(), waiting: vec![root] };
    while let Some(directory) = comparison.waiting.pop() {
        checkpoint()?;
        comparison.compare(&directory)?;
    }
    comparison.changes.sort_unstable_by(|left, right| left.path.cmp(&right.path));
    Ok(comparison.changes)
}

impl<'a> Comparison<'a> {
    fn compare(&mut self, directory: &Directory<'a>) -> Result<(), Error> {
        let Directory { tree, path: prefix, within, cached, depth } = directory;
        if tree.is_some()
            && cached.and_then(|cached| cached.valid) == tree.map(|id| (within.len(), id))
        {
            return Ok(());
        }
        if *depth > MAX_TREE_DEPTH {
            return Err(too_deep());
        }
        let tree = tree
            .map(|id| self.repo.find_tree(id))
            .transpose()
            .map_err(|error| git_err(STATUS_INDEX_OPERATION, error))?;
        let index = self.index;
        let mut items = tree_items(tree.as_ref()).into_iter().peekable();
        let mut at = within.start;
        while at < within.end || items.peek().is_some() {
            let next = next_key(&index.entries[at..within.end], prefix.len());
            let removed = |item: &TreeItem| next.is_none_or(|key| item.key.as_slice() < key);
            if let Some(item) = items.next_if(removed) {
                self.subtree_or_file(directory, item, at..at);
                continue;
            }
            let Some(key) = next else {
                break;
            };
            let path = [prefix.as_slice(), key].concat();
            let item = items.next_if(|item| item.key == key);
            if key.last() == Some(&SEPARATOR) {
                let below = index.under(at..within.end, &path);
                at = below.end;
                match item {
                    Some(item) => self.subtree_or_file(directory, item, below),
                    None => self.waiting.push(directory.below(None, path, below, None)),
                }
                continue;
            }
            let stages = index.under(at..within.end, &path);
            let end = stages.start
                + index.entries[stages.clone()]
                    .iter()
                    .take_while(|entry| entry.path == path)
                    .count();
            at = end;
            let entry = &index.entries[stages.start];
            if entry.stage != 0 {
                continue;
            }
            let old = item.map(|item| item.version);
            let new = (!entry.intent_to_add).then_some((entry.mode, entry.id));
            if old != new {
                self.changes.push(HeadChange { path, old, new });
            }
        }
        Ok(())
    }

    fn subtree_or_file(&mut self, directory: &Directory<'a>, item: TreeItem, within: Range<usize>) {
        let path = [directory.path.as_slice(), &item.key].concat();
        if !item.directory {
            self.changes.push(HeadChange { path, old: Some(item.version), new: None });
            return;
        }
        let name = &item.key[..item.key.len() - 1];
        let cached = directory
            .cached
            .and_then(|cached| cached.children.iter().find(|child| child.name.as_slice() == name));
        self.waiting.push(directory.below(Some(item.version.1), path, within, cached));
    }
}

fn next_key(entries: &[Entry], prefix: usize) -> Option<&[u8]> {
    let rest = &entries.first()?.path[prefix..];
    Some(match rest.iter().position(|byte| *byte == SEPARATOR) {
        Some(length) => &rest[..=length],
        None => rest,
    })
}

fn tree_items(tree: Option<&Tree<'_>>) -> Vec<TreeItem> {
    tree.into_iter()
        .flat_map(|tree| tree.iter())
        .map(|entry| {
            let directory = entry.kind() == Some(ObjectType::Tree);
            let mut key = entry.name_bytes().to_vec();
            if directory {
                key.push(SEPARATOR);
            }
            TreeItem { key, directory, version: (entry.filemode() as u32, entry.id()) }
        })
        .collect()
}
