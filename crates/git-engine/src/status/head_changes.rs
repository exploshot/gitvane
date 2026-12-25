use std::ops::Range;

use git2::{ObjectType, Oid, Repository, Tree};
use shared_errors::Error;

use super::STATUS_INDEX_OPERATION;
use super::index_file::{CachedTree, Entry, IndexFile};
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
    checkpoint: &'a dyn Fn() -> Result<(), Error>,
    changes: Vec<HeadChange>,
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
    let mut comparison = Comparison { repo, index, checkpoint, changes: Vec::new() };
    let tree = head_tree(repo)?;
    comparison.directory(tree.as_ref(), &[], 0..index.entries.len(), index.cached_tree.as_ref())?;
    Ok(comparison.changes)
}

impl Comparison<'_> {
    fn directory(
        &mut self,
        tree: Option<&Tree<'_>>,
        prefix: &[u8],
        within: Range<usize>,
        cached: Option<&CachedTree>,
    ) -> Result<(), Error> {
        (self.checkpoint)()?;
        if let (Some(tree), Some((length, id))) = (tree, cached.and_then(|cached| cached.valid))
            && id == tree.id()
            && length == within.len()
        {
            return Ok(());
        }
        let index = self.index;
        let mut items = tree_items(tree).into_iter().peekable();
        let mut at = within.start;
        while at < within.end || items.peek().is_some() {
            let next = next_key(&index.entries[at..within.end], prefix.len());
            let removed = |item: &TreeItem| next.is_none_or(|key| item.key.as_slice() < key);
            if let Some(item) = items.next_if(removed) {
                self.subtree_or_file(prefix, item, at..at, cached)?;
                continue;
            }
            let Some(key) = next else {
                break;
            };
            let path = [prefix, key].concat();
            let item = items.next_if(|item| item.key == key);
            if key.last() == Some(&SEPARATOR) {
                let below = index.under(at..within.end, &path);
                at = below.end;
                let item = match item {
                    Some(item) => item,
                    None => {
                        self.directory(None, &path, below, None)?;
                        continue;
                    }
                };
                self.subtree_or_file(prefix, item, below, cached)?;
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

    fn subtree_or_file(
        &mut self,
        prefix: &[u8],
        item: TreeItem,
        within: Range<usize>,
        cached: Option<&CachedTree>,
    ) -> Result<(), Error> {
        let path = [prefix, &item.key].concat();
        if !item.directory {
            self.changes.push(HeadChange { path, old: Some(item.version), new: None });
            return Ok(());
        }
        let name = &item.key[..item.key.len() - 1];
        let below = cached
            .and_then(|cached| cached.children.iter().find(|child| child.name.as_slice() == name));
        let tree = self
            .repo
            .find_tree(item.version.1)
            .map_err(|error| git_err(STATUS_INDEX_OPERATION, error))?;
        self.directory(Some(&tree), &path, within, below)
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
