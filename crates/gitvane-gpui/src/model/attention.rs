use std::collections::HashMap;

use workspace_runtime::dashboard::{
    AttentionAction, AttentionItem, AttentionKind, DashboardRow, DashboardSnapshot,
};
use workspace_runtime::dashboard_actions::{AttentionActionKind, attention_action_kind};
use workspace_runtime::dashboard_view::ViewFilter;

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

fn item_view(item: &AttentionItem, row: &DashboardRow) -> AttentionView {
    let (label, button) = action_copy(item.action);
    AttentionView {
        path: item.path.clone(),
        title: title_of(row),
        label,
        button,
        kind: attention_action_kind(item),
        stale: item.stale,
        checking: item.checking,
    }
}

pub(crate) fn group_views(
    snapshot: &DashboardSnapshot,
    filter: ViewFilter,
) -> Vec<AttentionGroupView> {
    let rows_by_path: HashMap<&str, &DashboardRow> =
        snapshot.rows.iter().map(|row| (row.path(), row)).collect();
    filter
        .groups(snapshot)
        .iter()
        .filter_map(|group| {
            let items: Vec<AttentionView> = group
                .items
                .iter()
                .filter_map(|item| {
                    rows_by_path.get(item.path.as_str()).map(|row| item_view(item, row))
                })
                .collect();
            (!items.is_empty())
                .then(|| AttentionGroupView { heading: heading_of(group.kind), items })
        })
        .collect()
}
