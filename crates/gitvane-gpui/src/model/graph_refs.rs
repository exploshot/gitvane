use shared_types::{BranchRef, RefKind};

use crate::copy;
use crate::model::RefRowKind;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRefView {
    pub id: String,
    pub name: String,
    pub kind: RefRowKind,
    pub tone: RefTone,
}

impl GraphRefView {
    pub fn of(branch: &BranchRef) -> Self {
        let kind = match branch.kind {
            RefKind::LocalBranch => RefRowKind::LocalBranch,
            RefKind::RemoteBranch => RefRowKind::RemoteBranch,
            RefKind::Tag => RefRowKind::Tag,
        };
        Self {
            id: branch.full_name.clone(),
            name: branch.name.clone(),
            kind,
            tone: RefTone::of(branch.kind, branch.is_head, branch.upstream.is_some()),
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
    let segment = match label.rsplit_once('/') {
        Some((_, segment)) => segment,
        None => label,
    };
    let ellipsis = copy::REF_LABEL_ELLIPSIS.chars().count();
    let room =
        theme::REF_LABEL_MAX_CHARS.saturating_sub(ellipsis + theme::REF_LABEL_MIN_PREFIX_CHARS);
    let suffix = segment.chars().count().min(room).max(1);
    let prefix = theme::REF_LABEL_MAX_CHARS.saturating_sub(ellipsis + suffix);
    let head: String = label.chars().take(prefix).collect();
    let tail: String = label.chars().skip(length.saturating_sub(suffix)).collect();
    format!("{head}{}{tail}", copy::REF_LABEL_ELLIPSIS)
}
