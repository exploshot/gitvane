use std::path::Path;

use workspace_runtime::dashboard::{
    AttentionAction, AttentionGroup, AttentionItem, AttentionKind, DashboardRow, DashboardSnapshot,
    RepositorySummary, RowPhase, RowState, Tracking, UnavailableReason,
};

use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    ReopenRemote,
    RegrantLocal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadySummary {
    pub head: String,
    pub changes: String,
    pub sync: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowBody {
    Loading,
    Ready(ReadySummary),
    Stale(ReadySummary),
    Unavailable(&'static str),
    RemoteClosed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowView {
    pub path: String,
    pub title: String,
    pub body: RowBody,
    pub needs_attention: bool,
    pub action: Option<RowAction>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionView {
    pub path: String,
    pub title: String,
    pub label: String,
    pub button: &'static str,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardModel {
    pub rows: Vec<RowView>,
    pub groups: Vec<AttentionGroupView>,
    pub attention: AttentionState,
    pub refreshing: bool,
    pub recent_failure: Option<String>,
    pub rows_loaded: bool,
}

impl DashboardModel {
    pub fn empty() -> Self {
        Self {
            rows: Vec::new(),
            groups: Vec::new(),
            attention: AttentionState::Empty,
            refreshing: false,
            recent_failure: None,
            rows_loaded: false,
        }
    }

    pub fn from_snapshot(snapshot: &DashboardSnapshot) -> Self {
        let rows: Vec<RowView> = snapshot.rows.iter().map(row_view).collect();
        let groups: Vec<AttentionGroupView> =
            snapshot.attention().iter().map(|group| group_view(group, &snapshot.rows)).collect();
        let attention = if !groups.is_empty() {
            AttentionState::Groups
        } else if snapshot.checking() {
            AttentionState::Checking
        } else if rows.is_empty() {
            AttentionState::Empty
        } else {
            AttentionState::Clear
        };
        let settled_rows = snapshot.rows.iter().any(|row| row.state.phase() != RowPhase::Loading);
        let rows_loaded = snapshot.generation > 0
            && if snapshot.rows.is_empty() {
                !snapshot.refreshing && snapshot.recent_failure.is_none()
            } else {
                settled_rows
            };
        Self {
            rows,
            groups,
            attention,
            refreshing: snapshot.refreshing,
            recent_failure: snapshot
                .recent_failure
                .as_ref()
                .map(|failure| format!("{}: {}", failure.code, failure.detail)),
            rows_loaded,
        }
    }

    pub fn row(&self, path: &str) -> Option<&RowView> {
        self.rows.iter().find(|row| row.path == path)
    }
}

fn title_of(row: &DashboardRow) -> String {
    if let Some(remote) = &row.entry.remote {
        return remote.label.clone();
    }
    match Path::new(&row.entry.path).file_name().and_then(|name| name.to_str()) {
        Some(name) => name.to_owned(),
        None => row.entry.path.clone(),
    }
}

fn unavailable_copy(reason: &UnavailableReason) -> &'static str {
    match reason {
        UnavailableReason::Missing => copy::MISSING_PATH,
        UnavailableReason::InvalidRepository => copy::INVALID_REPOSITORY,
        UnavailableReason::PermissionDenied => copy::PERMISSION_DENIED,
        UnavailableReason::IdentityChanged => copy::IDENTITY_CHANGED,
        UnavailableReason::RemoteSessionExpired => copy::REMOTE_SESSION_EXPIRED,
        UnavailableReason::RemoteHostUnreachable => copy::REMOTE_HOST_UNREACHABLE,
        UnavailableReason::AccessNeeded => copy::ACCESS_NEEDED,
        UnavailableReason::AccessUnavailable(_) => copy::ACCESS_UNAVAILABLE,
        UnavailableReason::StatusUnavailable(_) => copy::STATUS_UNAVAILABLE,
        UnavailableReason::NotChecked => copy::NOT_CHECKED,
    }
}

fn head_label(summary: &RepositorySummary) -> String {
    match (&summary.head, summary.detached) {
        (_, true) => copy::DETACHED_HEAD.to_owned(),
        (Some(head), false) => head.clone(),
        (None, false) => copy::UNBORN_HEAD.to_owned(),
    }
}

fn changes_label(summary: &RepositorySummary) -> String {
    if summary.conflicts > 0 {
        copy::conflict_files(summary.conflicts)
    } else if summary.changed > 0 {
        copy::changed_files(summary.changed)
    } else {
        copy::CLEAN.to_owned()
    }
}

fn sync_label(summary: &RepositorySummary) -> String {
    match (summary.tracking, summary.ahead, summary.behind) {
        (Tracking::NoUpstream, _, _) => copy::NO_UPSTREAM.to_owned(),
        (Tracking::Upstream, Some(0), Some(0)) => copy::UP_TO_DATE.to_owned(),
        (Tracking::Upstream, Some(ahead), Some(behind)) => {
            format!("{} · {}", copy::ahead(ahead), copy::behind(behind))
        }
        (Tracking::Upstream | Tracking::Unknown | Tracking::Detached, _, _) => {
            copy::UNKNOWN.to_owned()
        }
    }
}

fn ready_summary(summary: &RepositorySummary) -> ReadySummary {
    ReadySummary {
        head: head_label(summary),
        changes: changes_label(summary),
        sync: sync_label(summary),
    }
}

fn action_of(row: &DashboardRow) -> Option<RowAction> {
    match (&row.state, row.is_remote()) {
        (RowState::RemoteClosed, true) => Some(RowAction::ReopenRemote),
        (
            RowState::Unavailable(
                UnavailableReason::RemoteSessionExpired | UnavailableReason::RemoteHostUnreachable,
            ),
            true,
        ) => Some(RowAction::ReopenRemote),
        (
            RowState::Unavailable(
                UnavailableReason::AccessNeeded | UnavailableReason::IdentityChanged,
            ),
            false,
        ) if row.needs_regrant() => Some(RowAction::RegrantLocal),
        _ => None,
    }
}

fn body_of(row: &DashboardRow) -> RowBody {
    match &row.state {
        RowState::Loading { previous: None } => RowBody::Loading,
        RowState::Loading { previous: Some(report) } | RowState::Stale { report, .. } => {
            RowBody::Stale(ready_summary(&report.summary))
        }
        RowState::Ready(report) => RowBody::Ready(ready_summary(&report.summary)),
        RowState::Unavailable(reason) => RowBody::Unavailable(unavailable_copy(reason)),
        RowState::RemoteClosed => RowBody::RemoteClosed,
    }
}

fn row_view(row: &DashboardRow) -> RowView {
    RowView {
        path: row.entry.path.clone(),
        title: title_of(row),
        body: body_of(row),
        needs_attention: workspace_runtime::dashboard::attention_item(row).is_some(),
        action: action_of(row),
    }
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
        None => item.path.clone(),
    };
    let (label, button) = action_copy(item.action);
    AttentionView {
        path: item.path.clone(),
        title,
        label,
        button,
        stale: item.stale,
        checking: item.checking,
    }
}

fn group_view(group: &AttentionGroup, rows: &[DashboardRow]) -> AttentionGroupView {
    AttentionGroupView {
        heading: heading_of(group.kind),
        items: group.items.iter().map(|item| item_view(item, rows)).collect(),
    }
}
