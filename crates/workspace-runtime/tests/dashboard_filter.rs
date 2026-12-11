use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use shared_types::RepositoryStatus;
use shared_types::recent_repositories::{
    RecentRemoteRepository, RecentRepositoryAvailability, RecentRepositoryEntry,
};
use workspace_runtime::dashboard::{
    BranchState, DashboardRow, DashboardSnapshot, RepositoryReport, RowState, attention_item,
};
use workspace_runtime::dashboard_filter::{
    EmptyReason, RECENT_PREVIEW_LIMIT, RecentFilter, select_recents,
};
use workspace_runtime::recent_repositories::{
    REMOTE_SESSION_EXPIRED_NAME, RemoteSessions, classify, describe,
};

const ROW_COUNT: usize = RECENT_PREVIEW_LIMIT + 4;
const REMOTE_RAW_PATH: &str = "ssh://opaque-token";
const REMOTE_HOST: &str = "builder.test";
const REMOTE_PORT: u16 = 2222;
const REMOTE_PATH: &str = "/srv/work";
const EXPIRED_GRANT_LENGTH: usize = 32;
const EXPIRED_SESSION_LENGTH: usize = 64;
const REMOTE_LABEL: &str = "work";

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

fn snapshot_of(states: impl Fn(usize) -> RowState) -> DashboardSnapshot {
    let rows = (0..ROW_COUNT)
        .map(|index| DashboardRow { entry: entry(index), state: states(index) })
        .collect();
    DashboardSnapshot { generation: 1, rows, ..DashboardSnapshot::default() }
}

fn all_ready() -> DashboardSnapshot {
    snapshot_of(|_| RowState::Ready(report()))
}

#[test]
fn preview_caps_the_default_list_and_a_query_lists_every_match() {
    let snapshot = all_ready();
    assert_eq!(snapshot.rows.iter().filter_map(attention_item).count(), 0);
    let preview = select_recents(&snapshot, &RecentFilter::default());
    assert_eq!(preview.rows.len(), RECENT_PREVIEW_LIMIT);
    assert_eq!(preview.total, ROW_COUNT);
    let filter = RecentFilter { query: "repo".to_owned(), ..RecentFilter::default() };
    assert_eq!(select_recents(&snapshot, &filter).rows.len(), ROW_COUNT);
}

#[test]
fn query_matches_name_and_path_case_insensitively_and_ignores_the_cap() {
    let snapshot = all_ready();
    let filter = RecentFilter { query: " REPO-1 ".to_owned(), ..RecentFilter::default() };
    let expected = snapshot.rows.iter().filter(|row| row.entry.path.contains("repo-1")).count();
    assert!(expected > 1);
    let selection = select_recents(&snapshot, &filter);
    assert_eq!(selection.rows.len(), expected);
    assert_eq!(selection.empty, None);
}

#[test]
fn query_matches_the_remote_display_path_not_the_raw_path() {
    let mut remote = entry(0);
    remote.path = REMOTE_RAW_PATH.to_owned();
    remote.remote = Some(RecentRemoteRepository {
        host: REMOTE_HOST.to_owned(),
        port: Some(REMOTE_PORT),
        remote_path: REMOTE_PATH.to_owned(),
        label: REMOTE_LABEL.to_owned(),
        live_endpoint: None,
    });
    let snapshot = DashboardSnapshot {
        generation: 1,
        rows: vec![DashboardRow { entry: remote, state: RowState::Ready(report()) }],
        ..DashboardSnapshot::default()
    };
    let by_display_path = RecentFilter {
        query: format!("{REMOTE_HOST}:{REMOTE_PORT}:{REMOTE_PATH}"),
        ..RecentFilter::default()
    };
    assert_eq!(select_recents(&snapshot, &by_display_path).rows.len(), 1);
    let by_raw_path = RecentFilter { query: REMOTE_RAW_PATH.to_owned(), ..RecentFilter::default() };
    assert_eq!(select_recents(&snapshot, &by_raw_path).empty, Some(EmptyReason::NoMatches));
}

#[test]
fn query_without_matches_reports_no_matches() {
    let snapshot = all_ready();
    let filter = RecentFilter { query: "absent".to_owned(), ..RecentFilter::default() };
    let selection = select_recents(&snapshot, &filter);
    assert!(selection.rows.is_empty());
    assert_eq!(selection.empty, Some(EmptyReason::NoMatches));
}

#[test]
fn empty_snapshot_distinguishes_loading_from_no_repositories() {
    let not_started = DashboardSnapshot::default();
    assert_eq!(
        select_recents(&not_started, &RecentFilter::default()).empty,
        Some(EmptyReason::Loading)
    );
    let in_flight =
        DashboardSnapshot { generation: 1, refreshing: true, ..DashboardSnapshot::default() };
    assert_eq!(
        select_recents(&in_flight, &RecentFilter::default()).empty,
        Some(EmptyReason::Loading)
    );
    let settled = DashboardSnapshot { generation: 1, ..DashboardSnapshot::default() };
    assert!(!settled.refreshing);
    assert_eq!(
        select_recents(&settled, &RecentFilter::default()).empty,
        Some(EmptyReason::NoRepositories)
    );
}

#[test]
fn expired_session_matches_its_name_and_description_and_never_its_grant() {
    let grant = "a".repeat(EXPIRED_GRANT_LENGTH);
    let session = "e".repeat(EXPIRED_SESSION_LENGTH);
    let incarnation = "3".repeat(EXPIRED_SESSION_LENGTH);
    let mut entries = vec![RecentRepositoryEntry {
        path: format!("remote://{EXPIRED_SESSION_LENGTH}-{session}-{incarnation}/{grant}"),
        opened_at: 1,
        availability: None,
        remote: None,
    }];
    classify(&mut entries, &HashMap::new(), &RemoteSessions::process_without_sessions())
        .expect("classify the expired session");
    assert_eq!(entries[0].availability, Some(RecentRepositoryAvailability::RemoteSessionExpired));
    let snapshot = DashboardSnapshot {
        generation: 1,
        rows: vec![DashboardRow { entry: entries[0].clone(), state: RowState::Ready(report()) }],
        ..DashboardSnapshot::default()
    };
    let select = |query: &str| {
        let filter = RecentFilter { query: query.to_owned(), ..RecentFilter::default() };
        select_recents(&snapshot, &filter).rows.len()
    };
    assert_eq!(select(&describe(&entries[0])), 1);
    assert_eq!(select(&REMOTE_SESSION_EXPIRED_NAME.to_lowercase()), 1);
    assert_eq!(select(&grant), 0);
    assert_eq!(select(&session), 0);
}

#[test]
fn the_current_repository_sorts_first_inside_the_preview_and_every_filter() {
    let snapshot = all_ready();
    assert_eq!(snapshot.rows.len(), ROW_COUNT);
    let last = snapshot.rows[ROW_COUNT - 1].path().to_owned();
    let filter = RecentFilter { current: Some(PathBuf::from(&last)), ..RecentFilter::default() };
    let preview = select_recents(&snapshot, &filter);
    assert_eq!(preview.rows.len(), RECENT_PREVIEW_LIMIT);
    assert_eq!(preview.rows[0].path(), last);
    let rest: Vec<&str> = preview.rows[1..].iter().map(|row| row.path()).collect();
    let original: Vec<&str> =
        snapshot.rows[..RECENT_PREVIEW_LIMIT - 1].iter().map(|row| row.path()).collect();
    assert!(!rest.is_empty());
    assert_eq!(rest, original);
    let queried = RecentFilter { query: "repo".to_owned(), ..filter.clone() };
    let listed = select_recents(&snapshot, &queried);
    assert_eq!(listed.rows.len(), ROW_COUNT);
    assert_eq!(listed.rows[0].path(), last);
    let unmatched = RecentFilter { current: Some(PathBuf::from("/work/elsewhere")), ..filter };
    let untouched: Vec<&str> =
        select_recents(&snapshot, &unmatched).rows.iter().map(|row| row.path()).collect();
    assert_eq!(untouched.len(), RECENT_PREVIEW_LIMIT);
    assert_eq!(untouched[0], snapshot.rows[0].path());
}
