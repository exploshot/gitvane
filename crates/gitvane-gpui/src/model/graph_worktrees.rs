use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use shared_types::Worktree;

use crate::model::ChangeCounts;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRowView {
    pub path: String,
    pub name: Option<String>,
    pub counts: ChangeCounts,
    pub current: bool,
}

impl WorktreeRowView {
    fn of(path: &str, counts: ChangeCounts, current: bool) -> Self {
        Self {
            path: path.to_owned(),
            name: Path::new(path).file_name().and_then(OsStr::to_str).map(str::to_owned),
            counts,
            current,
        }
    }
}

pub fn worktree_rows(
    repository: &Path,
    current: Option<ChangeCounts>,
    listing: &[Worktree],
    loaded: &BTreeMap<String, ChangeCounts>,
) -> Vec<WorktreeRowView> {
    let others =
        listing.iter().filter(|tree| Path::new(&tree.path) != repository).filter_map(|tree| {
            loaded.get(&tree.path).map(|counts| WorktreeRowView::of(&tree.path, *counts, false))
        });
    let current = current
        .and_then(|counts| repository.to_str().map(|path| WorktreeRowView::of(path, counts, true)));
    current.into_iter().chain(others).collect()
}
