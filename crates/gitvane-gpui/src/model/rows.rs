use std::fmt::Display;
use std::path::{Path, PathBuf};

use chrono::TimeZone;
use texts::errors::shown;
use workspace_runtime::dashboard::{
    DashboardRow, DashboardSnapshot, RepositoryReport, RepositorySummary, RowFailureSource,
    RowState, Tracking, UnavailableReason,
};
use workspace_runtime::dashboard_actions::{RecentActions, recent_actions};
use workspace_runtime::dashboard_filter::display_name;
use workspace_runtime::recent_repositories::describe;

use crate::copy;
use crate::model::OperationKind;
use crate::model::times;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadySummary {
    pub head: String,
    pub dirty: Option<String>,
    pub conflicts: Option<String>,
    pub unsynced: Option<String>,
    pub behind: Option<u32>,
    pub changed: usize,
    pub operation: Option<&'static str>,
    pub checked_at: String,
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
    Unavailable(String),
    Remote { live: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowView {
    pub path: String,
    pub title: String,
    pub display_path: String,
    pub host: Option<String>,
    pub status: StatusTone,
    pub body: RowBody,
    pub actions: RecentActions,
    pub failure: Option<RowFailureSource>,
    pub last_opened: Option<String>,
    pub open_tab: bool,
    pub recorded: bool,
}

pub(crate) fn title_of(row: &DashboardRow) -> String {
    shown(display_name(row)).to_owned()
}

pub(crate) fn unavailable_copy(reason: &UnavailableReason) -> &'static str {
    match reason {
        UnavailableReason::Missing => copy::MISSING_PATH.as_str(),
        UnavailableReason::InvalidRepository => copy::INVALID_REPOSITORY.as_str(),
        UnavailableReason::PermissionDenied => copy::PERMISSION_DENIED.as_str(),
        UnavailableReason::IdentityChanged => copy::IDENTITY_CHANGED.as_str(),
        UnavailableReason::RemoteSessionExpired => copy::REMOTE_SESSION_EXPIRED.as_str(),
        UnavailableReason::RemoteHostUnreachable => copy::REMOTE_HOST_UNREACHABLE.as_str(),
        UnavailableReason::AccessNeeded => copy::ACCESS_NEEDED.as_str(),
        UnavailableReason::RestoreFailed(_) => copy::ACCESS_RESTORE_FAILED.as_str(),
        UnavailableReason::RestoreTimedOut => copy::RESTORE_TIMED_OUT.as_str(),
        UnavailableReason::AccessUnavailable(_) => copy::ACCESS_UNAVAILABLE.as_str(),
        UnavailableReason::StatusUnavailable(_) => copy::STATUS_UNAVAILABLE.as_str(),
        UnavailableReason::NotChecked => copy::NOT_CHECKED.as_str(),
    }
}

fn head_label(summary: &RepositorySummary) -> String {
    if summary.jujutsu {
        return copy::JUJUTSU_HEAD.as_str().to_owned();
    }
    match (&summary.head, summary.detached) {
        (_, true) => copy::DETACHED_HEAD.as_str().to_owned(),
        (Some(head), false) if summary.unborn => copy::unborn_branch_label(head),
        (Some(head), false) => head.clone(),
        (None, false) => copy::COMMON_NO_COMMITS_YET.to_owned(),
    }
}

fn unsynced_label(summary: &RepositorySummary) -> Option<String> {
    match (summary.tracking, summary.ahead) {
        (Tracking::NoUpstream, _) => Some(copy::NO_UPSTREAM.to_owned()),
        (Tracking::Upstream, Some(ahead)) if ahead > 0 => Some(copy::ahead(ahead)),
        (Tracking::Upstream, Some(_)) if summary.behind == Some(0) => {
            Some(copy::SYNCHRONIZED.to_owned())
        }
        (Tracking::Upstream | Tracking::Unknown | Tracking::Detached, _) => None,
    }
}

fn operation_of(report: &RepositoryReport) -> Option<OperationKind> {
    match report.summary.operations {
        Some(progress) => OperationKind::from_flags(
            progress.rebasing,
            progress.cherry_picking,
            progress.reverting,
            progress.merging,
        ),
        None => report.status.merge_state.is_some().then_some(OperationKind::Merge),
    }
}

fn ready_summary<Tz: TimeZone>(report: &RepositoryReport, zone: &Tz) -> ReadySummary
where
    Tz::Offset: Display,
{
    let summary = &report.summary;
    ReadySummary {
        head: head_label(summary),
        dirty: (summary.changed > 0).then(|| copy::changed_files(summary.changed)),
        conflicts: (summary.conflicts > 0).then(|| copy::conflict_files(summary.conflicts)),
        unsynced: unsynced_label(summary),
        behind: summary.behind.filter(|count| *count > 0),
        changed: summary.changed,
        operation: operation_of(report).map(OperationKind::job_label),
        checked_at: times::checked_label(report.checked_at, zone),
    }
}

fn status_of(body: &RowBody) -> StatusTone {
    match body {
        RowBody::Loading => StatusTone::Loading,
        RowBody::Unavailable(_) | RowBody::Remote { live: false } => StatusTone::Unavailable,
        RowBody::Stale(_) => StatusTone::Stale,
        RowBody::Ready(summary) if summary.conflicts.is_some() => StatusTone::Conflict,
        RowBody::Ready(summary) if summary.dirty.is_some() => StatusTone::Dirty,
        RowBody::Ready(_) | RowBody::Remote { live: true } => StatusTone::Clean,
    }
}

fn body_of<Tz: TimeZone>(row: &DashboardRow, zone: &Tz) -> RowBody
where
    Tz::Offset: Display,
{
    match &row.state {
        RowState::Loading { previous: None } => RowBody::Loading,
        RowState::Loading { previous: Some(report) } | RowState::Ready(report) => {
            RowBody::Ready(ready_summary(report, zone))
        }
        RowState::Stale { report, .. } => RowBody::Stale(ready_summary(report, zone)),
        RowState::Unavailable(UnavailableReason::PermissionDenied) => {
            RowBody::Unavailable(copy::folder_denied(&row.entry.path))
        }
        RowState::Unavailable(reason) => RowBody::Unavailable(unavailable_copy(reason).to_owned()),
        RowState::Remote { live } => RowBody::Remote { live: *live },
    }
}

pub(crate) fn row_view<Tz: TimeZone>(
    row: &DashboardRow,
    snapshot: &DashboardSnapshot,
    current: Option<&Path>,
    open: &[PathBuf],
    zone: &Tz,
) -> RowView
where
    Tz::Offset: Display,
{
    let body = body_of(row, zone);
    let status = status_of(&body);
    RowView {
        path: row.entry.path.clone(),
        title: title_of(row),
        display_path: copy::home_relative(shown(&describe(&row.entry))),
        host: row.entry.remote.as_ref().map(|remote| remote.host.clone()),
        status,
        body,
        actions: recent_actions(row, current),
        failure: snapshot.row_failure(row.path()).map(|failure| failure.source),
        last_opened: times::opened_label(row.entry.opened_at, zone),
        open_tab: open.iter().any(|tab| tab.as_path() == Path::new(row.open_target())),
        recorded: snapshot.unrecorded(row.path()).is_none(),
    }
}
