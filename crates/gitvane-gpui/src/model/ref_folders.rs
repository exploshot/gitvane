use std::collections::HashSet;

use super::repository::{RefGroup, RefRowView, RefSectionKind};

const FOLDED_SECTIONS: [RefSectionKind; 3] =
    [RefSectionKind::Branches, RefSectionKind::Remotes, RefSectionKind::Tags];
const FOLDER_SEPARATOR: char = '/';
pub(super) const SCOPE_SEPARATOR: &str = "\u{1f}";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefFolder {
    pub key: String,
    pub name: String,
    pub depth: usize,
    pub expanded: bool,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefEntry {
    Folder(RefFolder),
    Leaf { row: RefRowView, depth: usize },
}

pub fn folder_scope(section: &str, heading: Option<&str>) -> String {
    match heading {
        Some(heading) => format!("{section}{SCOPE_SEPARATOR}{heading}"),
        None => section.to_owned(),
    }
}

pub fn names_folder(id: &str) -> bool {
    id.contains(SCOPE_SEPARATOR)
}

pub fn group_entries(
    kind: RefSectionKind,
    group: &RefGroup,
    collapsed: &HashSet<String>,
) -> Vec<RefEntry> {
    if FOLDED_SECTIONS.contains(&kind) {
        let scope = folder_scope(kind.title(), group.heading.as_deref());
        fold_rows(&scope, &group.rows, collapsed)
    } else {
        group.rows.iter().map(|row| RefEntry::Leaf { row: row.clone(), depth: 0 }).collect()
    }
}

pub fn fold_rows(scope: &str, rows: &[RefRowView], collapsed: &HashSet<String>) -> Vec<RefEntry> {
    let items: Vec<PendingRow> = rows.iter().map(|row| (row.label.as_str(), row)).collect();
    let mut entries = Vec::new();
    fold_level(scope, "", 0, &items, collapsed, &mut entries);
    entries
}

type PendingRow<'a> = (&'a str, &'a RefRowView);
type PendingFolder<'a> = (&'a str, Vec<PendingRow<'a>>);

fn fold_level(
    scope: &str,
    prefix: &str,
    depth: usize,
    items: &[PendingRow],
    collapsed: &HashSet<String>,
    entries: &mut Vec<RefEntry>,
) {
    let mut folders: Vec<PendingFolder> = Vec::new();
    let mut leaves = Vec::new();
    for &(rest, row) in items {
        match rest.split_once(FOLDER_SEPARATOR) {
            Some((head, tail)) if !head.is_empty() && !tail.is_empty() => {
                match folders.iter_mut().find(|(name, _)| *name == head) {
                    Some((_, members)) => members.push((tail, row)),
                    None => folders.push((head, vec![(tail, row)])),
                }
            }
            _ => leaves.push((rest, row)),
        }
    }
    for (name, members) in folders {
        let path = format!("{prefix}{name}{FOLDER_SEPARATOR}");
        let key = format!("{scope}{SCOPE_SEPARATOR}{path}");
        let expanded = !collapsed.contains(&key);
        entries.push(RefEntry::Folder(RefFolder {
            key,
            name: name.to_owned(),
            depth,
            expanded,
            count: members.len(),
        }));
        if expanded {
            fold_level(scope, &path, depth + 1, &members, collapsed, entries);
        }
    }
    entries.extend(leaves.into_iter().map(|(rest, row)| RefEntry::Leaf {
        row: RefRowView { label: rest.to_owned(), ..row.clone() },
        depth,
    }));
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSubtree {
    pub prefix: String,
    pub folders: Vec<String>,
    pub rows: Vec<RefRowView>,
}

pub fn folder_subtree(scope: &str, rows: &[RefRowView], key: &str) -> Option<FolderSubtree> {
    let entries = fold_rows(scope, rows, &HashSet::new());
    let start = entries
        .iter()
        .position(|entry| matches!(entry, RefEntry::Folder(folder) if folder.key == key))?;
    let RefEntry::Folder(root) = &entries[start] else { return None };
    let mut subtree = FolderSubtree {
        prefix: key.rsplit(SCOPE_SEPARATOR).next()?.to_owned(),
        folders: Vec::new(),
        rows: Vec::new(),
    };
    for entry in &entries[start..] {
        match entry {
            RefEntry::Folder(folder) if folder.depth > root.depth || folder.key == root.key => {
                subtree.folders.push(folder.key.clone());
            }
            RefEntry::Leaf { row, depth } if *depth > root.depth => subtree.rows.push(row.clone()),
            _ => break,
        }
    }
    Some(subtree)
}
