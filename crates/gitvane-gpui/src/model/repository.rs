use super::ManagementTab;
use crate::element_ids::{
    OPERATION_ABORT_SLUG, OPERATION_CONFLICTS_SLUG, OPERATION_CONTINUE_SLUG, OPERATION_FORGET_SLUG,
    OPERATION_SKIP_SLUG,
};
use crate::symbols;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use engine_git::AGENT_WORKTREE_DIRECTORY;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use engine_git::OpenSequence;
use shared_errors::{Error, Result};
use shared_types::automatic_fetch::AutomaticFetchStatus;
use shared_types::{
    BranchRef, RefKind, RemoteEntry, RepositoryUnavailableReason, StashEntry, SubmoduleEntry,
    SubmoduleListing, SubmoduleMetadata, SubtreeListing, Worktree, compare_names,
};

use super::agent_runs::SHORT_RUN_ID_CHARS;
use super::context_menu::{FolderDeletion, Inspection, remote_delete_request};
use super::ref_folders::{folder_scope, folder_subtree};
use super::repository_pull_requests::OpenCount;
use crate::copy::{self, BranchLink};
use crate::jobs::{is_endpoint_unsupported, is_scheduler_shutdown, is_superseded};
use crate::model::times::relative_short;
use crate::model::{
    BranchContext, BranchWorktree, CommandsModel, ContextTarget, HistoryPurgeModel,
    ManagementAction, ManagementModel, OperationAction, OperationsModel, RefView, SavedRow,
    TooltipCard, ViewChipView, WorktreeReadout, describe_worktree, worktree_tooltip,
};

const BRANCH_ID_PREFIX: &str = "branch:";
const REMOTE_ID_PREFIX: &str = "remote:";
const REMOTE_REF_PREFIX: &str = "refs/remotes/";
const REMOTE_NAME_ID_PREFIX: &str = "remote-name:";
const TAG_ID_PREFIX: &str = "tag:";
pub use shared_types::TAG_REF_PREFIX;
const STASH_ID_PREFIX: &str = "stash:";
const WORKTREE_ID_PREFIX: &str = "worktree:";
const AGENT_CHECKOUT_LEAF: &str = "checkout";
const SUBMODULE_ID_PREFIX: &str = "submodule:";
const SUBTREE_ID_PREFIX: &str = "subtree:";
const SAVED_VIEW_ID_PREFIX: &str = "saved-pr-view:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchDrag {
    pub id: String,
}

#[derive(Debug, Clone)]
pub enum DropPlan {
    Integrate { source: String, target: String },
    Menu(Box<ContextTarget>),
}

pub fn local_branch_row_id(full_name: &str) -> String {
    format!("{BRANCH_ID_PREFIX}{full_name}")
}

pub fn remote_name_row_id(name: &str) -> String {
    format!("{REMOTE_NAME_ID_PREFIX}{name}")
}

pub fn names_remote(id: &str) -> bool {
    id.starts_with(REMOTE_NAME_ID_PREFIX)
}

pub fn remote_branch_row_id(full_name: &str) -> String {
    format!("{REMOTE_ID_PREFIX}{full_name}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefRowKind {
    LocalBranch,
    RemoteBranch,
    Tag,
    Stash,
    Worktree,
    Submodule,
    Subtree,
    SavedPullRequestView,
    HostNote,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefRowView {
    pub id: String,
    pub kind: RefRowKind,
    pub color: Option<usize>,
    pub label: String,
    pub current: bool,
    pub ahead: u32,
    pub behind: u32,
    pub readout: Option<WorktreeReadout>,
    pub tooltip: Option<TooltipCard>,
    pub meta: Option<String>,
    pub overlap_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefGroup {
    pub heading: Option<String>,
    pub rows: Vec<RefRowView>,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum RefSectionKind {
        RemoteHost => (copy::COMMON_REMOTE_HOST.as_str(), "section-remote-host"),
        Branches => (copy::COMMON_LOCAL.as_str(), "section-branches"),
        Remotes => (copy::COMMON_REMOTES.as_str(), "section-remotes"),
        Tags => (copy::SECTION_TAGS.as_str(), "section-tags"),
        Stashes => (copy::COMMON_STASHES.as_str(), "section-stashes"),
        Worktrees => (copy::COMMON_WORKTREES.as_str(), "section-worktrees"),
        Submodules => (copy::COMMON_SUBMODULES.as_str(), "section-submodules"),
        Subtrees => (copy::COMMON_SUBTREES.as_str(), "section-subtrees"),
        PullRequests => (copy::COMMON_PULL_REQUESTS.as_str(), "section-pull-requests"),
    }
    title: &'static str = 0;
    slug: &'static str = 1;
}

pub type SectionStates = HashMap<RefSectionKind, bool>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefSection {
    pub kind: RefSectionKind,
    pub groups: Vec<RefGroup>,
    pub unavailable: bool,
    pub loading: bool,
    pub count: Option<String>,
}

impl RefSection {
    pub fn row_count(&self) -> usize {
        self.groups.iter().map(|group| group.rows.len()).sum()
    }

    pub fn count_label(&self) -> Option<String> {
        if self.unavailable {
            Some(symbols::SECTION_COUNT_UNAVAILABLE.to_owned())
        } else if self.loading {
            Some(symbols::SECTION_COUNT_LOADING.to_owned())
        } else {
            match &self.count {
                Some(count) => Some(count.clone()).filter(|count| !count.is_empty()),
                None => Some(self.row_count().to_string()),
            }
        }
    }

    pub fn expanded(&self, chosen: &SectionStates) -> bool {
        match chosen.get(&self.kind) {
            Some(expanded) => *expanded,
            None => self.row_count() > 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StickySection {
    pub index: usize,
    pub offset_px: f32,
}

pub fn sticky_section(tops: &[f32], viewport_top: f32, header_px: f32) -> Option<StickySection> {
    let index = tops.iter().rposition(|top| *top < viewport_top)?;
    let offset_px = match tops.get(index + 1) {
        Some(next) => (next - viewport_top - header_px).min(0.0),
        None => 0.0,
    };
    Some(StickySection { index, offset_px })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadChip {
    pub color: usize,
    pub id: String,
    pub name: String,
    pub tracking: Option<(u32, u32)>,
    pub changes: Option<usize>,
    pub unborn: bool,
}

impl HeadChip {
    pub fn of(data: &RepositoryData, unborn: Option<&str>, changes: Option<usize>) -> Option<Self> {
        let Some(head) = data.head_branch() else {
            return unborn.map(|name| Self {
                color: data.branch_color(name),
                id: BRANCH_ID_PREFIX.to_owned(),
                name: name.to_owned(),
                tracking: None,
                changes,
                unborn: true,
            });
        };
        Some(Self {
            color: data.branch_color(&head.full_name),
            id: format!("{BRANCH_ID_PREFIX}{}", head.full_name),
            name: head.name.clone(),
            tracking: head
                .upstream
                .as_ref()
                .filter(|_| !data.uncounted.contains(&head.full_name))
                .map(|_| (head.ahead, head.behind)),
            changes,
            unborn: false,
        })
    }

    pub fn label(&self) -> String {
        if self.unborn { copy::unborn_branch_label(&self.name) } else { self.name.clone() }
    }

    pub fn status(&self) -> String {
        match self.changes {
            None | Some(0) if self.unborn => copy::COMMON_NO_COMMITS_YET.to_owned(),
            None => symbols::SIDEBAR_COUNT_UNKNOWN.to_owned(),
            Some(0) => copy::COMMON_CLEAN.to_owned(),
            Some(count) => copy::change_count(count),
        }
    }
}

pub const STOPPED_ACTIONS: [(&str, ::texts::Text, OperationAction); 5] = [
    (OPERATION_FORGET_SLUG, copy::OPS_FORGET, OperationAction::Forget),
    (OPERATION_CONFLICTS_SLUG, copy::COMMON_CONFLICTS, OperationAction::Conflicts),
    (OPERATION_CONTINUE_SLUG, copy::COMMON_CONTINUE, OperationAction::Continue),
    (OPERATION_SKIP_SLUG, copy::COMMON_SKIP, OperationAction::Skip),
    (OPERATION_ABORT_SLUG, copy::COMMON_ABORT, OperationAction::Abort),
];

pub type OfferedOperations = [bool; STOPPED_ACTIONS.len()];

pub fn is_offered(offered: OfferedOperations, wanted: OperationAction) -> bool {
    STOPPED_ACTIONS.iter().zip(offered).any(|((_, _, action), on)| on && *action == wanted)
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum OperationKind {
        Merge => (false, copy::OPERATION_MERGE.as_str()),
        Rebase => (true, copy::OPERATION_REBASE.as_str()),
        CherryPick => (true, copy::OPERATION_CHERRY_PICK.as_str()),
        Revert => (false, copy::OPERATION_REVERT.as_str()),
    }
    supports_skip: bool = 0;
    job_label: &'static str = 1;
}

impl OperationKind {
    pub fn from_flags(
        rebasing: bool,
        cherry_picking: bool,
        reverting: bool,
        merging: bool,
    ) -> Option<Self> {
        if rebasing {
            Some(Self::Rebase)
        } else if cherry_picking {
            Some(Self::CherryPick)
        } else if reverting {
            Some(Self::Revert)
        } else if merging {
            Some(Self::Merge)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub enum Listing<T> {
    Pending,
    Listed(T),
    Unavailable(Error),
}

impl<T> Listing<T> {
    pub fn from_read(read: Result<T>) -> Self {
        match read {
            Ok(listed) => Self::Listed(listed),
            Err(error) => Self::Unavailable(error),
        }
    }

    pub fn map<U>(self, with: impl FnOnce(T) -> U) -> Listing<U> {
        match self {
            Self::Pending => Listing::Pending,
            Self::Listed(listed) => Listing::Listed(with(listed)),
            Self::Unavailable(error) => Listing::Unavailable(error),
        }
    }

    pub fn listed(&self) -> Option<&T> {
        match self {
            Self::Listed(listed) => Some(listed),
            Self::Pending | Self::Unavailable(_) => None,
        }
    }

    pub fn failure(&self) -> Option<&Error> {
        match self {
            Self::Pending | Self::Listed(_) => None,
            Self::Unavailable(error) => Some(error),
        }
    }

    pub fn superseded(&self) -> bool {
        self.failure().is_some_and(is_superseded)
    }
}

#[derive(Debug, Clone)]
pub struct RepositoryData {
    pub trunk: Listing<String>,
    pub common_directory: Option<PathBuf>,
    pub branches: Vec<BranchRef>,
    pub tags: Listing<Vec<String>>,
    pub remotes: Vec<RemoteEntry>,
    pub fetch_status: Listing<AutomaticFetchStatus>,
    pub stashes: Vec<StashEntry>,
    pub worktrees: Listing<Vec<Worktree>>,
    pub submodules: Listing<SubmoduleListing>,
    pub subtrees: Listing<SubtreeListing>,
    pub uncounted: HashSet<String>,
    pub merging: bool,
    pub rebasing: bool,
    pub cherry_picking: bool,
    pub reverting: bool,
    pub open_sequence: Option<OpenSequence>,
    pub waiting_step: Listing<Option<shared_types::RebaseStepMessage>>,
    pub bisect_states: Vec<shared_types::bisect::BisectState>,
}

impl RepositoryData {
    pub fn of_lore(remotes: Vec<RemoteEntry>) -> Self {
        Self {
            trunk: Listing::Pending,
            common_directory: None,
            branches: Vec::new(),
            tags: Listing::Listed(Vec::new()),
            remotes,
            fetch_status: Listing::Pending,
            stashes: Vec::new(),
            worktrees: Listing::Listed(Vec::new()),
            submodules: Listing::Listed(SubmoduleListing::default()),
            subtrees: Listing::Listed(SubtreeListing {
                entries: Vec::new(),
                complete: true,
                malformed_count: 0,
            }),
            uncounted: HashSet::new(),
            merging: false,
            rebasing: false,
            cherry_picking: false,
            reverting: false,
            open_sequence: None,
            waiting_step: Listing::Listed(None),
            bisect_states: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DivergenceKey<T> {
    branch: T,
    branch_target: T,
    upstream: T,
    upstream_target: T,
}

impl DivergenceKey<&str> {
    fn to_owned_key(&self) -> DivergenceKey<String> {
        DivergenceKey {
            branch: self.branch.to_owned(),
            branch_target: self.branch_target.to_owned(),
            upstream: self.upstream.to_owned(),
            upstream_target: self.upstream_target.to_owned(),
        }
    }
}

fn remote_targets(branches: &[BranchRef]) -> HashMap<&str, &str> {
    branches
        .iter()
        .filter(|branch| !matches!(branch.kind, RefKind::Tag))
        .map(|branch| (branch.name.as_str(), branch.target_sha.as_str()))
        .collect()
}

fn divergence_key<'a>(
    branch: &'a BranchRef,
    remotes: &HashMap<&'a str, &'a str>,
) -> Option<DivergenceKey<&'a str>> {
    let upstream = branch.upstream.as_deref()?;
    let target = remotes.get(upstream)?;
    Some(DivergenceKey {
        branch: branch.full_name.as_str(),
        branch_target: branch.target_sha.as_str(),
        upstream,
        upstream_target: target,
    })
}

fn head_target(branches: &[BranchRef]) -> Option<(&str, &str)> {
    let head = branches.iter().find(|branch| branch.is_head)?;
    Some((head.full_name.as_str(), head.target_sha.as_str()))
}

impl Listing<Vec<Worktree>> {
    pub fn detached_heads(&self) -> Option<BTreeSet<&str>> {
        let detached = |worktree: &&Worktree| worktree.branch_name.is_none() && !worktree.prunable;
        let heads = self.listed()?.iter().filter(detached);
        Some(heads.filter_map(|worktree| worktree.head_oid.as_deref()).collect())
    }
}

impl RepositoryData {
    pub fn trunk(&self) -> Option<&str> {
        self.trunk.listed().map(String::as_str)
    }

    pub fn branch_color(&self, name: &str) -> usize {
        crate::theme::branch_color_index(name, self.trunk())
    }

    pub fn uncounted_branches(branches: &[BranchRef]) -> HashSet<String> {
        let remotes = remote_targets(branches);
        branches
            .iter()
            .filter(|branch| {
                matches!(branch.kind, RefKind::LocalBranch)
                    && divergence_key(branch, &remotes).is_some()
            })
            .map(|branch| branch.full_name.clone())
            .collect()
    }

    pub fn pending_divergence(&self) -> Vec<DivergenceKey<String>> {
        let remotes = remote_targets(&self.branches);
        let mut keys: Vec<_> = self
            .branches
            .iter()
            .filter(|branch| self.uncounted.contains(&branch.full_name))
            .filter_map(|branch| divergence_key(branch, &remotes))
            .map(|key| key.to_owned_key())
            .collect();
        keys.sort_unstable();
        keys
    }

    pub fn keep_listings(&mut self, previous: &Self) {
        self.fetch_status = previous.fetch_status.clone();
        self.tags = previous.tags.clone();
        self.worktrees = previous.worktrees.clone();
        self.submodules = previous.submodules.clone();
        self.subtrees = previous.subtrees.clone();
    }

    pub fn adopt_divergence(&mut self, source: &[BranchRef], source_uncounted: &HashSet<String>) {
        let source_remotes = remote_targets(source);
        let known: HashMap<DivergenceKey<&str>, (u32, u32)> = source
            .iter()
            .filter(|branch| !source_uncounted.contains(&branch.full_name))
            .filter_map(|branch| {
                divergence_key(branch, &source_remotes)
                    .map(|key| (key, (branch.ahead, branch.behind)))
            })
            .collect();
        let remotes = remote_targets(&self.branches);
        let counts: Vec<Option<(u32, u32)>> = self
            .branches
            .iter()
            .map(|branch| divergence_key(branch, &remotes).and_then(|key| known.get(&key)).copied())
            .collect();
        for (branch, counts) in self.branches.iter_mut().zip(counts) {
            if let Some((ahead, behind)) = counts {
                branch.ahead = ahead;
                branch.behind = behind;
                self.uncounted.remove(&branch.full_name);
            }
        }
    }

    pub fn moves_head(&self, previous: &Self) -> bool {
        let head = head_target(&self.branches);
        head.is_none() || head != head_target(&previous.branches)
    }

    pub fn moves_graph(&self, previous: &Self) -> bool {
        self.graph_refs() != previous.graph_refs()
    }

    fn graph_refs(&self) -> Vec<(&str, &str, bool)> {
        let mut refs: Vec<_> = self
            .branches
            .iter()
            .map(|branch| (branch.full_name.as_str(), branch.target_sha.as_str(), branch.is_head))
            .collect();
        refs.sort_unstable();
        refs
    }

    pub fn operation(&self) -> Option<OperationKind> {
        OperationKind::from_flags(self.rebasing, self.cherry_picking, self.reverting, self.merging)
    }

    pub fn offers(&self, action: OperationAction) -> bool {
        let sequence = self.open_sequence;
        match action {
            OperationAction::Forget => sequence.is_some(),
            OperationAction::Skip => self.rebasing || (self.cherry_picking && sequence.is_none()),
            OperationAction::Abort => sequence != Some(OpenSequence::StartMissing),
            _ => true,
        }
    }

    pub fn offered_operations(
        &self,
        change_there: bool,
        loose_conflicts: bool,
    ) -> OfferedOperations {
        STOPPED_ACTIONS.map(|(_, _, action)| match self.operation() {
            None => loose_conflicts && action == OperationAction::Conflicts,
            Some(_) => {
                self.offers(action) && !(change_there && action == OperationAction::Continue)
            }
        })
    }

    pub fn job_actions(&self) -> impl Iterator<Item = (&'static str, OperationAction)> + '_ {
        [
            (copy::OPS_FORGET, OperationAction::Forget),
            (copy::COMMON_CONTINUE, OperationAction::Continue),
            (copy::COMMON_ABORT, OperationAction::Abort),
        ]
        .into_iter()
        .filter(|(_, action)| self.offers(*action))
        .map(|(label, action)| (label.as_str(), action))
    }

    pub fn abort_discards(&self) -> bool {
        self.open_sequence == Some(OpenSequence::AbortDiscards)
    }

    pub fn local_branch(&self, id: &str) -> Option<&BranchRef> {
        let full_name = id.strip_prefix(BRANCH_ID_PREFIX)?;
        self.branches.iter().find(|branch| {
            matches!(branch.kind, RefKind::LocalBranch) && branch.full_name == full_name
        })
    }

    pub fn names_ref(&self, id: &str) -> bool {
        [TAG_ID_PREFIX, BRANCH_ID_PREFIX, REMOTE_ID_PREFIX]
            .iter()
            .any(|prefix| id.starts_with(prefix))
    }

    pub fn names_worktree(&self, id: &str) -> bool {
        id.starts_with(WORKTREE_ID_PREFIX)
    }

    pub fn worktree_path(&self, id: &str) -> Option<&str> {
        let path = id.strip_prefix(WORKTREE_ID_PREFIX)?;
        let worktrees = self.worktrees.listed()?;
        worktrees
            .iter()
            .find(|worktree| worktree.path == path)
            .map(|worktree| worktree.path.as_str())
    }

    pub fn worktree_branch(&self, path: &Path) -> Option<String> {
        self.worktrees
            .listed()?
            .iter()
            .find(|worktree| Path::new(&worktree.path) == path)?
            .branch_name
            .clone()
    }

    pub fn worktree_entry(&self, id: &str) -> Option<(usize, &Worktree)> {
        let path = id.strip_prefix(WORKTREE_ID_PREFIX)?;
        self.worktrees.listed()?.iter().enumerate().find(|(_, worktree)| worktree.path == path)
    }

    pub fn names_registered_only(&self, id: &str) -> bool {
        id.starts_with(SUBMODULE_ID_PREFIX) || id.starts_with(SUBTREE_ID_PREFIX)
    }

    pub fn names_submodule(&self, id: &str) -> bool {
        id.starts_with(SUBMODULE_ID_PREFIX)
    }

    pub fn submodule_id_path<'a>(&self, id: &'a str) -> Option<&'a str> {
        id.strip_prefix(SUBMODULE_ID_PREFIX)
    }

    pub fn subtree_id_prefix<'a>(&self, id: &'a str) -> Option<&'a str> {
        id.strip_prefix(SUBTREE_ID_PREFIX)
    }

    pub fn submodule_index(&self, id: &str) -> Option<usize> {
        let path = self.submodule_id_path(id)?;
        self.submodules.listed()?.entries.iter().position(|entry| entry.path == path)
    }

    pub fn ref_target(&self, id: &str) -> Option<String> {
        if let Some(name) = id.strip_prefix(TAG_ID_PREFIX) {
            let tags = self.tags.listed()?;
            return tags.iter().any(|tag| tag == name).then(|| format!("{TAG_REF_PREFIX}{name}"));
        }
        self.branch_by_row_id(id).map(|branch| branch.target_sha.clone())
    }

    fn branch_by_row_id(&self, id: &str) -> Option<&BranchRef> {
        let full_name =
            id.strip_prefix(BRANCH_ID_PREFIX).or_else(|| id.strip_prefix(REMOTE_ID_PREFIX))?;
        self.branches.iter().find(|branch| branch.full_name == full_name)
    }

    pub fn remote_name_target(&self, id: &str) -> Option<ContextTarget> {
        let name = id.strip_prefix(REMOTE_NAME_ID_PREFIX)?;
        let (index, remote) =
            self.remotes.iter().enumerate().find(|(_, remote)| remote.name == name)?;
        Some(ContextTarget::RemoteName {
            index,
            name: remote.name.clone(),
            url: remote.sanitized_url.clone(),
        })
    }

    pub fn folder_target(&self, sections: &[RefSection], key: &str) -> Option<ContextTarget> {
        sections.iter().find_map(|section| {
            section.groups.iter().find_map(|group| {
                let scope = folder_scope(section.kind.title(), group.heading.as_deref());
                let subtree = folder_subtree(&scope, &group.rows, key)?;
                let deletion =
                    self.folder_deletion(section.kind, group.heading.as_deref(), &subtree.rows);
                Some(ContextTarget::Folder {
                    prefix: subtree.prefix,
                    folders: subtree.folders,
                    deletion,
                })
            })
        })
    }

    fn folder_deletion(
        &self,
        kind: RefSectionKind,
        heading: Option<&str>,
        rows: &[RefRowView],
    ) -> Option<FolderDeletion> {
        let (remote, branches, skipped): (Option<String>, Vec<BranchRef>, usize) = match kind {
            RefSectionKind::Branches => {
                let deletable = self.deletable_branches();
                let listed = rows.iter().filter_map(|row| self.branch_by_row_id(&row.id));
                let branches = listed
                    .filter(|branch| {
                        deletable.iter().any(|kept| kept.full_name == branch.full_name)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                let skipped = rows.len() - branches.len();
                (None, branches, skipped)
            }
            RefSectionKind::Remotes => {
                let listed = rows.iter().filter_map(|row| self.branch_by_row_id(&row.id));
                let branches =
                    listed.filter(|branch| remote_delete_request(branch).is_some()).cloned();
                let branches = branches.collect::<Vec<_>>();
                let skipped = rows.len() - branches.len();
                (Some(heading?.to_owned()), branches, skipped)
            }
            _ => return None,
        };
        let unmerged = if remote.is_some() { Inspection::Ready(0) } else { Inspection::Inspecting };
        Some(FolderDeletion { remote, skipped, branches, unmerged })
    }

    fn linked_worktree(&self, branch: &BranchRef) -> Option<BranchWorktree> {
        if branch.is_head {
            return None;
        }
        self.worktrees.listed()?.iter().enumerate().find_map(|(index, worktree)| {
            (worktree.branch_name.as_deref() == Some(branch.name.as_str()))
                .then_some(BranchWorktree { index, removable: !worktree.locked })
        })
    }

    pub fn deletable_branches(&self) -> Vec<&BranchRef> {
        let in_worktrees: Vec<&str> = self
            .worktrees
            .listed()
            .into_iter()
            .flatten()
            .filter_map(|worktree| worktree.branch_name.as_deref())
            .collect();
        self.branches
            .iter()
            .filter(|branch| {
                matches!(branch.kind, RefKind::LocalBranch)
                    && !branch.is_head
                    && !in_worktrees.contains(&branch.name.as_str())
            })
            .collect()
    }

    pub fn head_oid(&self, repository: &Path) -> Option<String> {
        self.head_branch().map(|branch| branch.target_sha.clone()).or_else(|| {
            match &self.worktrees {
                Listing::Listed(worktrees) => worktrees
                    .iter()
                    .find(|tree| Path::new(&tree.path) == repository)
                    .and_then(|tree| tree.head_oid.clone()),
                _ => None,
            }
        })
    }

    pub fn head_branch(&self) -> Option<&BranchRef> {
        self.branches
            .iter()
            .find(|branch| matches!(branch.kind, RefKind::LocalBranch) && branch.is_head)
    }

    pub fn remote_branch_at(&self, sha: &str) -> Option<String> {
        self.branches
            .iter()
            .find(|branch| matches!(branch.kind, RefKind::RemoteBranch) && branch.target_sha == sha)
            .map(|branch| branch.full_name.clone())
    }

    pub fn upstream_of(&self, branch: &BranchRef) -> Option<BranchRef> {
        let full_name = format!("{REMOTE_REF_PREFIX}{}", branch.upstream.as_ref()?);
        self.branches
            .iter()
            .find(|candidate| {
                matches!(candidate.kind, RefKind::RemoteBranch) && candidate.full_name == full_name
            })
            .cloned()
    }

    pub fn head_upstream(&self) -> Option<(RemoteEntry, String)> {
        let upstream = self.upstream_of(self.head_branch()?)?;
        let remote = self
            .remotes
            .iter()
            .find(|remote| upstream.remote_name.as_ref() == Some(&remote.name))?;
        let branch = remote_branch_label(&upstream, &remote.name)?;
        Some((remote.clone(), branch.to_owned()))
    }

    pub fn context_target(
        &self,
        id: &str,
        view: impl Fn(&str) -> RefView,
    ) -> Option<ContextTarget> {
        let by_full_name = |prefix: &str, kind: fn(&BranchRef) -> bool| {
            let full_name = id.strip_prefix(prefix)?;
            self.branches
                .iter()
                .find(|branch| kind(branch) && branch.full_name == full_name)
                .cloned()
        };
        if let Some(branch) =
            by_full_name(BRANCH_ID_PREFIX, |branch| matches!(branch.kind, RefKind::LocalBranch))
        {
            let upstream = self.upstream_of(&branch);
            let ref_view = view(&branch.full_name);
            let worktree = self.linked_worktree(&branch);
            return Some(ContextTarget::Branch(
                branch,
                BranchContext::inspecting(upstream, ref_view)
                    .with_worktree(worktree)
                    .with_remote(!self.remotes.is_empty()),
            ));
        }
        if let Some(branch) =
            by_full_name(REMOTE_ID_PREFIX, |branch| matches!(branch.kind, RefKind::RemoteBranch))
        {
            let context = BranchContext::inspecting(None, view(&branch.full_name));
            return Some(ContextTarget::Remote(branch, context));
        }
        if let Some(name) = id.strip_prefix(TAG_ID_PREFIX) {
            return Some(ContextTarget::Tag(name.to_owned(), None));
        }
        self.stash_entry(id).cloned().map(ContextTarget::Stash)
    }

    fn drag_branch_id(&self, id: &str) -> Option<String> {
        let Some((_, worktree)) = self.worktree_entry(id) else {
            return Some(id.to_owned());
        };
        let name = worktree.branch_name.as_deref()?;
        self.branches
            .iter()
            .find(|branch| matches!(branch.kind, RefKind::LocalBranch) && branch.name == name)
            .map(|branch| local_branch_row_id(&branch.full_name))
    }

    pub fn resolve_drop(
        &self,
        source_id: &str,
        target_id: &str,
        busy: bool,
    ) -> std::result::Result<DropPlan, ::texts::Text> {
        if busy {
            return Err(copy::REFUSAL_DROP_BUSY);
        }
        let source_id = self.drag_branch_id(source_id).ok_or(copy::REFUSAL_DROP_NO_BRANCH)?;
        if let (Some(source), Some(target)) =
            (self.local_branch(&source_id), self.local_branch(target_id))
        {
            if source.full_name == target.full_name {
                return Err(copy::REFUSAL_DROP_SAME_BRANCH);
            }
            return Ok(DropPlan::Integrate {
                source: source.full_name.clone(),
                target: target.full_name.clone(),
            });
        }
        self.drop_menu_target(&source_id, target_id, busy)
            .map(|target| DropPlan::Menu(Box::new(target)))
    }

    pub fn drop_menu_target(
        &self,
        source_id: &str,
        target_id: &str,
        busy: bool,
    ) -> std::result::Result<ContextTarget, ::texts::Text> {
        if busy {
            return Err(copy::REFUSAL_DROP_BUSY);
        }
        if source_id == target_id {
            return Err(copy::REFUSAL_DROP_SAME_BRANCH);
        }
        if self.head_branch().is_none() {
            return Err(copy::REFUSAL_DROP_DETACHED);
        }
        let source = self
            .context_target(source_id, |_| RefView::default())
            .ok_or(copy::REFUSAL_TARGET_CHANGED)?;
        let target = self
            .context_target(target_id, |_| RefView::default())
            .ok_or(copy::REFUSAL_TARGET_CHANGED)?;
        let source_leads = match (&source, &target) {
            (ContextTarget::Branch(_, _), ContextTarget::Branch(onto, _)) if onto.is_head => true,
            (ContextTarget::Branch(dragged, _), ContextTarget::Branch(_, _)) if dragged.is_head => {
                false
            }
            (ContextTarget::Branch(dragged, _), ContextTarget::Remote(..)) if dragged.is_head => {
                true
            }
            _ => return Err(copy::REFUSAL_DROP_REMOTE_NOT_CURRENT),
        };
        Ok(if source_leads { source } else { target })
    }

    pub fn names_stash(&self, id: &str) -> bool {
        id.starts_with(STASH_ID_PREFIX)
    }

    pub fn stash_id_for_oid(&self, oid: &str) -> Option<String> {
        self.stashes.iter().find(|stash| stash.oid == oid).map(stash_row_id)
    }

    pub fn stash_entry(&self, id: &str) -> Option<&StashEntry> {
        let index = stash_index(id)?;
        self.stashes.iter().find(|stash| stash.index == index)
    }

    pub fn current_branch(&self) -> Option<&str> {
        self.head_branch().map(|branch| branch.name.as_str())
    }

    pub fn current_upstream(&self) -> Option<&str> {
        self.head_branch().and_then(|branch| branch.upstream.as_deref())
    }
}

pub(super) fn matches_query(label: &str, query: &str) -> bool {
    query.is_empty() || label.to_lowercase().contains(&query.to_lowercase())
}

fn branch_card(full_name: &str, link: BranchLink, counted: Option<(u32, u32)>) -> TooltipCard {
    let card = TooltipCard::titled(full_name);
    let counts = |card: TooltipCard| match counted {
        Some((ahead, behind)) => card
            .row(copy::COMMON_AHEAD, copy::commit_count(ahead))
            .row(copy::COMMON_BEHIND, copy::commit_count(behind)),
        None => card,
    };
    match link {
        BranchLink::Untracked => card.row(copy::BRANCH_TIP_UPSTREAM, copy::BRANCH_NO_UPSTREAM),
        BranchLink::Upstream(upstream) => counts(card.row(copy::BRANCH_TIP_UPSTREAM, upstream)),
        BranchLink::TrackedBy(tracker) => counts(card.row(copy::BRANCH_TIP_TRACKED_BY, tracker)),
    }
}

pub struct TrackerIndex<'a> {
    locals: HashMap<&'a str, &'a BranchRef>,
    uncounted: &'a HashSet<String>,
}

impl<'a> TrackerIndex<'a> {
    pub fn tracker(&self, upstream: &str) -> Option<&'a BranchRef> {
        self.locals.get(upstream).copied()
    }

    pub fn pending(&self, local: &BranchRef) -> bool {
        self.uncounted.contains(&local.full_name)
    }
}

pub fn tracker_index<'a>(
    branches: &'a [BranchRef],
    uncounted: &'a HashSet<String>,
) -> TrackerIndex<'a> {
    let mut locals = HashMap::new();
    for local in branches.iter().filter(|local| matches!(local.kind, RefKind::LocalBranch)) {
        if let Some(upstream) = local.upstream.as_deref() {
            locals.entry(upstream).or_insert(local);
        }
    }
    TrackerIndex { locals, uncounted }
}

fn branch_tracking(trackers: &TrackerIndex, branch: &BranchRef) -> (u32, u32, TooltipCard) {
    let full_name = &branch.full_name;
    if matches!(branch.kind, RefKind::LocalBranch) {
        return match &branch.upstream {
            Some(upstream) if trackers.pending(branch) => {
                (0, 0, branch_card(full_name, BranchLink::Upstream(upstream), None))
            }
            Some(upstream) => (
                branch.ahead,
                branch.behind,
                branch_card(
                    full_name,
                    BranchLink::Upstream(upstream),
                    Some((branch.ahead, branch.behind)),
                ),
            ),
            None => match &branch.upstream_gone {
                Some(gone) => {
                    let gone = copy::upstream_gone(gone);
                    (0, 0, branch_card(full_name, BranchLink::Upstream(&gone), None))
                }
                None => (0, 0, branch_card(full_name, BranchLink::Untracked, None)),
            },
        };
    }
    if matches!(branch.kind, RefKind::Tag) {
        return (0, 0, TooltipCard::titled(full_name));
    }
    match trackers.tracker(branch.name.as_str()) {
        Some(local) if trackers.pending(local) => {
            (0, 0, branch_card(full_name, BranchLink::TrackedBy(&local.name), None))
        }
        Some(local) => (
            local.ahead,
            local.behind,
            branch_card(
                full_name,
                BranchLink::TrackedBy(&local.name),
                Some((local.ahead, local.behind)),
            ),
        ),
        None => (0, 0, TooltipCard::titled(full_name)),
    }
}

fn branch_row(
    data: &RepositoryData,
    trackers: &TrackerIndex,
    branch: &BranchRef,
    label: String,
) -> RefRowView {
    let (kind, prefix) = match branch.kind {
        RefKind::LocalBranch => (RefRowKind::LocalBranch, BRANCH_ID_PREFIX),
        RefKind::RemoteBranch => (RefRowKind::RemoteBranch, REMOTE_ID_PREFIX),
        RefKind::Tag => (RefRowKind::Tag, TAG_ID_PREFIX),
    };
    let (ahead, behind, tooltip) = branch_tracking(trackers, branch);
    RefRowView {
        id: format!("{prefix}{}", branch.full_name),
        color: (kind != RefRowKind::Tag).then(|| data.branch_color(&branch.full_name)),
        kind,
        label,
        current: branch.is_head,
        ahead,
        behind,
        readout: None,
        tooltip: Some(tooltip),
        meta: branch
            .conflicted
            .then_some(copy::BRANCH_CONFLICTED_NOTE)
            .or(branch.upstream_gone.as_ref().map(|_| copy::UPSTREAM_GONE_NOTE))
            .map(|note| note.to_owned()),
        overlap_hint: None,
    }
}

fn local_group(data: &RepositoryData, query: &str) -> RefGroup {
    let trackers = tracker_index(&data.branches, &data.uncounted);
    let mut rows: Vec<RefRowView> = data
        .branches
        .iter()
        .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
        .filter(|branch| matches_query(&branch.name, query))
        .map(|branch| branch_row(data, &trackers, branch, branch.name.clone()))
        .collect();
    rows.sort_by(|left, right| {
        right.current.cmp(&left.current).then_with(|| compare_names(&left.label, &right.label))
    });
    RefGroup { heading: None, rows }
}

fn remote_branch_label<'a>(branch: &'a BranchRef, remote: &str) -> Option<&'a str> {
    branch.name.strip_prefix(remote)?.strip_prefix('/')
}

fn remote_groups(data: &RepositoryData, query: &str) -> Vec<RefGroup> {
    let mut names: Vec<&str> = data.remotes.iter().map(|remote| remote.name.as_str()).collect();
    names.sort_by(|left, right| compare_names(left, right));
    let trackers = tracker_index(&data.branches, &data.uncounted);
    names
        .into_iter()
        .map(|name| {
            let mut rows: Vec<RefRowView> = data
                .branches
                .iter()
                .filter(|branch| {
                    matches!(branch.kind, RefKind::RemoteBranch)
                        && branch.remote_name.as_deref() == Some(name)
                })
                .filter(|branch| matches_query(&branch.name, query))
                .filter_map(|branch| {
                    let label = remote_branch_label(branch, name)?;
                    Some(branch_row(data, &trackers, branch, label.to_owned()))
                })
                .collect();
            rows.sort_by(|left, right| compare_names(&left.label, &right.label));
            RefGroup { heading: Some(name.to_owned()), rows }
        })
        .filter(|group| query.is_empty() || !group.rows.is_empty())
        .collect()
}

fn listing_group<'a, T>(
    listing: &'a Listing<T>,
    rows: impl FnOnce(&'a T) -> Vec<RefRowView>,
) -> RefGroup {
    RefGroup { heading: None, rows: listing.listed().map(rows).into_iter().flatten().collect() }
}

fn tag_group(data: &RepositoryData, query: &str) -> RefGroup {
    listing_group(&data.tags, |tags| {
        tags.iter()
            .filter(|tag| matches_query(tag, query))
            .map(|tag| plain_row(format!("{TAG_ID_PREFIX}{tag}"), RefRowKind::Tag, tag.clone()))
            .collect()
    })
}

fn stash_row_id(stash: &StashEntry) -> String {
    format!("{}{}", STASH_ID_PREFIX, stash.index)
}

pub fn stash_index(id: &str) -> Option<usize> {
    id.strip_prefix(STASH_ID_PREFIX)?.parse::<usize>().ok()
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum StashRowAction {
        Apply => (copy::COMMON_APPLY.as_str(),),
        Pop => (copy::STASH_POP.as_str(),),
        Drop => (copy::STASH_DROP.as_str(),),
    }
    label: &'static str = 0;
}

impl StashRowAction {
    pub const ALL: [Self; 3] = [Self::Apply, Self::Pop, Self::Drop];

    pub fn management(self, index: usize) -> Option<ManagementAction> {
        match self {
            Self::Apply => Some(ManagementAction::ApplyStash(index)),
            Self::Pop => Some(ManagementAction::PopStash(index)),
            Self::Drop => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StashDropStep {
    Ask,
    Confirm,
    Cancel,
}

const STASH_BRANCH_SEPARATOR: &str = ": ";

pub(crate) fn stash_row_label(stash: &StashEntry) -> String {
    let label = match stash.message.split_once(STASH_BRANCH_SEPARATOR) {
        Some((_, message)) if stash.branch_name.is_some() => message,
        _ => stash.message.as_str(),
    };
    if label.is_empty() { copy::STASH_NO_MESSAGE.to_owned() } else { label.to_owned() }
}

fn stash_tooltip(stash: &StashEntry) -> TooltipCard {
    let label = stash_row_label(stash);
    match stash.branch_name.as_deref() {
        Some(branch) => TooltipCard::titled(copy::stash_tooltip(&label, branch)),
        None => TooltipCard::titled(label),
    }
}

pub(crate) fn stash_meta(stash: &StashEntry, now: i64) -> String {
    match (stash.created_at, stash.branch_name.as_deref()) {
        (Some(created), _) => relative_short(created, now),
        (None, Some(branch)) => branch.to_owned(),
        (None, None) => copy::COMMON_DETACHED.to_owned(),
    }
}

fn stash_group(data: &RepositoryData, query: &str) -> RefGroup {
    let now = chrono::Utc::now().timestamp();
    RefGroup {
        heading: None,
        rows: data
            .stashes
            .iter()
            .filter(|stash| {
                matches_query(&stash.message, query)
                    || stash
                        .branch_name
                        .as_deref()
                        .is_some_and(|branch| matches_query(branch, query))
            })
            .map(|stash| RefRowView {
                meta: Some(stash_meta(stash, now)),
                tooltip: Some(stash_tooltip(stash)),
                ..plain_row(stash_row_id(stash), RefRowKind::Stash, stash_row_label(stash))
            })
            .collect(),
    }
}

pub(super) fn plain_row(id: String, kind: RefRowKind, label: String) -> RefRowView {
    RefRowView {
        color: None,
        id,
        kind,
        label,
        current: false,
        ahead: 0,
        behind: 0,
        readout: None,
        tooltip: None,
        meta: None,
        overlap_hint: None,
    }
}

fn worktree_label(worktree: &Worktree) -> String {
    let description = describe_worktree(worktree);
    copy::worktree_name_branch(&description.name, &description.branch)
}

fn worktree_group(data: &RepositoryData, query: &str) -> RefGroup {
    listing_group(&data.worktrees, |worktrees| {
        worktrees
            .iter()
            .filter(|worktree| {
                matches_query(&worktree.path, query)
                    || worktree
                        .branch_name
                        .as_deref()
                        .is_some_and(|branch| matches_query(branch, query))
            })
            .map(|worktree| RefRowView {
                meta: worktree.unavailable_reason.map(|_| copy::COMMON_UNAVAILABLE.to_owned()),
                tooltip: Some(TooltipCard::titled(worktree_tooltip(
                    &worktree.path,
                    worktree.unavailable_reason,
                ))),
                ..plain_row(
                    format!("{WORKTREE_ID_PREFIX}{}", worktree.path),
                    RefRowKind::Worktree,
                    worktree_label(worktree),
                )
            })
            .collect()
    })
}

fn submodule_label(entry: &SubmoduleEntry) -> &str {
    match &entry.metadata {
        SubmoduleMetadata::Configured { name, .. } => name,
        SubmoduleMetadata::Undeclared => &entry.path,
    }
}

fn submodule_group(data: &RepositoryData, query: &str) -> RefGroup {
    listing_group(&data.submodules, |listing| {
        listing
            .entries
            .iter()
            .filter(|entry| matches_query(&entry.path, query))
            .map(|entry| {
                plain_row(
                    format!("{SUBMODULE_ID_PREFIX}{}", entry.path),
                    RefRowKind::Submodule,
                    submodule_label(entry).to_owned(),
                )
            })
            .collect()
    })
}

fn subtree_group(data: &RepositoryData, query: &str) -> RefGroup {
    listing_group(&data.subtrees, |listing| {
        listing
            .entries
            .iter()
            .filter(|entry| matches_query(&entry.prefix, query))
            .map(|entry| {
                plain_row(
                    format!("{SUBTREE_ID_PREFIX}{}", entry.prefix),
                    RefRowKind::Subtree,
                    entry.prefix.clone(),
                )
            })
            .collect()
    })
}

fn listed<T>(kind: RefSectionKind, groups: Vec<RefGroup>, listing: &Listing<T>) -> RefSection {
    RefSection {
        kind,
        groups,
        unavailable: listing.failure().is_some(),
        loading: matches!(listing, Listing::Pending),
        count: None,
    }
}

pub fn sidebar_sections(data: &RepositoryData, term: &str) -> Vec<RefSection> {
    let query = term.trim();
    let section =
        |kind, groups| RefSection { kind, groups, unavailable: false, loading: false, count: None };
    let sections = [
        section(RefSectionKind::Branches, vec![local_group(data, query)]),
        section(RefSectionKind::Remotes, remote_groups(data, query)),
        listed(RefSectionKind::Tags, vec![tag_group(data, query)], &data.tags),
        section(RefSectionKind::Stashes, vec![stash_group(data, query)]),
        listed(RefSectionKind::Worktrees, vec![worktree_group(data, query)], &data.worktrees),
        listed(RefSectionKind::Submodules, vec![submodule_group(data, query)], &data.submodules),
        listed(RefSectionKind::Subtrees, vec![subtree_group(data, query)], &data.subtrees),
    ];
    sections
        .into_iter()
        .filter(|section| query.is_empty() || section.row_count() > 0 || section.unavailable)
        .collect()
}

pub fn with_worktree_readouts(
    mut sections: Vec<RefSection>,
    readouts: &BTreeMap<String, WorktreeReadout>,
    current: Option<(&str, WorktreeReadout)>,
) -> Vec<RefSection> {
    let rows = sections.iter_mut().flat_map(|section| section.groups.iter_mut());
    for row in rows.flat_map(|group| group.rows.iter_mut()) {
        if let Some(path) = row.id.strip_prefix(WORKTREE_ID_PREFIX) {
            row.readout = match current {
                Some((current_path, readout)) if current_path == path => Some(readout),
                _ => readouts.get(path).copied(),
            };
        }
    }
    sections
}

fn agent_run_of(path: &str) -> Option<&str> {
    let checkout = Path::new(path);
    let run = checkout.parent()?;
    let owned = checkout.file_name()? == AGENT_CHECKOUT_LEAF
        && run.parent()?.file_name()? == AGENT_WORKTREE_DIRECTORY;
    run.file_name()?.to_str().filter(|_| owned)
}

pub fn with_run_titles(
    mut sections: Vec<RefSection>,
    titles: &HashMap<String, String>,
) -> Vec<RefSection> {
    let rows = sections.iter_mut().flat_map(|section| section.groups.iter_mut());
    for row in rows.flat_map(|group| group.rows.iter_mut()) {
        let run = row.id.strip_prefix(WORKTREE_ID_PREFIX).and_then(agent_run_of);
        if let Some(run) = run {
            row.label = match titles.get(run) {
                Some(title) => title.clone(),
                None => copy::agent_run_worktree(
                    run.chars().take(SHORT_RUN_ID_CHARS).collect::<String>(),
                ),
            };
        }
    }
    sections
}

pub fn with_worktree_overlaps(
    mut sections: Vec<RefSection>,
    overlaps: &BTreeMap<String, String>,
) -> Vec<RefSection> {
    let rows = sections.iter_mut().flat_map(|section| section.groups.iter_mut());
    for row in rows.flat_map(|group| group.rows.iter_mut()) {
        if let Some(path) = row.id.strip_prefix(WORKTREE_ID_PREFIX) {
            row.overlap_hint = overlaps.get(path).cloned();
        }
    }
    sections
}

pub fn with_saved_views(
    mut sections: Vec<RefSection>,
    views: &[SavedRow],
    chips: &[ViewChipView],
    open_pull_requests: OpenCount,
    query: &str,
) -> Vec<RefSection> {
    let rows: Vec<RefRowView> = views
        .iter()
        .filter(|view| !view.rejected && matches_query(&view.name, query.trim()))
        .map(|view| {
            let row = plain_row(
                format!("{SAVED_VIEW_ID_PREFIX}{}", view.id),
                RefRowKind::SavedPullRequestView,
                view.name.clone(),
            );
            let meta = chips
                .iter()
                .find(|chip| chip.id.as_deref() == Some(view.id.as_str()))
                .and_then(|chip| chip.count.clone());
            RefRowView { meta, ..row }
        })
        .collect();
    if !rows.is_empty() {
        let (loading, count) = match open_pull_requests {
            OpenCount::Loading => (true, None),
            OpenCount::Known(count) => (false, Some(count)),
            OpenCount::Unknown => (false, Some(String::new())),
        };
        sections.push(RefSection {
            kind: RefSectionKind::PullRequests,
            groups: vec![RefGroup { heading: None, rows }],
            unavailable: false,
            loading,
            count,
        });
    }
    sections
}

pub fn saved_view_id(id: &str) -> Option<&str> {
    id.strip_prefix(SAVED_VIEW_ID_PREFIX)
}

pub fn mutation_unavailable_reason(error: &Error) -> Option<RepositoryUnavailableReason> {
    unavailable_reason(error)
        .filter(|reason| !matches!(reason, RepositoryUnavailableReason::InvalidRepository))
}

pub fn unavailable_reason(error: &Error) -> Option<RepositoryUnavailableReason> {
    RepositoryUnavailableReason::classify(error)
}

pub struct RepositorySurfaces<'a> {
    pub commands: &'a mut CommandsModel,
    pub operations: &'a mut OperationsModel,
    pub management: &'a mut ManagementModel,
    pub history_purge: &'a mut HistoryPurgeModel,
}

impl RepositorySurfaces<'_> {
    pub fn close_keeping_conflicts(self) {
        self.commands.close();
        self.operations.close_all_keeping_choices();
        self.management.close();
        self.history_purge.close();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteAction {
    Commit,
    Amend,
    Checkout,
    Stage,
    StagePart,
    Branch,
    Tag,
    Rebase,
    Rewrite,
    Pull,
    Stash,
    Worktree,
    Workspace,
    Submodule,
    Remote,
    TeamDocument,
    Stack,
    Agent,
    Undo,
}

const JUJUTSU_OPEN: &[WriteAction] = &[
    WriteAction::Commit,
    WriteAction::Amend,
    WriteAction::Checkout,
    WriteAction::Branch,
    WriteAction::Pull,
    WriteAction::Undo,
    WriteAction::Rewrite,
    WriteAction::Workspace,
];
const LORE_OPEN: &[WriteAction] = &[WriteAction::Commit, WriteAction::Stage, WriteAction::Pull];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryKind {
    #[default]
    Git,
    Jujutsu,
    Lore,
}

impl RepositoryKind {
    pub fn is_lore(self) -> bool {
        self == Self::Lore
    }

    pub fn refusal(self, action: WriteAction) -> Option<::texts::Text> {
        let (open, reason) = match self {
            Self::Git => return None,
            Self::Jujutsu => (JUJUTSU_OPEN, copy::JUJUTSU_REFUSAL),
            Self::Lore => (LORE_OPEN, copy::LORE_REFUSAL),
        };
        (!open.contains(&action)).then_some(reason)
    }

    pub fn refusal_for(self, action: Option<WriteAction>) -> Option<::texts::Text> {
        action.and_then(|action| self.refusal(action))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum RepositorySubview {
    #[default]
    History,
    PullRequests,
    Stacks,
    Issues,
    Insights,
    Dependencies,
    Ci,
    Agents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositorySurface {
    PullRequests,
    Issues,
    Stack,
    HistoryPurge,
    Releases,
    BranchReview,
    Fit(shared_types::LocalChange),
    Settings,
    Management(ManagementTab),
    Discards,
    Bisect,
}

#[derive(Debug, Clone, Default)]
pub struct LoadGate {
    latest: Arc<AtomicU64>,
    settled: u64,
}

impl LoadGate {
    pub fn begin(&mut self) -> u64 {
        self.latest.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn current(&self) -> u64 {
        self.latest.load(Ordering::SeqCst)
    }

    pub fn latest_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.latest)
    }

    pub fn in_flight(&self) -> bool {
        self.settled != self.current()
    }

    pub fn admits(&self, generation: u64) -> bool {
        generation == self.current()
    }

    pub fn watch_unavailable(
        &self,
        generation: u64,
        effect: &WatchStartEffect,
    ) -> Option<RepositoryUnavailableReason> {
        effect.unavailable.filter(|_| self.admits(generation))
    }

    pub fn resolve(&mut self, generation: u64, outcome: Result<RepositoryData>) -> LoadEffect {
        if !self.admits(generation) {
            return LoadEffect::Stale;
        }
        self.settled = generation;
        match outcome {
            Ok(data) => LoadEffect::Ready(Box::new(data)),
            Err(error) if is_scheduler_shutdown(&error) => LoadEffect::Stopped,
            Err(error) if is_superseded(&error) => LoadEffect::Superseded,
            Err(error) if is_endpoint_unsupported(&error) => {
                LoadEffect::EndpointUnsupported(error.to_string())
            }
            Err(error @ Error::GitConfigurationUnreadable { .. }) => {
                LoadEffect::Unreadable(error.to_string())
            }
            Err(error) => match unavailable_reason(&error) {
                Some(reason) => LoadEffect::Unavailable(reason),
                None => LoadEffect::Failed(error.to_string()),
            },
        }
    }
}

#[derive(Debug)]
pub enum LoadEffect {
    Stale,
    Ready(Box<RepositoryData>),
    Unavailable(RepositoryUnavailableReason),
    Unreadable(String),
    EndpointUnsupported(String),
    Superseded,
    Stopped,
    Failed(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct WatchStartEffect {
    pub unavailable: Option<RepositoryUnavailableReason>,
    pub toast: Option<String>,
}

pub fn watch_start_effect(error: &Error) -> WatchStartEffect {
    let unavailable = mutation_unavailable_reason(error);
    WatchStartEffect {
        unavailable,
        toast: if unavailable.is_some() || is_endpoint_unsupported(error) {
            None
        } else {
            Some(error.to_string())
        },
    }
}

pub fn unavailable_line(reason: RepositoryUnavailableReason) -> ::texts::Caption {
    match reason {
        RepositoryUnavailableReason::Missing => copy::MISSING_PATH.into(),
        RepositoryUnavailableReason::InvalidRepository => copy::INVALID_REPOSITORY.into(),
        RepositoryUnavailableReason::PermissionDenied => copy::PERMISSION_DENIED.as_str().into(),
    }
}
