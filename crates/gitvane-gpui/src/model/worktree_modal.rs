use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use shared_types::{AgentWorktreeLease, CheckoutRequest, Worktree, WorktreeSettings};
use workspace_runtime::mutations::{MutationOperation, WorktreePlacement};

use super::management::{
    live_lease_for, registration_only, single_word, valid_name, worktree_remove_refusal,
};
use super::{
    ContextTarget, HighlightStep, Listing, ManagementAction, ManagementPlan, ManagementRefusal,
    WorktreeReadout, WorktreeRowView, describe_worktree,
};
use crate::copy;
use crate::theme;
use texts::Label;

const WORKTREE_START_DEFAULT: &str = "HEAD";
const CURRENT_CHANGE: &str = "@";
const PARENT_REPOSITORY: &str = "{repo}";
const PARENT_BRANCH: &str = "{branch}";
const BRANCH_PATH_SEPARATOR: char = '/';
const BRANCH_PATH_REPLACEMENT: &str = "-";

pub fn update_workspace_plan() -> ManagementPlan {
    ManagementPlan {
        operation: MutationOperation::Checkout {
            request: CheckoutRequest { target: CURRENT_CHANGE.to_owned() },
        },
        job: copy::COMMON_CHECKOUT,
        failure: copy::CHECKOUT_FAILED,
    }
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub enum WorktreeGroup {
        Current => (copy::COMMON_CURRENT.as_str(), "worktree-current"),
        Changes => (copy::WORKTREE_GROUP_CHANGES.as_str(), "worktree-changes"),
        Clean => (copy::COMMON_CLEAN.as_str(), "worktree-clean"),
        Locked => (copy::COMMON_LOCKED.as_str(), "worktree-locked"),
        Stale => (copy::WORKTREE_GROUP_STALE.as_str(), "worktree-stale"),
    }
    label: &'static str = 0;
    slug: &'static str = 1;
}

impl WorktreeGroup {
    pub const ALL: [Self; 5] =
        [Self::Current, Self::Changes, Self::Clean, Self::Locked, Self::Stale];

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
    pub remove_refusal: Option<::texts::Text>,
    pub overlap_hint: Option<String>,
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
    overlaps: &BTreeMap<String, String>,
    bisecting: &std::collections::HashSet<String>,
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
                remove_refusal: worktree_remove_refusal(
                    worktree,
                    lease,
                    leases_confirmed,
                    bisecting.contains(worktree.path.as_str()),
                ),
                overlap_hint: overlaps.get(&worktree.path).cloned(),
            }
        })
        .collect();
    entries.sort_by_key(|entry| (entry.group, entry.index));
    entries
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeListRow {
    Header(WorktreeGroup, usize),
    Entry(usize),
}

pub fn worktree_list_rows(visible: &[&WorktreeEntry], grouped: bool) -> Vec<WorktreeListRow> {
    if !grouped {
        return visible.iter().map(|entry| WorktreeListRow::Entry(entry.index)).collect();
    }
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeCreateDraft {
    pub existing: bool,
    pub branch: String,
    pub from: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeCreateNotice {
    pub line: String,
    pub open: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeModalAction {
    Query(String),
    Filter(Option<WorktreeGroup>),
    OpenCreate,
    CloseCreate,
    DismissCreate,
    CreateExisting(bool),
    CreateBranch(String),
    BranchMenu(bool),
    CreateFrom(String),
    SubmitCreate,
    OpenSelected,
    Reveal(usize),
    Manage(ManagementAction),
}

#[derive(Debug, Default)]
pub struct WorktreeModalModel {
    query: String,
    filter: Option<WorktreeGroup>,
    create: Option<WorktreeCreateDraft>,
    dismissed: Option<WorktreeCreateDraft>,
    refusal: Option<Label>,
    adding: bool,
    pub branch_menu: bool,
    selected: Option<String>,
    defaults: WorktreeSettings,
}

impl WorktreeModalModel {
    pub fn set_defaults(&mut self, defaults: WorktreeSettings) {
        self.defaults = defaults;
    }

    fn target_branch(&self, draft: &WorktreeCreateDraft) -> String {
        match draft.existing {
            true => draft.branch.trim().to_owned(),
            false => format!("{}{}", self.defaults.branch_prefix, draft.branch.trim()),
        }
    }

    pub fn reset(&mut self) {
        let dismissed = self.create.take().or(self.dismissed.take());
        *self = Self { dismissed, ..Self::default() };
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.selected = None;
    }

    pub fn is_selected(&self, entry: &WorktreeEntry) -> bool {
        self.selected.as_ref() == Some(&entry.path)
    }

    pub fn step(
        &mut self,
        step: HighlightStep,
        rows: &[WorktreeListRow],
        entries: &[WorktreeEntry],
    ) -> Option<usize> {
        let listed: Vec<(usize, &WorktreeEntry)> = rows
            .iter()
            .enumerate()
            .filter_map(|(position, row)| match row {
                WorktreeListRow::Entry(index) => entries
                    .iter()
                    .find(|entry| entry.index == *index)
                    .map(|entry| (position, entry)),
                WorktreeListRow::Header(..) => None,
            })
            .collect();
        let last = listed.len().checked_sub(1)?;
        let current = listed.iter().position(|(_, entry)| self.is_selected(entry));
        let next = match (step, current) {
            (HighlightStep::First, _) | (HighlightStep::Next, None) => 0,
            (HighlightStep::Last, _) | (HighlightStep::Previous, None) => last,
            (HighlightStep::Next, Some(at)) => last.min(at + 1),
            (HighlightStep::Previous, Some(at)) => at.saturating_sub(1),
        };
        let (position, entry) = *listed.get(next)?;
        self.selected = Some(entry.path.clone());
        Some(position)
    }

    pub fn filter(&self) -> Option<WorktreeGroup> {
        self.filter
    }

    pub fn set_filter(&mut self, filter: Option<WorktreeGroup>) {
        self.filter = filter;
        self.selected = None;
    }

    pub fn create(&self) -> Option<&WorktreeCreateDraft> {
        self.create.as_ref()
    }

    pub fn open_create(&mut self) {
        self.create = self.dismissed.take().or(Some(WorktreeCreateDraft::default()));
    }

    pub fn close_create(&mut self) {
        self.create = None;
        self.branch_menu = false;
        self.refusal = None;
    }

    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    pub fn adding(&self) -> bool {
        self.adding
    }

    pub fn branch_holder(&self, worktrees: Option<&[Worktree]>) -> Option<WorktreeCreateNotice> {
        let branch = self.target_branch(self.create.as_ref()?);
        let (index, worktree) = worktrees
            .into_iter()
            .flatten()
            .enumerate()
            .find(|(_, worktree)| worktree.branch_name.as_deref() == Some(branch.as_str()))?;
        let stale = registration_only(worktree);
        let line = if stale {
            copy::worktree_branch_held_by_missing(&worktree.path)
        } else if worktree.is_current {
            copy::WORKTREE_BRANCH_HELD_HERE.to_owned()
        } else {
            copy::blocker_checked_out_elsewhere(&worktree.path)
        };
        let open = (!stale && !worktree.is_current).then_some(index);
        Some(WorktreeCreateNotice { line, open })
    }

    pub fn begin_add(&mut self) {
        self.adding = true;
    }

    pub fn finish_add(&mut self, refusal: Option<Label>) {
        if !std::mem::take(&mut self.adding) {
            return;
        }
        if refusal.is_some() {
            self.refusal = refusal;
        } else {
            self.close_create();
            self.dismissed = None;
        }
    }

    pub fn dismiss_create(&mut self) {
        self.dismissed = self.create.take();
    }

    pub fn edit_create(&mut self, edit: impl FnOnce(&mut WorktreeCreateDraft)) {
        if let Some(draft) = self.create.as_mut() {
            edit(draft);
            self.refusal = None;
        }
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
        let name =
            self.target_branch(draft).replace(BRANCH_PATH_SEPARATOR, BRANCH_PATH_REPLACEMENT);
        let folder = repository.file_name()?.to_string_lossy();
        let template = &self.defaults.default_parent_template;
        let filled = PathBuf::from(
            template.replace(PARENT_REPOSITORY, &folder).replace(PARENT_BRANCH, &name),
        );
        let path = if template.is_empty() {
            repository.parent()?.join(format!("{folder}-{name}"))
        } else if template.contains(PARENT_BRANCH) {
            filled
        } else {
            filled.join(format!("{folder}-{name}"))
        };
        path.to_str().map(str::to_owned)
    }

    pub fn create_plan(&self, repository: &Path) -> Result<ManagementPlan, ManagementRefusal> {
        let draft = self.create.as_ref().ok_or(ManagementRefusal::EmptyName)?;
        let branch = draft.branch.trim();
        if branch.is_empty() {
            return Err(ManagementRefusal::EmptyName);
        }
        let target = self.target_branch(draft);
        let branch_name = single_word(&target).ok_or(ManagementRefusal::InvalidName)?.to_owned();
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
            job: copy::COMMON_ADDING_WORKTREE,
            failure: copy::WORKTREE_ADD_FAILED,
        })
    }
}
