use std::rc::Rc;
use std::sync::Arc;

use crate::support;

use gitvane_gpui::element_ids::review_thread_id;
use gitvane_gpui::model::{
    AnalysisState, DiffLayout, DraftPhase, OwnershipRows, PendingControls, ReviewRuns,
    ReviewSideTab, ReviewThread, ReviewThreadState, ReviewThreadsStatus, ThreadAnchor, ThreadBlock,
    ThreadColumn, ThreadDisplay, ThreadSlot, ThreadUi,
};
use gitvane_gpui::organisms::{ReviewSide, review_side_pane};
use gitvane_gpui::theme;
use gpui::prelude::*;
use gpui::{App, Context, ListAlignment, ListState, TestAppContext, Window, div, px};
use shared_types::DiffSide;

const LONG_REVIEW: usize = 200;

fn block(slot: Option<ThreadSlot>) -> ThreadBlock {
    ThreadBlock {
        id: 0,
        thread: Arc::new(ReviewThread {
            id: None,
            root_comment_id: None,
            can_reply: None,
            can_resolve: None,
            state: ReviewThreadState::Unresolved,
            location: "a.rs:3".into(),
            path: Some("a.rs".to_owned()),
            line: Some(3),
            outdated: false,
            anchor: slot.map(|slot| ThreadAnchor { path: "a.rs".to_owned(), slot }),
            hunk: None,
            hunk_emphases: Vec::new(),
            raw_original: None,
            comments: Vec::new(),
        }),
        open: true,
        grouped: false,
        rows: 4,
        truncated: false,
        view: ThreadDisplay::default(),
    }
}

fn line(side: DiffSide) -> Option<ThreadSlot> {
    Some(ThreadSlot::spanning(side, 3, 3))
}

#[test]
fn split_threads_stay_in_their_own_column() {
    assert_eq!(block(line(DiffSide::Old)).column(DiffLayout::Split), ThreadColumn::Old);
    assert_eq!(block(line(DiffSide::New)).column(DiffLayout::Split), ThreadColumn::New);
    assert_eq!(block(Some(ThreadSlot::File)).column(DiffLayout::Split), ThreadColumn::Full);
    assert_eq!(block(line(DiffSide::Old)).column(DiffLayout::Unified), ThreadColumn::Full);
    assert_eq!(block(line(DiffSide::New)).column(DiffLayout::Unified), ThreadColumn::Full);
}

struct ThreadsHost {
    threads: Vec<Arc<ReviewThread>>,
    thread_ui: ThreadUi,
    list: ListState,
    ownership: OwnershipRows,
}

impl Render for ThreadsHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let side = ReviewSide {
            tab: ReviewSideTab::Threads,
            threads: &self.threads,
            thread_ui: &self.thread_ui,
            list: &self.list,
            threads_status: ReviewThreadsStatus::Loaded,
            pending_review: None,
            confirming_pending_delete: false,
            pending_busy: false,
            pending_stale: false,
            checks: &[],
            checks_empty: "",
            check_runs: &[],
            now_seconds: 0,
            ci: None,
            pending: &[],
            pending_phase: DraftPhase::default(),
            pending_controls: PendingControls {
                recovery: None,
                discard_armed: false,
                busy: false,
                discardable: false,
            },
            pending_edit: None,
            analysis: None,
            group_files: &[],
            selected_file: None,
            analysis_state: &AnalysisState::Idle,
            ownership: &self.ownership,
            runs: &ReviewRuns::default(),
        };
        div().flex().size_full().child(review_side_pane(
            theme::REVIEW_SIDE_DEFAULT_WIDTH_PX,
            &side,
            div().into_any_element(),
            &(Rc::new(|_, _: &mut App| {}) as _),
        ))
    }
}

#[gpui::test]
fn an_off_screen_review_thread_is_not_rendered(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    support::install_shortcuts(cx);
    let thread = block(line(DiffSide::New)).thread;
    let (_, window) = cx.add_window_view(move |_, _| ThreadsHost {
        threads: vec![thread; LONG_REVIEW],
        thread_ui: ThreadUi::default(),
        list: ListState::new(0, ListAlignment::Top, px(theme::LIST_OVERDRAW_PX)).measure_all(),
        ownership: OwnershipRows::default(),
    });
    support::redraw(window);
    support::redraw(window);
    let row = |index| review_thread_id(index).to_string();
    assert!(support::bounds(window, row(0)).is_some());
    assert!(support::bounds(window, row(LONG_REVIEW - 1)).is_none());
}

#[test]
fn resolved_lfs_lines_have_no_anchors_marks_or_inline_threads() {
    use gitvane_gpui::model::{Anchoring, DiffEffect, DiffModel, DiffRow, LineAnchor, RangeSource};
    use shared_types::{DiffBlob, DiffLineOrigin, DiffTarget, LfsBlobStatus};

    let mut file = crate::diff_support::file(
        "a.rs",
        vec![shared_types::DiffHunk {
            selection: None,
            header: "@@ -1,2 +1,2 @@".to_owned(),
            old_start: 1,
            old_lines: 2,
            new_start: 1,
            new_lines: 2,
            lines: vec![
                crate::diff_support::numbered_line(DiffLineOrigin::Context, 1),
                crate::diff_support::numbered_line(DiffLineOrigin::Deletion, 2),
                crate::diff_support::numbered_line(DiffLineOrigin::Addition, 2),
            ],
        }],
    );
    file.new_blob = Some(DiffBlob {
        working: None,
        oid: Some("blob".to_owned()),
        bytes: 16,
        lfs: Some(LfsBlobStatus::Found { size: 16 }),
    });
    let thread = block(Some(ThreadSlot::spanning(DiffSide::New, 2, 2))).thread;
    let mark = thread.anchor.clone().unwrap();
    for layout in [DiffLayout::Unified, DiffLayout::Split] {
        let mut model = DiffModel::default();
        model.set_layout(layout);
        model.set_anchoring(Anchoring::Commenting);
        let generation = model.begin("review");
        assert_eq!(model.apply(generation, Ok(vec![file.clone()])), DiffEffect::Applied);
        model.set_threads(vec![Arc::clone(&thread)]);
        model.set_draft_marks(vec![mark.clone()]);
        model.set_revealed(Some(mark.clone()));
        let rows = model.visible(0..model.len());
        let lines: Vec<_> = rows
            .iter()
            .flat_map(|row| match row {
                DiffRow::Unified(view) => vec![view],
                DiffRow::Split { old, new } => old.iter().chain(new.iter()).collect(),
                _ => Vec::new(),
            })
            .collect();
        assert!(lines.len() >= 3);
        for view in lines {
            assert!(view.anchor.is_none());
            assert!(!model.draft_marked(view, None));
        }
        let hunk = rows.iter().position(|row| matches!(row, DiffRow::Hunk { .. })).unwrap();
        let thread_row = model.thread_row(0).unwrap();
        assert!(thread_row < hunk);
        let DiffRow::Thread { block, .. } = &rows[thread_row] else { panic!("thread row") };
        assert!(block.grouped);
        assert_eq!(block.column(layout), ThreadColumn::Full);
        assert!(
            rows[..thread_row]
                .iter()
                .any(|row| matches!(row, DiffRow::OutdatedHeading { count: 1 }))
        );
        assert!(model.range_lines(LineAnchor { file: 0, hunk: 0, index: 2 }).is_none());
        assert!(model.revert_operation(&DiffTarget::WorkdirToIndex, 0, 0).is_none());
        assert!(model.new_side_lines("a.rs", 2, 2).is_none());
        let jump = model.reveal_new_line("a.rs", 2).unwrap();
        assert!(matches!(model.visible(jump..jump + 1), [DiffRow::File(_)]));
    }
}
