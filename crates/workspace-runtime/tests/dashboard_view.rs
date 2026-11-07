use std::time::SystemTime;

use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use workspace_runtime::dashboard::{
    BranchState, DashboardRow, DashboardSnapshot, RepositoryReport, RowState, UnavailableReason,
};
use workspace_runtime::dashboard_view::{
    AttentionCoverage, Count, DashboardSummary, ViewFilter,
};

const CLEAN: &str = "/work/clean";
const DIRTY: &str = "/work/dirty";
const MISSING: &str = "/work/missing";
const EXPECTED_FILTERS: usize = 4;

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

fn paths(rows: Vec<&DashboardRow>) -> Vec<String> {
    rows.into_iter().map(|row| row.path().to_owned()).collect()
}

#[test]
fn every_filter_is_enumerated_and_only_attention_narrows_recents() {
    assert_eq!(ViewFilter::ALL.len(), EXPECTED_FILTERS);
    let snapshot = snapshot(false);
    let mut narrowing = 0;
    for filter in ViewFilter::ALL {
        let visible = paths(filter.rows(&snapshot));
        if filter.narrows_repositories() {
            narrowing += 1;
            assert_eq!(visible, vec![DIRTY.to_owned()], "{filter:?}");
        } else {
            assert_eq!(visible.len(), snapshot.rows.len(), "{filter:?}");
        }
    }
    assert_eq!(narrowing, 1);
}

#[test]
fn attention_groups_only_hold_visible_rows_for_every_filter() {
    let snapshot = snapshot(false);
    let mut populated = 0;
    for filter in ViewFilter::ALL {
        let visible = paths(filter.rows(&snapshot));
        for group in filter.groups(&snapshot) {
            assert!(!group.items.is_empty());
            for item in group.items {
                populated += 1;
                assert!(visible.contains(&item.path), "{filter:?}");
            }
        }
    }
    assert!(populated >= ViewFilter::ALL.len());
}

#[test]
fn summary_counts_checked_attention_and_unavailable_rows() {
    let summary = DashboardSummary::from_snapshot(&snapshot(false));
    assert_eq!((summary.total, summary.ready, summary.unavailable), (3, 2, 1));
    assert_eq!(summary.attention, 1);
    assert_eq!(summary.repositories(), Count::Known(3));
    assert_eq!(summary.attention_count(), Count::Known(1));
    assert_eq!(summary.attention_coverage(), AttentionCoverage::Partial { checked: 2 });
    for filter in ViewFilter::ALL {
        assert!(summary.selectable(filter), "{filter:?}");
    }
}

#[test]
fn summary_is_unknown_before_any_status_and_while_refreshing_nothing_ready() {
    let empty = DashboardSnapshot { refreshing: true, ..DashboardSnapshot::default() };
    let summary = DashboardSummary::from_snapshot(&empty);
    assert_eq!(summary.repositories(), Count::Unknown);
    assert_eq!(summary.attention_count(), Count::Unknown);
    assert_eq!(summary.attention_coverage(), AttentionCoverage::Refreshing);
    assert!(!summary.selectable(ViewFilter::Repositories));
    assert!(!summary.selectable(ViewFilter::Attention));
}

#[test]
fn fully_ready_clean_snapshot_reports_complete_coverage_and_zero_attention() {
    let mut clean = snapshot(false);
    clean.rows = vec![row(CLEAN, RowState::Ready(report(Vec::new())))];
    let summary = DashboardSummary::from_snapshot(&clean);
    assert_eq!(summary.attention_count(), Count::Known(0));
    assert_eq!(summary.attention_coverage(), AttentionCoverage::Complete { total: 1 });
    assert!(!summary.selectable(ViewFilter::Attention));
}
