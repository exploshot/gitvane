use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::issue_references::ReferenceBinding;
use gitvane_gpui::atoms::{tone_colors, visible_rows};
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    COMMIT_CARD_PIN_SELECTOR, COMMIT_CARD_ROOT_SELECTOR, COMMIT_CARD_STATUS_SELECTOR,
    GRAPH_LIST_SELECTOR, GRAPH_MENU_SELECTOR, GRAPH_ROW_ACCENT_BAR_SELECTOR,
    commit_card_copy_selector, commit_card_ref_selector, commit_overflow_selector,
    commit_ref_chip_selector, commit_row_selector, graph_ref_action_selector,
    graph_ref_row_selector, uncommitted_count_selector, uncommitted_counts_selector,
    uncommitted_current_selector, uncommitted_name_selector, uncommitted_open_selector,
    uncommitted_row_selector,
};
use gitvane_gpui::jobs::JobOutcome;
use gitvane_gpui::model::GraphHeat;
use gitvane_gpui::model::times::relative_short;
use gitvane_gpui::model::{
    CardKey, CardMove, ChangeCounts, CodeSearchEffect, CodeSearchModel, CodeSearchStatus,
    CommitCard, CommitCardView, CommitSelection, GraphColumn, GraphColumns, GraphHover, GraphModel,
    GraphRefAction, GraphRefView, GraphRow, GraphStatus, HistoryReorder, PageEffect, PageRequest,
    RefTone, SelectionGesture, WorktreeReadout, WorktreeRowView, cursor_target, next_hit,
    rail_width, reveal_span, row_scroll_offset_px, short_ref_label, tracker_index, worktree_rows,
    worktree_status_targets,
};
use gitvane_gpui::model::{
    Dimming, NodeShape, bezier, edge_dash, edge_points, lane_x, node_shape, overflows, spans,
};
use gitvane_gpui::molecules::DismissHandler;
use gitvane_gpui::molecules::{
    BranchDropWiring, ColumnGestureHandler, ContextRequest, HashAction, IssueHover, IssueOpen,
    ref_menu_title,
};
use gitvane_gpui::organisms::{
    CardHover, CommitAction, CommitFocus, CommitGraph, CommitGraphHandlers, CommitReorder,
    CommitSelect, RefAct, UncommittedSelect, WorktreeOpen, commit_graph, commit_rows_scope,
};
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::theme;
use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Point,
    Render, ScrollHandle, Styled, TestAppContext, VisualTestContext, Window, div,
};
use shared_errors::Error;
use shared_types::durable::DEFAULT_GRAPH_NODE_LIMIT;
use shared_types::{
    BranchRef, CommitNode, GraphCursor, GraphHoverLineage, GraphLayoutEdge, GraphLayoutRow,
    GraphPage, HistorySearchHit, HistorySearchMode, HistorySearchOutcome, RefKind, Signature,
    Worktree, WorktreeUnavailableReason,
};
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::graph_rows::{GraphRows, RailLevel, RailSegment, RailStyle, RowRail};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use crate::click_support;
use crate::git_fixture;
use crate::support;
use git_fixture::git;

const HUGE_HISTORY: usize = 100_000;
const SNAPSHOT: &str = "snapshot";
const PAGE_ROWS: usize = 50;
const VIEWPORT_ROWS: usize = 10;
const VIEWPORT_PX: f32 = 900.0;
const RESTART_LIMIT: usize = 4;
const REPLACEMENT_FIRST: usize = 1_000;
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
        open_lanes: Default::default(),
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

fn outcome(hits: usize, truncated: bool) -> HistorySearchOutcome {
    HistorySearchOutcome {
        hits: (0..hits)
            .map(|index| HistorySearchHit { sha: sha(index), summary: format!("commit {index}") })
            .collect(),
        examined: 10,
        truncated,
    }
}

#[test]
fn a_blank_pattern_never_starts_a_code_search() {
    let mut search = CodeSearchModel::default();
    assert!(!search.can_search(true, ""));
    assert!(search.begin(true, "").is_none());
    assert!(search.begin(true, "   ").is_none());
    assert_eq!(search.status(), CodeSearchStatus::Idle);
    let (_, request) = search.begin(true, " needle ").unwrap();
    assert_eq!(request.pattern, "needle");
    assert_eq!(request.mode, HistorySearchMode::Occurrences);
    assert_eq!(request.path, None);
    assert_eq!(search.status(), CodeSearchStatus::Searching);
    assert!(search.begin(true, "needle").is_none());
}

#[test]
fn code_search_requires_a_ready_history() {
    let mut search = CodeSearchModel::default();
    assert!(!search.can_search(false, "needle"));
    assert!(search.begin(false, "needle").is_none());
    assert_eq!(search.status(), CodeSearchStatus::Idle);
    assert!(search.begin(true, "needle").is_some());
}

#[test]
fn code_search_results_map_to_a_status_and_stale_runs_are_dropped() {
    let cases = [
        (outcome(0, false), CodeSearchStatus::Empty, 0),
        (outcome(3, false), CodeSearchStatus::Found, 3),
        (outcome(3, true), CodeSearchStatus::Truncated, 3),
    ];
    let population = cases.len();
    let mut mapped = 0;
    for (found, status, hits) in cases {
        let mut search = CodeSearchModel::default();
        let (generation, _) = search.begin(true, "needle").unwrap();
        assert_eq!(search.apply(generation, Ok(found)), CodeSearchEffect::Applied);
        assert_eq!((search.status(), search.hits().len()), (status, hits));
        mapped += 1;
    }
    assert_eq!(mapped, population);
    assert!(mapped >= 3);
    let mut search = CodeSearchModel::default();
    let (first, _) = search.begin(true, "needle").unwrap();
    search.apply(first, Ok(outcome(1, false)));
    let (second, _) = search.begin(true, "needle").unwrap();
    assert_eq!(search.apply(first, Ok(outcome(5, false))), CodeSearchEffect::Stale);
    assert!(search.hits().is_empty());
    let failure = Error::Validation { reason: "broken".to_owned() };
    assert!(matches!(search.apply(second, Err(failure)), CodeSearchEffect::Failed(_)));
    assert_eq!(search.status(), CodeSearchStatus::Failed);
}

#[test]
fn a_pattern_over_the_byte_bound_is_refused() {
    let mut search = CodeSearchModel::default();
    assert!(search.can_search(true, &"a".repeat(theme::CODE_SEARCH_MAX_PATTERN_BYTES)));
    assert!(!search.can_search(true, &"a".repeat(theme::CODE_SEARCH_MAX_PATTERN_BYTES + 1)));
    assert!(search.begin(true, &"b".repeat(theme::CODE_SEARCH_MAX_PATTERN_BYTES + 1)).is_none());
    assert!(!search.is_scoped());
    search.toggle_scope();
    assert!(search.is_scoped());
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
        let window = visible_rows(theme::COMMIT_ROW_HEIGHT_PX, offset, VIEWPORT_PX, HUGE_HISTORY);
        assert!(window.len() <= bound, "window {window:?} exceeds {bound}");
        assert!(window.end <= HUGE_HISTORY);
        checked += 1;
        offset += theme::COMMIT_ROW_HEIGHT_PX * 997.0;
    }
    assert!(checked >= HUGE_HISTORY / 997);
}

#[test]
fn window_clamps_at_both_ends_of_the_list() {
    assert_eq!(
        visible_rows(theme::COMMIT_ROW_HEIGHT_PX, -500.0, VIEWPORT_PX, HUGE_HISTORY).start,
        0
    );
    let past_end = HUGE_HISTORY as f32 * theme::COMMIT_ROW_HEIGHT_PX * 2.0;
    let window = visible_rows(theme::COMMIT_ROW_HEIGHT_PX, past_end, VIEWPORT_PX, HUGE_HISTORY);
    assert_eq!((window.start, window.end), (HUGE_HISTORY, HUGE_HISTORY));
    assert!(visible_rows(theme::COMMIT_ROW_HEIGHT_PX, 0.0, VIEWPORT_PX, 3).len() == 3);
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
fn a_reload_swaps_in_only_when_the_staged_rows_reach_the_old_length() {
    let old = PAGE_ROWS * 2;
    let mut model = loaded(old);
    let generation = model.begin_reload();
    issue(&mut model);
    let first = page(SNAPSHOT, REPLACEMENT_FIRST, PAGE_ROWS, true);
    assert_eq!(model.apply(generation, Ok(first)), PageEffect::Applied);
    assert!(model.staging());
    assert_eq!(model.len(), old);
    assert!(model.locate(&sha(0)).is_some());
    assert!(model.locate(&sha(REPLACEMENT_FIRST)).is_none());
    issue(&mut model);
    let second = page(SNAPSHOT, REPLACEMENT_FIRST + PAGE_ROWS, PAGE_ROWS, true);
    assert_eq!(model.apply(generation, Ok(second)), PageEffect::Applied);
    assert!(!model.staging());
    assert_eq!(model.len(), old);
    assert!(model.locate(&sha(0)).is_none());
    assert!(model.locate(&sha(REPLACEMENT_FIRST)).is_some());
}

#[test]
fn a_reload_of_a_shorter_history_swaps_in_when_the_history_ends() {
    let mut model = loaded(PAGE_ROWS * 2);
    let generation = model.begin_reload();
    issue(&mut model);
    let shorter = page(SNAPSHOT, REPLACEMENT_FIRST, PAGE_ROWS, false);
    assert_eq!(model.apply(generation, Ok(shorter)), PageEffect::Applied);
    assert!(!model.staging());
    assert_eq!(model.len(), PAGE_ROWS);
    assert!(model.locate(&sha(REPLACEMENT_FIRST)).is_some());
}

#[test]
fn a_failed_staged_reload_keeps_the_old_rows_and_reports_failure() {
    let mut model = loaded(PAGE_ROWS);
    let generation = model.begin_reload();
    issue(&mut model);
    let effect = model.apply(generation, Err(Error::Validation { reason: "boom".to_owned() }));
    assert!(matches!(effect, PageEffect::Failed(_)));
    assert_eq!(model.status(), GraphStatus::Failed);
    assert_eq!(model.len(), PAGE_ROWS);
    assert!(model.locate(&sha(0)).is_some());
    model.begin_reload();
    assert_ne!(model.status(), GraphStatus::Failed);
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
        model.visible(0..model.len()).into_iter().map(|(row, _)| row.index).collect();
    assert_eq!(rows.len(), model.len());
    assert!(rows.windows(2).all(|pair| pair[1] == pair[0] + 1));
}

#[test]
fn locate_returns_the_row_and_parents_of_a_loaded_commit_only() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    model.apply(generation, Ok(page(SNAPSHOT, 0, PAGE_ROWS, true)));
    assert_eq!(model.len(), PAGE_ROWS);
    let target = PAGE_ROWS - 3;
    assert_eq!(model.locate(&sha(target)), Some((target, vec![sha(target + 1)])));
    assert_eq!(model.locate(&sha(PAGE_ROWS)), None);
}

#[test]
fn the_scroll_offset_of_a_row_is_its_index_times_the_row_height() {
    assert_eq!(row_scroll_offset_px(0), 0.0);
    assert_eq!(row_scroll_offset_px(1), 28.0);
    assert_eq!(row_scroll_offset_px(7), 196.0);
    assert_eq!(row_scroll_offset_px(PAGE_ROWS), 1400.0);
    assert!(row_scroll_offset_px(2) > row_scroll_offset_px(1));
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
fn a_page_that_keeps_being_superseded_leaves_a_pending_reload_and_no_error() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    model.apply(generation, Ok(page(SNAPSHOT, 0, PAGE_ROWS, true)));
    let generation = model.begin_reload();
    issue(&mut model);
    let superseded = || Error::JobCancelled {
        query_key: "gitvane:get_commit_index_status".to_owned(),
        sequence: 1,
        reason: "SupersededByNewerRequest".to_owned(),
        cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
    };
    let mut retries = 0;
    let effect = loop {
        match model.apply(generation, Err(superseded())) {
            PageEffect::Retry { .. } => {
                retries += 1;
                issue(&mut model);
            }
            other => break other,
        }
    };
    assert_eq!(retries, RESTART_LIMIT);
    assert_eq!(effect, PageEffect::Abandoned);
    assert!(model.reload_pending());
    assert!(!model.in_flight());
    assert_ne!(model.status(), GraphStatus::Failed);
    assert!(model.request().unwrap().is_none());
    model.begin_reload();
    assert!(!model.reload_pending());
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
    assert_eq!((departing, landing), (1, 2));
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
    let visible = model.visible(window.clone());
    assert_eq!(visible.len(), window.len());
    let indices: Vec<usize> = visible.iter().map(|(row, _)| row.index).collect();
    assert_eq!(indices, window.collect::<Vec<_>>());
    assert!(visible.iter().all(|(row, _)| row.timestamp == signature().timestamp));
    assert!(model.visible(PAGE_ROWS..PAGE_ROWS + 10).is_empty());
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
    let visible = model.visible(0..3);
    assert_eq!(visible.len(), 3);
    let parents: Vec<Vec<String>> =
        visible.into_iter().map(|(row, _)| row.parents.to_vec()).collect();
    assert_eq!(parents, vec![Vec::new(), vec![sha(2), sha(9)], vec![sha(3)]]);
}

fn loaded(count: usize) -> GraphModel {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    model.apply(generation, Ok(page(SNAPSHOT, 0, count, false)));
    model
}

#[test]
fn modifiers_map_to_selection_gestures() {
    let cases = [
        ((false, false), SelectionGesture::Replace),
        ((true, false), SelectionGesture::Range),
        ((false, true), SelectionGesture::Toggle),
        ((true, true), SelectionGesture::Range),
    ];
    let mut checked = 0;
    for ((shift, toggle), expected) in cases {
        assert_eq!(SelectionGesture::of(shift, toggle), expected);
        checked += 1;
    }
    assert_eq!(checked, cases.len());
}

#[test]
fn toggling_commits_builds_a_pair_to_compare() {
    let mut selection = CommitSelection::default();
    selection.replace(&sha(1));
    assert!(selection.compare_endpoints().is_none());
    selection.toggle(&sha(4));
    assert_eq!(selection.len(), 2);
    assert_eq!(selection.compare_endpoints(), Some((sha(1).as_str(), sha(4).as_str())));
    selection.toggle(&sha(4));
    assert_eq!(selection.len(), 1);
    assert!(selection.compare_endpoints().is_none());
    selection.toggle(&sha(1));
    assert!(selection.is_empty());
    assert!(selection.end().is_none());
}

#[test]
fn a_range_selects_every_commit_between_the_anchor_and_the_target() {
    let model = loaded(10);
    let range = model.range(&sha(6), &sha(3)).unwrap();
    assert_eq!(range, (3..=6).map(sha).collect::<Vec<_>>());
    assert!(model.range(&sha(3), &sha(99)).is_none());
    let mut selection = CommitSelection::default();
    selection.replace(&sha(6));
    selection.select_range(range.clone(), &sha(3));
    assert!(range.iter().all(|member| selection.contains(member)));
    assert!(!selection.contains(&sha(7)));
    assert_eq!(selection.compare_endpoints(), Some((sha(6).as_str(), sha(3).as_str())));
}

#[test]
fn the_columns_run_branch_graph_message_author_when_sha() {
    let labels: Vec<&str> = GraphColumn::ALL.iter().map(|column| column.label()).collect();
    assert_eq!(labels, vec!["Branch / tag", "Graph", "Commit message", "Author", "When", "SHA"]);
    let columns = GraphColumns::default();
    let widths: Vec<f32> = GraphColumn::ALL.iter().map(|column| columns.width(*column)).collect();
    assert_eq!(widths, vec![180.0, theme::GRAPH_RAIL_WIDTH_PX, 360.0, 112.0, 64.0, 74.0]);
    assert!(columns.fills(GraphColumn::Message));
    assert!(!columns.fills(GraphColumn::Author));
}

#[test]
fn dragging_a_column_handle_right_widens_it_within_its_bounds() {
    let mut columns = GraphColumns::default();
    let start = columns.width(GraphColumn::Author);
    columns.begin(GraphColumn::Author, 500.0);
    assert_eq!(columns.dragging(), Some(GraphColumn::Author));
    columns.drag_to(550.0);
    assert_eq!(columns.width(GraphColumn::Author), start + 50.0);
    columns.drag_to(10_000.0);
    assert_eq!(columns.width(GraphColumn::Author), GraphColumn::Author.maximum());
    columns.drag_to(-10_000.0);
    assert_eq!(columns.width(GraphColumn::Author), GraphColumn::Author.minimum());
    columns.end();
    assert!(columns.dragging().is_none());
    columns.drag_to(0.0);
    assert_eq!(columns.width(GraphColumn::Author), GraphColumn::Author.minimum());
}

#[test]
fn every_column_resizes_independently() {
    for target in GraphColumn::ALL {
        let mut columns = GraphColumns::default();
        let before: Vec<f32> =
            GraphColumn::ALL.iter().map(|column| columns.width(*column)).collect();
        columns.begin(target, 100.0);
        columns.drag_to(80.0);
        columns.end();
        let after: Vec<f32> =
            GraphColumn::ALL.iter().map(|column| columns.width(*column)).collect();
        assert_eq!(before.len(), theme::GRAPH_COLUMN_COUNT);
        let changed: Vec<usize> =
            (0..before.len()).filter(|index| before[*index] != after[*index]).collect();
        assert_eq!(changed, vec![target as usize], "{target:?}");
    }
}

#[test]
fn dragging_the_message_column_stops_it_filling_the_pane() {
    let mut columns = GraphColumns::default();
    columns.set_available(1400.0);
    let filled = columns.width(GraphColumn::Message);
    assert!(columns.fills(GraphColumn::Message));
    assert!(filled > theme::GRAPH_MESSAGE_DEFAULT_PX);
    columns.begin(GraphColumn::Message, 600.0);
    columns.drag_to(640.0);
    columns.end();
    assert!(!columns.fills(GraphColumn::Message));
    assert_eq!(columns.width(GraphColumn::Message), filled + 40.0);
}

#[test]
fn a_narrow_pane_collapses_sha_then_when_then_author() {
    let mut columns = GraphColumns::default();
    let order = [GraphColumn::Sha, GraphColumn::When, GraphColumn::Author];
    let minima = theme::GRAPH_COLUMN_MIN_PX;
    let base: f32 = minima[0] + minima[1] + theme::GRAPH_MESSAGE_DEFAULT_PX;
    let collapsed = |columns: &GraphColumns| -> Vec<bool> {
        order.iter().map(|column| columns.width(*column) == 0.0).collect()
    };
    columns.set_available(base + minima[3] + minima[4] + minima[5]);
    assert_eq!(collapsed(&columns), vec![false, false, false]);
    columns.set_available(base + minima[3] + minima[4] + minima[5] - 1.0);
    assert_eq!(collapsed(&columns), vec![true, false, false]);
    columns.set_available(base + minima[3] + minima[4] - 1.0);
    assert_eq!(collapsed(&columns), vec![true, true, false]);
    columns.set_available(base + minima[3] - 1.0);
    assert_eq!(collapsed(&columns), vec![true, true, true]);
    assert!(GraphColumn::ALL.iter().any(|column| columns.width(*column) > 0.0));
}

#[test]
fn the_when_column_is_a_relative_short_age() {
    let now = 1_700_000_000;
    let ages = [
        (0, "now"),
        (44, "now"),
        (45, "45s ago"),
        (59, "59s ago"),
        (60, "1m ago"),
        (3_599, "59m ago"),
        (3_600, "1h ago"),
        (86_399, "23h ago"),
        (86_400, "1d ago"),
        (3 * 86_400, "3d ago"),
    ];
    assert_eq!(ages.len(), 10);
    for (elapsed, label) in ages {
        assert_eq!(relative_short(now - elapsed, now), label, "{elapsed}");
    }
    assert_eq!(relative_short(now + 500, now), "now");
}

#[test]
fn an_active_query_keeps_paging_until_the_history_is_searched() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    let rows = theme::COMMIT_PREFETCH_VIEWPORTS * VIEWPORT_ROWS + PAGE_ROWS;
    model.apply(generation, Ok(page(SNAPSHOT, 0, rows, true)));
    let far_from_the_end = 0;
    assert!(!model.wants_more(far_from_the_end, VIEWPORT_ROWS, "", false));
    assert!(!model.wants_more(far_from_the_end, VIEWPORT_ROWS, "   ", false));
    assert!(model.wants_more(far_from_the_end, VIEWPORT_ROWS, "commit 7", false));
    issue(&mut model);
    assert!(!model.wants_more(far_from_the_end, VIEWPORT_ROWS, "commit 7", false));
}

struct Fixture {
    tokio: tokio::runtime::Runtime,
    root: tempfile::TempDir,
    repository: PathBuf,
}

fn commit(directory: &Path, index: usize) {
    git(directory, &["commit", "--quiet", "--allow-empty", "-m", &format!("commit {index}")]);
}

impl Fixture {
    fn new(commits: usize) -> Self {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "--quiet", "repository"]);
        let repository = root.path().join("repository");
        (0..commits).for_each(|index| commit(&repository, index));
        Self { tokio: tokio::runtime::Runtime::new().unwrap(), root, repository }
    }

    fn open(&self, data_directory: &Path) -> (Arc<DashboardSession>, RepositoryRuntime, PathBuf) {
        let database = Arc::new(store::open_app_sql_store(data_directory).unwrap());
        let dashboard = crate::support::open_session(&self.tokio, database);
        let runtime = RepositoryRuntime::new(self.tokio.handle().clone(), Arc::clone(&dashboard));
        let canonical =
            self.tokio.block_on(dashboard.open_repository(self.repository.clone())).unwrap();
        (dashboard, runtime, canonical)
    }

    fn first_page(&self) -> shared_errors::Result<GraphPage> {
        let (_dashboard, runtime, canonical) = self.open(self.root.path());
        self.tokio
            .block_on(runtime.graph_page_with_baseline(
                canonical,
                PageRequest {
                    generation: 0,
                    cursor: None,
                    limit: 500,
                    pinned_sha: None,
                    seed_filter: None,
                },
                None,
            ))
            .map(|(page, _)| page)
    }
}

#[test]
fn session_graph_page_read_returns_the_fixture_commits() {
    let commits = 3;
    let fixture = Fixture::new(commits);
    let (dashboard, runtime, canonical) = fixture.open(fixture.root.path());
    let page = fixture
        .tokio
        .block_on(runtime.graph_page_with_baseline(
            canonical.clone(),
            PageRequest {
                generation: 0,
                cursor: None,
                limit: 10,
                pinned_sha: None,
                seed_filter: None,
            },
            None,
        ))
        .map(|(page, _)| page)
        .unwrap();
    assert_eq!(page.nodes.len(), commits);
    let ReadResult::CommitGraph(cached) = fixture
        .tokio
        .block_on(
            dashboard.read(canonical.clone(), ReadOperation::CommitGraph { seed_filter: None }),
        )
        .unwrap()
    else {
        panic!("graph cache read returned another result");
    };
    assert_eq!(cached.len(), commits);
    let ReadResult::MessageInsightsSample(sample) = fixture
        .tokio
        .block_on(dashboard.read(canonical, ReadOperation::MessageInsightsSample {}))
        .unwrap()
    else {
        panic!("history-index read returned another result");
    };
    assert!(sample.bound > 0);
    assert!(sample.subjects.len() <= commits);
}

#[test]
fn a_first_open_creates_a_missing_data_directory() {
    let commits = 2;
    let fixture = Fixture::new(commits);
    let data = fixture.root.path().join("absent").join("profile");
    assert!(!data.exists());
    let (_dashboard, runtime, canonical) = fixture.open(&data);
    assert!(data.is_dir());
    let page = fixture
        .tokio
        .block_on(runtime.graph_page_with_baseline(
            canonical,
            PageRequest {
                generation: 0,
                cursor: None,
                limit: 10,
                pinned_sha: None,
                seed_filter: None,
            },
            None,
        ))
        .map(|(page, _)| page)
        .unwrap();
    assert_eq!(page.nodes.len(), commits);
}

#[test]
fn a_linked_worktree_branch_adds_its_commits_to_the_page() {
    let fixture = Fixture::new(3);
    let linked = fixture.root.path().join("linked");
    git(&fixture.repository, &["worktree", "add", "--quiet", "-b", "side", "../linked"]);
    commit(&linked, 3);
    git(&fixture.repository, &["worktree", "add", "--quiet", "--detach", "../detached", "HEAD~1"]);
    let page = fixture.first_page().unwrap();
    assert_eq!(page.nodes.len(), 4);
}

#[test]
fn a_linked_worktree_whose_directory_vanished_does_not_break_history() {
    let fixture = Fixture::new(3);
    let linked = fixture.root.path().join("linked");
    git(&fixture.repository, &["worktree", "add", "--quiet", "-b", "side", "../linked"]);
    std::fs::remove_dir_all(&linked).unwrap();
    assert!(!linked.exists());
    assert_eq!(fixture.first_page().unwrap().nodes.len(), 3);
}

#[test]
fn tags_on_non_commits_are_not_history_tips() {
    let fixture = Fixture::new(3);
    let tree = git(&fixture.repository, &["rev-parse", "HEAD^{tree}"]);
    git(&fixture.repository, &["tag", "tree-tag", &tree]);
    git(&fixture.repository, &["tag", "-a", "-m", "annotated", "annotated", "HEAD~1"]);
    assert_eq!(fixture.first_page().unwrap().nodes.len(), 3);
}

#[test]
fn a_ref_to_a_missing_object_fails_typed_and_names_the_ref() {
    let fixture = Fixture::new(3);
    let ghost = fixture.repository.join(".git/refs/heads/ghost");
    std::fs::write(&ghost, format!("{}\n", "a".repeat(40))).unwrap();
    let error = fixture.first_page().unwrap_err();
    assert!(
        matches!(&error, Error::Git { detail, .. } if detail.contains("refs/heads/ghost")),
        "{error:?}"
    );
}

#[test]
fn many_branches_stay_within_the_reference_budget() {
    let fixture = Fixture::new(3);
    let branches = 600;
    let head = git(&fixture.repository, &["rev-parse", "HEAD"]);
    let updates: String =
        (0..branches).map(|index| format!("create refs/heads/topic-{index} {head}\n")).collect();
    let mut child = Command::new("git")
        .args(["update-ref", "--stdin"])
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
        .current_dir(&fixture.repository)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), updates.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success());
    let listed = git(&fixture.repository, &["for-each-ref", "refs/heads/topic-*"]);
    assert_eq!(listed.lines().count(), branches);
    assert_eq!(fixture.first_page().unwrap().nodes.len(), 3);
}

const BASE_COMMITS: usize = 100;
const SIDE_A_COMMITS: usize = 70;
const SIDE_B_COMMITS: usize = 60;
const HEAD_COMMITS: usize = 30;

fn branch_with(fixture: &Fixture, name: &str, trunk: &str, commits: usize, first: usize) {
    git(&fixture.repository, &["switch", "--quiet", "-c", name, trunk]);
    (first..first + commits).for_each(|index| commit(&fixture.repository, index));
    git(&fixture.repository, &["switch", "--quiet", trunk]);
}

#[test]
fn the_first_page_of_three_branches_fills_the_page_and_carries_head() {
    let fixture = Fixture::new(BASE_COMMITS);
    let trunk = git(&fixture.repository, &["rev-parse", "--abbrev-ref", "HEAD"]);
    branch_with(&fixture, "side-a", &trunk, SIDE_A_COMMITS, BASE_COMMITS);
    branch_with(&fixture, "side-b", &trunk, SIDE_B_COMMITS, BASE_COMMITS + SIDE_A_COMMITS);
    let first_head = BASE_COMMITS + SIDE_A_COMMITS + SIDE_B_COMMITS;
    (first_head..first_head + HEAD_COMMITS).for_each(|index| commit(&fixture.repository, index));
    let total = BASE_COMMITS + SIDE_A_COMMITS + SIDE_B_COMMITS + HEAD_COMMITS;
    let branches = git(&fixture.repository, &["for-each-ref", "--format=%(refname)", "refs/heads"]);
    assert_eq!(branches.lines().count(), 3);
    let counted = git(&fixture.repository, &["rev-list", "--all", "--count"]);
    assert_eq!(counted, total.to_string());
    let head = git(&fixture.repository, &["rev-parse", "HEAD"]);
    let (_dashboard, runtime, canonical) = fixture.open(fixture.root.path());
    let page_size = u32::try_from(total).unwrap();
    let page = fixture
        .tokio
        .block_on(runtime.graph_page_with_baseline(
            canonical,
            PageRequest {
                generation: 0,
                cursor: None,
                limit: page_size,
                pinned_sha: None,
                seed_filter: None,
            },
            None,
        ))
        .map(|(page, _)| page)
        .unwrap();
    assert_eq!(page.nodes.len(), page_size as usize);
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    assert_eq!(model.apply(generation, Ok(page)), PageEffect::Applied);
    assert_eq!(model.len(), total);
    assert!(model.locate(&head).is_some());
    assert_ne!(model.status(), GraphStatus::Limited);
    assert_eq!(model.status(), GraphStatus::Complete);
}

#[test]
fn the_limit_notice_appears_only_when_the_node_bound_is_reached() {
    let below = PAGE_ROWS;
    let bound = DEFAULT_GRAPH_NODE_LIMIT as usize;
    let mut partial = GraphModel::default();
    let generation = partial.begin_reload();
    issue(&mut partial);
    partial.apply(generation, Ok(page(SNAPSHOT, 0, below, true)));
    assert_eq!(partial.len(), below);
    assert_ne!(partial.status(), GraphStatus::Limited);
    let mut full = GraphModel::default();
    let generation = full.begin_reload();
    issue(&mut full);
    full.apply(generation, Ok(page(SNAPSHOT, 0, bound, true)));
    assert_eq!(full.len(), bound);
    assert_eq!(full.status(), GraphStatus::Limited);
    assert!(full.request().unwrap().is_none());
}
fn branch(name: &str, target: usize) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/heads/{name}"),
        kind: RefKind::LocalBranch,
        remote_name: None,
        target_sha: sha(target),
        is_head: false,
        upstream: None,
        ahead: 0,
        behind: 0,
    }
}
struct GraphHost {
    model: GraphModel,
    menu: Option<String>,
    query: &'static str,
    scroll: ScrollHandle,
    members: CommitSelection,
    columns: GraphColumns,
    acts: Rc<RefCell<Vec<String>>>,
    hover: Option<GraphHover>,
    worktrees: Vec<WorktreeRowView>,
    opened: Rc<RefCell<Vec<String>>>,
    selects: Rc<RefCell<u32>>,
    wip_selected: bool,
    card: Option<CommitCardView>,
    pinned: bool,
}
impl Render for GraphHost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.model.set_wip(self.worktrees.clone());
        let select: CommitSelect = Rc::new(|_, _, _, _| {});
        let menu: CommitAction = Rc::new(|_, _| {});
        let selects = Rc::clone(&self.selects);
        let uncommitted: UncommittedSelect = Rc::new(move |_, _| *selects.borrow_mut() += 1);
        let opened = Rc::clone(&self.opened);
        let open: WorktreeOpen = Rc::new(move |path, _| opened.borrow_mut().push(path.to_owned()));
        let column: ColumnGestureHandler = Rc::new(|_, _, _| {});
        let context: ContextRequest = Rc::new(|_, _, _| {});
        let on_branch: CardHover = Rc::new(|_, _, _, _| {});
        let focus: CommitFocus = Rc::new(|_, _, _| {});
        let acts = Rc::clone(&self.acts);
        let act: RefAct = Rc::new(move |entry, _| acts.borrow_mut().push(entry.id.clone()));
        let copied = Rc::clone(&self.acts);
        let on_copy: HashAction = Rc::new(move |text, _| copied.borrow_mut().push(text.to_owned()));
        let on_issue: IssueOpen = Rc::new(|_, _, _, _| {});
        let on_issue_hover: IssueHover = Rc::new(|_, _, _, _| {});
        let host = cx.entity();
        let on_card: CardHover = Rc::new(move |target, hovered, _, app| {
            host.update(app, |host, cx| {
                host.card = card_of(&host.model, target).filter(|_| hovered);
                cx.notify();
            })
        });
        let on_card_dismiss: DismissHandler = Rc::new(|_| {});
        let reorder_model = HistoryReorder::default();
        let on_reorder: CommitReorder = Rc::new(|_, _, _| {});
        let branch_drop = BranchDropWiring {
            can_drop: Rc::new(|_, _, _| false),
            on_drop: Rc::new(|_, _, _, _| {}),
        };
        let found = self.model.find_hits(self.query);
        let props = CommitGraph {
            model: &self.model,
            found: &found,
            scroll: &self.scroll,
            selected: None,
            members: &self.members,
            columns: &self.columns,
            now: 0,
            menu: self.menu.as_deref(),
            menu_highlight: None,
            hover: self.hover.as_ref(),
            uncommitted_selected: self.wip_selected.then_some(CHECKOUT),
            open_pending: false,
            card: self.card.as_ref(),
            branch_card: None,
            branch_anchor: Point::default(),
            card_anchor: Default::default(),
            card_pinned: self.pinned,
            card_copied: false,
            issue_card_open: false,
            cursor: None,
            issue_binding: ReferenceBinding::default(),
            insights: None,
            heat: &GraphHeat::default(),
            reorder: reorder_model.gate(None),
            branch_draft: None,
        };
        div().size_full().child(commit_graph(
            &props,
            &CommitGraphHandlers {
                on_select: &select,
                on_menu: &menu,
                on_uncommitted: &uncommitted,
                on_open_worktree: &open,
                on_column: &column,
                on_context: &context,
                on_branch: &on_branch,
                on_card: &on_card,
                on_card_dismiss: &on_card_dismiss,
                on_copy: &on_copy,
                on_issue: &on_issue,
                on_issue_hover: &on_issue_hover,
                on_act: &act,
                on_focus: &focus,
                on_reorder: &on_reorder,
                branch_drop: &branch_drop,
            },
        ))
    }
}
fn mount_graph<'a>(
    cx: &'a mut TestAppContext,
    model: GraphModel,
    query: &'static str,
) -> &'a mut VisualTestContext {
    mount_graph_with_menu(cx, model, query, None)
}
fn mount_graph_with_menu<'a>(
    cx: &'a mut TestAppContext,
    model: GraphModel,
    query: &'static str,
    menu: Option<String>,
) -> &'a mut VisualTestContext {
    mount_recording(cx, model, query, menu, Rc::default(), None)
}
fn mount_recording<'a>(
    cx: &'a mut TestAppContext,
    model: GraphModel,
    query: &'static str,
    menu: Option<String>,
    acts: Rc<RefCell<Vec<String>>>,
    hover: Option<GraphHover>,
) -> &'a mut VisualTestContext {
    let host = GraphHost {
        acts,
        model,
        menu,
        query,
        scroll: ScrollHandle::new(),
        members: CommitSelection::default(),
        columns: GraphColumns::default(),
        hover,
        worktrees: Vec::new(),
        opened: Rc::default(),
        selects: Rc::default(),
        wip_selected: false,
        card: None,
        pinned: false,
    };
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    window
}
fn tree(path: &str, counts: ChangeCounts, current: bool) -> WorktreeRowView {
    WorktreeRowView {
        path: path.to_owned(),
        readout: WorktreeReadout::Counts(counts),
        current,
        head: Some(sha(0)),
        branch: Some(WIP_BRANCH.to_owned()),
    }
}
fn mount_wip(
    cx: &mut TestAppContext,
    worktrees: Vec<WorktreeRowView>,
    opened: Rc<RefCell<Vec<String>>>,
    selected: bool,
) -> &mut VisualTestContext {
    let host = GraphHost {
        acts: Rc::default(),
        model: loaded(PAGE_ROWS),
        menu: None,
        query: "",
        scroll: ScrollHandle::new(),
        members: CommitSelection::default(),
        columns: GraphColumns::default(),
        hover: None,
        card: None,
        pinned: false,
        worktrees,
        opened,
        selects: Rc::default(),
        wip_selected: selected,
    };
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    window
}
fn present(window: &mut VisualTestContext, selector: &str) -> bool {
    support::bounds(window, selector.to_owned()).is_some()
}
#[test]
fn a_find_without_matches_keeps_every_row_in_the_list() {
    let mut cx = TestAppContext::single();
    let window = mount_graph(&mut cx, loaded(PAGE_ROWS), "no-such-commit");
    assert!(present(window, GRAPH_LIST_SELECTOR));
}

#[test]
fn find_hits_follow_the_matcher_in_row_order_and_ignore_a_blank_query() {
    let model = loaded(PAGE_ROWS);
    let hits = model.find_hits("commit 4");
    assert_eq!(hits.len(), 11);
    assert_eq!(model.hit_sha(&hits, 0), Some(sha(4).as_str()));
    assert_eq!(model.hit_rank(&hits, &sha(4)), Some(0));
    assert!(model.find_hits("  ").is_empty());
}

#[test]
fn find_steps_wrap_around_in_both_directions() {
    assert_eq!(next_hit(None, 3, true), Some(0));
    assert_eq!(next_hit(None, 3, false), Some(2));
    assert_eq!(next_hit(Some(2), 3, true), Some(0));
    assert_eq!(next_hit(Some(0), 3, false), Some(2));
    assert_eq!(next_hit(None, 0, true), None);
}

fn ref_of(name: &str, kind: RefKind, is_head: bool, upstream: bool, target: usize) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/{name}"),
        kind,
        remote_name: None,
        target_sha: sha(target),
        is_head,
        upstream: upstream.then(|| format!("origin/{name}")),
        ahead: 0,
        behind: 0,
    }
}
fn model_with_refs(refs: &[BranchRef]) -> GraphModel {
    let mut model = loaded(PAGE_ROWS);
    model.set_refs(refs, &HashSet::new());
    model
}
#[test]
fn a_refs_reload_without_the_pinned_branch_clears_the_pin() {
    let kept = branch("kept", 9);
    let doomed = branch("doomed", 30);
    let mut model = model_with_refs(&[kept.clone(), doomed.clone()]);
    assert!(model.pin(Some(doomed.full_name.clone()), &[kept.clone(), doomed.clone()]));
    assert_eq!(model.pinned_ref(), Some(doomed.full_name.as_str()));
    let reconciled = model.set_refs(std::slice::from_ref(&kept), &HashSet::new());
    assert!(reconciled.cleared && reconciled.moved);
    assert_eq!(model.pinned_ref(), None);
    assert_eq!(model.pinned_sha(), None);
    let held = model.set_refs(&[kept], &HashSet::new());
    assert!(!held.cleared && !held.moved);
}
#[test]
fn ref_tones_follow_kind_head_and_upstream() {
    let cases = [
        (RefKind::Tag, false, false, RefTone::Tag),
        (RefKind::RemoteBranch, true, true, RefTone::Remote),
        (RefKind::LocalBranch, true, true, RefTone::Head),
        (RefKind::LocalBranch, false, true, RefTone::Tracked),
        (RefKind::LocalBranch, false, false, RefTone::Untracked),
    ];
    let mut tones = HashSet::new();
    for (kind, head, upstream, expected) in cases {
        assert_eq!(RefTone::of(kind, head, upstream), expected);
        tones.insert(expected as u8);
    }
    assert_eq!(tones.len(), cases.len());
}
#[test]
fn the_head_chip_label_is_prefixed_and_other_labels_are_not() {
    let head = GraphRefView::of(
        &ref_of("main", RefKind::LocalBranch, true, true, 0),
        &tracker_index(&[], &HashSet::new()),
    );
    let other = GraphRefView::of(
        &ref_of("dev", RefKind::LocalBranch, false, true, 0),
        &tracker_index(&[], &HashSet::new()),
    );
    assert_eq!(head.label(), copy::head_ref("main"));
    assert_eq!(other.label(), "dev");
}
#[test]
fn long_ref_labels_shorten_to_the_limit_keeping_the_last_segment() {
    let short = "feature/x";
    assert_eq!(short_ref_label(short), short);
    let long = "feature/very-long-branch-name/final-leaf";
    let shortened = short_ref_label(long);
    assert_eq!(shortened.chars().count(), theme::REF_LABEL_MAX_CHARS);
    assert!(shortened.contains(copy::REF_LABEL_ELLIPSIS));
    assert!(shortened.ends_with("final-leaf"));
    assert!(shortened.starts_with("fea"));
    let unsegmented = "a".repeat(theme::REF_LABEL_MAX_CHARS * 2);
    assert_eq!(short_ref_label(&unsegmented).chars().count(), theme::REF_LABEL_MAX_CHARS);
}
#[test]
fn a_row_with_several_refs_shows_one_chip_and_a_count_pill() {
    let refs = [
        ref_of("heads/main", RefKind::LocalBranch, true, true, 3),
        ref_of("remotes/origin/main", RefKind::RemoteBranch, false, false, 3),
        ref_of("tags/v1", RefKind::Tag, false, false, 3),
        ref_of("heads/solo", RefKind::LocalBranch, false, false, 4),
    ];
    let mut cx = TestAppContext::single();
    let window = mount_graph(&mut cx, model_with_refs(&refs), "");
    let chip = support::bounds(window, commit_ref_chip_selector(&sha(3))).unwrap();
    assert_eq!(f32::from(chip.size.height), theme::REF_CHIP_HEIGHT_PX);
    assert!(present(window, &commit_overflow_selector(&sha(3))));
    assert!(present(window, &commit_ref_chip_selector(&sha(4))));
    assert!(!present(window, &commit_overflow_selector(&sha(4))));
    assert!(!present(window, &commit_ref_chip_selector(&sha(5))));
    assert_eq!(copy::ref_overflow(2), "+2");
}
#[test]
fn the_ref_menu_lists_every_ref_on_the_commit_at_the_row_height() {
    let refs = [
        ref_of("heads/main", RefKind::LocalBranch, true, true, 3),
        ref_of("remotes/origin/main", RefKind::RemoteBranch, false, false, 3),
        ref_of("tags/v1", RefKind::Tag, false, false, 3),
    ];
    let mut cx = TestAppContext::single();
    let window = mount_graph_with_menu(&mut cx, model_with_refs(&refs), "", Some(sha(3)));
    let menu = support::bounds(window, GRAPH_MENU_SELECTOR.to_owned()).unwrap();
    assert_eq!(f32::from(menu.size.height), refs.len() as f32 * theme::GRAPH_MENU_ROW_HEIGHT_PX);
}

fn worktree_of(path: &str, branch: &str) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch_name: Some(branch.to_owned()),
        head_oid: None,
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: None,
    }
}
fn action_refs() -> [BranchRef; 5] {
    [
        ref_of("heads/main", RefKind::LocalBranch, true, true, 3),
        ref_of("heads/dev", RefKind::LocalBranch, false, true, 3),
        ref_of("heads/wt", RefKind::LocalBranch, false, true, 3),
        ref_of("remotes/origin/main", RefKind::RemoteBranch, false, false, 3),
        ref_of("tags/v1", RefKind::Tag, false, false, 3),
    ]
}
fn model_with_actions() -> GraphModel {
    let mut model = model_with_refs(&action_refs());
    let trees = [worktree_of("/trees/wt", "heads/wt"), worktree_of("/repo", "heads/main")];
    model.set_worktrees(Path::new("/repo"), &trees);
    model
}
#[test]
fn chip_colours_are_distinct_for_each_of_the_five_tones() {
    let tones =
        [RefTone::Head, RefTone::Tracked, RefTone::Untracked, RefTone::Remote, RefTone::Tag];
    let fills: HashSet<u32> = tones.iter().map(|tone| tone_colors(*tone).fill.bits()).collect();
    let texts: HashSet<u32> = tones.iter().map(|tone| tone_colors(*tone).text).collect();
    assert_eq!(fills.len(), tones.len());
    assert_eq!(texts.len(), tones.len());
}
#[test]
fn ref_actions_follow_kind_head_and_worktree_occupancy() {
    let model = model_with_actions();
    let rows = model.visible(0..PAGE_ROWS);
    let row = rows.iter().find(|(view, _)| *view.sha == sha(3)).unwrap().0.clone();
    let actions: Vec<(String, GraphRefAction)> =
        row.refs.iter().map(|entry| (entry.name.clone(), entry.action)).collect();
    assert_eq!(actions.len(), action_refs().len());
    assert_eq!(
        actions,
        vec![
            ("heads/main".to_owned(), GraphRefAction::None),
            ("heads/dev".to_owned(), GraphRefAction::Switch),
            ("heads/wt".to_owned(), GraphRefAction::OpenWorktree),
            ("remotes/origin/main".to_owned(), GraphRefAction::None),
            ("tags/v1".to_owned(), GraphRefAction::None),
        ]
    );
    let occupied: Vec<&str> =
        row.refs.iter().filter_map(|entry| entry.worktree.as_deref()).collect();
    assert_eq!(occupied, vec!["/repo", "/trees/wt"]);
}
#[test]
fn the_ref_menu_offers_a_button_only_where_an_action_exists() {
    let mut cx = TestAppContext::single();
    let window =
        mount_recording(&mut cx, model_with_actions(), "", Some(sha(3)), Rc::default(), None);
    let rows: Vec<bool> = action_refs()
        .iter()
        .map(|branch| present(window, &graph_ref_row_selector(&branch.full_name)))
        .collect();
    assert_eq!(rows.len(), action_refs().len());
    assert!(rows.iter().all(|shown| *shown));
    let buttons: Vec<bool> = action_refs()
        .iter()
        .map(|branch| present(window, &graph_ref_action_selector(&branch.full_name)))
        .collect();
    assert_eq!(buttons, vec![false, true, true, false, false]);
}
#[test]
fn clicking_a_ref_menu_button_reports_that_ref() {
    let acts = Rc::new(RefCell::new(Vec::new()));
    let mut cx = TestAppContext::single();
    let window =
        mount_recording(&mut cx, model_with_actions(), "", Some(sha(3)), Rc::clone(&acts), None);
    for name in ["refs/heads/dev", "refs/heads/wt"] {
        click_support::click(window, graph_ref_action_selector(name));
    }
    assert_eq!(*acts.borrow(), vec!["refs/heads/dev".to_owned(), "refs/heads/wt".to_owned()]);
}

#[test]
fn a_ref_menu_row_is_inert_and_only_its_button_acts() {
    let acts = Rc::new(RefCell::new(Vec::new()));
    let mut cx = TestAppContext::single();
    let window =
        mount_recording(&mut cx, model_with_actions(), "", Some(sha(3)), Rc::clone(&acts), None);
    for name in ["refs/heads/dev", "refs/heads/wt", "refs/remotes/origin/main"] {
        click_support::click(window, graph_ref_row_selector(name));
    }
    assert!(acts.borrow().is_empty());
    click_support::click(window, graph_ref_action_selector("refs/heads/dev"));
    assert_eq!(*acts.borrow(), vec!["refs/heads/dev".to_owned()]);
}
#[test]
fn a_ref_menu_row_shows_the_short_ref_name() {
    let rows = model_with_actions().visible(0..PAGE_ROWS);
    let row = rows.iter().find(|(view, _)| *view.sha == sha(3)).unwrap().0.clone();
    let titles: Vec<String> =
        row.refs.iter().map(|entry| ref_menu_title(entry).to_string()).collect();
    assert_eq!(titles.len(), action_refs().len());
    let expected: Vec<String> = action_refs().iter().map(|entry| entry.name.clone()).collect();
    assert_eq!(titles, expected);
    assert!(titles.iter().all(|title| !title.starts_with("refs/")));
}

fn open_page(count: usize) -> GraphRows {
    let mut chain = page(SNAPSHOT, 0, count, false);
    chain.nodes[count - 1].parents = Vec::new();
    chain.layout[count - 1].edges = Vec::new();
    let mut rows = GraphRows::default();
    rows.append(chain, HUGE_HISTORY).unwrap();
    rows
}

#[test]
fn hovering_keeps_only_the_ancestors_and_descendants() {
    let rows = open_page(6);
    assert_eq!(
        rows.lineage_rows(&sha(2), GraphHoverLineage::Both).unwrap(),
        HashSet::from([0, 1, 2, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(2), GraphHoverLineage::Ancestors).unwrap(),
        HashSet::from([2, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(2), GraphHoverLineage::Descendants).unwrap(),
        HashSet::from([0, 1, 2])
    );
    assert!(rows.lineage_rows(&sha(99), GraphHoverLineage::Both).is_none());
    let mut fork = page(SNAPSHOT, 0, 6, false);
    fork.nodes[1].parents = vec![sha(3)];
    fork.layout[1].edges[0].parent_sha = sha(3);
    fork.layout[1].edges[0].parent_row = 3;
    fork.nodes[5].parents = Vec::new();
    fork.layout[5].edges = Vec::new();
    let mut rows = GraphRows::default();
    rows.append(fork, HUGE_HISTORY).unwrap();
    assert_eq!(
        rows.lineage_rows(&sha(2), GraphHoverLineage::Both).unwrap(),
        HashSet::from([2, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(1), GraphHoverLineage::Both).unwrap(),
        HashSet::from([0, 1, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(1), GraphHoverLineage::Ancestors).unwrap(),
        HashSet::from([1, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(1), GraphHoverLineage::Descendants).unwrap(),
        HashSet::from([0, 1])
    );
}

#[test]
fn the_lineage_spans_every_loaded_row_beyond_the_old_node_limit() {
    let count = 6000;
    let rows = open_page(count);
    let middle = rows.lineage_rows(&sha(3000), GraphHoverLineage::Both).unwrap();
    assert_eq!(middle.len(), count);
    assert!(middle.contains(&0) && middle.contains(&(count - 1)));
    let tip = rows.lineage_rows(&sha(0), GraphHoverLineage::Both).unwrap();
    assert_eq!(tip.len(), count);
}

#[test]
fn rail_segments_name_their_child_and_parent_rows() {
    let mut rows = GraphRows::default();
    rows.append(linked_pair(1, 1), HUGE_HISTORY).unwrap();
    let rails = rows.rails(0..2);
    let segments: Vec<_> = rails
        .iter()
        .flat_map(|rail| rail.segments.iter())
        .filter(|segment| segment.child_row == 0)
        .collect();
    assert_eq!(segments.len(), 2);
    assert!(segments.iter().all(|segment| segment.child_row == 0 && segment.parent_row == 1));
    assert!(segments.iter().all(|segment| segment.parent_lane == 0));
}

#[test]
fn the_rail_follows_the_widest_loaded_lane() {
    let mut rows = GraphRows::default();
    assert_eq!(rows.lane_count(), 0);
    rows.append(linked_pair(4, 1), HUGE_HISTORY).unwrap();
    assert_eq!(rows.lane_count(), 5);
}

#[test]
fn the_rail_width_is_ten_pixels_per_lane_between_the_minimum_and_the_overflow_cap() {
    let lane = theme::GRAPH_LANE_WIDTH_PX;
    assert_eq!(rail_width(0), theme::GRAPH_RAIL_MIN_PX);
    assert_eq!(rail_width(4), theme::GRAPH_RAIL_MIN_PX);
    assert_eq!(rail_width(7), 7.0 * lane);
    assert_eq!(rail_width(13), theme::GRAPH_RAIL_WIDTH_PX);
    assert_eq!(rail_width(40), theme::GRAPH_RAIL_WIDTH_PX);
    let mut columns = GraphColumns::default();
    columns.set_lane_count(7);
    assert_eq!(columns.width(GraphColumn::Graph), 7.0 * lane);
    columns.begin(GraphColumn::Graph, 0.0);
    columns.drag_to(-10.0);
    columns.end();
    let dragged = columns.width(GraphColumn::Graph);
    columns.set_lane_count(12);
    assert_eq!(columns.width(GraphColumn::Graph), dragged);
}

#[test]
fn a_hover_dims_every_row_outside_its_lineage() {
    let hover = GraphHover::new(sha(1), 1, HashSet::from([1]), GraphHoverLineage::Both);
    assert!(hover.dims(0) && hover.dims(2) && !hover.dims(1));
}

#[test]
fn the_model_builds_a_hover_for_a_loaded_commit_only() {
    let model = loaded(6);
    let hover = model.hover_for(&sha(2), GraphHoverLineage::Both).unwrap();
    assert_eq!(hover.sha, sha(2));
    assert!(model.hover_for(&sha(99), GraphHoverLineage::Both).is_none());
}

#[test]
fn a_dimmed_graph_still_draws_every_visible_row() {
    let model = loaded(6);
    let hover =
        Some(GraphHover::new(sha(2), 2, HashSet::from([2, 3, 4, 5]), GraphHoverLineage::Both));
    let mut cx = TestAppContext::single();
    let window = mount_recording(&mut cx, model, "", None, Rc::default(), hover);
    assert!(present(window, GRAPH_LIST_SELECTOR));
    let expected = visible_rows(theme::COMMIT_ROW_HEIGHT_PX, 0.0, VIEWPORT_PX, 6).len();
    let drawn = (0..6).filter(|index| present(window, &commit_row_selector(&sha(*index)))).count();
    assert_eq!(expected, 6);
    assert_eq!(drawn, expected);
}

const EDGE_EPSILON: f32 = 0.01;
const EDGE_ROWS: usize = 4;

fn edge_rails(child_lane: usize, parent_lane: usize) -> Vec<RowRail> {
    let mut chain = page(SNAPSHOT, 0, EDGE_ROWS, false);
    chain.layout[0].lane = child_lane;
    chain.nodes[0].parents = vec![sha(EDGE_ROWS - 1)];
    chain.layout[0].edges = vec![GraphLayoutEdge {
        parent_sha: sha(EDGE_ROWS - 1),
        parent_lane,
        parent_row: EDGE_ROWS - 1,
    }];
    let mut rows = GraphRows::default();
    rows.append(chain, HUGE_HISTORY).unwrap();
    rows.rails(0..EDGE_ROWS)
}

fn child_segment(rail: &RowRail) -> RailSegment {
    let own: Vec<RailSegment> =
        rail.segments.iter().copied().filter(|segment| segment.child_row == 0).collect();
    assert_eq!(own.len(), 1);
    own[0]
}

#[test]
fn a_lane_changing_edge_is_one_continuous_curve_across_every_row_it_spans() {
    let height = theme::COMMIT_ROW_HEIGHT_PX;
    let rails = edge_rails(1, 0);
    let rows: Vec<Vec<(f32, f32)>> = rails
        .iter()
        .enumerate()
        .map(|(row, rail)| edge_points(&child_segment(rail), row, height))
        .collect();
    assert_eq!(rows.len(), EDGE_ROWS);
    assert_eq!(rows[0][0], (lane_x(1), height * 0.5));
    let last = rows[EDGE_ROWS - 1].last().unwrap();
    assert!(
        (last.0 - lane_x(0)).abs() < EDGE_EPSILON && (last.1 - height * 0.5).abs() < EDGE_EPSILON
    );
    for (row, points) in rows.iter().enumerate() {
        assert_eq!(points.len(), theme::GRAPH_CURVE_STEPS + 1);
        assert!(
            points.iter().all(|point| point.1 >= -EDGE_EPSILON && point.1 <= height + EDGE_EPSILON)
        );
        assert!(points.windows(2).all(|pair| pair[1].0 <= pair[0].0 + EDGE_EPSILON));
        if let Some(next) = rows.get(row + 1) {
            let (exit, entry) = (points.last().unwrap(), next[0]);
            assert!((exit.0 - entry.0).abs() < EDGE_EPSILON);
            assert!((exit.1 - height - entry.1).abs() < EDGE_EPSILON);
        }
    }
    let middle = &rows[1];
    assert!(middle[0].0 < lane_x(1) && middle[0].0 > lane_x(0));
}

#[test]
fn lane_changing_edges_meet_across_worktree_rows() {
    let height = theme::COMMIT_ROW_HEIGHT_PX;
    for (parent_row, anchors, unanchored) in [
        (EDGE_ROWS - 1, vec![], false),
        (EDGE_ROWS - 1, vec![1], false),
        (EDGE_ROWS - 1, vec![1, 1], false),
        (EDGE_ROWS - 1, vec![0], false),
        (EDGE_ROWS - 1, vec![3], false),
        (EDGE_ROWS - 1, vec![3, 3], false),
        (EDGE_ROWS - 1, vec![0, 3], false),
        (EDGE_ROWS - 1, vec![1, 2], true),
        (EDGE_ROWS - 1, vec![], true),
        (EDGE_ROWS + 5, vec![1], true),
        (HUGE_HISTORY / PAGE_ROWS, vec![1, 1], false),
    ] {
        let mut chain = page(SNAPSHOT, 0, EDGE_ROWS, false);
        chain.layout[0].lane = 1;
        chain.nodes[0].parents = vec![sha(parent_row)];
        chain.layout[0].edges =
            vec![GraphLayoutEdge { parent_sha: sha(parent_row), parent_lane: 0, parent_row }];
        let mut model = GraphModel::default();
        let generation = model.begin_reload();
        issue(&mut model);
        assert_eq!(model.apply(generation, Ok(chain)), PageEffect::Applied);
        let mut trees: Vec<_> = anchors
            .iter()
            .enumerate()
            .map(|(index, anchor)| {
                let mut worktree = tree(&format!("/trees/{index}"), ALL_COUNTS, false);
                worktree.head = Some(sha(*anchor));
                worktree
            })
            .collect();
        if unanchored {
            trees.push(unavailable_tree(SPARE));
        }
        model.set_wip(trees);
        let rows = model.rows(0..model.display_len());
        assert_eq!(rows.len(), EDGE_ROWS + anchors.len() + usize::from(unanchored));
        let child = model.display_index(&sha(0)).unwrap();
        let parent = parent_row
            + anchors.iter().filter(|anchor| **anchor <= parent_row).count()
            + usize::from(unanchored);
        let unchanged = edge_rails(1, 0);
        let mut previous: Option<(f32, f32)> = None;
        for (display, row) in rows.iter().enumerate() {
            let rail = match row {
                GraphRow::Commit(_, rail) | GraphRow::Wip { rail, .. } => rail,
            };
            let segments: Vec<_> = rail
                .segments
                .iter()
                .filter(|segment| segment.style == RailStyle::Committed && segment.child_row == 0)
                .collect();
            if display < child {
                assert_eq!(segments.len(), 0);
                continue;
            }
            assert_eq!(segments.len(), 1, "anchors {anchors:?}, display {display}");
            let points = rail.points(segments[0], height);
            assert_eq!(points.len(), theme::GRAPH_CURVE_STEPS + 1);
            if anchors.is_empty() && !unanchored {
                assert_eq!(
                    points,
                    edge_points(&child_segment(&unchanged[display]), display, height)
                );
            }
            let single = model.rows(display..display + 1);
            assert_eq!(single.len(), 1);
            let single_rail = match &single[0] {
                GraphRow::Commit(_, rail) | GraphRow::Wip { rail, .. } => rail,
            };
            assert_eq!(rail.segments, single_rail.segments);
            assert_eq!(points, single_rail.points(segments[0], height));
            let mapped = RailSegment { child_row: child, parent_row: parent, ..*segments[0] };
            assert_eq!(points, edge_points(&mapped, display, height));
            let hover =
                GraphHover::new(sha(0), 0, HashSet::from([0, parent_row]), GraphHoverLineage::Both);
            assert_eq!(Dimming::new(Some(hover), 0).edge(segments[0]), 1.0);
            let child_only =
                GraphHover::new(sha(0), 0, HashSet::from([0]), GraphHoverLineage::Both);
            assert_eq!(
                Dimming::new(Some(child_only), 0).edge(segments[0]),
                theme::GRAPH_HOVER_DIM_OPACITY
            );
            let entry = points[0];
            if let Some((x, y)) = previous {
                assert!((entry.0 - x).abs() < EDGE_EPSILON);
                assert!((entry.1 + height - y).abs() < EDGE_EPSILON);
                assert!(entry.1.abs() < EDGE_EPSILON);
            } else {
                assert_eq!(entry, (lane_x(1), height * 0.5));
            }
            let exit = *points.last().unwrap();
            if display == parent {
                assert!((exit.0 - lane_x(0)).abs() < EDGE_EPSILON);
                assert!((exit.1 - height * 0.5).abs() < EDGE_EPSILON);
            } else {
                assert!((exit.1 - height).abs() < EDGE_EPSILON);
            }
            previous = Some(exit);
        }
        assert!(previous.is_some());
    }
}

#[test]
fn an_edge_to_a_parent_beyond_the_loaded_rows_runs_to_the_last_row() {
    let mut chain = page(SNAPSHOT, 0, EDGE_ROWS, true);
    chain.layout[0].lane = 1;
    chain.nodes[0].parents = vec![sha(EDGE_ROWS + 5)];
    chain.layout[0].edges = Vec::new();
    let mut rows = GraphRows::default();
    rows.append(chain, HUGE_HISTORY).unwrap();
    let rails = rows.rails(1..EDGE_ROWS);
    assert_eq!(rails.len(), EDGE_ROWS - 1);
    assert!(rails.iter().all(|rail| {
        rail.segments
            .iter()
            .any(|segment| segment.child_row == 0 && segment.from_lane == 1 && segment.to_lane == 1)
    }));
}

#[test]
fn a_same_lane_edge_stays_a_vertical_slice_per_row() {
    let height = theme::COMMIT_ROW_HEIGHT_PX;
    let rails = edge_rails(0, 0);
    assert_eq!(rails.len(), EDGE_ROWS);
    let slices: Vec<Vec<(f32, f32)>> = rails
        .iter()
        .enumerate()
        .flat_map(|(row, rail)| rail.segments.iter().map(move |segment| (row, segment)))
        .map(|(row, segment)| edge_points(segment, row, height))
        .collect();
    assert!(slices.len() >= EDGE_ROWS);
    assert!(slices.iter().all(|points| points.len() == 2));
    assert!(slices.iter().all(|points| points[0].0 == lane_x(0) && points[1].0 == lane_x(0)));
}

#[test]
fn the_curve_samples_the_requested_window_of_a_two_pixel_bezier() {
    let (from, to) = ((15.0, 0.0), (5.0, 28.0));
    let whole = bezier(from, to, (0.0, 1.0));
    assert_eq!(whole.len(), theme::GRAPH_CURVE_STEPS + 1);
    assert_eq!(whole[0], from);
    let end = whole.last().unwrap();
    assert!((end.0 - to.0).abs() < EDGE_EPSILON && (end.1 - to.1).abs() < EDGE_EPSILON);
    let half = bezier(from, to, (0.0, 0.5));
    let centre = half.last().unwrap();
    assert!((centre.0 - (from.0 + to.0) * 0.5).abs() < EDGE_EPSILON);
}

#[test]
fn edges_past_the_visible_lanes_dash_with_the_overflow_pattern() {
    let height = theme::COMMIT_ROW_HEIGHT_PX;
    let edge_spans =
        |segment: &RailSegment| spans(&edge_points(segment, 0, height), edge_dash(segment));
    let [on, off] = theme::GRAPH_OVERFLOW_DASH_PX;
    let visible = edge_rails(theme::GRAPH_VISIBLE_LANES - 1, theme::GRAPH_VISIBLE_LANES - 1);
    let past = edge_rails(theme::GRAPH_VISIBLE_LANES, theme::GRAPH_VISIBLE_LANES);
    let solid = child_segment(&visible[0]);
    let dashed = child_segment(&past[0]);
    assert_eq!(edge_dash(&solid), None);
    assert_eq!(edge_dash(&dashed), Some([on, off]));
    let solid_spans = edge_spans(&solid);
    assert_eq!(solid_spans.len(), 1);
    let lit: f32 = edge_spans(&dashed).iter().map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1)).sum();
    let drawn = height * 0.5;
    let expected = (drawn / (on + off)).floor() * on + (drawn % (on + off)).min(on);
    assert!((lit - expected).abs() < EDGE_EPSILON);
    assert!(edge_spans(&dashed).len() > 1);
}

#[test]
fn nodes_past_the_visible_lanes_are_diamonds_and_visible_ones_circles() {
    let circles: Vec<usize> = (0..theme::GRAPH_VISIBLE_LANES * 2)
        .filter(|lane| node_shape(*lane) == NodeShape::Circle)
        .collect();
    let diamonds: Vec<usize> = (0..theme::GRAPH_VISIBLE_LANES * 2)
        .filter(|lane| node_shape(*lane) == NodeShape::Diamond)
        .collect();
    assert_eq!(circles.len(), theme::GRAPH_VISIBLE_LANES);
    assert_eq!(diamonds.len(), theme::GRAPH_VISIBLE_LANES);
    assert!(diamonds.iter().all(|lane| overflows(*lane)));
    assert_eq!(lane_x(40), lane_x(theme::GRAPH_VISIBLE_LANES));
}

#[test]
fn dimming_applies_to_edges_and_nodes_only_for_dimmed_rows() {
    let hover = GraphHover::new(sha(0), 0, HashSet::from([0, 1]), GraphHoverLineage::Both);
    let rails = edge_rails(0, 0);
    let touching = rails[0].segments[0];
    let across = RailSegment { child_row: 0, parent_row: 2, ..touching };
    let apart = RailSegment { child_row: 0, parent_row: 1, ..touching };
    let dimmed_row = Dimming::new(Some(hover.clone()), 2);
    let clear_row = Dimming::new(Some(hover.clone()), 0);
    assert_eq!(dimmed_row.node(), theme::GRAPH_HOVER_DIM_OPACITY);
    assert_eq!(clear_row.node(), 1.0);
    assert_eq!(clear_row.edge(&across), theme::GRAPH_HOVER_DIM_OPACITY);
    assert_eq!(clear_row.edge(&apart), 1.0);
    assert_eq!(Dimming::new(None, 2).node(), 1.0);
}

const WIP_BRANCH: &str = "main";
const CHECKOUT: &str = "/work/checkout";
const LINKED: &str = "/work/linked";
const SPARE: &str = "/work/spare";
const ALL_COUNTS: ChangeCounts = ChangeCounts { conflicted: 1, modified: 2, added: 3, deleted: 4 };
const NO_CONFLICTS: ChangeCounts =
    ChangeCounts { conflicted: 0, modified: 2, added: 3, deleted: 4 };
const CLEAN: ChangeCounts = ChangeCounts { conflicted: 0, modified: 0, added: 0, deleted: 0 };
#[test]
fn the_wip_row_shows_counts_the_current_marker_and_the_author_cell() {
    let mut cx = TestAppContext::single();
    let window = mount_wip(&mut cx, vec![tree(CHECKOUT, ALL_COUNTS, true)], Rc::default(), false);
    let selectors = [
        uncommitted_row_selector(CHECKOUT),
        uncommitted_counts_selector(CHECKOUT),
        uncommitted_current_selector(CHECKOUT),
        uncommitted_name_selector(CHECKOUT),
    ];
    let mounted = selectors.iter().filter(|selector| present(window, selector)).count();
    assert_eq!(mounted, selectors.len());
    assert!(!present(window, &uncommitted_open_selector(CHECKOUT)));
    assert_eq!(ALL_COUNTS.total(), 10);
}
#[test]
fn every_count_symbol_is_shown_and_the_conflict_symbol_hides_at_zero() {
    let symbols = [
        copy::GRAPH_WIP_CONFLICTED,
        copy::GRAPH_WIP_MODIFIED,
        copy::GRAPH_WIP_ADDED,
        copy::GRAPH_WIP_DELETED,
    ];
    let mut cx = TestAppContext::single();
    let full = mount_wip(&mut cx, vec![tree(CHECKOUT, ALL_COUNTS, true)], Rc::default(), false);
    let shown =
        symbols.iter().filter(|s| present(full, &uncommitted_count_selector(CHECKOUT, s))).count();
    assert_eq!(shown, symbols.len());
    let mut other = TestAppContext::single();
    let clean =
        mount_wip(&mut other, vec![tree(CHECKOUT, NO_CONFLICTS, true)], Rc::default(), false);
    let hidden: Vec<bool> =
        symbols.iter().map(|s| present(clean, &uncommitted_count_selector(CHECKOUT, s))).collect();
    assert_eq!(hidden, vec![false, true, true, true]);
}
#[test]
fn a_clean_worktree_and_a_loading_one_hide_the_wip_row() {
    let mut cx = TestAppContext::single();
    let clean = mount_wip(&mut cx, vec![tree(CHECKOUT, CLEAN, true)], Rc::default(), false);
    assert!(!present(clean, &uncommitted_row_selector(CHECKOUT)));
    let mut other = TestAppContext::single();
    let unknown = mount_wip(&mut other, Vec::new(), Rc::default(), false);
    assert!(!present(unknown, &uncommitted_row_selector(CHECKOUT)));
    assert!(present(unknown, GRAPH_LIST_SELECTOR));
}
#[test]
fn every_worktree_gets_a_row_and_only_the_other_ones_offer_to_open() {
    let rows = vec![
        tree(CHECKOUT, ALL_COUNTS, true),
        tree(LINKED, NO_CONFLICTS, false),
        tree(SPARE, ALL_COUNTS, false),
    ];
    let mut cx = TestAppContext::single();
    let window = mount_wip(&mut cx, rows.clone(), Rc::default(), false);
    let mounted =
        rows.iter().filter(|row| present(window, &uncommitted_row_selector(&row.path))).count();
    assert_eq!(mounted, rows.len());
    let offers: Vec<bool> =
        rows.iter().map(|row| present(window, &uncommitted_open_selector(&row.path))).collect();
    assert_eq!(offers, vec![false, true, true]);
    let markers: Vec<bool> =
        rows.iter().map(|row| present(window, &uncommitted_current_selector(&row.path))).collect();
    assert_eq!(markers, vec![true, false, false]);
}
#[test]
fn clicking_open_worktree_reports_that_worktree_only() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let rows = vec![
        tree(CHECKOUT, ALL_COUNTS, true),
        tree(LINKED, NO_CONFLICTS, false),
        tree(SPARE, ALL_COUNTS, false),
    ];
    let mut cx = TestAppContext::single();
    let window = mount_wip(&mut cx, rows, Rc::clone(&opened), false);
    click_support::click(window, uncommitted_open_selector(SPARE));
    click_support::click(window, uncommitted_open_selector(LINKED));
    assert_eq!(*opened.borrow(), vec![SPARE.to_owned(), LINKED.to_owned()]);
}
#[test]
fn the_selected_wip_row_carries_the_accent_bar_and_an_unselected_one_does_not() {
    let mut cx = TestAppContext::single();
    let selected =
        mount_wip(&mut cx, vec![tree(CHECKOUT, NO_CONFLICTS, true)], Rc::default(), true);
    assert!(present(selected, GRAPH_ROW_ACCENT_BAR_SELECTOR));
    let mut other = TestAppContext::single();
    let idle =
        mount_wip(&mut other, vec![tree(CHECKOUT, NO_CONFLICTS, true)], Rc::default(), false);
    assert!(!present(idle, GRAPH_ROW_ACCENT_BAR_SELECTOR));
}
#[test]
fn worktree_rows_lead_with_the_current_one_and_skip_unloaded_status() {
    let listing = [
        worktree_of(CHECKOUT, "heads/main"),
        worktree_of(LINKED, "heads/linked"),
        worktree_of(SPARE, "heads/spare"),
    ];
    let loaded =
        std::collections::BTreeMap::from([(LINKED.to_owned(), WorktreeReadout::Counts(CLEAN))]);
    let rows = worktree_rows(Path::new(CHECKOUT), Some(ALL_COUNTS), &listing, &loaded);
    let paths: Vec<&str> = rows.iter().map(|row| row.path.as_str()).collect();
    assert_eq!(paths, vec![CHECKOUT, LINKED]);
    assert_eq!(rows.iter().filter(|row| row.current).count(), 1);
    assert!(
        worktree_rows(Path::new(CHECKOUT), None, &listing, &loaded).iter().all(|row| !row.current)
    );
}

fn card_of(model: &GraphModel, target: &str) -> Option<CommitCardView> {
    let (node, date) = model.detail(target)?;
    Some(CommitCardView::new(node, date, model.refs_for(target), 1_700_000_000 + 7_200))
}

#[test]
fn an_unavailable_worktree_is_left_out_of_the_graph_and_gets_no_status_read() {
    let mut gone = worktree_of(SPARE, "heads/spare");
    gone.unavailable_reason = Some(WorktreeUnavailableReason::Missing);
    let listing = [worktree_of(CHECKOUT, "heads/main"), worktree_of(LINKED, "heads/linked"), gone];
    let targets = worktree_status_targets(Path::new(CHECKOUT), &listing);
    assert_eq!(targets, vec![LINKED.to_owned()]);
    let loaded =
        std::collections::BTreeMap::from([(LINKED.to_owned(), WorktreeReadout::Counts(CLEAN))]);
    let rows = worktree_rows(Path::new(CHECKOUT), Some(ALL_COUNTS), &listing, &loaded);
    let paths: Vec<&str> = rows.iter().map(|row| row.path.as_str()).collect();
    assert_eq!(paths, vec![CHECKOUT, LINKED]);
}

fn card_for(model: &GraphModel, index: usize) -> CommitCardView {
    card_of(model, &sha(index)).unwrap()
}
fn mount_card(
    cx: &mut TestAppContext,
    model: GraphModel,
    card: Option<CommitCardView>,
    pinned: bool,
    acts: Rc<RefCell<Vec<String>>>,
) -> &mut VisualTestContext {
    mount_card_with(cx, model, card, pinned, acts, GraphColumns::default())
}
fn mount_card_with(
    cx: &mut TestAppContext,
    model: GraphModel,
    card: Option<CommitCardView>,
    pinned: bool,
    acts: Rc<RefCell<Vec<String>>>,
    columns: GraphColumns,
) -> &mut VisualTestContext {
    let host = GraphHost {
        acts,
        model,
        menu: None,
        query: "",
        scroll: ScrollHandle::new(),
        members: CommitSelection::default(),
        columns,
        hover: None,
        worktrees: Vec::new(),
        opened: Rc::default(),
        selects: Rc::default(),
        wip_selected: false,
        card,
        pinned,
    };
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    window
}
fn key(text: &'static str) -> Option<CardKey> {
    CardKey::of(&gpui::Keystroke::parse(text).unwrap())
}
#[test]
fn arrows_home_end_enter_and_alt_down_map_to_card_keys() {
    let cases = [
        ("down", Some(CardKey::Move(CardMove::Next))),
        ("up", Some(CardKey::Move(CardMove::Previous))),
        ("home", Some(CardKey::Move(CardMove::First))),
        ("end", Some(CardKey::Move(CardMove::Last))),
        ("enter", Some(CardKey::Select)),
        ("alt-down", Some(CardKey::Open)),
        ("escape", Some(CardKey::Dismiss)),
        ("alt-up", None),
        ("ctrl-down", None),
        ("cmd-down", None),
        ("shift-down", None),
        ("a", None),
    ];
    assert!(cases.iter().filter(|(_, expected)| expected.is_some()).count() >= 2);
    for (text, expected) in cases {
        assert_eq!(key(text), expected, "{text}");
    }
}
#[test]
fn the_cursor_moves_one_row_and_clamps_at_both_ends() {
    let cases = [
        (CardMove::Next, Some(2), 5, Some(3)),
        (CardMove::Next, Some(4), 5, Some(4)),
        (CardMove::Next, None, 5, Some(0)),
        (CardMove::Previous, Some(2), 5, Some(1)),
        (CardMove::Previous, Some(0), 5, Some(0)),
        (CardMove::First, Some(3), 5, Some(0)),
        (CardMove::Last, Some(1), 5, Some(4)),
        (CardMove::Last, None, 0, None),
        (CardMove::Next, Some(0), 0, None),
    ];
    assert!(cases.iter().filter(|(_, _, _, expected)| expected.is_some()).count() >= 2);
    for (movement, current, total, expected) in cases {
        assert_eq!(cursor_target(movement, current, total), expected, "{movement:?} {current:?}");
    }
}
#[test]
fn scrolling_a_row_into_view_moves_the_minimum_distance() {
    let row = theme::COMMIT_ROW_HEIGHT_PX;
    let viewport = row * 10.0;
    assert_eq!(reveal_span(3.0 * row, row, viewport, 0.0), 0.0);
    assert_eq!(reveal_span(10.0 * row, row, viewport, 0.0), row);
    assert_eq!(reveal_span(2.0 * row, row, viewport, row * 5.0), row * 2.0);
    assert_eq!(reveal_span(5.0 * row, row, 0.0, row * 2.0), row * 2.0);
}
#[test]
fn hovering_opens_after_the_delay_and_leaving_cancels_a_pending_open() {
    let mut card = CommitCard::default();
    let first = card.hover("a", true).unwrap();
    assert_eq!(first.delay_ms, theme::COMMIT_CARD_OPEN_DELAY_MS);
    assert!(first.show);
    assert!(card.hover("a", false).is_none());
    card.settle(first, "a".to_owned());
    assert!(card.open().is_none());
    let second = card.hover("a", true).unwrap();
    card.settle(second, "a".to_owned());
    assert_eq!(card.open(), Some("a"));
    assert!(!card.pinned());
}
#[test]
fn leaving_closes_after_the_delay_unless_the_card_is_re_entered() {
    let mut card = CommitCard::default();
    let open = card.hover("a", true).unwrap();
    card.settle(open, "a".to_owned());
    assert!(card.hover("a", true).is_none());
    let close = card.hover("a", false).unwrap();
    assert_eq!(close.delay_ms, theme::COMMIT_CARD_CLOSE_DELAY_MS);
    assert!(!close.show);
    assert!(card.hover("a", true).is_none());
    card.settle(close, "a".to_owned());
    assert_eq!(card.open(), Some("a"));
    let leave = card.hover("a", false).unwrap();
    card.settle(leave, "a".to_owned());
    assert!(card.open().is_none());
    assert!(!card.dismiss());
}
#[test]
fn a_keyboard_opened_card_stays_open_when_the_pointer_leaves() {
    let mut card = CommitCard::default();
    card.open_pinned("a".to_owned());
    assert!(card.pinned());
    assert!(card.hover("a", false).is_none());
    assert_eq!(card.open(), Some("a"));
    assert!(card.dismiss());
    assert!(card.open().is_none() && !card.pinned());
}
#[test]
fn a_dismissed_card_is_no_longer_pinned_and_a_later_keyboard_open_pins_again() {
    let mut card = CommitCard::default();
    card.open_pinned("a".to_owned());
    card.dismiss();
    assert!(!card.pinned());
    card.open_pinned("b".to_owned());
    assert_eq!((card.open(), card.pinned()), (Some("b"), true));
}
#[test]
fn the_card_lists_the_commit_identity_date_parents_and_refs() {
    let refs = [
        ref_of("heads/main", RefKind::LocalBranch, true, true, 3),
        ref_of("tags/v1", RefKind::Tag, false, false, 3),
    ];
    let model = model_with_refs(&refs);
    let view = card_for(&model, 3);
    assert_eq!(view.parents, vec![sha(4)]);
    assert_eq!(view.refs.len(), refs.len());
    assert_eq!(view.initials.as_ref(), "AD");
    assert!(view.when.contains(copy::COMMIT_CARD_DATE_SEPARATOR));
    assert!(view.body.is_none());
}
#[test]
fn the_mounted_card_is_380_wide_and_copies_the_sha_a_parent_and_a_ref() {
    let refs = [ref_of("heads/main", RefKind::LocalBranch, true, true, 3)];
    let model = model_with_refs(&refs);
    let view = card_for(&model, 3);
    let id = view.refs[0].id.clone();
    let copies = Rc::new(RefCell::new(Vec::new()));
    let mut cx = TestAppContext::single();
    let window = mount_card(&mut cx, model, Some(view), false, Rc::clone(&copies));
    let root = support::bounds(window, COMMIT_CARD_ROOT_SELECTOR.to_owned()).unwrap();
    let expected = theme::COMMIT_CARD_WIDTH_PX - 2.0 * theme::PANEL_BORDER_PX;
    assert!((f32::from(root.size.width) - expected).abs() < 1.0);
    assert!(!present(window, COMMIT_CARD_PIN_SELECTOR));
    let targets = [
        commit_card_copy_selector(&sha(3)),
        commit_card_copy_selector(&sha(4)),
        commit_card_ref_selector(&id),
    ];
    for selector in &targets {
        assert!(present(window, selector), "{selector}");
        click_support::click(window, selector.clone());
    }
    assert_eq!(*copies.borrow(), vec![sha(3), sha(4), id]);
}
#[test]
fn a_pinned_card_shows_the_pin_and_a_root_commit_has_no_parent_copy() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    let mut root = page(SNAPSHOT, 0, 1, false);
    root.nodes[0].parents.clear();
    model.apply(generation, Ok(root));
    let view = card_for(&model, 0);
    assert!(view.parents.is_empty());
    let mut cx = TestAppContext::single();
    let window = mount_card(&mut cx, model, Some(view), true, Rc::default());
    assert!(present(window, COMMIT_CARD_PIN_SELECTOR));
    assert!(present(window, &commit_card_copy_selector(&sha(0))));
    assert!(!present(window, &commit_card_copy_selector(&sha(1))));
    assert!(!present(window, COMMIT_CARD_STATUS_SELECTOR));
}
#[test]
fn without_an_open_card_nothing_is_floated() {
    let mut cx = TestAppContext::single();
    let window = mount_card(&mut cx, loaded(PAGE_ROWS), None, false, Rc::default());
    assert!(!present(window, COMMIT_CARD_ROOT_SELECTOR));
}

struct ScopeHost {
    rows_focus: FocusHandle,
    input_focus: FocusHandle,
    row_keys: Rc<RefCell<Vec<CardKey>>>,
}
impl Render for ScopeHost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = commit_rows_scope(div().size_full(), &self.rows_focus).on_key_down(cx.listener(
            |this, event: &KeyDownEvent, _, _| {
                if let Some(key) = CardKey::of(&event.keystroke) {
                    this.row_keys.borrow_mut().push(key);
                }
            },
        ));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().size_full().track_focus(&self.input_focus))
            .child(rows)
    }
}
#[test]
fn navigation_keys_typed_in_a_sibling_input_never_reach_the_commit_rows() {
    let mut cx = TestAppContext::single();
    let row_keys: Rc<RefCell<Vec<CardKey>>> = Rc::default();
    let recorded = Rc::clone(&row_keys);
    let (host, window) = cx.add_window_view(move |_, cx| ScopeHost {
        rows_focus: cx.focus_handle(),
        input_focus: cx.focus_handle(),
        row_keys: recorded,
    });
    support::redraw(window);
    let rows_focus = host.read_with(window, |host, _| host.rows_focus.clone());
    let input_focus = host.read_with(window, |host, _| host.input_focus.clone());
    window.update(|window, cx| window.focus(&rows_focus, cx));
    window.simulate_keystrokes("down");
    let reached_rows = row_keys.borrow().len();
    assert_eq!(reached_rows, 1);
    window.update(|window, cx| window.focus(&input_focus, cx));
    window.simulate_keystrokes("down up home end enter escape");
    assert_eq!(row_keys.borrow().len(), reached_rows);
}

fn unavailable_tree(path: &str) -> WorktreeRowView {
    WorktreeRowView {
        path: path.to_owned(),
        readout: WorktreeReadout::Unavailable(None),
        current: false,
        head: None,
        branch: None,
    }
}

fn wip_rows_of(model: &GraphModel) -> Vec<GraphRow> {
    model
        .rows(0..model.display_len())
        .into_iter()
        .filter(|row| matches!(row, GraphRow::Wip { .. }))
        .collect()
}

#[test]
fn a_wip_row_is_a_hollow_node_with_a_dashed_edge_and_commit_rows_stay_solid() {
    let mut model = loaded(3);
    model.set_wip(vec![tree(CHECKOUT, ALL_COUNTS, true)]);
    let rows = model.rows(0..model.display_len());
    let wip = wip_rows_of(&model);
    assert_eq!(wip.len(), 1);
    let GraphRow::Wip { rail, .. } = &wip[0] else { unreachable!("filtered to WIP rows") };
    assert_eq!(rail.style, RailStyle::Pending);
    assert!(!rail.segments.is_empty());
    assert!(rail.segments.iter().all(|segment| edge_dash(segment).is_some()));
    let committed: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            GraphRow::Commit(_, rail) => Some(rail),
            GraphRow::Wip { .. } => None,
        })
        .collect();
    assert_eq!(committed.len(), 3);
    assert!(committed.iter().all(|rail| rail.style == RailStyle::Committed));
}

#[test]
fn a_zero_change_worktree_row_is_hidden_and_an_unavailable_one_stays() {
    let mut model = loaded(3);
    model.set_wip(vec![
        tree(CHECKOUT, ALL_COUNTS, true),
        tree(LINKED, CLEAN, false),
        unavailable_tree(SPARE),
    ]);
    let paths: Vec<String> = wip_rows_of(&model)
        .into_iter()
        .filter_map(|row| match row {
            GraphRow::Wip { worktree, .. } => Some(worktree.path),
            GraphRow::Commit(..) => None,
        })
        .collect();
    assert_eq!(paths.len(), 2);
    assert!(paths.contains(&CHECKOUT.to_owned()));
    assert!(paths.contains(&SPARE.to_owned()));
    assert!(!paths.contains(&LINKED.to_owned()));
}

#[test]
fn an_unavailable_worktree_without_a_head_keeps_a_row_without_a_node() {
    let mut model = loaded(3);
    model.set_wip(vec![unavailable_tree(SPARE)]);
    let wip = wip_rows_of(&model);
    assert_eq!(wip.len(), 1);
    let GraphRow::Wip { anchor, rail, .. } = &wip[0] else { unreachable!("filtered to WIP rows") };
    assert_eq!(*anchor, None);
    assert!(rail.segments.is_empty());
    assert_eq!(model.anchor_sha_at(0), None);
}

#[test]
fn the_history_job_warns_only_when_a_query_runs_over_a_limited_graph() {
    let mut full = GraphModel::default();
    let generation = full.begin_reload();
    issue(&mut full);
    full.apply(generation, Ok(page(SNAPSHOT, 0, DEFAULT_GRAPH_NODE_LIMIT as usize, true)));
    assert_eq!(full.status(), GraphStatus::Limited);
    assert_eq!(
        full.history_job_outcome("fix"),
        Some(JobOutcome::Warning(copy::HISTORY_SEARCH_LOADED_ONLY))
    );
    assert_eq!(full.history_job_outcome(""), Some(JobOutcome::Finished));
}
