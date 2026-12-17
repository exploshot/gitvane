use std::rc::Rc;

use gitvane_gpui::atoms::AvatarSource;
use gitvane_gpui::element_ids::{DIFF_MARKER_SELECTOR, diff_line_selector};
use gitvane_gpui::model::{Before, BlameModel, DiffModel, LineAnchor};
use gitvane_gpui::molecules::{GapAction, IssueHover};
use gitvane_gpui::organisms::{
    BlameTools, CloseAction, DiffViewer, FocusAction, HunkStepAction, LayoutAction, diff_viewer,
};
use gitvane_gpui::theme;
use gpui::{
    Context, FocusHandle, IntoElement, ParentElement, Render, ScrollHandle, Styled, TestAppContext,
    VisualTestContext, Window, div, px,
};
use shared_types::{
    DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, FileBlame, FileBlameLine,
};

mod support;

const VIEWPORT_PX: f32 = 400.0;
const PATH: &str = "a.rs";
const HEAD: &str = "feedface";

fn blame() -> BlameModel {
    let mut model = BlameModel::default();
    let request = model.begin(Before { revision: HEAD.to_owned(), path: PATH.to_owned() });
    let line = FileBlameLine {
        number: 1,
        content: String::new(),
        sha: HEAD.to_owned(),
        original_path: PATH.to_owned(),
        original_line: 1,
        author: "Ada Lovelace".to_owned(),
        author_email: "ada@example.test".to_owned(),
        timestamp: 0,
        offset_minutes: 0,
        summary: "init".to_owned(),
        parent_sha: None,
        parent_path: None,
    };
    let file = FileBlame { revision: HEAD.to_owned(), path: PATH.to_owned(), lines: vec![line] };
    model.apply(request.generation, Ok(file), 0);
    model
}

fn diff() -> DiffModel {
    let line = DiffLine {
        origin: DiffLineOrigin::Addition,
        old_lineno: Some(1),
        new_lineno: Some(1),
        content: "fn a() {}\n".to_owned(),
        raw_content: Vec::new(),
    };
    let hunk = DiffHunk {
        selection: None,
        header: "@@ -1 +1 @@".to_owned(),
        old_start: 1,
        old_lines: 1,
        new_start: 1,
        new_lines: 1,
        lines: vec![line],
    };
    let file = DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some(PATH.to_owned()),
        new_path: Some(PATH.to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks: vec![hunk],
    };
    let mut model = DiffModel::default();
    let generation = model.begin("abc1234");
    model.apply(generation, Ok(vec![file]));
    model
}

struct ReviewHost {
    model: DiffModel,
    blame: BlameModel,
    scroll: ScrollHandle,
    focus: FocusAction,
    close: CloseAction,
    close_focus: FocusHandle,
    context: GapAction,
    with_blame: bool,
}

impl Render for ReviewHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let hunk_step: HunkStepAction = Rc::new(|_, _| {});
        let hover: IssueHover = Rc::new(|_, _, _, _| {});
        let picture_of = |_: &str| -> Option<AvatarSource> { None };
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
            blame: self.with_blame.then_some(BlameTools {
                revision: HEAD,
                on_blame: &self.focus,
                on_blame_hover: &hover,
                blame_highlight: None,
                blame: &self.blame,
                picture_of: &picture_of,
                scroll: &self.scroll,
            }),
            on_context: &self.context,
            on_less_all: &self.focus,
            on_hunk_step: &hunk_step,
            on_wrap: &self.focus,
            dependencies: None,
            agent_markers: None,
            on_thread: None,
            review_mark: None,
        };
        let layout: LayoutAction = Rc::new(|_, _| {});
        div().h(px(VIEWPORT_PX)).flex().flex_col().child(diff_viewer(&props, &layout))
    }
}

fn marker_offset(with_blame: bool) -> f32 {
    let mut cx = TestAppContext::single();
    let (_, window) = cx.add_window_view(move |_, cx| ReviewHost {
        model: diff(),
        blame: blame(),
        scroll: ScrollHandle::new(),
        focus: Rc::new(|_| {}),
        close: Rc::new(|_, _| {}),
        close_focus: cx.focus_handle().tab_stop(true),
        context: Rc::new(|_, _, _, _| {}),
        with_blame,
    });
    support::redraw(window);
    let line = LineAnchor { file: 0, hunk: 0, index: 0 };
    let row = support::bounds(window, diff_line_selector(line)).expect("line row");
    let marker = support::bounds(window, DIFF_MARKER_SELECTOR.to_owned()).expect("marker");
    f32::from(marker.origin.x - row.origin.x)
}

#[test]
fn the_review_diff_viewer_shows_the_blame_gutter_when_given_blame_tools() {
    let plain = marker_offset(false);
    let blamed = marker_offset(true);
    assert_eq!(blamed - plain, theme::BLAME_GUTTER_WIDTH_PX);
}
