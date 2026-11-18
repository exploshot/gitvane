use std::path::Path;

use shared_types::{BranchRef, RefKind, Worktree};

use crate::copy;
use crate::copy::BranchLink;
use crate::model::{
    RefRowKind, TooltipCard, branch_card, local_branch_row_id, remote_branch_row_id,
};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefTone {
    Head,
    Tracked,
    Untracked,
    Remote,
    Tag,
}

impl RefTone {
    pub fn of(kind: RefKind, is_head: bool, has_upstream: bool) -> Self {
        match kind {
            RefKind::Tag => Self::Tag,
            RefKind::RemoteBranch => Self::Remote,
            RefKind::LocalBranch if is_head => Self::Head,
            RefKind::LocalBranch if has_upstream => Self::Tracked,
            RefKind::LocalBranch => Self::Untracked,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphRefAction {
    Switch,
    OpenWorktree,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRefView {
    pub id: String,
    pub name: String,
    pub kind: RefRowKind,
    pub tone: RefTone,
    pub worktree: Option<String>,
    pub action: GraphRefAction,
    pub tooltip: TooltipCard,
}

impl GraphRefView {
    pub fn of(branch: &BranchRef) -> Self {
        let kind = match branch.kind {
            RefKind::LocalBranch => RefRowKind::LocalBranch,
            RefKind::RemoteBranch => RefRowKind::RemoteBranch,
            RefKind::Tag => RefRowKind::Tag,
        };
        let tone = RefTone::of(branch.kind, branch.is_head, branch.upstream.is_some());
        let action = match tone {
            RefTone::Head | RefTone::Remote | RefTone::Tag => GraphRefAction::None,
            RefTone::Tracked | RefTone::Untracked => GraphRefAction::Switch,
        };
        let tooltip = match (&branch.kind, &branch.upstream) {
            (RefKind::LocalBranch, Some(upstream)) => branch_card(
                &branch.full_name,
                BranchLink::Upstream(upstream),
                branch.ahead,
                branch.behind,
            ),
            (RefKind::LocalBranch, None) => {
                branch_card(&branch.full_name, BranchLink::Untracked, 0, 0)
            }
            _ => TooltipCard::titled(branch.full_name.clone()),
        };
        Self {
            id: branch.full_name.clone(),
            name: branch.name.clone(),
            kind,
            tone,
            worktree: None,
            action,
            tooltip,
        }
    }

    pub fn occupy(&mut self, repository: &Path, worktrees: &[Worktree]) {
        if self.kind != RefRowKind::LocalBranch {
            return;
        }
        let current = self.current();
        self.worktree = worktrees
            .iter()
            .find(|tree| {
                tree.branch_name.as_deref() == Some(self.name.as_str())
                    && (current || Path::new(&tree.path) != repository)
            })
            .map(|tree| tree.path.clone());
        if !current && self.worktree.is_some() {
            self.action = GraphRefAction::OpenWorktree;
        }
    }

    pub fn drop_id(&self) -> Option<String> {
        match self.kind {
            RefRowKind::LocalBranch => Some(local_branch_row_id(&self.id)),
            RefRowKind::RemoteBranch => Some(remote_branch_row_id(&self.id)),
            _ => None,
        }
    }

    pub fn current(&self) -> bool {
        self.tone == RefTone::Head
    }

    pub fn label(&self) -> String {
        if self.current() { copy::head_ref(&self.name) } else { self.name.clone() }
    }

    pub fn chip_label(&self) -> String {
        short_ref_label(&self.label())
    }
}

pub fn short_ref_label(label: &str) -> String {
    let length = label.chars().count();
    if length <= theme::REF_LABEL_MAX_CHARS {
        return label.to_owned();
    }
    let segment = label.rsplit_once('/').map_or(label, |(_, segment)| segment);
    let ellipsis = copy::REF_LABEL_ELLIPSIS.chars().count();
    let room =
        theme::REF_LABEL_MAX_CHARS.saturating_sub(ellipsis + theme::REF_LABEL_MIN_PREFIX_CHARS);
    let suffix = segment.chars().count().min(room).max(1);
    let prefix = theme::REF_LABEL_MAX_CHARS.saturating_sub(ellipsis + suffix);
    let head: String = label.chars().take(prefix).collect();
    let tail: String = label.chars().skip(length.saturating_sub(suffix)).collect();
    format!("{head}{}{tail}", copy::REF_LABEL_ELLIPSIS)
}
