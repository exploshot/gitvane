use chrono::Utc;
use gitvane_gpui::model::DashboardModel;
use shared_types::RepositoryStatus;
use shared_types::recent_repositories::{
    RecentRemoteRepository, RecentRepositoryAvailability, RecentRepositoryEntry,
};
use workspace_runtime::dashboard::{
    BranchState, DashboardRow, DashboardSnapshot, RepositoryReport, RowState,
};
use workspace_runtime::dashboard_filter::RecentFilter;
use workspace_runtime::recent_repositories::describe;

const REMOTE_PATH: &str = "ssh://builder.test:2222/srv/work";
const EXPIRED_PATH: &str = "ssh://session-0123456789abcdef/srv/work";
const LOCAL_PATH: &str = "/work/local";
const ROW_COUNT: usize = 3;

fn entry(
    path: &str,
    availability: Option<RecentRepositoryAvailability>,
    remote: Option<RecentRemoteRepository>,
) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_owned(), opened_at: 1, availability, remote }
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
        std::time::SystemTime::UNIX_EPOCH,
    )
}

fn snapshot() -> DashboardSnapshot {
    let remote = RecentRemoteRepository {
        host: "builder.test".to_owned(),
        port: Some(2222),
        remote_path: "/srv/work".to_owned(),
        label: "work".to_owned(),
    };
    let entries = [
        entry(REMOTE_PATH, None, Some(remote)),
        entry(EXPIRED_PATH, Some(RecentRepositoryAvailability::RemoteSessionExpired), None),
        entry(LOCAL_PATH, None, None),
    ];
    let rows = entries
        .into_iter()
        .map(|entry| DashboardRow { entry, state: RowState::Ready(report()) })
        .collect();
    DashboardSnapshot { generation: 1, rows, ..DashboardSnapshot::default() }
}

fn model_for(snapshot: &DashboardSnapshot, query: &str) -> DashboardModel {
    let filter = RecentFilter { query: query.to_owned(), ..RecentFilter::default() };
    DashboardModel::from_snapshot(snapshot, &filter, &Utc)
}

#[test]
fn card_display_path_is_what_search_matches() {
    let snapshot = snapshot();
    let all = model_for(&snapshot, "");
    assert_eq!(all.rows.len(), ROW_COUNT);
    for row in &all.rows {
        let source = snapshot.row(&row.path).expect("row from snapshot");
        assert_eq!(row.display_path, describe(&source.entry));
        let matched = model_for(&snapshot, &row.display_path);
        assert!(matched.rows.iter().any(|candidate| candidate.path == row.path));
    }
}

#[test]
fn expired_session_hex_is_neither_shown_nor_searchable() {
    let snapshot = snapshot();
    let all = model_for(&snapshot, "");
    let expired = all.row(EXPIRED_PATH).expect("expired row");
    assert!(!expired.display_path.contains("0123456789abcdef"));
    assert!(model_for(&snapshot, "0123456789abcdef").rows.is_empty());
    assert!(model_for(&snapshot, "ssh://builder").rows.is_empty());
}
