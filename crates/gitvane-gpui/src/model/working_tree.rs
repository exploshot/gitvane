use gpui::SharedString;
use shared_errors::Result;
use shared_types::{DiffTarget, RepositoryStatus, RepositoryUnavailableReason, WorkingTreeStatus};

use super::detail::FileEntry;
use super::diff::path_title;
use super::repository::{LoadGate, unavailable_reason};
use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkingGroup {
    Conflicted,
    Staged,
    Unstaged,
}

impl WorkingGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::Conflicted => copy::GROUP_CONFLICTED,
            Self::Staged => copy::GROUP_STAGED,
            Self::Unstaged => copy::GROUP_UNSTAGED,
        }
    }

    pub fn diff_target(self) -> DiffTarget {
        match self {
            Self::Staged => DiffTarget::IndexToHead,
            Self::Conflicted | Self::Unstaged => DiffTarget::WorkdirToIndex,
        }
    }

    pub fn action_label(self) -> Option<&'static str> {
        match self {
            Self::Conflicted => None,
            Self::Staged => Some(copy::ACTION_UNSTAGE),
            Self::Unstaged => Some(copy::ACTION_STAGE),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingRow {
    pub group: WorkingGroup,
    pub path: String,
    pub entry: FileEntry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkingItem {
    Header { group: WorkingGroup, count: usize },
    File(usize),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WorkingStatus {
    #[default]
    Loading,
    Ready,
    Unavailable(RepositoryUnavailableReason),
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkingEffect {
    Stale,
    Applied,
    Unavailable,
    Failed(String),
}

#[derive(Debug, Default)]
pub struct WorkingTreeModel {
    gate: LoadGate,
    status: WorkingStatus,
    rows: Vec<WorkingRow>,
    items: Vec<WorkingItem>,
    selected: Option<(WorkingGroup, String)>,
}

fn status_label(status: WorkingTreeStatus) -> Option<&'static str> {
    match status {
        WorkingTreeStatus::Unmodified | WorkingTreeStatus::Ignored => None,
        WorkingTreeStatus::Modified => Some(copy::STATUS_MODIFIED),
        WorkingTreeStatus::Added => Some(copy::STATUS_ADDED),
        WorkingTreeStatus::Deleted => Some(copy::STATUS_DELETED),
        WorkingTreeStatus::Renamed => Some(copy::STATUS_RENAMED),
        WorkingTreeStatus::Copied => Some(copy::STATUS_COPIED),
        WorkingTreeStatus::Untracked => Some(copy::STATUS_UNTRACKED),
        WorkingTreeStatus::Conflicted => Some(copy::STATUS_CONFLICTED),
    }
}

fn row(
    group: WorkingGroup,
    path: &str,
    orig_path: &Option<String>,
    status: &'static str,
) -> WorkingRow {
    WorkingRow {
        group,
        path: path.to_owned(),
        entry: FileEntry {
            title: SharedString::from(path_title(orig_path, &Some(path.to_owned()))),
            status,
        },
    }
}

fn rows_of(status: &RepositoryStatus) -> Vec<WorkingRow> {
    let mut rows = Vec::new();
    for entry in &status.entries {
        let conflicted = entry.index_status == WorkingTreeStatus::Conflicted
            || entry.worktree_status == WorkingTreeStatus::Conflicted;
        if conflicted {
            rows.push(row(
                WorkingGroup::Conflicted,
                &entry.path,
                &entry.orig_path,
                copy::STATUS_CONFLICTED,
            ));
            continue;
        }
        let staged = match entry.index_status {
            WorkingTreeStatus::Untracked => None,
            other => status_label(other),
        };
        if let Some(label) = staged {
            rows.push(row(WorkingGroup::Staged, &entry.path, &entry.orig_path, label));
        }
        if let Some(label) = status_label(entry.worktree_status) {
            rows.push(row(WorkingGroup::Unstaged, &entry.path, &None, label));
        }
    }
    rows.sort_by_key(|row| row.group as u8);
    rows
}

fn items_of(rows: &[WorkingRow]) -> Vec<WorkingItem> {
    let mut items = Vec::new();
    let mut current = None;
    for (index, row) in rows.iter().enumerate() {
        if current != Some(row.group) {
            current = Some(row.group);
            let count = rows.iter().filter(|other| other.group == row.group).count();
            items.push(WorkingItem::Header { group: row.group, count });
        }
        items.push(WorkingItem::File(index));
    }
    items
}

impl WorkingTreeModel {
    pub fn begin(&mut self) -> u64 {
        self.gate.begin()
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<RepositoryStatus>) -> WorkingEffect {
        if !self.gate.admits(generation) {
            return WorkingEffect::Stale;
        }
        match outcome {
            Ok(status) => {
                self.rows = rows_of(&status);
                self.items = items_of(&self.rows);
                self.status = WorkingStatus::Ready;
                WorkingEffect::Applied
            }
            Err(error) => match unavailable_reason(&error) {
                Some(reason) => {
                    self.clear();
                    self.status = WorkingStatus::Unavailable(reason);
                    WorkingEffect::Unavailable
                }
                None => {
                    self.clear();
                    self.status = WorkingStatus::Failed;
                    WorkingEffect::Failed(error.to_string())
                }
            },
        }
    }

    pub fn mark_unavailable(&mut self, reason: RepositoryUnavailableReason) {
        self.gate.begin();
        self.clear();
        self.status = WorkingStatus::Unavailable(reason);
    }

    fn clear(&mut self) {
        self.rows.clear();
        self.items.clear();
        self.selected = None;
    }

    pub fn status(&self) -> WorkingStatus {
        self.status
    }

    pub fn items(&self) -> &[WorkingItem] {
        &self.items
    }

    pub fn row(&self, index: usize) -> Option<&WorkingRow> {
        self.rows.get(index)
    }

    pub fn staged_count(&self) -> usize {
        self.rows.iter().filter(|row| row.group == WorkingGroup::Staged).count()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn select(&mut self, index: usize) -> Option<&WorkingRow> {
        let row = self.rows.get(index)?;
        self.selected = Some((row.group, row.path.clone()));
        Some(row)
    }

    pub fn is_selected(&self, index: usize) -> bool {
        self.rows
            .get(index)
            .zip(self.selected.as_ref())
            .is_some_and(|(row, (group, path))| row.group == *group && row.path == *path)
    }

    pub fn selected_group(&self) -> Option<WorkingGroup> {
        self.selected.as_ref().map(|(group, _)| *group)
    }
}
