use std::time::SystemTime;

use shared_types::RepositoryStatus;
use shared_types::recent_repositories::RecentRepositoryEntry;
use workspace_runtime::dashboard::{
    BranchState, DashboardRow, DashboardSnapshot, RepositoryReport, RowState, UnavailableReason,
};
use workspace_runtime::dashboard_filter::{
    EmptyReason, RECENT_PREVIEW_LIMIT, RecentFilter, RecentScope, select_recents,
};

const ROW_COUNT: usize = RECENT_PREVIEW_LIMIT + 4;

fn entry(index: usize) -> RecentRepositoryEntry {
    RecentRepositoryEntry {
        path: format!("/work/repo-{index}"),
        opened_at: index as i64,
        availability: None,
        remote: None,
    }
}

fn report() -> RepositoryReport {
    RepositoryReport::new(
        RepositoryStatus {
            head: Some("main".to_owned()),
            head_sha: Some("a".repeat(40)),
            detached: false,
            merge_state: None,
            entries: Vec::new(),
        },
        BranchState::Loaded(Vec::new()),
        SystemTime::UNIX_EPOCH,
    )
}

fn snapshot(unavailable_every: usize) -> DashboardSnapshot {
    let rows = (0..ROW_COUNT)
        .map(|index| DashboardRow {
            entry: entry(index),
            state: if index % unavailable_every == 0 {
                RowState::Unavailable(UnavailableReason::Missing)
            } else {
                RowState::Ready(report())
            },
        })
        .collect();
    DashboardSnapshot { generation: 1, rows, ..DashboardSnapshot::default() }
}

#[test]
fn preview_caps_the_default_list_and_all_lists_every_row() {
    let snapshot = snapshot(usize::MAX);
    assert_eq!(snapshot.rows.len(), ROW_COUNT);
    let preview = select_recents(&snapshot, &RecentFilter::default());
    assert_eq!(preview.rows.len(), RECENT_PREVIEW_LIMIT);
    assert!(preview.more_available);
    let all = select_recents(&snapshot, &RecentFilter::showing_all());
    assert_eq!(all.rows.len(), ROW_COUNT);
    assert!(!all.more_available);
}

#[test]
fn query_matches_name_and_path_case_insensitively_and_ignores_the_cap() {
    let snapshot = snapshot(usize::MAX);
    let filter = RecentFilter { query: " REPO-1 ".to_owned(), ..RecentFilter::default() };
    let expected = snapshot.rows.iter().filter(|row| row.entry.path.contains("repo-1")).count();
    assert!(expected > 1);
    let selection = select_recents(&snapshot, &filter);
    assert_eq!(selection.rows.len(), expected);
    assert_eq!(selection.empty, None);
}

#[test]
fn status_issue_scope_keeps_only_unavailable_rows() {
    let snapshot = snapshot(3);
    let expected = snapshot.status_issues().len();
    assert!(expected > 0 && expected < ROW_COUNT);
    let selection = select_recents(&snapshot, &RecentFilter::scoped(RecentScope::StatusIssues));
    assert_eq!(selection.rows.len(), expected);
    assert_eq!(selection.scope_total, expected);
}

#[test]
fn clear_status_scope_reports_the_clear_reason() {
    let snapshot = snapshot(usize::MAX);
    let selection = select_recents(&snapshot, &RecentFilter::scoped(RecentScope::StatusIssues));
    assert!(selection.rows.is_empty());
    assert_eq!(selection.empty, Some(EmptyReason::StatusFilterClear));
}

#[test]
fn query_without_matches_reports_no_matches() {
    let snapshot = snapshot(usize::MAX);
    let filter = RecentFilter { query: "absent".to_owned(), ..RecentFilter::default() };
    let selection = select_recents(&snapshot, &filter);
    assert!(selection.rows.is_empty());
    assert_eq!(selection.empty, Some(EmptyReason::NoMatches));
}

#[test]
fn empty_snapshot_distinguishes_loading_from_no_repositories() {
    let loading = DashboardSnapshot::default();
    assert_eq!(
        select_recents(&loading, &RecentFilter::default()).empty,
        Some(EmptyReason::Loading)
    );
    let loaded = DashboardSnapshot { generation: 1, ..DashboardSnapshot::default() };
    assert_eq!(
        select_recents(&loaded, &RecentFilter::default()).empty,
        Some(EmptyReason::NoRepositories)
    );
}
