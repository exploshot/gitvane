use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use gitvane_core::issue_references::ReferenceBinding;
use gitvane_gpui::atoms::visible_rows;
use gitvane_gpui::element_ids::{
    DETAIL_EMPTY_SELECTOR, DETAIL_HEADER_SELECTOR, DETAIL_MERGE_NOTE_SELECTOR,
    DETAIL_MISSING_SHA_SELECTOR, DETAIL_ROOT_NOTE_SELECTOR, detail_hash_copy_selector,
    detail_hash_reveal_selector,
};
use gitvane_gpui::model::times::relative_long;
use gitvane_gpui::model::{
    CommitHeader, DetailEffect, DetailModel, DetailRow, DetailStatus, DiffModel, FileLocation,
    GraphModel, SplitDrag, SplitLayout, SplitSide, Unavailable,
};
use gitvane_gpui::molecules::{
    CommitHeaderProps, HashAction, IssueHover, IssueOpen, commit_header,
};
use gitvane_gpui::organisms::{CommitDetail, DetailActions, DetailIntent, commit_detail};
use gitvane_gpui::{copy, theme};
use gpui::{Context, IntoElement, Render, ScrollHandle, TestAppContext, VisualTestContext, Window};
use shared_errors::Error;
use shared_types::{
    CommitNode, DiffFile, DiffFileStatus, DiffFileSummary, GraphLayoutRow, GraphPage,
    RepositoryUnavailableReason, Signature,
};

mod click_support;
mod support;

const HUGE_FILES: usize = 100_000;
const VIEWPORT_PX: f32 = 220.0;
const COMMITS: usize = 3;
const MIN_DISTINCT_PHRASES: usize = 5;
const SNAPSHOT: &str = "snapshot";
const NOW_SECONDS: i64 = 1_700_000_000 + 7_200;

fn sha(index: usize) -> String {
    format!("{:x}{:039}", index + 1, 0)
}

fn node(index: usize, parents: Vec<String>, body: Option<&str>) -> CommitNode {
    let signature = Signature {
        name: "Ada".to_owned(),
        email: "ada@example.com".to_owned(),
        timestamp: 1_700_000_000,
        offset_minutes: 60,
    };
    CommitNode {
        sha: sha(index),
        parents,
        author: signature.clone(),
        committer: signature,
        summary: format!("commit {index}"),
        body: body.map(str::to_owned),
    }
}

fn graph() -> GraphModel {
    let nodes = vec![
        node(0, vec![sha(1), sha(2)], Some("  why  \n")),
        node(1, vec![sha(2)], Some("   ")),
        node(2, Vec::new(), None),
    ];
    let layout = nodes
        .iter()
        .enumerate()
        .map(|(row, node)| GraphLayoutRow {
            sha: node.sha.clone(),
            row,
            lane: 0,
            edges: Vec::new(),
        })
        .collect();
    let mut model = GraphModel::default();
    model.begin_reload();
    let request = model.request().unwrap().unwrap();
    let page = GraphPage {
        snapshot_id: SNAPSHOT.to_owned(),
        refs: Vec::new(),
        nodes,
        layout,
        opening_rails: Vec::new(),
        open_lanes: Default::default(),
        next_cursor: None,
        has_more: false,
        truncation: None,
    };
    model.apply(request.generation, Ok(page));
    model
}

fn summary(path: &str, status: DiffFileStatus) -> DiffFileSummary {
    DiffFileSummary {
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        status,
        identity: None,
    }
}

fn header(model: &GraphModel, index: usize) -> CommitHeader {
    let (node, _) = model.detail(&sha(index)).unwrap();
    CommitHeader::new(node, NOW_SECONDS)
}

#[test]
fn selecting_a_graph_commit_yields_its_header_and_file_list() {
    let graph = graph();
    assert_eq!(graph.len(), COMMITS);
    let mut detail = DetailModel::default();
    assert_eq!(detail.status(), DetailStatus::Idle);
    let generation = detail.begin(header(&graph, 0));
    assert_eq!(detail.status(), DetailStatus::Loading);
    let files = vec![
        summary("a.rs", DiffFileStatus::Modified),
        DiffFileSummary {
            old_path: Some("old.rs".to_owned()),
            new_path: Some("new.rs".to_owned()),
            status: DiffFileStatus::Renamed,
            identity: None,
        },
    ];
    assert_eq!(detail.apply(generation, Ok(files)), DetailEffect::Applied);
    assert_eq!(detail.status(), DetailStatus::Ready);
    let shown = detail.header().unwrap();
    assert_eq!(shown.sha, sha(0));
    assert_eq!(shown.body.as_ref().map(|body| body.as_ref()), Some("why"));
    assert_eq!(shown.parents.len(), 2);
    assert_eq!(detail.len(), 2);
    let renamed = detail.file(1).unwrap();
    assert_eq!(renamed.title.as_ref(), "old.rs → new.rs");
    assert_eq!(renamed.status.label(), "Renamed");
}

#[test]
fn header_carries_identity_full_parents_and_relative_time() {
    let graph = graph();
    let headers: Vec<CommitHeader> = (0..COMMITS).map(|index| header(&graph, index)).collect();
    assert_eq!(headers.len(), graph.len());
    assert_eq!(headers[0].parents, vec![sha(1), sha(2)]);
    assert_eq!(headers[1].parents, vec![sha(2)]);
    assert!(headers[2].parents.is_empty());
    assert_eq!(headers[0].sha, sha(0));
    assert_eq!(headers[0].author.as_ref(), "Ada");
    assert_eq!(headers[0].initials.as_ref(), "AD");
    assert_eq!(headers[0].committed.as_ref(), "committed 2 hours ago");
    assert!(headers[1].body.is_none());
    assert!(graph.detail(&sha(COMMITS)).is_none());
}

#[test]
fn relative_long_picks_the_unit_and_singular_phrase() {
    let at = |elapsed: i64| relative_long(NOW_SECONDS, NOW_SECONDS - elapsed);
    let cases = [
        (0, "now"),
        (44, "now"),
        (45, "45 seconds ago"),
        (60, "1 minute ago"),
        (3_599, "59 minutes ago"),
        (3_600, "1 hour ago"),
        (86_399, "23 hours ago"),
        (86_400, "yesterday"),
        (172_800, "2 days ago"),
    ];
    let observed: Vec<String> = cases.iter().map(|(elapsed, _)| at(*elapsed)).collect();
    let distinct: HashSet<&String> = observed.iter().collect();
    assert!(distinct.len() >= MIN_DISTINCT_PHRASES);
    for ((_, expected), observed) in cases.iter().zip(&observed) {
        assert_eq!(observed, expected);
    }
}

#[test]
fn initials_cover_empty_single_and_multi_word_names() {
    let graph = graph();
    let (base, _) = graph.detail(&sha(0)).unwrap();
    let initials = |name: &str| {
        let mut named = base.clone();
        named.author.name = name.to_owned();
        CommitHeader::new(&named, NOW_SECONDS).initials.to_string()
    };
    let cases = [
        ("", copy::ANONYMOUS_INITIALS),
        ("   ", copy::ANONYMOUS_INITIALS),
        ("ada", "AD"),
        ("x", "X"),
        ("Ada Lovelace", "AL"),
        ("ada king lovelace", "AL"),
    ];
    let observed: Vec<String> = cases.iter().map(|(name, _)| initials(name)).collect();
    assert!(
        observed.iter().filter(|value| value.as_str() == copy::ANONYMOUS_INITIALS).count() >= 2
    );
    for ((_, expected), observed) in cases.iter().zip(&observed) {
        assert_eq!(observed, expected);
    }
}

#[test]
fn every_selection_change_clears_the_copied_hash() {
    let graph = graph();
    let mut detail = DetailModel::default();
    detail.begin(header(&graph, 0));
    detail.mark_copied(&sha(0));
    detail.mark_commit_missing(&sha(1));
    assert!(detail.copied().is_none());
    detail.begin(header(&graph, 0));
    detail.mark_copied(&sha(0));
    detail.reset();
    assert!(detail.copied().is_none());
    detail.begin(header(&graph, 0));
    detail.mark_copied(&sha(0));
    detail.mark_clock_failed();
    assert!(detail.copied().is_none());
}

#[test]
fn a_clock_failure_leaves_no_stale_header() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(&graph, 0));
    detail.mark_clock_failed();
    assert_eq!(detail.status(), DetailStatus::Failed);
    assert!(detail.header().is_none());
    assert_eq!(detail.apply(generation, Ok(Vec::new())), DetailEffect::Stale);
    assert_eq!(detail.status(), DetailStatus::Failed);
}

#[test]
fn copying_a_hash_is_remembered_until_the_next_commit_begins() {
    let graph = graph();
    let mut detail = DetailModel::default();
    assert!(detail.copied().is_none());
    detail.begin(header(&graph, 0));
    detail.mark_copied(&sha(1));
    assert_eq!(detail.copied(), Some(sha(1).as_str()));
    detail.begin(header(&graph, 1));
    assert!(detail.copied().is_none());
}

#[test]
fn hash_tooltips_join_explanation_reveal_and_sha() {
    assert_eq!(
        copy::hash_reveal_tooltip(Some(copy::HASH_MERGED_HINT), "abc"),
        format!("{}\n{}\nabc", copy::HASH_MERGED_HINT, copy::HASH_REVEAL)
    );
    assert_eq!(copy::hash_reveal_tooltip(None, "abc"), format!("{}\nabc", copy::HASH_REVEAL));
    assert_eq!(copy::hash_copy_tooltip("abc"), format!("{}\nabc", copy::HASH_COPY));
}

#[test]
fn missing_commit_is_an_explicit_unavailable_state() {
    let mut detail = DetailModel::default();
    detail.mark_commit_missing(&sha(1));
    assert_eq!(detail.missing_sha(), Some(sha(1).as_str()));
    assert_eq!(detail.status(), DetailStatus::Unavailable(Unavailable::Commit));
    assert!(detail.header().is_none());
    assert!(!Unavailable::Commit.line().is_empty());
    assert!(!Unavailable::Commit.detail().is_empty());
}

#[test]
fn unreadable_repository_is_unavailable_and_other_errors_fail() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let cases = [
        (
            Error::RepositoryNotFound { path: PathBuf::from("gone") },
            DetailStatus::Unavailable(Unavailable::Repository(
                RepositoryUnavailableReason::Missing,
            )),
        ),
        (
            Error::Validation { reason: "broken".to_owned() },
            DetailStatus::Unavailable(Unavailable::Repository(
                RepositoryUnavailableReason::InvalidRepository,
            )),
        ),
        (Error::Ipc { detail: "closed".to_owned() }, DetailStatus::Failed),
    ];
    for (error, expected) in cases {
        let generation = detail.begin(header(&graph, 0));
        let effect = detail.apply(generation, Err(error));
        assert_eq!(detail.status(), expected);
        assert_eq!(matches!(effect, DetailEffect::Failed(_)), expected == DetailStatus::Failed);
    }
}

#[test]
fn a_superseded_load_is_ignored() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let first = detail.begin(header(&graph, 0));
    let second = detail.begin(header(&graph, 1));
    assert_eq!(detail.apply(first, Ok(Vec::new())), DetailEffect::Stale);
    assert_eq!(detail.status(), DetailStatus::Loading);
    assert_eq!(detail.apply(second, Ok(Vec::new())), DetailEffect::Applied);
    assert!(detail.is_empty());
}

#[test]
fn file_window_stays_bounded_across_a_huge_file_list() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(&graph, 0));
    let files =
        (0..HUGE_FILES).map(|index| summary(&format!("f{index}.rs"), DiffFileStatus::Added));
    detail.apply(generation, Ok(files.collect()));
    assert_eq!(detail.len(), HUGE_FILES);
    let bound = (VIEWPORT_PX / theme::COMMIT_ROW_HEIGHT_PX).ceil() as usize
        + 2 * theme::COMMIT_OVERSCAN_ROWS
        + 1;
    let mut checked = 0;
    let mut offset = 0.0;
    while offset < HUGE_FILES as f32 * theme::COMMIT_ROW_HEIGHT_PX {
        let window = visible_rows(theme::COMMIT_ROW_HEIGHT_PX, offset, VIEWPORT_PX, detail.len());
        assert!(detail.visible_rows(window.clone()).len() <= bound);
        checked += 1;
        offset += theme::COMMIT_ROW_HEIGHT_PX * 997.0;
    }
    assert!(checked >= HUGE_FILES / 997);
    assert_eq!(detail.visible_rows(HUGE_FILES - 1..HUGE_FILES + 50).len(), 1);
}

#[test]
fn selecting_a_file_records_it_and_rejects_an_unknown_index() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(&graph, 0));
    detail.apply(generation, Ok(vec![summary("a.rs", DiffFileStatus::Added)]));
    assert!(detail.select(5).is_none());
    assert_eq!(detail.selected(), None);
    assert_eq!(detail.select(0).map(|file| file.title.to_string()), Some("a.rs".to_owned()));
    assert_eq!(detail.selected(), Some(0));
    let again = detail.begin(header(&graph, 1));
    assert_eq!(detail.selected(), None);
    assert_ne!(generation, again);
}

#[test]
fn diff_locates_the_header_row_of_a_selected_file() {
    let file = |path: &str| DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        status: DiffFileStatus::Modified,
        binary: true,
        old_blob: None,
        new_blob: None,
        hunks: Vec::new(),
    };
    let mut diff = DiffModel::default();
    let generation = diff.begin("abc1234");
    diff.apply(generation, Ok(vec![file("a.rs"), file("b.rs")]));
    assert_eq!(diff.len(), 4);
    assert_eq!(diff.locate_file("a.rs"), FileLocation::Row(0));
    assert_eq!(diff.locate_file("b.rs"), FileLocation::Row(2));
    assert_eq!(diff.locate_file("c.rs"), FileLocation::Missing);
}

#[test]
fn a_file_is_pending_while_the_diff_loads() {
    let mut diff = DiffModel::default();
    diff.begin("abc1234");
    assert_eq!(diff.locate_file("a.rs"), FileLocation::Pending);
}

#[test]
fn reset_returns_the_detail_to_idle_and_drops_in_flight_loads() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(&graph, 0));
    detail.reset();
    assert_eq!(detail.status(), DetailStatus::Idle);
    assert!(detail.header().is_none());
    assert_eq!(
        detail.apply(generation, Ok(vec![summary("a.rs", DiffFileStatus::Added)])),
        DetailEffect::Stale
    );
    assert!(detail.is_empty());
}

const TREE_PATHS: [&str; 5] =
    ["src/a/x.rs", "src/a/y.rs", "src/b/z.rs", "README.md", "deep/er/f.rs"];
const TREE_ROWS: usize = 9;
const SRC_DESCENDANTS: usize = 5;
const DRAG_ORIGIN_X: f32 = 500.0;
const DRAG_DELTA: f32 = 40.0;
const DRAG_OVERSHOOT: f32 = 10_000.0;

fn tree_detail() -> DetailModel {
    let graph = graph();
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(&graph, 0));
    let files = TREE_PATHS.iter().map(|path| summary(path, DiffFileStatus::Modified)).collect();
    detail.apply(generation, Ok(files));
    detail
}

fn labels(detail: &DetailModel) -> Vec<String> {
    detail
        .visible_rows(0..detail.row_count())
        .into_iter()
        .map(|row| match row {
            DetailRow::File { label, depth, .. } => format!("{depth}:{label}"),
            DetailRow::Directory { label, depth, collapsed, .. } => {
                format!("{depth}:{label}/{}", if collapsed { "closed" } else { "open" })
            }
        })
        .collect()
}

#[test]
fn list_mode_rows_are_the_flat_files() {
    let mut detail = tree_detail();
    assert!(!detail.is_tree());
    assert_eq!(detail.row_count(), TREE_PATHS.len());
    let rows = detail.visible_rows(0..detail.row_count());
    assert_eq!(rows.len(), TREE_PATHS.len());
    assert!(rows.iter().all(|row| matches!(row, DetailRow::File { depth: 0, .. })));
    detail.toggle_tree();
    detail.toggle_tree();
    assert_eq!(detail.row_count(), TREE_PATHS.len());
}

#[test]
fn tree_mode_nests_files_under_directories_and_folds_single_chains() {
    let mut detail = tree_detail();
    detail.toggle_tree();
    assert!(detail.is_tree());
    let shown = labels(&detail);
    assert_eq!(detail.row_count(), TREE_ROWS);
    assert_eq!(shown.len(), TREE_ROWS);
    assert_eq!(
        shown,
        [
            "0:deep/er/open",
            "1:f.rs",
            "0:src/open",
            "1:a/open",
            "2:x.rs",
            "2:y.rs",
            "1:b/open",
            "2:z.rs",
            "0:README.md",
        ]
    );
}

#[test]
fn collapsing_a_directory_hides_its_descendants() {
    let mut detail = tree_detail();
    detail.toggle_tree();
    detail.toggle_directory("src");
    let shown = labels(&detail);
    assert_eq!(shown.len(), TREE_ROWS - SRC_DESCENDANTS);
    assert!(shown.contains(&"0:src/closed".to_owned()));
    detail.toggle_directory("src");
    assert_eq!(detail.row_count(), TREE_ROWS);
}

#[test]
fn inspector_toggle_swaps_between_width_and_rail() {
    let mut layout = SplitLayout::new(SplitSide::Inspector);
    assert!(!layout.is_collapsed());
    let expanded = layout.rendered_width();
    layout.toggle();
    assert!(layout.is_collapsed());
    assert!(layout.rendered_width() < expanded);
    layout.toggle();
    assert_eq!(layout.rendered_width(), expanded);
}

#[test]
fn inspector_drag_grows_leftwards_and_clamps() {
    let origin = SplitLayout::new(SplitSide::Inspector).width();
    let drag = SplitDrag::begin(SplitSide::Inspector, DRAG_ORIGIN_X, origin);
    assert_eq!(drag.size_at(DRAG_ORIGIN_X - DRAG_DELTA), origin + DRAG_DELTA);
    assert!(drag.size_at(DRAG_ORIGIN_X + DRAG_OVERSHOOT) < origin);
    assert!(drag.size_at(DRAG_ORIGIN_X - DRAG_OVERSHOOT) > origin);
    let mut layout = SplitLayout::new(SplitSide::Inspector);
    layout.set_width(drag.size_at(DRAG_ORIGIN_X - DRAG_OVERSHOOT));
    assert!(layout.width() > origin);
    let sidebar = SplitDrag::begin(SplitSide::Sidebar, DRAG_ORIGIN_X, origin);
    assert_eq!(sidebar.size_at(DRAG_ORIGIN_X + DRAG_DELTA), origin + DRAG_DELTA);
}

#[test]
fn a_changed_file_without_a_usable_path_fails_the_detail_instead_of_borrowing_a_title() {
    let pathless = |old_path: Option<&str>, new_path: Option<&str>| DiffFileSummary {
        old_path: old_path.map(str::to_owned),
        new_path: new_path.map(str::to_owned),
        status: DiffFileStatus::Modified,
        identity: None,
    };
    let cases = [pathless(None, None), pathless(None, Some("")), pathless(Some("/"), None)];
    assert_eq!(cases.len(), 3);
    for case in cases {
        let graph = graph();
        let mut detail = DetailModel::default();
        let generation = detail.begin(header(&graph, 0));
        let effect =
            detail.apply(generation, Ok(vec![summary("ok.rs", DiffFileStatus::Added), case]));
        assert!(matches!(
            effect,
            DetailEffect::Failed(message) if message.contains(copy::DETAIL_PATH_MISSING)
        ));
        assert_eq!(detail.status(), DetailStatus::Failed);
        assert!(detail.is_empty());
    }
}

struct HeaderHost {
    header: CommitHeader,
}

impl Render for HeaderHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let action: HashAction = Rc::new(|_, _| {});
        let on_issue: IssueOpen = Rc::new(|_, _, _| {});
        let on_issue_hover: IssueHover = Rc::new(|_, _, _, _| {});
        commit_header(&CommitHeaderProps {
            header: &self.header,
            copied: None,
            on_reveal: &action,
            on_copy: &action,
            issue_binding: ReferenceBinding::default(),
            on_issue: &on_issue,
            on_issue_hover: &on_issue_hover,
        })
    }
}

fn mount_header(cx: &mut TestAppContext, header: CommitHeader) -> &mut VisualTestContext {
    let (_, window) = cx.add_window_view(move |_, _| HeaderHost { header });
    support::redraw(window);
    window
}

#[test]
fn the_root_note_shows_only_for_a_commit_without_parents() {
    let graph = graph();
    let notes: Vec<(bool, bool)> = (0..COMMITS)
        .map(|index| {
            let mut cx = TestAppContext::single();
            let window = mount_header(&mut cx, header(&graph, index));
            let root = support::bounds(window, DETAIL_ROOT_NOTE_SELECTOR.to_owned());
            let merge = support::bounds(window, DETAIL_MERGE_NOTE_SELECTOR.to_owned());
            (root.is_some(), merge.is_some())
        })
        .collect();
    assert_eq!(notes.len(), graph.len());
    assert_eq!(notes, [(false, true), (false, false), (true, false)]);
}

struct DetailHost {
    model: DetailModel,
    scroll: ScrollHandle,
    inspection_scroll: ScrollHandle,
    layout: SplitLayout,
    intents: Rc<RefCell<Vec<DetailIntent>>>,
}

impl Render for DetailHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let intents = Rc::clone(&self.intents);
        let actions = DetailActions {
            on_file: Rc::new(|_, _| {}),
            on_file_context: Rc::new(|_, _, _| {}),
            on_intent: Rc::new(move |intent, _| intents.borrow_mut().push(intent)),
            on_issue: Rc::new(|_, _, _| {}),
            on_issue_hover: Rc::new(|_, _, _, _| {}),
        };
        commit_detail(
            &CommitDetail {
                model: &self.model,
                scroll: &self.scroll,
                inspection_scroll: &self.inspection_scroll,
                layout: &self.layout,
                issue_binding: ReferenceBinding::default(),
                preview: None,
            },
            &actions,
        )
    }
}

fn mount_detail(
    cx: &mut TestAppContext,
    model: DetailModel,
) -> (&mut VisualTestContext, Rc<RefCell<Vec<DetailIntent>>>) {
    let intents = Rc::new(RefCell::new(Vec::new()));
    let host = DetailHost {
        model,
        scroll: ScrollHandle::new(),
        inspection_scroll: ScrollHandle::new(),
        layout: SplitLayout::new(SplitSide::Inspector),
        intents: Rc::clone(&intents),
    };
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    (window, intents)
}

fn ready_detail(graph: &GraphModel, index: usize) -> DetailModel {
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(graph, index));
    let files = vec![summary("a.rs", DiffFileStatus::Modified)];
    assert_eq!(detail.apply(generation, Ok(files)), DetailEffect::Applied);
    assert_eq!(detail.status(), DetailStatus::Ready);
    detail
}

#[test]
fn the_hash_action_dispatches_copy_hash_with_the_full_sha() {
    let graph = graph();
    let mut cx = TestAppContext::single();
    let (window, intents) = mount_detail(&mut cx, ready_detail(&graph, 1));
    assert!(support::bounds(window, DETAIL_HEADER_SELECTOR.to_owned()).is_some());
    assert!(intents.borrow().is_empty());
    click_support::click(window, detail_hash_copy_selector(&sha(1)));
    assert_eq!(*intents.borrow(), vec![DetailIntent::CopyHash(sha(1))]);
}

#[test]
fn the_parent_row_dispatches_navigate_with_the_parent_sha() {
    let graph = graph();
    let mut cx = TestAppContext::single();
    let (window, intents) = mount_detail(&mut cx, ready_detail(&graph, 1));
    assert!(intents.borrow().is_empty());
    click_support::click(window, detail_hash_reveal_selector(&sha(2)));
    assert_eq!(*intents.borrow(), vec![DetailIntent::Navigate(sha(2))]);
}

#[test]
fn the_idle_detail_renders_the_clock_notice_without_a_missing_sha() {
    let mut cx = TestAppContext::single();
    let model = DetailModel::default();
    assert_eq!(model.status(), DetailStatus::Idle);
    let (window, intents) = mount_detail(&mut cx, model);
    assert!(support::bounds(window, DETAIL_EMPTY_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, DETAIL_MISSING_SHA_SELECTOR.to_owned()).is_none());
    assert!(support::bounds(window, DETAIL_HEADER_SELECTOR.to_owned()).is_none());
    assert!(intents.borrow().is_empty());
}

#[test]
fn a_missing_commit_renders_the_clock_notice_with_its_sha() {
    let mut cx = TestAppContext::single();
    let mut model = DetailModel::default();
    model.mark_commit_missing(&sha(COMMITS));
    assert_eq!(model.status(), DetailStatus::Unavailable(Unavailable::Commit));
    assert_eq!(model.missing_sha(), Some(sha(COMMITS).as_str()));
    let (window, _) = mount_detail(&mut cx, model);
    assert!(support::bounds(window, DETAIL_EMPTY_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, DETAIL_MISSING_SHA_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, DETAIL_HEADER_SELECTOR.to_owned()).is_none());
}
