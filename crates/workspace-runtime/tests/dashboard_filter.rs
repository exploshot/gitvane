use std::time::SystemTime;

use shared_types::RepositoryStatus;
use shared_types::recent_repositories::{RecentRemoteRepository, RecentRepositoryEntry};
use workspace_runtime::dashboard::{
    BranchState, DashboardRow, DashboardSnapshot, RepositoryReport, RowState,
};
use workspace_runtime::dashboard_filter::{
    EmptyReason, RECENT_PREVIEW_LIMIT, RecentFilter, select_recents,
};

const ROW_COUNT: usize = RECENT_PREVIEW_LIMIT + 4;
const REMOTE_RAW_PATH: &str = "ssh://opaque-token";
const REMOTE_HOST: &str = "builder.test";
const REMOTE_PORT: u16 = 2222;
const REMOTE_PATH: &str = "/srv/work";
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
            jujutsu: false,
            lore: false,
            stale: false,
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
fn an_open_repository_beyond_the_preview_stays_listed() {
    let snapshot = all_ready();
    let last = entry(ROW_COUNT - 1).path;
    let filter = RecentFilter { open: vec![last.clone().into()], ..RecentFilter::default() };

    let selection = select_recents(&snapshot, &filter);

    assert_eq!(selection.rows.len(), RECENT_PREVIEW_LIMIT + 1);
    assert!(selection.rows.iter().any(|row| row.entry.path == last));
    assert!(selection.preview_truncated);
}
