use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use shared_types::endpoint::is_remote_endpoint;
use shared_types::{Worktree, WorktreeUnavailableReason};

use crate::copy;
use crate::model::{ChangeCounts, short_oid, worktree_unavailable_line};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeReadout {
    Counts(ChangeCounts),
    Unavailable(Option<WorktreeUnavailableReason>),
}

pub fn worktree_tooltip(path: &str, reason: Option<WorktreeUnavailableReason>) -> String {
    match reason {
        Some(reason) => copy::worktree_tooltip(path, worktree_unavailable_line(reason)),
        None => path.to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeDescription {
    pub name: String,
    pub branch: String,
    pub path: String,
}

pub fn describe_worktree(worktree: &Worktree) -> WorktreeDescription {
    let name = match Path::new(&worktree.path).file_name().and_then(OsStr::to_str) {
        Some(segment) => segment.to_owned(),
        None => worktree.path.clone(),
    };
    let branch = match (&worktree.branch_name, &worktree.head_oid) {
        (Some(branch), _) => branch.clone(),
        (None, Some(oid)) => short_oid(oid),
        (None, None) => copy::WORKTREE_DETACHED.to_owned(),
    };
    WorktreeDescription {
        name,
        branch,
        path: middle_ellipsis(&worktree.path, theme::WORKTREE_PATH_MAX_CHARS),
    }
}

pub fn middle_ellipsis(text: &str, max_chars: usize) -> String {
    let length = text.chars().count();
    let ellipsis = copy::REF_LABEL_ELLIPSIS.chars().count();
    if length <= max_chars || max_chars <= ellipsis {
        return text.to_owned();
    }
    let kept = max_chars - ellipsis;
    let tail = kept.div_ceil(2);
    let head: String = text.chars().take(kept - tail).collect();
    let end: String = text.chars().skip(length - tail).collect();
    format!("{head}{}{end}", copy::REF_LABEL_ELLIPSIS)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRowView {
    pub path: String,
    pub name: Option<String>,
    pub readout: WorktreeReadout,
    pub current: bool,
    pub head: Option<String>,
    pub branch: Option<String>,
}

impl WorktreeRowView {
    fn of(path: &str, readout: WorktreeReadout, current: bool, listed: Option<&Worktree>) -> Self {
        Self {
            path: path.to_owned(),
            name: if is_remote_endpoint(path) {
                None
            } else {
                Path::new(path).file_name().and_then(OsStr::to_str).map(str::to_owned)
            },
            readout,
            current,
            head: listed.and_then(|tree| tree.head_oid.clone()),
            branch: listed.and_then(|tree| tree.branch_name.clone()),
        }
    }
}

fn other_worktrees<'a>(
    repository: &'a Path,
    listing: &'a [Worktree],
) -> impl Iterator<Item = &'a Worktree> {
    listing.iter().filter(move |tree| Path::new(&tree.path) != repository)
}

fn is_listed_unavailable(tree: &Worktree) -> bool {
    !tree.prunable
        && tree
            .unavailable_reason
            .is_some_and(|reason| reason != WorktreeUnavailableReason::Missing)
}

pub fn worktree_status_targets(repository: &Path, listing: &[Worktree]) -> Vec<String> {
    other_worktrees(repository, listing)
        .filter(|tree| tree.unavailable_reason.is_none() && !tree.prunable)
        .map(|tree| tree.path.clone())
        .collect()
}

pub fn worktree_rows(
    repository: &Path,
    current: Option<ChangeCounts>,
    listing: &[Worktree],
    loaded: &BTreeMap<String, WorktreeReadout>,
) -> Vec<WorktreeRowView> {
    let others = other_worktrees(repository, listing).filter_map(|tree| {
        let readout = match loaded.get(&tree.path) {
            Some(readout) => *readout,
            None if is_listed_unavailable(tree) => {
                WorktreeReadout::Unavailable(tree.unavailable_reason)
            }
            None => return None,
        };
        Some(WorktreeRowView::of(&tree.path, readout, false, Some(tree)))
    });
    let listed = listing.iter().find(|tree| Path::new(&tree.path) == repository);
    let current = current.and_then(|counts| {
        repository
            .to_str()
            .map(|path| WorktreeRowView::of(path, WorktreeReadout::Counts(counts), true, listed))
    });
    current.into_iter().chain(others).collect()
}
