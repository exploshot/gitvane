use std::collections::{BTreeMap, HashSet};

use gpui::SharedString;

use super::detail::FileEntry;

const PATH_SEPARATOR: &str = "/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailRow {
    File { index: usize, depth: usize, label: SharedString },
    Directory { path: String, label: SharedString, depth: usize, files: usize, collapsed: bool },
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

fn emit(
    node: &Node,
    prefix: &str,
    depth: usize,
    collapsed: &HashSet<String>,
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
        rows.push(DetailRow::Directory {
            path: path.clone(),
            label: SharedString::from(label),
            depth,
            files: current.count,
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            emit(current, &path, depth + 1, collapsed, rows);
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

pub fn tree_rows(
    files: &[FileEntry],
    paths: &[Option<String>],
    collapsed: &HashSet<String>,
) -> Vec<DetailRow> {
    let mut root = Node::default();
    for (index, (file, path)) in files.iter().zip(paths).enumerate() {
        match path {
            Some(path) => {
                let mut segments: Vec<&str> =
                    path.split(PATH_SEPARATOR).filter(|segment| !segment.is_empty()).collect();
                match segments.pop() {
                    Some(name) => insert(&mut root, &segments, name.to_owned(), index),
                    None => insert(&mut root, &[], file.title.to_string(), index),
                }
            }
            None => insert(&mut root, &[], file.title.to_string(), index),
        }
    }
    let mut rows = Vec::new();
    emit(&root, "", 0, collapsed, &mut rows);
    rows
}
