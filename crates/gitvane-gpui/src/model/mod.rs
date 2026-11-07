mod attention;
mod rows;
mod times;

use workspace_runtime::dashboard::{DashboardSnapshot, RowPhase};
use workspace_runtime::dashboard_filter::{EmptyReason, RecentFilter, select_recents};

pub use attention::{AttentionGroupView, AttentionState, AttentionView};
pub use rows::{ReadySummary, RowBody, RowTitle, RowView, StatusTone};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardModel {
    pub rows: Vec<RowView>,
    pub groups: Vec<AttentionGroupView>,
    pub attention: AttentionState,
    pub refreshing: bool,
    pub recent_failure: Option<String>,
    pub rows_loaded: bool,
    pub empty: Option<EmptyReason>,
    pub more_available: bool,
    pub status_issue_count: usize,
    pub attention_count: usize,
    pub total_rows: usize,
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
            more_available: false,
            status_issue_count: 0,
            attention_count: 0,
            total_rows: 0,
        }
    }

    pub fn from_snapshot(snapshot: &DashboardSnapshot, filter: &RecentFilter) -> Self {
        let selection = select_recents(snapshot, filter);
        let rows: Vec<RowView> =
            selection.rows.iter().map(|row| rows::row_view(row, snapshot)).collect();
        let groups: Vec<AttentionGroupView> = attention::group_views(&snapshot.rows);
        let groups_total: usize = groups.iter().map(|group| group.items.len()).sum();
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
            more_available: selection.more_available,
            status_issue_count: snapshot.status_issues().len(),
            attention_count: groups_total,
            total_rows: selection.total,
        }
    }

    pub fn row(&self, path: &str) -> Option<&RowView> {
        self.rows.iter().find(|row| row.path == path)
    }
}
