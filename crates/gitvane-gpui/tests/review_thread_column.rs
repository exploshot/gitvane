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
