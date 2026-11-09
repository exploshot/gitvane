use std::path::PathBuf;

use gitvane_gpui::atoms::visible_rows;
use gitvane_gpui::model::{GraphModel, GraphStatus, PageEffect};
use gitvane_gpui::theme;
use shared_errors::Error;
use shared_types::{CommitNode, GraphCursor, GraphLayoutRow, GraphPage, Signature};
use workspace_runtime::graph_rows::{GraphRows, RailLevel};

const HUGE_HISTORY: usize = 100_000;
const SNAPSHOT: &str = "snapshot";
const PAGE_ROWS: usize = 50;
const VIEWPORT_PX: f32 = 900.0;
const RESTART_LIMIT: usize = 4;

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
            row: index,
            lane: 0,
            edges: Vec::new(),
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
    let stale = model.request().unwrap();
    assert_eq!(stale.generation, first);
    let second = model.begin_reload();
    assert_ne!(first, second);
    assert_eq!(model.apply(first, Ok(page(SNAPSHOT, 0, 5, false))), PageEffect::Stale);
    assert!(model.is_empty());
    let current = model.request().unwrap();
    assert_eq!(current.generation, second);
    assert_eq!(model.apply(second, Ok(page(SNAPSHOT, 0, 7, false))), PageEffect::Applied);
    assert_eq!(model.len(), 7);
}

#[test]
fn pages_append_in_order_and_stop_when_the_history_ends() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    let request = model.request().unwrap();
    assert!(request.cursor.is_none());
    assert_eq!(model.status(), GraphStatus::Loading);
    assert_eq!(
        model.apply(generation, Ok(page(SNAPSHOT, 0, PAGE_ROWS, true))),
        PageEffect::Applied
    );
    let next = model.request().unwrap();
    assert_eq!(next.cursor.unwrap().position, sha(PAGE_ROWS));
    let applied = model.apply(generation, Ok(page(SNAPSHOT, PAGE_ROWS, PAGE_ROWS, false)));
    assert_eq!(applied, PageEffect::Applied);
    assert_eq!(model.len(), 2 * PAGE_ROWS);
    assert!(model.request().is_none());
    assert_eq!(model.status(), GraphStatus::Complete);
    let rows: Vec<usize> =
        (0..model.len()).filter_map(|index| model.row(index, "")).map(|row| row.index).collect();
    assert_eq!(rows.len(), model.len());
    assert!(rows.windows(2).all(|pair| pair[1] == pair[0] + 1));
}

#[test]
fn a_page_from_another_snapshot_is_rejected() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    model.request().unwrap();
    model.apply(generation, Ok(page(SNAPSHOT, 0, 5, true)));
    model.request().unwrap();
    let effect = model.apply(generation, Ok(page("other", 5, 5, false)));
    assert_eq!(effect, PageEffect::Restart);
    assert_eq!(model.len(), 5);
}

#[test]
fn errors_map_to_typed_effects() {
    let unavailable = Error::RepositoryNotFound { path: PathBuf::from("gone") };
    let cases = [
        (unavailable, PageEffect::Unavailable),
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
        model.request().unwrap();
        let effect = model.apply(generation, Err(error));
        match (&effect, &expected) {
            (PageEffect::Failed(_), PageEffect::Failed(_)) => {}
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
        model.request().unwrap();
        match model.apply(generation, Err(expired())) {
            PageEffect::Restart => restarts += 1,
            other => break other,
        }
    };
    assert_eq!(restarts, RESTART_LIMIT);
    assert!(matches!(effect, PageEffect::Failed(_)));
    assert!(model.request().is_none());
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
