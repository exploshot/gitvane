use std::path::Path;

use workspace_runtime::dashboard::{
    DashboardRow, DashboardSnapshot, RepositoryReport, RepositorySummary, RowFailureSource,
    RowState, Tracking, UnavailableReason,
};
use workspace_runtime::dashboard_actions::{RecentActions, recent_actions};

use crate::copy;
use crate::model::times;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadySummary {
    pub head: String,
    pub dirty: Option<String>,
    pub conflicts: Option<String>,
    pub sync: String,
    pub checked_at: String,
}

impl ReadySummary {
    pub fn changes(&self) -> String {
        match (&self.conflicts, &self.dirty) {
            (Some(conflicts), Some(dirty)) => format!("{conflicts}{}{dirty}", copy::SEPARATOR),
            (Some(only), None) | (None, Some(only)) => only.clone(),
            (None, None) => copy::CLEAN.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Clean,
    Dirty,
    Conflict,
    Stale,
    Unavailable,
    Loading,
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
pub enum RowTitle {
    Remote(String),
    Directory(String),
    Unnamed(String),
}

impl RowTitle {
    pub fn text(&self) -> &str {
        match self {
            Self::Remote(text) | Self::Directory(text) | Self::Unnamed(text) => text,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowView {
    pub path: String,
    pub title: RowTitle,
    pub status: StatusTone,
    pub opened_at: String,
    pub body: RowBody,
    pub needs_attention: bool,
    pub actions: RecentActions,
    pub failure: Option<RowFailureSource>,
}

pub(crate) fn title_of(row: &DashboardRow) -> RowTitle {
    match (&row.entry.remote, Path::new(&row.entry.path).file_name().and_then(|name| name.to_str()))
    {
        (Some(remote), _) => RowTitle::Remote(remote.label.clone()),
        (None, Some(name)) => RowTitle::Directory(name.to_owned()),
        (None, None) => RowTitle::Unnamed(row.entry.path.clone()),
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

fn ready_summary(report: &RepositoryReport) -> ReadySummary {
    let summary = &report.summary;
    ReadySummary {
        head: head_label(summary),
        dirty: (summary.changed > 0).then(|| copy::changed_files(summary.changed)),
        conflicts: (summary.conflicts > 0).then(|| copy::conflict_files(summary.conflicts)),
        sync: sync_label(summary),
        checked_at: times::checked_label(report.checked_at),
    }
}

fn status_of(body: &RowBody) -> StatusTone {
    match body {
        RowBody::Loading => StatusTone::Loading,
        RowBody::Unavailable(_) | RowBody::RemoteClosed => StatusTone::Unavailable,
        RowBody::Stale(_) => StatusTone::Stale,
        RowBody::Ready(summary) if summary.conflicts.is_some() => StatusTone::Conflict,
        RowBody::Ready(summary) if summary.dirty.is_some() => StatusTone::Dirty,
        RowBody::Ready(_) => StatusTone::Clean,
    }
}

fn body_of(row: &DashboardRow) -> RowBody {
    match &row.state {
        RowState::Loading { previous: None } => RowBody::Loading,
        RowState::Loading { previous: Some(report) } | RowState::Stale { report, .. } => {
            RowBody::Stale(ready_summary(report))
        }
        RowState::Ready(report) => RowBody::Ready(ready_summary(report)),
        RowState::Unavailable(reason) => RowBody::Unavailable(unavailable_copy(reason)),
        RowState::RemoteClosed => RowBody::RemoteClosed,
    }
}

pub(crate) fn row_view(row: &DashboardRow, snapshot: &DashboardSnapshot) -> RowView {
    let body = body_of(row);
    let status = status_of(&body);
    RowView {
        path: row.entry.path.clone(),
        title: title_of(row),
        status,
        opened_at: times::opened_label(row.entry.opened_at),
        body,
        needs_attention: workspace_runtime::dashboard::attention_item(row).is_some(),
        actions: recent_actions(row),
        failure: snapshot.row_failure(row.path()).map(|failure| failure.source),
    }
}
