use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use shared_types::{RepositoryUnavailableReason, Worktree, WorktreeUnavailableReason};

use crate::copy;
use crate::model::ChangeCounts;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeReadout {
    Counts(ChangeCounts),
    Unavailable(Option<WorktreeUnavailableReason>),
}

pub const WORKTREE_UNAVAILABLE_REASONS: [WorktreeUnavailableReason; 3] = [
    WorktreeUnavailableReason::PermissionDenied,
    WorktreeUnavailableReason::Missing,
    WorktreeUnavailableReason::InvalidRepository,
];

pub fn worktree_reason(reason: RepositoryUnavailableReason) -> WorktreeUnavailableReason {
    match reason {
        RepositoryUnavailableReason::PermissionDenied => {
            WorktreeUnavailableReason::PermissionDenied
        }
        RepositoryUnavailableReason::Missing => WorktreeUnavailableReason::Missing,
        RepositoryUnavailableReason::InvalidRepository => {
            WorktreeUnavailableReason::InvalidRepository
        }
    }
}

pub fn worktree_unavailable_label(reason: Option<WorktreeUnavailableReason>) -> &'static str {
    match reason {
        Some(WorktreeUnavailableReason::PermissionDenied) => copy::GRAPH_WIP_DENIED,
        Some(WorktreeUnavailableReason::Missing) => copy::GRAPH_WIP_MISSING,
        Some(WorktreeUnavailableReason::InvalidRepository) => copy::GRAPH_WIP_INVALID,
        None => copy::GRAPH_WIP_UNAVAILABLE,
    }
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
            name: Path::new(path).file_name().and_then(OsStr::to_str).map(str::to_owned),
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
