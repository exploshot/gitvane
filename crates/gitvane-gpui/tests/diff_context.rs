use gitvane_gpui::model::{
    ContextDirection, DiffEffect, DiffLayout, DiffModel, DiffRow, initial_gaps,
};
use gitvane_gpui::theme;
use shared_types::{
    DiffContext, DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, DiffTarget,
};

const FILE_LINES: u32 = 40;
const HUNK_START: u32 = 11;
const HUNK_LINES: u32 = 4;
const LEADING_GAP: u32 = HUNK_START - 1;
const TRAILING_START: u32 = HUNK_START + HUNK_LINES;
const TRAILING_GAP: u32 = FILE_LINES + 1 - TRAILING_START;
const GAP_ROWS: usize = 2;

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
        content_unchanged: false,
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
