use workspace_runtime::dashboard::{
    ATTENTION_ORDER, AttentionAction, AttentionItem, AttentionKind, DashboardRow, attention_item,
};
use workspace_runtime::dashboard_actions::{AttentionActionKind, attention_action_kind};

use crate::copy;
use crate::model::rows::{title_of, unavailable_label};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionView {
    pub path: String,
    pub title: String,
    pub label: String,
    pub button: &'static str,
    pub kind: AttentionActionKind,
    pub stale: bool,
    pub checking: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionGroupView {
    pub kind: AttentionKind,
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
        AttentionKind::Unavailable => copy::ATTENTION_UNAVAILABLE,
    }
}

fn action_copy(action: AttentionAction, row: &DashboardRow) -> Option<(String, &'static str)> {
    let copy = match action {
        AttentionAction::ResolveConflicts { files } => {
            (copy::conflict_files(files), copy::RESOLVE_CONFLICTS)
        }
        AttentionAction::ReviewChanges { files } => {
            (copy::changed_files(files), copy::REVIEW_CHANGES)
        }
        AttentionAction::InspectDetachedHead => {
            (copy::DETACHED_BRANCH.to_owned(), copy::INSPECT_BRANCHES)
        }
        AttentionAction::ReopenUnavailable => (unavailable_label(row)?.to_owned(), copy::REOPEN),
    };
    Some(copy)
}

fn item_view(item: &AttentionItem, row: &DashboardRow) -> Option<AttentionView> {
    let (label, button) = action_copy(item.action, row)?;
    Some(AttentionView {
        path: item.path.clone(),
        title: title_of(row),
        label,
        button,
        kind: attention_action_kind(item),
        stale: item.stale,
        checking: item.checking,
    })
}

pub(crate) fn group_views(rows: &[&DashboardRow]) -> Vec<AttentionGroupView> {
    let items: Vec<(&DashboardRow, AttentionItem)> =
        rows.iter().filter_map(|row| attention_item(row).map(|item| (*row, item))).collect();
    ATTENTION_ORDER
        .iter()
        .map(|kind| AttentionGroupView {
            kind: *kind,
            heading: heading_of(*kind),
            items: items
                .iter()
                .filter(|(_, item)| item.action.kind() == *kind)
                .filter_map(|(row, item)| item_view(item, row))
                .collect(),
        })
        .filter(|group| !group.items.is_empty())
        .collect()
}
