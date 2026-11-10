use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use gitvane_gpui::atoms::visible_rows;
use gitvane_gpui::model::{GraphModel, GraphStatus, PageEffect, PageRequest};
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::theme;
use shared_errors::Error;
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::{
    CommitNode, GraphCursor, GraphLayoutEdge, GraphLayoutRow, GraphPage, Signature,
};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};
use workspace_runtime::graph_rows::{GraphRows, RailLevel};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const HUGE_HISTORY: usize = 100_000;
const SNAPSHOT: &str = "snapshot";
const PAGE_ROWS: usize = 50;
const VIEWPORT_PX: f32 = 900.0;
const RESTART_LIMIT: usize = 4;
const NULL_DEVICE: &str = "/dev/null";

fn sha(index: usize) -> String {
    format!("{index:040x}")
}

fn signature() -> Signature {
    Signature {
        name: "Ada".to_owned(),
        email: "ada@example.com".to_owned(),
        timestamp: 1_700_000_000,
        offset_minutes: 60,
    }
}

fn page(snapshot: &str, first: usize, count: usize, has_more: bool) -> GraphPage {
    let nodes: Vec<CommitNode> = (first..first + count)
        .map(|index| CommitNode {
            sha: sha(index),
            parents: vec![sha(index + 1)],
            author: signature(),
            committer: signature(),
            summary: format!("commit {index}"),
            body: None,
        })
        .collect();
    let layout = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| GraphLayoutRow {
            sha: node.sha.clone(),
            row: first + index,
            lane: 0,
            edges: vec![GraphLayoutEdge {
                parent_sha: sha(first + index + 1),
                parent_lane: 0,
                parent_row: first + index + 1,
            }],
        })
        .collect();
    GraphPage {
        snapshot_id: snapshot.to_owned(),
        refs: Vec::new(),
        nodes,
        layout,
        opening_rails: Vec::new(),
        next_cursor: has_more.then(|| GraphCursor {
            snapshot_id: snapshot.to_owned(),
            position: sha(first + count),
        }),
        has_more,
        truncation: None,
    }
}

fn issue(model: &mut GraphModel) -> PageRequest {
    model.request().unwrap().unwrap()
}

fn linked_pair(first_lane: usize, parent_row: usize) -> GraphPage {
    let mut pair = page(SNAPSHOT, 0, 2, false);
    pair.layout[0].lane = first_lane;
    pair.layout[0].edges = vec![GraphLayoutEdge { parent_sha: sha(1), parent_lane: 0, parent_row }];
    pair.layout[1].edges = Vec::new();
    pair
}

fn expired() -> Error {
    Error::GraphCursorExpired { snapshot_id: SNAPSHOT.to_owned() }
}

#[test]
fn mounted_rows_stay_bounded_across_a_hundred_thousand_rows() {
    let bound = (VIEWPORT_PX / theme::COMMIT_ROW_HEIGHT_PX).ceil() as usize
        + 2 * theme::COMMIT_OVERSCAN_ROWS
        + 1;
    let mut checked = 0;
    let mut offset = 0.0;
    while offset < HUGE_HISTORY as f32 * theme::COMMIT_ROW_HEIGHT_PX {
        let window = visible_rows(offset, VIEWPORT_PX, HUGE_HISTORY);
        assert!(window.len() <= bound, "window {window:?} exceeds {bound}");
        assert!(window.end <= HUGE_HISTORY);
        checked += 1;
        offset += theme::COMMIT_ROW_HEIGHT_PX * 997.0;
    }
    assert!(checked >= HUGE_HISTORY / 997);
}

#[test]
fn window_clamps_at_both_ends_of_the_list() {
    assert_eq!(visible_rows(-500.0, VIEWPORT_PX, HUGE_HISTORY).start, 0);
    let past_end = HUGE_HISTORY as f32 * theme::COMMIT_ROW_HEIGHT_PX * 2.0;
    let window = visible_rows(past_end, VIEWPORT_PX, HUGE_HISTORY);
    assert_eq!((window.start, window.end), (HUGE_HISTORY, HUGE_HISTORY));
    assert!(visible_rows(0.0, VIEWPORT_PX, 3).len() == 3);
}

#[test]
fn stale_page_never_overwrites_a_newer_load() {
    let mut model = GraphModel::default();
    let first = model.begin_reload();
    let stale = issue(&mut model);
    assert_eq!(stale.generation, first);
    let second = model.begin_reload();
    assert_ne!(first, second);
    assert_eq!(model.apply(first, Ok(page(SNAPSHOT, 0, 5, false))), PageEffect::Stale);
    assert!(model.is_empty());
    let current = issue(&mut model);
    assert_eq!(current.generation, second);
    assert_eq!(model.apply(second, Ok(page(SNAPSHOT, 0, 7, false))), PageEffect::Applied);
    assert_eq!(model.len(), 7);
}

#[test]
fn pages_append_in_order_and_stop_when_the_history_ends() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    let request = issue(&mut model);
    assert!(request.cursor.is_none());
    assert_eq!(model.status(), GraphStatus::Loading);
    assert_eq!(
        model.apply(generation, Ok(page(SNAPSHOT, 0, PAGE_ROWS, true))),
        PageEffect::Applied
    );
    let next = issue(&mut model);
    assert_eq!(next.cursor.unwrap().position, sha(PAGE_ROWS));
    let applied = model.apply(generation, Ok(page(SNAPSHOT, PAGE_ROWS, PAGE_ROWS, false)));
    assert_eq!(applied, PageEffect::Applied);
    assert_eq!(model.len(), 2 * PAGE_ROWS);
    assert!(model.request().unwrap().is_none());
    assert_eq!(model.status(), GraphStatus::Complete);
    let rows: Vec<usize> =
        model.visible(0..model.len(), "").into_iter().map(|(row, _)| row.index).collect();
    assert_eq!(rows.len(), model.len());
    assert!(rows.windows(2).all(|pair| pair[1] == pair[0] + 1));
}

#[test]
fn a_page_from_another_snapshot_is_rejected() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    model.apply(generation, Ok(page(SNAPSHOT, 0, 5, true)));
    issue(&mut model);
    let effect = model.apply(generation, Ok(page("other", 5, 5, false)));
    assert_eq!(effect, PageEffect::Restart);
    assert_eq!(model.len(), 5);
}

#[test]
fn errors_map_to_typed_effects() {
    let unavailable = Error::RepositoryNotFound { path: PathBuf::from("gone") };
    let cases = [
        (unavailable, PageEffect::Unavailable(String::new())),
        (expired(), PageEffect::Restart),
        (
            Error::Validation { reason: "broken".to_owned() },
            PageEffect::Failed("broken".to_owned()),
        ),
    ];
    let mut mapped = 0;
    for (error, expected) in cases {
        let mut model = GraphModel::default();
        let generation = model.begin_reload();
        issue(&mut model);
        let effect = model.apply(generation, Err(error));
        match (&effect, &expected) {
            (PageEffect::Failed(_), PageEffect::Failed(_)) => {}
            (PageEffect::Unavailable(detail), PageEffect::Unavailable(_)) => {
                assert!(!detail.is_empty());
            }
            _ => assert_eq!(effect, expected),
        }
        mapped += 1;
    }
    assert_eq!(mapped, 3);
}

#[test]
fn a_cursor_that_keeps_expiring_ends_in_a_failure() {
    let mut model = GraphModel::default();
    let mut restarts = 0;
    let effect = loop {
        let generation = model.begin_reload();
        issue(&mut model);
        match model.apply(generation, Err(expired())) {
            PageEffect::Restart => restarts += 1,
            other => break other,
        }
    };
    assert_eq!(restarts, RESTART_LIMIT);
    assert!(matches!(effect, PageEffect::Failed(_)));
    assert!(model.request().unwrap().is_none());
}

#[test]
fn rails_cover_exactly_the_requested_window() {
    let mut rows = GraphRows::default();
    rows.append(page(SNAPSHOT, 0, PAGE_ROWS, true), HUGE_HISTORY).unwrap();
    rows.append(page(SNAPSHOT, PAGE_ROWS, PAGE_ROWS, false), HUGE_HISTORY).unwrap();
    let window = 40..60;
    let rails = rows.rails(window.clone());
    assert_eq!(rails.len(), window.len());
    let crossing = &rails[PAGE_ROWS - 1 - window.start];
    assert!(
        crossing.segments.iter().any(|segment| {
            segment.from == RailLevel::Center && segment.to == RailLevel::Bottom
        })
    );
    let joined = &rails[PAGE_ROWS - window.start];
    assert!(
        joined
            .segments
            .iter()
            .any(|segment| { segment.from == RailLevel::Top && segment.to == RailLevel::Center })
    );
    assert!(rows.rails(500..600).is_empty());
}

#[test]
fn an_engine_edge_between_lanes_draws_center_to_center() {
    let mut rows = GraphRows::default();
    rows.append(linked_pair(1, 1), HUGE_HISTORY).unwrap();
    let rails = rows.rails(0..2);
    assert_eq!(rails.len(), 2);
    assert_eq!(rails[0].node_lane, 1);
    assert_eq!(rails[0].segments.len(), 1);
    assert_eq!(
        (rails[0].segments[0].from, rails[0].segments[0].to),
        (RailLevel::Center, RailLevel::Bottom)
    );
    let landing = rails[1].segments.iter().filter(|segment| {
        segment.from == RailLevel::Center
            && segment.to == RailLevel::Center
            && segment.from_lane == 1
            && segment.to_lane == 0
    });
    assert_eq!(landing.count(), 1);
}

#[test]
fn an_engine_edge_is_never_duplicated_by_the_parent_list() {
    let mut rows = GraphRows::default();
    rows.append(linked_pair(0, 1), HUGE_HISTORY).unwrap();
    let rails = rows.rails(0..2);
    let departing = rails[0].segments.len();
    let landing = rails[1].segments.len();
    assert_eq!((departing, landing), (1, 1));
}

#[test]
fn an_engine_edge_past_the_loaded_rows_spans_the_whole_window() {
    let mut rows = GraphRows::default();
    rows.append(linked_pair(0, 10), HUGE_HISTORY).unwrap();
    let rails = rows.rails(0..2);
    assert_eq!(rails.len(), 2);
    assert!(
        rails[1]
            .segments
            .iter()
            .any(|segment| { segment.from == RailLevel::Top && segment.to == RailLevel::Bottom })
    );
}

#[test]
fn visible_rows_pair_each_commit_with_its_rail() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    model.apply(generation, Ok(page(SNAPSHOT, 0, PAGE_ROWS, false)));
    let window = 2..6;
    let visible = model.visible(window.clone(), "");
    assert_eq!(visible.len(), window.len());
    let indices: Vec<usize> = visible.iter().map(|(row, _)| row.index).collect();
    assert_eq!(indices, window.collect::<Vec<_>>());
    assert!(visible.iter().all(|(row, _)| !row.date.is_empty() && row.matched));
    assert!(model.visible(PAGE_ROWS..PAGE_ROWS + 10, "").is_empty());
    let narrowed = model.visible(0..PAGE_ROWS, "commit 7");
    assert_eq!(narrowed.iter().filter(|(row, _)| row.matched).count(), 1);
}

#[test]
fn a_page_with_an_invalid_timestamp_fails_typed_and_stops_loading() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    let mut broken = page(SNAPSHOT, 0, 3, false);
    broken.nodes[1].author.offset_minutes = i32::MAX;
    assert!(matches!(model.apply(generation, Ok(broken)), PageEffect::Failed(_)));
    assert!(model.is_empty());
    assert!(model.request().unwrap().is_none());
    assert_eq!(model.status(), GraphStatus::Failed);
}

#[test]
fn rows_carry_their_parents_for_root_and_merge_commits() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    let mut loaded = page(SNAPSHOT, 0, 3, false);
    loaded.nodes[0].parents = Vec::new();
    loaded.nodes[1].parents = vec![sha(2), sha(9)];
    model.apply(generation, Ok(loaded));
    let visible = model.visible(0..3, "");
    assert_eq!(visible.len(), 3);
    let parents: Vec<Vec<String>> = visible.into_iter().map(|(row, _)| row.parents).collect();
    assert_eq!(parents, vec![Vec::new(), vec![sha(2), sha(9)], vec![sha(3)]]);
}

#[test]
fn session_graph_page_read_returns_the_fixture_commits() {
    let tokio = tokio::runtime::Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    let commits = 3;
    assert!(
        Command::new("git")
            .args(["init", "--quiet", "repository"])
            .current_dir(root.path())
            .status()
            .unwrap()
            .success()
    );
    for index in 0..commits {
        let message = format!("commit {index}");
        assert!(
            Command::new("git")
                .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
                .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
                .args(["commit", "--quiet", "--allow-empty", "-m", &message])
                .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
                .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
                .current_dir(&repository)
                .status()
                .unwrap()
                .success()
        );
    }
    let database = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let dashboard = Arc::new(
        tokio
            .block_on(async {
                DashboardSession::open(
                    database,
                    RecentRepositoryProfile::Development,
                    Arc::new(UnsupportedRemoteReopener),
                )
            })
            .unwrap(),
    );
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&dashboard));
    let canonical = tokio.block_on(dashboard.open_repository(repository)).unwrap();
    let page =
        tokio
            .block_on(runtime.graph_page(
                canonical.clone(),
                PageRequest { generation: 0, cursor: None, limit: 10 },
            ))
            .unwrap();
    assert_eq!(page.nodes.len(), commits);
    let ReadResult::CommitGraph(cached) = tokio
        .block_on(
            dashboard.read(canonical.clone(), ReadOperation::CommitGraph { seed_filter: None }),
        )
        .unwrap()
    else {
        panic!("graph cache read returned another result");
    };
    assert_eq!(cached.len(), commits);
    let ReadResult::MessageInsightsSample(sample) =
        tokio.block_on(dashboard.read(canonical, ReadOperation::MessageInsightsSample {})).unwrap()
    else {
        panic!("history-index read returned another result");
    };
    assert!(sample.bound > 0);
    assert!(sample.subjects.len() <= commits);
}
