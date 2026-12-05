use std::collections::BTreeSet;
use std::path::Path;

use shared_types::{AgentWorktreeLease, Worktree};
use workspace_runtime::mutations::{MutationOperation, WorktreePlacement};

use super::management::{
    live_lease_for, registration_only, single_word, valid_name, worktree_remove_refusal,
};
use super::{
    ContextTarget, Listing, ManagementAction, ManagementPlan, ManagementRefusal, WorktreeReadout,
    WorktreeRowView, describe_worktree,
};
use crate::copy;
use crate::element_ids;
use crate::theme;

const WORKTREE_START_DEFAULT: &str = "HEAD";
const BRANCH_PATH_SEPARATOR: char = '/';
const BRANCH_PATH_REPLACEMENT: &str = "-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorktreeGroup {
    Current,
    Changes,
    Clean,
    Locked,
    Stale,
}

impl WorktreeGroup {
    pub const ALL: [Self; 5] =
        [Self::Current, Self::Changes, Self::Clean, Self::Locked, Self::Stale];

    pub fn label(self) -> &'static str {
        match self {
            Self::Current => copy::WORKTREE_GROUP_CURRENT,
            Self::Changes => copy::WORKTREE_GROUP_CHANGES,
            Self::Clean => copy::WORKTREE_GROUP_CLEAN,
            Self::Locked => copy::WORKTREE_GROUP_LOCKED,
            Self::Stale => copy::WORKTREE_GROUP_STALE,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Current => element_ids::SLUG_WORKTREE_CURRENT,
            Self::Changes => element_ids::SLUG_WORKTREE_CHANGES,
            Self::Clean => element_ids::SLUG_WORKTREE_CLEAN,
            Self::Locked => element_ids::SLUG_WORKTREE_LOCKED,
            Self::Stale => element_ids::SLUG_WORKTREE_STALE,
        }
    }

    pub fn color(self) -> u32 {
        let palette = theme::palette();
        match self {
            Self::Current => palette.accent,
            Self::Changes => palette.warning,
            Self::Clean => palette.success,
            Self::Locked => palette.text_muted,
            Self::Stale => palette.danger,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub index: usize,
    pub group: WorktreeGroup,
    pub name: String,
    pub path: String,
    pub branch: String,
    pub changes: Option<usize>,
    pub registration_only: bool,
    pub leased: bool,
    pub menu: bool,
    pub remove_refusal: Option<&'static str>,
}

impl WorktreeEntry {
    pub fn dirty(&self) -> bool {
        self.changes.is_some_and(|changes| changes > 0)
    }

    fn matches(&self, term: &str) -> bool {
        [&self.name, &self.path, &self.branch]
            .iter()
            .any(|value| value.to_lowercase().contains(term))
    }
}

pub fn worktree_entries(
    worktrees: &[Worktree],
    leases: Option<&Listing<Vec<AgentWorktreeLease>>>,
    leases_confirmed: bool,
    readouts: &[WorktreeRowView],
) -> Vec<WorktreeEntry> {
    let mut entries: Vec<WorktreeEntry> = worktrees
        .iter()
        .enumerate()
        .map(|(index, worktree)| {
            let changes = readouts.iter().find(|row| row.path == worktree.path).and_then(|row| {
                match row.readout {
                    WorktreeReadout::Counts(counts) => Some(counts.total()),
                    WorktreeReadout::Unavailable(_) => None,
                }
            });
            let description = describe_worktree(worktree);
            let lease = live_lease_for(leases, worktree);
            let group = if worktree.is_current {
                WorktreeGroup::Current
            } else if registration_only(worktree) {
                WorktreeGroup::Stale
            } else if worktree.locked {
                WorktreeGroup::Locked
            } else if changes.is_some_and(|changes| changes > 0) {
                WorktreeGroup::Changes
            } else {
                WorktreeGroup::Clean
            };
            WorktreeEntry {
                index,
                group,
                name: description.name,
                path: worktree.path.clone(),
                branch: description.branch,
                changes,
                registration_only: registration_only(worktree),
                leased: lease.is_some(),
                menu: ContextTarget::worktree(index, worktree).is_some(),
                remove_refusal: worktree_remove_refusal(worktree, lease, leases_confirmed),
            }
        })
        .collect();
    entries.sort_by_key(|entry| (entry.group, entry.index));
    entries
}

pub fn left_ellipsis(text: &str, max_chars: usize) -> String {
    let length = text.chars().count();
    let ellipsis = copy::REF_LABEL_ELLIPSIS.chars().count();
    if length <= max_chars || max_chars <= ellipsis {
        return text.to_owned();
    }
    let tail: String = text.chars().skip(length - (max_chars - ellipsis)).collect();
    format!("{}{tail}", copy::REF_LABEL_ELLIPSIS)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeListRow {
    Header(WorktreeGroup, usize),
    Entry(usize),
}

pub fn worktree_list_rows(visible: &[&WorktreeEntry]) -> Vec<WorktreeListRow> {
    WorktreeGroup::ALL
        .into_iter()
        .flat_map(|group| {
            let members: Vec<&&WorktreeEntry> =
                visible.iter().filter(|entry| entry.group == group).collect();
            let header = (!members.is_empty())
                .then_some(WorktreeListRow::Header(group, members.len()))
                .into_iter();
            header.chain(members.into_iter().map(|entry| WorktreeListRow::Entry(entry.index)))
        })
        .collect()
}

pub fn group_position(rows: &[WorktreeListRow], group: WorktreeGroup) -> Option<usize> {
    rows.iter().position(|row| matches!(row, WorktreeListRow::Header(found, _) if *found == group))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeCreateDraft {
    pub existing: bool,
    pub branch: String,
    pub from: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeModalAction {
    Query(String),
    Filter(Option<WorktreeGroup>),
    Jump(WorktreeGroup),
    ToggleSelect(usize),
    OpenCreate,
    CloseCreate,
    CreateExisting(bool),
    CreateBranch(String),
    CreateFrom(String),
    SubmitCreate,
    Reveal(usize),
    Manage(ManagementAction),
}

#[derive(Debug, Default)]
pub struct WorktreeModalModel {
    query: String,
    filter: Option<WorktreeGroup>,
    create: Option<WorktreeCreateDraft>,
    selected: BTreeSet<String>,
}

impl WorktreeModalModel {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    pub fn filter(&self) -> Option<WorktreeGroup> {
        self.filter
    }

    pub fn set_filter(&mut self, filter: Option<WorktreeGroup>) {
        self.filter = filter;
    }

    pub fn create(&self) -> Option<&WorktreeCreateDraft> {
        self.create.as_ref()
    }

    pub fn open_create(&mut self) {
        self.create = Some(WorktreeCreateDraft::default());
    }

    pub fn close_create(&mut self) {
        self.create = None;
    }

    pub fn edit_create(&mut self, edit: impl FnOnce(&mut WorktreeCreateDraft)) {
        if let Some(draft) = self.create.as_mut() {
            edit(draft);
        }
    }

    pub fn toggle_selected(&mut self, path: &str) {
        if !self.selected.remove(path) {
            self.selected.insert(path.to_owned());
        }
    }

    pub fn is_selected(&self, path: &str) -> bool {
        self.selected.contains(path)
    }

    pub fn selected_count(&self) -> usize {
        self.selected.len()
    }

    pub fn visible<'a>(&self, entries: &'a [WorktreeEntry]) -> Vec<&'a WorktreeEntry> {
        let term = self.query.trim().to_lowercase();
        entries
            .iter()
            .filter(|entry| self.filter.is_none_or(|group| entry.group == group))
            .filter(|entry| term.is_empty() || entry.matches(&term))
            .collect()
    }

    pub fn derived_path(&self, repository: &Path) -> Option<String> {
        let draft = self.create.as_ref()?;
        let name = draft.branch.trim().replace(BRANCH_PATH_SEPARATOR, BRANCH_PATH_REPLACEMENT);
        let parent = repository.parent()?;
        let folder = repository.file_name()?;
        let path = parent.join(format!("{}-{name}", folder.to_string_lossy()));
        path.to_str().map(str::to_owned)
    }

    pub fn create_plan(&self, repository: &Path) -> Result<ManagementPlan, ManagementRefusal> {
        let draft = self.create.as_ref().ok_or(ManagementRefusal::EmptyName)?;
        let branch = draft.branch.trim();
        if branch.is_empty() {
            return Err(ManagementRefusal::EmptyName);
        }
        let branch_name = single_word(branch).ok_or(ManagementRefusal::InvalidName)?.to_owned();
        let name = branch_name.replace(BRANCH_PATH_SEPARATOR, BRANCH_PATH_REPLACEMENT);
        valid_name(&name)?;
        let worktree_path = self.derived_path(repository).ok_or(ManagementRefusal::NoParent)?;
        let placement = WorktreePlacement::OutsideRepository;
        let operation = if draft.existing {
            MutationOperation::AddWorktree { name, worktree_path, branch_name, placement }
        } else {
            let from = draft.from.trim();
            MutationOperation::AddWorktreeFromStart {
                name,
                worktree_path,
                branch_name,
                start_point: if from.is_empty() { WORKTREE_START_DEFAULT } else { from }.to_owned(),
                force_branch: false,
                placement,
            }
        };
        Ok(ManagementPlan {
            operation,
            job: copy::JOB_ADDING_WORKTREE,
            failure: copy::WORKTREE_ADD_FAILED,
        })
    }
}
