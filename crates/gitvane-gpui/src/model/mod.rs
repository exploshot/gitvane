mod attention;
mod rows;
pub mod times;

use std::fmt::Display;

use chrono::TimeZone;
use workspace_runtime::dashboard::{DashboardSnapshot, RowPhase, attention_item};
use workspace_runtime::dashboard_filter::{EmptyReason, RecentFilter, select_recents};

pub use attention::{AttentionGroupView, AttentionState, AttentionView};
pub use rows::{ReadySummary, RowBody, RowView, StatusTone};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardModel {
    pub rows: Vec<RowView>,
    pub groups: Vec<AttentionGroupView>,
    pub attention: AttentionState,
    pub refreshing: bool,
    pub recent_failure: Option<String>,
    pub rows_loaded: bool,
    pub empty: Option<EmptyReason>,
    pub total_rows: usize,
    pub status_issue_count: usize,
    pub attention_count: usize,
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
            empty: Some(EmptyReason::Loading),
            total_rows: 0,
            status_issue_count: 0,
            attention_count: 0,
        }
    }

    pub fn from_snapshot<Tz: TimeZone>(
        snapshot: &DashboardSnapshot,
        filter: &RecentFilter,
        zone: &Tz,
    ) -> Self
    where
        Tz::Offset: Display,
    {
        let selection = select_recents(snapshot, filter);
        let rows: Vec<RowView> =
            selection.rows.iter().map(|row| rows::row_view(row, snapshot, zone)).collect();
        let groups: Vec<AttentionGroupView> = attention::group_views(&snapshot.rows);
        let attention = if !groups.is_empty() {
            AttentionState::Groups
        } else if snapshot.checking() {
            AttentionState::Checking
        } else if snapshot.rows.is_empty() {
            AttentionState::Empty
        } else {
            AttentionState::Clear
        };
        let mut local_rows = snapshot.rows.iter().filter(|row| !row.is_remote()).peekable();
        let rows_loaded = snapshot.generation > 0
            && local_rows.peek().is_some()
            && local_rows.all(|row| row.state.phase() != RowPhase::Loading);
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
            empty: selection.empty,
            total_rows: selection.total,
            status_issue_count: snapshot.status_issues().len(),
            attention_count: snapshot
                .rows
                .iter()
                .filter(|row| attention_item(row).is_some())
                .count(),
        }
    }

    pub fn row(&self, path: &str) -> Option<&RowView> {
        self.rows.iter().find(|row| row.path == path)
    }
}
