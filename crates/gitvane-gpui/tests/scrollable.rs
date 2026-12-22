use gpui::prelude::*;
use gpui::{
    Context, Render, ScrollDelta, ScrollEvent, TestAppContext, Window, div, point, px, size,
};
use gpui_component::scroll::ScrollableElement;

use crate::support::redraw;

const VIEWPORT: &str = "both-axis-viewport";
const CONTENT: &str = "both-axis-content";
const VIEWPORT_WIDTH_PX: f32 = 120.0;
const VIEWPORT_HEIGHT_PX: f32 = 100.0;
const CONTENT_WIDTH_PX: f32 = 320.0;
const CONTENT_HEIGHT_PX: f32 = 360.0;
const WHEEL_STEP_PX: f32 = 50.0;

struct BothAxisScrollable;

impl Render for BothAxisScrollable {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(VIEWPORT_WIDTH_PX))
            .h(px(VIEWPORT_HEIGHT_PX))
            .debug_selector(|| VIEWPORT.to_owned())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .debug_selector(|| CONTENT.to_owned())
                    .child(div().w(px(CONTENT_WIDTH_PX)).h(px(CONTENT_HEIGHT_PX)).flex_none())
                    .overflow_scrollbar()
                    .id("both-axis-scrollable")
                    .scroll_bounce(false),
            )
    }
}

#[test]
fn both_axis_wheel_scroll_preserves_natural_content_size() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| BothAxisScrollable);
    redraw(window);

    let viewport = window.debug_bounds(VIEWPORT).expect("viewport laid out");
    assert_eq!(viewport.size, size(px(VIEWPORT_WIDTH_PX), px(VIEWPORT_HEIGHT_PX)));
    let before = window.debug_bounds(CONTENT).expect("content laid out");
    assert_eq!(before.origin, viewport.origin);

    window.simulate_event(ScrollEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-WHEEL_STEP_PX))),
        ..Default::default()
    });
    redraw(window);

    let vertical = window.debug_bounds(CONTENT).expect("content after vertical wheel");
    let natural_size = size(px(CONTENT_WIDTH_PX), px(CONTENT_HEIGHT_PX));
    assert_eq!(vertical.origin, before.origin + point(px(0.0), px(-WHEEL_STEP_PX)));
    assert_eq!(vertical.size, natural_size);
    assert_eq!(before.size, natural_size);
    assert!(vertical.size.width > viewport.size.width);
    assert!(vertical.size.height > viewport.size.height);

    window.simulate_event(ScrollEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(-WHEEL_STEP_PX), px(0.0))),
        ..Default::default()
    });
    redraw(window);

    let horizontal = window.debug_bounds(CONTENT).expect("content after horizontal wheel");
    assert_eq!(horizontal.origin, vertical.origin + point(px(-WHEEL_STEP_PX), px(0.0)));
    assert_eq!(horizontal.size, natural_size);
}
