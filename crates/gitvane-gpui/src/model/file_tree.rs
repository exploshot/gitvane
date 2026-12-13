use std::collections::{BTreeMap, HashSet};

use gpui::SharedString;
use shared_errors::{Error, Result};

use crate::copy;

pub(super) const PATH_SEPARATOR: &str = "/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryRow {
    pub path: String,
    pub label: SharedString,
    pub depth: usize,
    pub files: usize,
    pub reviewed: usize,
    pub collapsed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailRow {
    File { index: usize, depth: usize, label: SharedString },
    Directory(DirectoryRow),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreePath {
    full: String,
    directories: Vec<String>,
    name: String,
}

impl TreePath {
    pub fn parse(path: &str) -> Result<Self> {
        let mut segments: Vec<String> = path
            .split(PATH_SEPARATOR)
            .filter(|segment| !segment.is_empty())
            .map(str::to_owned)
            .collect();
        let name = segments
            .pop()
            .ok_or_else(|| Error::Validation { reason: copy::DETAIL_PATH_MISSING.to_owned() })?;
        Ok(Self { full: path.to_owned(), directories: segments, name })
    }

    pub fn as_str(&self) -> &str {
        &self.full
    }
}

#[derive(Default)]
struct Node {
    directories: BTreeMap<String, Node>,
    files: Vec<(String, usize)>,
    count: usize,
}

fn insert(node: &mut Node, segments: &[&str], name: String, index: usize) {
    node.count += 1;
    match segments.split_first() {
        None => node.files.push((name, index)),
        Some((head, rest)) => {
            insert(node.directories.entry((*head).to_owned()).or_default(), rest, name, index)
        }
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() { name.to_owned() } else { format!("{prefix}{PATH_SEPARATOR}{name}") }
}

fn sole_directory(node: &Node) -> Option<(&String, &Node)> {
    if node.files.is_empty() && node.directories.len() == 1 {
        node.directories.iter().next()
    } else {
        None
    }
}

fn reviewed_count(node: &Node, is_reviewed: &impl Fn(usize) -> bool) -> usize {
    node.files.iter().filter(|(_, index)| is_reviewed(*index)).count()
        + node.directories.values().map(|child| reviewed_count(child, is_reviewed)).sum::<usize>()
}

fn emit(
    node: &Node,
    prefix: &str,
    depth: usize,
    collapsed: &HashSet<String>,
    is_reviewed: &impl Fn(usize) -> bool,
    rows: &mut Vec<DetailRow>,
) {
    for (name, child) in &node.directories {
        let mut label = name.clone();
        let mut path = join(prefix, name);
        let mut current = child;
        while let Some((next_name, next)) = sole_directory(current) {
            label = join(&label, next_name);
            path = join(&path, next_name);
            current = next;
        }
        let is_collapsed = collapsed.contains(&path);
        rows.push(DetailRow::Directory(DirectoryRow {
            path: path.clone(),
            label: SharedString::from(label),
            depth,
            files: current.count,
            reviewed: reviewed_count(current, is_reviewed),
            collapsed: is_collapsed,
        }));
        if !is_collapsed {
            emit(current, &path, depth + 1, collapsed, is_reviewed, rows);
        }
    }
    let mut files: Vec<&(String, usize)> = node.files.iter().collect();
    files.sort_by(|left, right| left.0.cmp(&right.0));
    rows.extend(files.into_iter().map(|(name, index)| DetailRow::File {
        index: *index,
        depth,
        label: SharedString::from(name.clone()),
    }));
}

#[derive(Default)]
pub struct FileTree {
    root: Node,
}

impl FileTree {
    pub fn extend(&mut self, paths: &[TreePath], first_index: usize) {
        for (offset, path) in paths.iter().enumerate() {
            let segments: Vec<&str> = path.directories.iter().map(String::as_str).collect();
            insert(&mut self.root, &segments, path.name.clone(), first_index + offset);
        }
    }

    pub fn rows(
        &self,
        collapsed: &HashSet<String>,
        is_reviewed: impl Fn(usize) -> bool,
    ) -> Vec<DetailRow> {
        let mut rows = Vec::new();
        emit(&self.root, "", 0, collapsed, &is_reviewed, &mut rows);
        rows
    }
}

pub fn tree_rows(paths: &[TreePath], collapsed: &HashSet<String>) -> Vec<DetailRow> {
    let mut tree = FileTree::default();
    tree.extend(paths, 0);
    tree.rows(collapsed, |_| false)
}
