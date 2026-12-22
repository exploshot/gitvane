use std::cell::RefCell;
use std::rc::Rc;

use gitvane_gpui::element_ids::diff_context_selector;
use gitvane_gpui::model::{
    ContextDirection, ContextIntent, DiffEffect, DiffLayout, DiffModel, DiffRow, initial_gaps,
};
use gitvane_gpui::molecules::GapAction;
use gitvane_gpui::organisms::{
    CloseAction, DiffViewer, FocusAction, HunkStepAction, LayoutAction, diff_viewer,
};
use gitvane_gpui::theme;
use gpui::{
    Context, FocusHandle, IntoElement, ParentElement, Render, ScrollHandle, Styled, TestAppContext,
    VisualTestContext, Window, div, px,
};
use shared_errors::Error;
use shared_types::{
    DiffContext, DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, DiffTarget,
};

use crate::click_support;
use crate::support;

const FILE_LINES: u32 = 40;
const HUNK_START: u32 = 11;
const HUNK_LINES: u32 = 4;
const LEADING_GAP: u32 = HUNK_START - 1;
const TRAILING_START: u32 = HUNK_START + HUNK_LINES;
const TRAILING_GAP: u32 = FILE_LINES + 1 - TRAILING_START;
const GAP_ROWS: usize = 2;
const UNKNOWN_INDEX: usize = 99;
const VIEWPORT_PX: f32 = 400.0;

fn numbered(origin: DiffLineOrigin, number: u32) -> DiffLine {
    DiffLine {
        origin,
        old_lineno: Some(number),
        new_lineno: Some(number),
        content: format!("line {number}\n"),
        raw_content: Vec::new(),
    }
}

fn changed_file() -> DiffFile {
    let lines = (HUNK_START..TRAILING_START)
        .map(|number| numbered(DiffLineOrigin::Context, number))
        .collect();
    DiffFile {
        context: Some(DiffContext {
            id: "context".to_owned(),
            target: DiffTarget::WorkdirToIndex,
            old_path_bytes: Some(b"a.rs".to_vec()),
            new_path_bytes: Some(b"a.rs".to_vec()),
            old_line_count: FILE_LINES,
            new_line_count: FILE_LINES,
        }),
        context_unavailable_reason: None,
        old_path: Some("a.rs".to_owned()),
        new_path: Some("a.rs".to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks: vec![DiffHunk {
            selection: None,
            header: "@@ -11,4 +11,4 @@".to_owned(),
            old_start: HUNK_START,
            old_lines: HUNK_LINES,
            new_start: HUNK_START,
            new_lines: HUNK_LINES,
            lines,
        }],
    }
}

fn ready(layout: DiffLayout) -> DiffModel {
    let mut model = DiffModel::default();
    model.set_layout(layout);
    let generation = model.begin("abc1234");
    model.apply(generation, Ok(vec![changed_file()]));
    model
}

fn gap_rows(model: &DiffModel) -> Vec<(u32, bool, bool)> {
    model
        .visible(0..model.len())
        .iter()
        .filter_map(|row| match row {
            DiffRow::Gap(gap) => Some((gap.count, gap.allow_up, gap.allow_down)),
            _ => None,
        })
        .collect()
}

fn lines(first: u32, count: u32) -> Vec<DiffLine> {
    (first..first + count).map(|number| numbered(DiffLineOrigin::Context, number)).collect()
}

#[test]
fn every_gap_between_and_around_hunks_is_a_row() {
    let model = ready(DiffLayout::Unified);
    let expected = initial_gaps(&changed_file()).map(|gaps| gaps.len());
    assert_eq!(expected, Some(GAP_ROWS));
    assert_eq!(gap_rows(&model), vec![(LEADING_GAP, true, false), (TRAILING_GAP, false, true)]);
    assert_eq!(model.len(), 1 + GAP_ROWS + 1 + HUNK_LINES as usize);
    assert!(!model.has_expanded_context());
}

#[test]
fn a_file_without_a_context_snapshot_has_no_gap_rows() {
    let mut model = DiffModel::default();
    let generation = model.begin("abc1234");
    model.apply(generation, Ok(vec![DiffFile { context: None, ..changed_file() }]));
    assert_eq!(model.len(), 1 + 1 + HUNK_LINES as usize);
    assert!(gap_rows(&model).is_empty());
    assert!(model.begin_context(0, 0, ContextDirection::Up).is_err());
}

#[test]
fn expanding_down_requests_a_bounded_window_and_adds_context_rows() {
    let mut model = ready(DiffLayout::Unified);
    let before = model.len();
    assert!(model.begin_context(0, 0, ContextDirection::Down).is_err(), "leading gap has no down");
    let load = model.begin_context(0, 1, ContextDirection::Down).expect("trailing gap admits down");
    assert_eq!(load.request.count, theme::DIFF_CONTEXT_LINES_PER_REQUEST);
    assert_eq!(load.request.old_start, TRAILING_START);
    assert!(model.begin_context(0, 1, ContextDirection::Down).is_err(), "already loading");
    let outcome = model.apply_context(&load, Ok(lines(TRAILING_START, load.request.count)));
    assert_eq!(outcome, DiffEffect::Applied);
    assert_eq!(model.len(), before + theme::DIFF_CONTEXT_LINES_PER_REQUEST as usize);
    assert_eq!(gap_rows(&model)[1].0, TRAILING_GAP - theme::DIFF_CONTEXT_LINES_PER_REQUEST);
    assert!(model.has_expanded_context());
}

#[test]
fn expanding_up_takes_the_window_nearest_the_next_hunk() {
    let mut model = ready(DiffLayout::Unified);
    let load = model.begin_context(0, 0, ContextDirection::Up).expect("leading gap admits up");
    assert_eq!(load.request.count, LEADING_GAP);
    assert_eq!(load.request.old_start, 1);
    assert_eq!(model.apply_context(&load, Ok(lines(1, LEADING_GAP))), DiffEffect::Applied);
    assert_eq!(gap_rows(&model)[0].0, 0);
    assert!(model.begin_context(0, 0, ContextDirection::Up).is_err(), "nothing left");
}

#[test]
fn a_response_that_misses_the_requested_lines_is_refused_and_unlocks_the_gap() {
    let mut model = ready(DiffLayout::Unified);
    let before = model.len();
    let load = model.begin_context(0, 1, ContextDirection::Down).expect("gap admits the request");
    let outcome = model.apply_context(&load, Ok(lines(1, load.request.count)));
    assert!(matches!(outcome, DiffEffect::Failed(_)));
    assert_eq!(model.len(), before);
    assert!(model.begin_context(0, 1, ContextDirection::Down).is_ok(), "unlocked");
}

#[test]
fn refused_context_intents_return_a_typed_validation_error() {
    let mut model = ready(DiffLayout::Unified);
    let refusals = [
        model.begin_context(0, 0, ContextDirection::Down).err(),
        model.begin_context(0, UNKNOWN_INDEX, ContextDirection::Up).err(),
        model.begin_context(UNKNOWN_INDEX, 0, ContextDirection::Up).err(),
        model.less_context(0, UNKNOWN_INDEX).err(),
        model.less_context(UNKNOWN_INDEX, 0).err(),
    ];
    assert_eq!(refusals.iter().flatten().count(), refusals.len());
    assert!(refusals.iter().flatten().all(|error| matches!(error, Error::Validation { .. })));
}

#[test]
fn a_failed_read_surfaces_the_error_and_leaves_the_gap_unexpanded() {
    let mut model = ready(DiffLayout::Unified);
    let load = model.begin_context(0, 1, ContextDirection::Down).expect("gap admits the request");
    let failure = Error::Validation { reason: "boom".to_owned() };
    assert!(matches!(model.apply_context(&load, Err(failure)), DiffEffect::Failed(_)));
    assert!(!model.has_expanded_context());
}

#[test]
fn less_context_restores_one_gap_and_discards_its_pending_response() {
    let mut model = ready(DiffLayout::Unified);
    let pristine = model.len();
    let load = model.begin_context(0, 1, ContextDirection::Down).expect("gap admits the request");
    model.apply_context(&load, Ok(lines(TRAILING_START, load.request.count)));
    assert_ne!(model.len(), pristine);
    model.less_context(0, 1).expect("gap restores");
    assert_eq!(model.len(), pristine);
    let pending =
        model.begin_context(0, 1, ContextDirection::Down).expect("gap admits the request");
    model.less_context(0, 1).expect("gap restores");
    let late = model.apply_context(&pending, Ok(lines(TRAILING_START, pending.request.count)));
    assert_eq!(late, DiffEffect::Stale);
    assert_eq!(model.len(), pristine);
}

#[test]
fn less_all_restores_every_gap() {
    let mut model = ready(DiffLayout::Unified);
    let pristine = model.len();
    for (gap, direction) in [(0, ContextDirection::Up), (1, ContextDirection::Down)] {
        let load = model.begin_context(0, gap, direction).expect("gap admits the request");
        let first = load.request.old_start;
        model.apply_context(&load, Ok(lines(first, load.request.count)));
    }
    assert!(model.len() > pristine);
    assert!(model.has_expanded_context());
    model.less_all_context();
    assert_eq!(model.len(), pristine);
    assert!(!model.has_expanded_context());
}

#[test]
fn split_layout_shows_expanded_context_on_both_sides() {
    let mut model = ready(DiffLayout::Split);
    let load = model.begin_context(0, 1, ContextDirection::Down).expect("gap admits the request");
    model.apply_context(&load, Ok(lines(TRAILING_START, load.request.count)));
    let both = model
        .visible(0..model.len())
        .iter()
        .filter(|row| matches!(row, DiffRow::Split { old: Some(_), new: Some(_) }))
        .count();
    assert_eq!(both, HUNK_LINES as usize + load.request.count as usize);
}

struct GapHost {
    model: DiffModel,
    scroll: ScrollHandle,
    focus: FocusAction,
    close: CloseAction,
    close_focus: FocusHandle,
    context: GapAction,
}

impl Render for GapHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let hunk_step: HunkStepAction = Rc::new(|_, _| {});
        let props = DiffViewer {
            relation: None,
            model: &self.model,
            scroll: &self.scroll,
            hunk_action: None,
            line_action: None,
            range_action: None,
            composer: None,
            focused: false,
            on_focus: &self.focus,
            on_close: &self.close,
            close_focus: &self.close_focus,
            on_edit: None,
            tools: None,
            blame: None,
            on_context: &self.context,
            on_less_all: &self.focus,
            on_hunk_step: &hunk_step,
            on_wrap: &self.focus,
            dependencies: None,
            agent_markers: None,
            on_thread: None,
            tickets: None,
            review_mark: None,
        };
        let layout: LayoutAction = Rc::new(|_, _| {});
        div().h(px(VIEWPORT_PX)).flex().flex_col().child(diff_viewer(&props, &layout))
    }
}

type Recorded = Rc<RefCell<Vec<(usize, usize, ContextIntent)>>>;

fn mount<'a>(
    cx: &'a mut TestAppContext,
    model: DiffModel,
    recorded: &Recorded,
) -> &'a mut VisualTestContext {
    let sink = Rc::clone(recorded);
    let (_, window) = cx.add_window_view(move |_, cx| {
        let close_focus = cx.focus_handle();
        GapHost {
            model,
            scroll: ScrollHandle::new(),
            focus: Rc::new(|_| {}),
            close: Rc::new(|_, _| {}),
            close_focus,
            context: Rc::new(move |file, gap, intent, _| {
                sink.borrow_mut().push((file, gap, intent))
            }),
        }
    });
    support::redraw(window);
    window
}

fn down() -> ContextIntent {
    ContextIntent::Expand(ContextDirection::Down)
}

fn up() -> ContextIntent {
    ContextIntent::Expand(ContextDirection::Up)
}

#[test]
fn gap_rows_mount_only_the_directions_a_gap_allows_and_report_clicks() {
    let mut cx = TestAppContext::single();
    let recorded = Recorded::default();
    let window = mount(&mut cx, ready(DiffLayout::Unified), &recorded);
    let mounted = |window: &mut VisualTestContext, intent, gap| {
        support::bounds(window, diff_context_selector(intent, 0, gap)).is_some()
    };
    assert!(mounted(window, up(), 0));
    assert!(!mounted(window, down(), 0));
    assert!(!mounted(window, up(), 1));
    assert!(mounted(window, down(), 1));
    assert!(!mounted(window, ContextIntent::Less, 0));
    click_support::click(window, diff_context_selector(down(), 0, 1));
    click_support::click(window, diff_context_selector(up(), 0, 0));
    assert_eq!(*recorded.borrow(), vec![(0, 1, down()), (0, 0, up())]);
}

#[test]
fn an_expanded_gap_offers_less_context_and_the_all_shown_label() {
    let mut model = ready(DiffLayout::Unified);
    let load = model.begin_context(0, 0, ContextDirection::Up).expect("gap admits the request");
    model.apply_context(&load, Ok(lines(1, LEADING_GAP)));
    let mut cx = TestAppContext::single();
    let recorded = Recorded::default();
    let window = mount(&mut cx, model, &recorded);
    let less = diff_context_selector(ContextIntent::Less, 0, 0);
    assert!(support::bounds(window, less.clone()).is_some());
    assert!(support::bounds(window, diff_context_selector(up(), 0, 0)).is_none());
    click_support::click(window, less);
    assert_eq!(*recorded.borrow(), vec![(0, 0, ContextIntent::Less)]);
}
