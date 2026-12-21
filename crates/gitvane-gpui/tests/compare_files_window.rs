use std::rc::Rc;

use gitvane_gpui::atoms::ActionHandler;
use gitvane_gpui::element_ids::compare_file_id;
use gitvane_gpui::model::{FileEntry, FileStats, StatusCode};
use gitvane_gpui::molecules::windowed_file_selector;
use gitvane_gpui::theme;
use gpui::prelude::*;
use gpui::{
    Context, IntoElement, Modifiers, Render, ScrollDelta, ScrollEvent, ScrollHandle, SharedString,
    TestAppContext, VisualTestContext, Window, div, point, px,
};

use crate::support;

const TOTAL_FILES: usize = 500;
const FAR_INDEX: usize = 495;
const VIEWPORT_ROWS: usize = 10;
const VIEWPORT_PX: f32 = VIEWPORT_ROWS as f32 * theme::ROW_H_DENSE_PX;
const CONTAINER_WIDTH_PX: f32 = 320.0;
const SCROLL_PIXELS: f32 = 100_000.0;
const HOST_SELECTOR: &str = "compare-files-window-host";

fn files() -> Vec<FileEntry> {
    (0..TOTAL_FILES)
        .map(|index| FileEntry {
            title: SharedString::from(format!("file-{index}.rs")),
            path: SharedString::from(format!("file-{index}.rs")),
            status: StatusCode::Modified,
            stats: FileStats::Pending,
            stats_reason: None,
        })
        .collect()
}

struct Host {
    files: Vec<FileEntry>,
    scroll: ScrollHandle,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let on_select: ActionHandler<usize> = Rc::new(|_, _| {});
        div()
            .flex()
            .flex_col()
            .w(px(CONTAINER_WIDTH_PX))
            .h(px(VIEWPORT_PX))
            .debug_selector(|| HOST_SELECTOR.to_owned())
            .child(windowed_file_selector(
                "compare-files-window-test",
                &self.scroll,
                &self.files,
                None,
                compare_file_id,
                std::convert::identity,
                &on_select,
                None,
            ))
    }
}

fn mount(cx: &mut TestAppContext) -> &mut VisualTestContext {
    let host = Host { files: files(), scroll: ScrollHandle::new() };
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    window
}

#[test]
fn compare_files_list_windows_far_rows_into_view_on_scroll() {
    let mut cx = TestAppContext::single();
    let window = mount(&mut cx);
    assert!(
        support::bounds(window, compare_file_id(0).to_string()).is_some(),
        "the first file is not inside the initial window"
    );
    assert!(
        support::bounds(window, compare_file_id(FAR_INDEX).to_string()).is_none(),
        "a far row is already rendered before any scrolling, windowing is not bounded"
    );
    let host_bounds = support::bounds(window, HOST_SELECTOR.to_owned()).expect("host bounds");
    window.simulate_mouse_move(host_bounds.center(), None, Modifiers::none());
    window.simulate_event(ScrollEvent {
        position: host_bounds.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-SCROLL_PIXELS))),
        ..ScrollEvent::default()
    });
    support::redraw(window);
    assert!(
        support::bounds(window, compare_file_id(FAR_INDEX).to_string()).is_some(),
        "scrolling past the old fixed row cap never reveals a far file row"
    );
}
