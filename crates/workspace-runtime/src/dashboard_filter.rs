use std::path::{Path, PathBuf};

use crate::dashboard::{DashboardRow, DashboardSnapshot, RowState};
use crate::dashboard_actions::is_current;
use shared_types::recent_repositories::RecentRepositoryAvailability;

use crate::dashboard_view::ViewFilter;
use crate::recent_repositories::{REMOTE_SESSION_EXPIRED_NAME, describe};

pub const RECENT_PREVIEW_LIMIT: usize = store::RECENT_REPOSITORY_LIMIT;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RecentScope {
    #[default]
    All,
    StatusIssues,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentFilter {
    pub query: String,
    pub scope: RecentScope,
    pub view: ViewFilter,
    pub current: Option<PathBuf>,
    pub open: Vec<PathBuf>,
    pub show_all: bool,
}

impl RecentFilter {
    pub fn scoped(scope: RecentScope) -> Self {
        Self { scope, ..Self::default() }
    }

    fn narrows(&self) -> bool {
        self.scope != RecentScope::All || !self.query.is_empty() || self.view.narrows_repositories()
    }

    fn lists_every_match(&self) -> bool {
        self.show_all || self.narrows()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyReason {
    Loading,
    NoRepositories,
    StatusFilterClear,
    ViewEmpty,
    NoMatches,
}

#[derive(Debug)]
pub struct RecentSelection<'a> {
    pub rows: Vec<&'a DashboardRow>,
    pub total: usize,
    pub preview_truncated: bool,
    pub preview_expanded: bool,
    pub empty: Option<EmptyReason>,
}

pub fn display_name(row: &DashboardRow) -> &str {
    match (
        &row.entry.remote,
        row.entry.availability,
        Path::new(&row.entry.path).file_name().and_then(|name| name.to_str()),
    ) {
        (Some(remote), _, _) => &remote.label,
        (None, Some(RecentRepositoryAvailability::RemoteSessionExpired), _) => {
            REMOTE_SESSION_EXPIRED_NAME
        }
        (None, _, Some(name)) => name,
        (None, _, None) => &row.entry.path,
    }
}

pub fn count_in_scope(snapshot: &DashboardSnapshot, scope: RecentScope) -> usize {
    snapshot.rows.iter().filter(|row| in_scope(row, scope)).count()
}

fn in_scope(row: &DashboardRow, scope: RecentScope) -> bool {
    match scope {
        RecentScope::All => true,
        RecentScope::StatusIssues => matches!(row.state, RowState::Unavailable(_)),
    }
}

fn matches_query(row: &DashboardRow, needle: &str) -> bool {
    needle.is_empty()
        || display_name(row).to_lowercase().contains(needle)
        || describe(&row.entry).to_lowercase().contains(needle)
}

fn empty_reason(
    snapshot: &DashboardSnapshot,
    scope: RecentScope,
    view_total: usize,
    scope_total: usize,
    none_visible: bool,
) -> Option<EmptyReason> {
    if snapshot.rows.is_empty() {
        return Some(if snapshot.generation == 0 || snapshot.refreshing {
            EmptyReason::Loading
        } else {
            EmptyReason::NoRepositories
        });
    }
    if !none_visible {
        return None;
    }
    if view_total == 0 {
        return Some(EmptyReason::ViewEmpty);
    }
    Some(match scope {
        RecentScope::StatusIssues if scope_total == 0 => EmptyReason::StatusFilterClear,
        RecentScope::All | RecentScope::StatusIssues => EmptyReason::NoMatches,
    })
}

pub fn select_recents<'a>(
    snapshot: &'a DashboardSnapshot,
    filter: &RecentFilter,
) -> RecentSelection<'a> {
    let viewed: Vec<&DashboardRow> = filter.view.rows(snapshot);
    let scoped: Vec<&DashboardRow> =
        viewed.iter().copied().filter(|row| in_scope(row, filter.scope)).collect();
    let needle = filter.query.trim().to_lowercase();
    let mut matching: Vec<&DashboardRow> =
        scoped.iter().copied().filter(|row| matches_query(row, &needle)).collect();
    matching.sort_by_key(|row| !is_current(row, filter.current.as_deref()));
    let limit = if filter.lists_every_match() { matching.len() } else { RECENT_PREVIEW_LIMIT };
    let preview_truncated = matching.len() > limit;
    let preview_expanded =
        filter.show_all && !filter.narrows() && matching.len() > RECENT_PREVIEW_LIMIT;
    let rows: Vec<&DashboardRow> = matching.iter().copied().take(limit).collect();
    let empty = empty_reason(snapshot, filter.scope, viewed.len(), scoped.len(), rows.is_empty());
    RecentSelection { total: snapshot.rows.len(), preview_truncated, preview_expanded, rows, empty }
}
