use shared_errors::{Error, PreviewSourceUnavailableReason, Result};
use shared_types::{BranchRef, RefKind, RemoteEntry, RepositoryUnavailableReason, StashEntry};

use crate::copy;
use crate::model::{CommandsModel, ContextTarget, ManagementModel, OperationsModel};

const BRANCH_ID_PREFIX: &str = "branch:";
const REMOTE_ID_PREFIX: &str = "remote:";
const TAG_ID_PREFIX: &str = "tag:";
const STASH_ID_PREFIX: &str = "stash:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefRowKind {
    LocalBranch,
    RemoteBranch,
    Tag,
    Stash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefRowView {
    pub id: String,
    pub kind: RefRowKind,
    pub label: String,
    pub current: bool,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefGroup {
    pub heading: Option<String>,
    pub rows: Vec<RefRowView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefSectionKind {
    Branches,
    Remotes,
    Tags,
    Stashes,
}

impl RefSectionKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Branches => copy::SECTION_BRANCHES,
            Self::Remotes => copy::SECTION_REMOTES,
            Self::Tags => copy::SECTION_TAGS,
            Self::Stashes => copy::SECTION_STASHES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefSection {
    pub kind: RefSectionKind,
    pub groups: Vec<RefGroup>,
}

impl RefSection {
    pub fn row_count(&self) -> usize {
        self.groups.iter().map(|group| group.rows.len()).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    Merge,
    Rebase,
    CherryPick,
}

impl OperationKind {
    pub fn banner(self) -> &'static str {
        match self {
            Self::Merge => copy::OPERATION_MERGE,
            Self::Rebase => copy::OPERATION_REBASE,
            Self::CherryPick => copy::OPERATION_CHERRY_PICK,
        }
    }
}

#[derive(Debug, Clone)]
pub enum TagState {
    Listed(Vec<String>),
    Unavailable(Error),
}

impl TagState {
    pub fn from_read(read: Result<Vec<String>>) -> Self {
        match read {
            Ok(tags) => Self::Listed(tags),
            Err(error) => Self::Unavailable(error),
        }
    }

    pub fn failure(&self) -> Option<&Error> {
        match self {
            Self::Listed(_) => None,
            Self::Unavailable(error) => Some(error),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RepositoryData {
    pub branches: Vec<BranchRef>,
    pub tags: TagState,
    pub remotes: Vec<RemoteEntry>,
    pub stashes: Vec<StashEntry>,
    pub merging: bool,
    pub rebasing: bool,
    pub cherry_picking: bool,
}

impl RepositoryData {
    pub fn operation(&self) -> Option<OperationKind> {
        if self.rebasing {
            Some(OperationKind::Rebase)
        } else if self.cherry_picking {
            Some(OperationKind::CherryPick)
        } else if self.merging {
            Some(OperationKind::Merge)
        } else {
            None
        }
    }

    pub fn local_branch(&self, id: &str) -> Option<&BranchRef> {
        let name = id.strip_prefix(BRANCH_ID_PREFIX)?;
        self.branches
            .iter()
            .find(|branch| matches!(branch.kind, RefKind::LocalBranch) && branch.name == name)
    }

    pub fn head_branch(&self) -> Option<&BranchRef> {
        self.branches
            .iter()
            .find(|branch| matches!(branch.kind, RefKind::LocalBranch) && branch.is_head)
    }

    pub fn context_target(&self, id: &str) -> Option<ContextTarget> {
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
            return Some(ContextTarget::Branch(branch));
        }
        if let Some(branch) =
            by_full_name(REMOTE_ID_PREFIX, |branch| matches!(branch.kind, RefKind::RemoteBranch))
        {
            return Some(ContextTarget::Remote(branch));
        }
        if let Some(name) = id.strip_prefix(TAG_ID_PREFIX) {
            return Some(ContextTarget::Tag(name.to_owned()));
        }
        let index = id.strip_prefix(STASH_ID_PREFIX)?.parse::<usize>().ok()?;
        self.stashes.iter().find(|stash| stash.index == index).cloned().map(ContextTarget::Stash)
    }

    pub fn current_branch(&self) -> Option<&str> {
        self.head_branch().map(|branch| branch.name.as_str())
    }
}

pub(super) fn matches_query(label: &str, query: &str) -> bool {
    query.is_empty() || label.to_lowercase().contains(&query.to_lowercase())
}

fn branch_row(branch: &BranchRef, label: String, kind: RefRowKind, prefix: &str) -> RefRowView {
    RefRowView {
        id: format!("{prefix}{}", branch.full_name),
        kind,
        label,
        current: branch.is_head,
        ahead: branch.ahead,
        behind: branch.behind,
    }
}

fn local_group(data: &RepositoryData, query: &str) -> RefGroup {
    let mut rows: Vec<RefRowView> = data
        .branches
        .iter()
        .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
        .filter(|branch| matches_query(&branch.name, query))
        .map(|branch| {
            branch_row(branch, branch.name.clone(), RefRowKind::LocalBranch, BRANCH_ID_PREFIX)
        })
        .collect();
    rows.sort_by(|left, right| {
        right.current.cmp(&left.current).then_with(|| left.label.cmp(&right.label))
    });
    RefGroup { heading: None, rows }
}

fn remote_branch_label<'a>(branch: &'a BranchRef, remote: &str) -> Option<&'a str> {
    branch.name.strip_prefix(remote)?.strip_prefix('/')
}

fn remote_groups(data: &RepositoryData, query: &str) -> Vec<RefGroup> {
    let mut names: Vec<&str> = data.remotes.iter().map(|remote| remote.name.as_str()).collect();
    names.sort_unstable();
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
                    Some(branch_row(
                        branch,
                        label.to_owned(),
                        RefRowKind::RemoteBranch,
                        REMOTE_ID_PREFIX,
                    ))
                })
                .collect();
            rows.sort_by(|left, right| left.label.cmp(&right.label));
            RefGroup { heading: Some(name.to_owned()), rows }
        })
        .filter(|group| query.is_empty() || !group.rows.is_empty())
        .collect()
}

fn tag_group(data: &RepositoryData, query: &str) -> RefGroup {
    let tags = match &data.tags {
        TagState::Listed(tags) => tags,
        TagState::Unavailable(_) => {
            return RefGroup { heading: Some(copy::TAGS_UNAVAILABLE.to_owned()), rows: Vec::new() };
        }
    };
    let mut names: Vec<&String> = tags.iter().filter(|tag| matches_query(tag, query)).collect();
    names.sort_unstable();
    RefGroup {
        heading: None,
        rows: names
            .into_iter()
            .map(|tag| RefRowView {
                id: format!("{}{tag}", TAG_ID_PREFIX),
                kind: RefRowKind::Tag,
                label: tag.clone(),
                current: false,
                ahead: 0,
                behind: 0,
            })
            .collect(),
    }
}

fn stash_group(data: &RepositoryData, query: &str) -> RefGroup {
    RefGroup {
        heading: None,
        rows: data
            .stashes
            .iter()
            .filter(|stash| matches_query(&stash.message, query))
            .map(|stash| RefRowView {
                id: format!("{}{}", STASH_ID_PREFIX, stash.index),
                kind: RefRowKind::Stash,
                label: stash.message.clone(),
                current: false,
                ahead: 0,
                behind: 0,
            })
            .collect(),
    }
}

pub fn sidebar_sections(data: &RepositoryData, query: &str) -> Vec<RefSection> {
    let query = query.trim();
    let sections = [
        RefSection { kind: RefSectionKind::Branches, groups: vec![local_group(data, query)] },
        RefSection { kind: RefSectionKind::Remotes, groups: remote_groups(data, query) },
        RefSection { kind: RefSectionKind::Tags, groups: vec![tag_group(data, query)] },
        RefSection { kind: RefSectionKind::Stashes, groups: vec![stash_group(data, query)] },
    ];
    sections
        .into_iter()
        .filter(|section| {
            section.row_count() > 0 || is_open_remote(section) || is_unavailable_tags(section, data)
        })
        .collect()
}

fn is_unavailable_tags(section: &RefSection, data: &RepositoryData) -> bool {
    matches!(section.kind, RefSectionKind::Tags) && data.tags.failure().is_some()
}

fn is_open_remote(section: &RefSection) -> bool {
    matches!(section.kind, RefSectionKind::Remotes) && !section.groups.is_empty()
}

pub fn mutation_unavailable_reason(error: &Error) -> Option<RepositoryUnavailableReason> {
    unavailable_reason(error)
        .filter(|reason| !matches!(reason, RepositoryUnavailableReason::InvalidRepository))
}

pub fn unavailable_reason(error: &Error) -> Option<RepositoryUnavailableReason> {
    match error {
        Error::RepositoryNotFound { .. } | Error::RepositoryPathUnavailable { .. } => {
            Some(RepositoryUnavailableReason::Missing)
        }
        Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::PermissionDenied,
            ..
        } => Some(RepositoryUnavailableReason::PermissionDenied),
        Error::Validation { .. } => Some(RepositoryUnavailableReason::InvalidRepository),
        _ => None,
    }
}

pub fn close_surfaces(
    commands: &mut CommandsModel,
    operations: &mut OperationsModel,
    management: &mut ManagementModel,
) {
    commands.close();
    operations.close_all();
    management.close();
}

#[derive(Debug, Default)]
pub struct LoadGate {
    latest: u64,
}

impl LoadGate {
    pub fn begin(&mut self) -> u64 {
        self.latest += 1;
        self.latest
    }

    pub fn current(&self) -> u64 {
        self.latest
    }

    pub fn admits(&self, generation: u64) -> bool {
        generation == self.latest
    }

    pub fn watch_unavailable(
        &self,
        generation: u64,
        effect: &WatchStartEffect,
    ) -> Option<RepositoryUnavailableReason> {
        effect.unavailable.filter(|_| self.admits(generation))
    }

    pub fn resolve(&self, generation: u64, outcome: Result<RepositoryData>) -> LoadEffect {
        if !self.admits(generation) {
            return LoadEffect::Stale;
        }
        match outcome {
            Ok(data) => LoadEffect::Ready(data),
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
    Ready(RepositoryData),
    Unavailable(RepositoryUnavailableReason),
    Failed(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct WatchStartEffect {
    pub unavailable: Option<RepositoryUnavailableReason>,
    pub toast: Option<String>,
}

pub fn watch_start_effect(error: &Error) -> WatchStartEffect {
    let unavailable = unavailable_reason(error);
    let reported_by_load =
        !matches!(unavailable, None | Some(RepositoryUnavailableReason::InvalidRepository));
    WatchStartEffect {
        unavailable,
        toast: if reported_by_load { None } else { Some(error.to_string()) },
    }
}

pub fn unavailable_line(reason: RepositoryUnavailableReason) -> &'static str {
    match reason {
        RepositoryUnavailableReason::Missing => copy::MISSING_PATH,
        RepositoryUnavailableReason::InvalidRepository => copy::INVALID_REPOSITORY,
        RepositoryUnavailableReason::PermissionDenied => copy::PERMISSION_DENIED,
    }
}
