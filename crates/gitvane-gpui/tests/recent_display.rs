use std::collections::HashMap;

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
use workspace_runtime::recent_repositories::{
    REMOTE_SESSION_EXPIRED_NAME, RemoteSessions, classify, describe,
};

const REMOTE_PATH: &str = "remote://builder.test/srv/work?port=2222";
const SESSION_HEX_LENGTH: usize = 64;
const GRANT_LENGTH: usize = 32;
const GRANT_ID: &str = "a";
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
        Ok(git_engine::InProgressOperations::default()),
        std::time::SystemTime::UNIX_EPOCH,
    )
}

fn expired_session_entry() -> RecentRepositoryEntry {
    let session = "e".repeat(SESSION_HEX_LENGTH);
    let incarnation = "3".repeat(SESSION_HEX_LENGTH);
    let path = format!(
        "remote://{SESSION_HEX_LENGTH}-{session}-{incarnation}/{}",
        GRANT_ID.repeat(GRANT_LENGTH)
    );
    let mut entries = vec![entry(&path, None, None)];
    classify(&mut entries, &HashMap::new(), &RemoteSessions::process_without_sessions())
        .expect("classify the expired session");
    entries.remove(0)
}

fn snapshot() -> DashboardSnapshot {
    let remote = RecentRemoteRepository {
        host: "builder.test".to_owned(),
        port: Some(2222),
        remote_path: "/srv/work".to_owned(),
        label: "work".to_owned(),
        live_endpoint: None,
    };
    snapshot_of(vec![
        entry(REMOTE_PATH, None, Some(remote)),
        expired_session_entry(),
        entry(LOCAL_PATH, None, None),
    ])
}

fn snapshot_of(entries: Vec<RecentRepositoryEntry>) -> DashboardSnapshot {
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
fn expired_session_shows_the_remote_repository_name_and_is_not_searchable_by_grant() {
    let expired = expired_session_entry();
    let path = expired.path.clone();
    let snapshot = snapshot_of(vec![expired]);
    let all = model_for(&snapshot, "");
    let row = all.row(&path).expect("expired row");
    assert_eq!(row.title, REMOTE_SESSION_EXPIRED_NAME);
    assert!(!row.display_path.contains(&GRANT_ID.repeat(GRANT_LENGTH)));
    assert!(model_for(&snapshot, &GRANT_ID.repeat(GRANT_LENGTH)).rows.is_empty());
    assert_eq!(model_for(&snapshot, REMOTE_SESSION_EXPIRED_NAME).rows.len(), 1);
}
