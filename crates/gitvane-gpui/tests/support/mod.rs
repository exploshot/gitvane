use gpui::{Bounds, Pixels, VisualTestContext};

pub fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

pub fn bounds(cx: &mut VisualTestContext, selector: String) -> Option<Bounds<Pixels>> {
    let leaked: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(leaked)
}

pub fn click(cx: &mut VisualTestContext, selector: String) {
    let found = bounds(cx, selector.clone());
    assert!(found.is_some(), "no element for {selector}");
    if let Some(found) = found {
        cx.simulate_click(found.center(), gpui::Modifiers::none());
    }
}
