use std::path::Path;

use crate::dashboard::{DashboardRow, DashboardSnapshot, RowState, attention_item};
use shared_types::recent_repositories::RecentRepositoryAvailability;

use crate::dashboard_view::ViewFilter;
use crate::recent_repositories::{REMOTE_SESSION_EXPIRED_NAME, describe};

pub const RECENT_PREVIEW_LIMIT: usize = store::RECENT_REPOSITORY_LIMIT;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RecentScope {
    #[default]
    All,
    StatusIssues,
    AttentionOnly,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentFilter {
    pub query: String,
    pub scope: RecentScope,
    pub view: ViewFilter,
}

impl RecentFilter {
    pub fn scoped(scope: RecentScope) -> Self {
        Self { scope, ..Self::default() }
    }

    fn lists_every_match(&self) -> bool {
        self.scope != RecentScope::All || !self.query.is_empty() || self.view.narrows_repositories()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyReason {
    Loading,
    NoRepositories,
    AttentionChecking,
    StatusFilterClear,
    AttentionClear,
    AttentionPartiallyClear,
    AttentionUnavailable,
    ViewEmpty,
    NoMatches,
}

#[derive(Debug)]
pub struct RecentSelection<'a> {
    pub rows: Vec<&'a DashboardRow>,
    pub total: usize,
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
        RecentScope::AttentionOnly => attention_item(row).is_some(),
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
    let has_status = snapshot.rows.iter().any(|row| row.summary().is_some());
    Some(match scope {
        RecentScope::AttentionOnly if snapshot.checking() => EmptyReason::AttentionChecking,
        RecentScope::StatusIssues if scope_total == 0 => EmptyReason::StatusFilterClear,
        RecentScope::AttentionOnly if scope_total == 0 && snapshot.valid() => {
            EmptyReason::AttentionClear
        }
        RecentScope::AttentionOnly if scope_total == 0 && has_status => {
            EmptyReason::AttentionPartiallyClear
        }
        RecentScope::AttentionOnly if scope_total == 0 => EmptyReason::AttentionUnavailable,
        RecentScope::All | RecentScope::StatusIssues | RecentScope::AttentionOnly => {
            EmptyReason::NoMatches
        }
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
    let matching: Vec<&DashboardRow> =
        scoped.iter().copied().filter(|row| matches_query(row, &needle)).collect();
    let limit = if filter.lists_every_match() { matching.len() } else { RECENT_PREVIEW_LIMIT };
    let rows: Vec<&DashboardRow> = matching.iter().copied().take(limit).collect();
    let empty = empty_reason(snapshot, filter.scope, viewed.len(), scoped.len(), rows.is_empty());
    RecentSelection { total: snapshot.rows.len(), rows, empty }
}
