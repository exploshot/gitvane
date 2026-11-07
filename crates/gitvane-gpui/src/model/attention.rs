use workspace_runtime::dashboard::{
    AttentionAction, AttentionGroup, AttentionItem, AttentionKind, DashboardRow,
};
use workspace_runtime::dashboard_actions::{AttentionActionKind, attention_action_kind};

use crate::copy;
use crate::model::rows::{RowTitle, title_of};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionView {
    pub path: String,
    pub title: RowTitle,
    pub label: String,
    pub button: &'static str,
    pub kind: AttentionActionKind,
    pub stale: bool,
    pub checking: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionGroupView {
    pub heading: &'static str,
    pub items: Vec<AttentionView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionState {
    Empty,
    Checking,
    Clear,
    Groups,
}

fn heading_of(kind: AttentionKind) -> &'static str {
    match kind {
        AttentionKind::Conflicts => copy::ATTENTION_CONFLICTS,
        AttentionKind::Changes => copy::ATTENTION_CHANGES,
        AttentionKind::Branches => copy::ATTENTION_BRANCHES,
    }
}

fn action_copy(action: AttentionAction) -> (String, &'static str) {
    match action {
        AttentionAction::ResolveConflicts { files } => {
            (copy::conflict_files(files), copy::RESOLVE_CONFLICTS)
        }
        AttentionAction::ReviewChanges { files } => {
            (copy::changed_files(files), copy::REVIEW_CHANGES)
        }
        AttentionAction::InspectDetachedHead => {
            (copy::DETACHED_BRANCH.to_owned(), copy::INSPECT_BRANCHES)
        }
    }
}

fn item_view(item: &AttentionItem, rows: &[DashboardRow]) -> AttentionView {
    let title = match rows.iter().find(|row| row.entry.path == item.path) {
        Some(row) => title_of(row),
        None => RowTitle::Unnamed(item.path.clone()),
    };
    let (label, button) = action_copy(item.action);
    AttentionView {
        path: item.path.clone(),
        title,
        label,
        button,
        kind: attention_action_kind(item),
        stale: item.stale,
        checking: item.checking,
    }
}

pub(crate) fn group_view(group: &AttentionGroup, rows: &[DashboardRow]) -> AttentionGroupView {
    AttentionGroupView {
        heading: heading_of(group.kind),
        items: group.items.iter().map(|item| item_view(item, rows)).collect(),
    }
}
