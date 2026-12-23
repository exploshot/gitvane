use gitvane_gpui::atoms::{markdown_text, written_markdown};
use gpui::prelude::*;
use gpui::{Context, Render, TestAppContext, Window, div, px};

use crate::support::redraw;

const FILE: &str = "file-text";
const WRITTEN: &str = "written-text";
const SOURCE: &str = "first\nsecond\r\nthird";
const WIDTH_PX: f32 = 600.0;

struct Texts;

impl Render for Texts {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(WIDTH_PX))
            .child(div().debug_selector(|| FILE.to_owned()).child(markdown_text("file", SOURCE)))
            .child(
                div()
                    .debug_selector(|| WRITTEN.to_owned())
                    .child(written_markdown("written", SOURCE)),
            )
    }
}

#[test]
fn a_written_text_keeps_its_line_breaks_and_a_markdown_file_reflows() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| Texts);
    redraw(window);
    window.run_until_parked();
    redraw(window);

    let file = window.debug_bounds(FILE).expect("file text laid out").size.height;
    let written = window.debug_bounds(WRITTEN).expect("written text laid out").size.height;
    assert!(file > px(0.0));
    assert!(written > file * 2.5, "{written:?} against {file:?}");
}
