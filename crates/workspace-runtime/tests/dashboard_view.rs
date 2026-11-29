use std::time::SystemTime;

use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use workspace_runtime::dashboard::{
    BranchState, DashboardRow, DashboardSnapshot, RepositoryReport, RowState, UnavailableReason,
};
use workspace_runtime::dashboard_view::{Count, DashboardSummary};

const CLEAN: &str = "/work/clean";
const DIRTY: &str = "/work/dirty";
const MISSING: &str = "/work/missing";

fn entry(path: &str) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_owned(), opened_at: 1, availability: None, remote: None }
}

fn report(entries: Vec<StatusEntry>) -> RepositoryReport {
    RepositoryReport::new(
        RepositoryStatus {
            head: Some("main".to_owned()),
            head_sha: Some("a".repeat(40)),
            detached: false,
            merge_state: None,
            entries,
        },
        BranchState::Loaded(Vec::new()),
        SystemTime::UNIX_EPOCH,
    )
}

fn modified() -> StatusEntry {
    StatusEntry {
        path: "file.txt".to_owned(),
        index_status: WorkingTreeStatus::Unmodified,
        worktree_status: WorkingTreeStatus::Modified,
        orig_path: None,
    }
}

fn row(path: &str, state: RowState) -> DashboardRow {
    DashboardRow { entry: entry(path), state }
}

fn snapshot(refreshing: bool) -> DashboardSnapshot {
    DashboardSnapshot {
        generation: 1,
        refreshing,
        rows: vec![
            row(CLEAN, RowState::Ready(report(Vec::new()))),
            row(DIRTY, RowState::Ready(report(vec![modified()]))),
            row(MISSING, RowState::Unavailable(UnavailableReason::Missing)),
        ],
        ..DashboardSnapshot::default()
    }
}

#[test]
fn summary_counts_checked_attention_and_unavailable_rows() {
    let summary = DashboardSummary::from_snapshot(&snapshot(false));
    assert_eq!((summary.total, summary.ready), (3, 2));
    assert_eq!(summary.attention, 2);
    assert_eq!(summary.repositories(), Count::Known(3));
    assert_eq!(summary.attention_count(), Count::Known(2));
}

#[test]
fn summary_is_unknown_before_any_status_and_while_refreshing_nothing_ready() {
    let empty = DashboardSnapshot { refreshing: true, ..DashboardSnapshot::default() };
    let summary = DashboardSummary::from_snapshot(&empty);
    assert_eq!(summary.repositories(), Count::Unknown);
    assert_eq!(summary.attention_count(), Count::Unknown);
}

#[test]
fn fully_ready_clean_snapshot_reports_zero_attention() {
    let mut clean = snapshot(false);
    clean.rows = vec![row(CLEAN, RowState::Ready(report(Vec::new())))];
    let summary = DashboardSummary::from_snapshot(&clean);
    assert_eq!(summary.attention_count(), Count::Known(0));
}
