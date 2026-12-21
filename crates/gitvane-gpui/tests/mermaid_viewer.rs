use std::cell::Cell;
use std::rc::Rc;

use gitvane_gpui::molecules::diagram_block;
use gpui::prelude::*;
use gpui::{Context, FocusHandle, Render, TestAppContext, Window, div};

use crate::{click_support::click, support::redraw};

const ID: &str = "diagram-test";
const EXPAND: &str = "diagram-test-expand";
const CLOSE: &str = "diagram-test-close";
const SOURCE: &str = "graph TD\n A --> B";

struct Host {
    focus: FocusHandle,
    clicks: Rc<Cell<usize>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.clicks.clone();
        div()
            .id("host")
            .size_full()
            .track_focus(&self.focus)
            .on_click(move |_, _, _| clicks.set(clicks.get() + 1))
            .child(diagram_block(ID, SOURCE))
    }
}

#[test]
fn expand_click_is_consumed_before_reaching_the_inline_frame() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let clicks = Rc::new(Cell::new(0));
    let observed = clicks.clone();
    let (_, window) = cx.add_window_view(move |_, cx| Host { focus: cx.focus_handle(), clicks });
    redraw(window);
    click(window, EXPAND.to_owned());
    redraw(window);
    assert!(window.debug_bounds(CLOSE).is_some());
    assert_eq!(observed.get(), 0);
}

#[test]
fn closing_the_viewer_restores_focus_and_allows_reopening() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) =
        cx.add_window_view(|_, cx| Host { focus: cx.focus_handle(), clicks: Rc::default() });
    redraw(window);
    let previous = host.read_with(window, |host, _| host.focus.clone());
    window.update(|window, cx| window.focus(&previous, cx));
    click(window, EXPAND.to_owned());
    redraw(window);
    assert_ne!(window.update(|window, cx| window.focused(cx)), Some(previous.clone()));
    click(window, CLOSE.to_owned());
    redraw(window);
    assert!(window.debug_bounds(CLOSE).is_none());
    assert_eq!(window.update(|window, cx| window.focused(cx)), Some(previous.clone()));
    click(window, EXPAND.to_owned());
    redraw(window);
    assert!(window.debug_bounds(CLOSE).is_some());
    window.simulate_keystrokes("escape");
    redraw(window);
    assert!(window.debug_bounds(CLOSE).is_none());
    assert_eq!(window.update(|window, cx| window.focused(cx)), Some(previous));
}
