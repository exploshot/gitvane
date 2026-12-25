use std::path::{Path, PathBuf};

use crate::dashboard::{DashboardRow, DashboardSnapshot};
use crate::dashboard_actions::is_current;
use shared_types::recent_repositories::RecentRepositoryAvailability;

use crate::recent_repositories::{REMOTE_SESSION_EXPIRED_NAME, describe};

pub const RECENT_PREVIEW_LIMIT: usize = store::RECENT_REPOSITORY_LIMIT;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentFilter {
    pub query: String,
    pub current: Option<PathBuf>,
    pub open: Vec<PathBuf>,
    pub show_all: bool,
}

impl RecentFilter {
    fn narrows(&self) -> bool {
        !self.query.is_empty()
    }

    fn lists_every_match(&self) -> bool {
        self.show_all || self.narrows()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyReason {
    Loading,
    NoRepositories,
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

fn matches_query(row: &DashboardRow, needle: &str) -> bool {
    needle.is_empty()
        || display_name(row).to_lowercase().contains(needle)
        || describe(&row.entry).to_lowercase().contains(needle)
}

fn empty_reason(snapshot: &DashboardSnapshot, none_visible: bool) -> Option<EmptyReason> {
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
    Some(EmptyReason::NoMatches)
}

pub fn select_recents<'a>(
    snapshot: &'a DashboardSnapshot,
    filter: &RecentFilter,
) -> RecentSelection<'a> {
    let needle = filter.query.trim().to_lowercase();
    let mut matching: Vec<&DashboardRow> =
        snapshot.rows.iter().filter(|row| matches_query(row, &needle)).collect();
    matching.sort_by_key(|row| !is_current(row, filter.current.as_deref()));
    let limit = if filter.lists_every_match() { matching.len() } else { RECENT_PREVIEW_LIMIT };
    let preview_expanded =
        filter.show_all && !filter.narrows() && matching.len() > RECENT_PREVIEW_LIMIT;
    let open = |row: &DashboardRow| {
        filter.open.iter().any(|tab| tab.as_path() == Path::new(row.open_target()))
    };
    let rows: Vec<&DashboardRow> = matching
        .iter()
        .enumerate()
        .filter(|(index, row)| *index < limit || open(row))
        .map(|(_, row)| *row)
        .collect();
    let preview_truncated = matching.len() > rows.len();
    let empty = empty_reason(snapshot, rows.is_empty());
    RecentSelection { total: snapshot.rows.len(), preview_truncated, preview_expanded, rows, empty }
}
