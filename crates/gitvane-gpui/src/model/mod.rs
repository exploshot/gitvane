mod attention;
mod pull_requests;
mod rows;

use workspace_runtime::dashboard::{DashboardSnapshot, RowPhase};

pub use attention::{AttentionGroupView, AttentionState, AttentionView};
pub use pull_requests::{
    PillView, PullRequestCardState, PullRequestCardView, PullRequestGroupView, PullRequestRowView,
    filter_label, is_browsable, notice_text, updated_ago,
};
pub use rows::{ReadySummary, RowBody, RowTitle, RowView};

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
        let rows: Vec<RowView> =
            snapshot.rows.iter().map(|row| rows::row_view(row, snapshot)).collect();
        let groups: Vec<AttentionGroupView> = attention::group_views(&snapshot.rows);
        let attention = if !groups.is_empty() {
            AttentionState::Groups
        } else if snapshot.checking() {
            AttentionState::Checking
        } else if rows.is_empty() {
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
        }
    }

    pub fn row(&self, path: &str) -> Option<&RowView> {
        self.rows.iter().find(|row| row.path == path)
    }
}
