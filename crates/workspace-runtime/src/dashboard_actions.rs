use crate::dashboard::{AttentionItem, AttentionKind, DashboardRow};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecentAction {
    Open,
    Regrant,
    ReopenRemote,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecentActions {
    pub primary: RecentAction,
    pub secondary: [RecentAction; 1],
}

impl RecentActions {
    pub fn all(&self) -> impl Iterator<Item = RecentAction> + '_ {
        std::iter::once(self.primary).chain(self.secondary.iter().copied())
    }
}

pub fn recent_actions(row: &DashboardRow) -> RecentActions {
    let primary = if row.is_remote() {
        RecentAction::ReopenRemote
    } else if row.needs_regrant() {
        RecentAction::Regrant
    } else {
        RecentAction::Open
    };
    RecentActions { primary, secondary: [RecentAction::Remove] }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttentionActionKind {
    Conflicts,
    Changes,
    Branches,
    ReopenStale,
    Reopen,
}

pub fn attention_action_kind(item: &AttentionItem) -> AttentionActionKind {
    if item.stale {
        return AttentionActionKind::ReopenStale;
    }
    match item.action.kind() {
        AttentionKind::Conflicts => AttentionActionKind::Conflicts,
        AttentionKind::Changes => AttentionActionKind::Changes,
        AttentionKind::Branches => AttentionActionKind::Branches,
        AttentionKind::Unavailable => AttentionActionKind::Reopen,
    }
}
