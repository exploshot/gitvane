use std::time::SystemTime;

use chrono::Utc;
use gitvane_gpui::copy;
use gitvane_gpui::model::{AttentionGroupView, DashboardModel};
use shared_types::recent_repositories::RecentRepositoryEntry;
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use workspace_runtime::dashboard::{
    AttentionKind, BranchState, DashboardRow, DashboardSnapshot, RepositoryReport, RowState,
    UnavailableReason,
};
use workspace_runtime::dashboard_filter::{EmptyReason, RecentFilter};
use workspace_runtime::dashboard_view::ViewFilter;

const CLEAN: &str = "/work/clean";
const DIRTY: &str = "/work/dirty";
const GONE: &str = "/work/gone";

fn entry(path: &str) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_owned(), opened_at: 1, availability: None, remote: None }
}

fn ready(entries: Vec<StatusEntry>) -> RowState {
    RowState::Ready(RepositoryReport::new(
        RepositoryStatus {
            head: Some("main".to_owned()),
            head_sha: Some("a".repeat(40)),
            detached: false,
            merge_state: None,
            entries,
        },
        BranchState::Loaded(Vec::new()),
        Ok(git_engine::InProgressOperations::default()),
        SystemTime::UNIX_EPOCH,
    ))
}

fn model_for(snapshot: &DashboardSnapshot, view: ViewFilter) -> DashboardModel {
    DashboardModel::from_snapshot(snapshot, &RecentFilter { view, ..RecentFilter::default() }, &Utc)
}

fn snapshot() -> DashboardSnapshot {
    let modified = StatusEntry {
        path: "file.txt".to_owned(),
        index_status: WorkingTreeStatus::Unmodified,
        worktree_status: WorkingTreeStatus::Modified,
        orig_path: None,
    };
    DashboardSnapshot {
        generation: 1,
        rows: vec![
            DashboardRow { entry: entry(CLEAN), state: ready(Vec::new()) },
            DashboardRow { entry: entry(DIRTY), state: ready(vec![modified]) },
        ],
        ..DashboardSnapshot::default()
    }
}

#[test]
fn attention_filter_narrows_recents_and_attention_and_selects_its_tab() {
    let snapshot = snapshot();
    let everything = model_for(&snapshot, ViewFilter::Repositories);
    let narrowed = model_for(&snapshot, ViewFilter::Attention);
    assert_eq!(everything.rows.len(), snapshot.rows.len());
    let paths: Vec<&str> = narrowed.rows.iter().map(|row| row.path.as_str()).collect();
    assert_eq!(paths, vec![DIRTY]);
    let items: usize = narrowed.groups.iter().map(|group| group.items.len()).sum();
    assert_eq!(items, 1);
    let selected: Vec<ViewFilter> =
        narrowed.tabs.iter().filter(|tab| tab.selected).map(|tab| tab.filter).collect();
    assert_eq!(selected, vec![ViewFilter::Attention]);
}

#[test]
fn tabs_cover_every_filter_with_counts_and_unknown_pull_request_chips() {
    let model = model_for(&snapshot(), ViewFilter::Repositories);
    let filters: Vec<ViewFilter> = model.tabs.iter().map(|tab| tab.filter).collect();
    assert_eq!(filters, ViewFilter::ALL.to_vec());
    let by = |filter: ViewFilter| model.tabs.iter().find(|tab| tab.filter == filter).cloned();
    let repositories = by(ViewFilter::Repositories);
    assert_eq!(repositories.as_ref().map(|tab| tab.count.as_str()), Some("2"));
    assert_eq!(
        repositories.as_ref().map(|tab| tab.detail.clone()),
        Some(copy::repositories_checked(2, 2))
    );
    assert_eq!(by(ViewFilter::Attention).as_ref().map(|tab| tab.count.as_str()), Some("1"));
    for filter in [ViewFilter::AwaitingReview, ViewFilter::Authored] {
        let tab = by(filter);
        assert_eq!(tab.as_ref().map(|tab| tab.count.as_str()), Some(copy::UNKNOWN));
        assert_eq!(tab.as_ref().map(|tab| tab.detail.as_str()), Some(copy::UNKNOWN));
        assert_eq!(tab.map(|tab| tab.enabled), Some(false));
    }
    let enabled: Vec<ViewFilter> =
        model.tabs.iter().filter(|tab| tab.enabled).map(|tab| tab.filter).collect();
    assert_eq!(enabled, vec![ViewFilter::Repositories, ViewFilter::Attention]);
}

#[test]
fn every_filter_selects_exactly_its_own_tab() {
    let snapshot = snapshot();
    for filter in ViewFilter::ALL {
        let model = model_for(&snapshot, filter);
        let selected: Vec<ViewFilter> =
            model.tabs.iter().filter(|tab| tab.selected).map(|tab| tab.filter).collect();
        assert_eq!(selected, vec![filter]);
    }
}

#[test]
fn filter_with_no_matching_rows_reports_filter_empty_not_no_repositories() {
    let mut clean = snapshot();
    clean.rows.retain(|row| row.path() == CLEAN);
    let filtered = model_for(&clean, ViewFilter::Attention);
    assert!(filtered.rows.is_empty());
    assert_eq!(filtered.empty, Some(EmptyReason::ViewEmpty));
    let everything = model_for(&clean, ViewFilter::Repositories);
    assert_eq!(everything.empty, None);
    let settled = DashboardSnapshot { generation: 1, ..DashboardSnapshot::default() };
    let none = model_for(&settled, ViewFilter::Attention);
    assert_eq!(none.empty, Some(EmptyReason::NoRepositories));
}

#[test]
fn unavailable_rows_are_counted_and_listed_for_reopen() {
    let mut snapshot = snapshot();
    snapshot.rows.push(DashboardRow {
        entry: entry(GONE),
        state: RowState::Unavailable(UnavailableReason::AccessNeeded),
    });
    let model = model_for(&snapshot, ViewFilter::Repositories);
    let unavailable: Vec<&AttentionGroupView> =
        model.groups.iter().filter(|group| group.kind == AttentionKind::Unavailable).collect();
    assert_eq!(unavailable.len(), 1);
    let items = &unavailable[0].items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].path, GONE);
    assert_eq!(items[0].button, copy::REOPEN);
    assert_eq!(items[0].label, copy::ACCESS_NEEDED);
    assert_eq!(unavailable[0].heading, copy::ATTENTION_UNAVAILABLE);
    let attention = model.tabs.iter().find(|tab| tab.filter == ViewFilter::Attention);
    assert_eq!(attention.map(|tab| tab.count.as_str()), Some("2"));
    let narrowed = model_for(&snapshot, ViewFilter::Attention);
    let paths: Vec<&str> = narrowed.rows.iter().map(|row| row.path.as_str()).collect();
    assert_eq!(paths, vec![DIRTY, GONE]);
}
