mod attention;
mod rows;
mod summary;

use workspace_runtime::dashboard::{DashboardSnapshot, RowPhase};
use workspace_runtime::dashboard_view::{DashboardSummary, ViewFilter};

pub use attention::{AttentionGroupView, AttentionState, AttentionView};
pub use rows::{ReadySummary, RowBody, RowTitle, RowView};
pub use summary::SummaryTabView;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardModel {
    pub filter: ViewFilter,
    pub tabs: Vec<SummaryTabView>,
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
            filter: ViewFilter::default(),
            tabs: summary::summary_tabs(
                &DashboardSummary::from_snapshot(&DashboardSnapshot::default()),
                ViewFilter::default(),
            ),
            rows: Vec::new(),
            groups: Vec::new(),
            attention: AttentionState::Empty,
            refreshing: false,
            recent_failure: None,
            rows_loaded: false,
        }
    }

    pub fn from_snapshot(snapshot: &DashboardSnapshot, filter: ViewFilter) -> Self {
        let visible = filter.rows(snapshot);
        let rows: Vec<RowView> =
            visible.iter().map(|row| rows::row_view(row, snapshot)).collect();
        let groups: Vec<AttentionGroupView> = attention::group_views(snapshot, filter);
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
            filter,
            tabs: summary::summary_tabs(&DashboardSummary::from_snapshot(snapshot), filter),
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
