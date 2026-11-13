use gpui::VisualTestContext;

use crate::support::bounds;

pub fn click(cx: &mut VisualTestContext, selector: String) {
    let found = bounds(cx, selector.clone());
    assert!(found.is_some(), "no element for {selector}");
    if let Some(found) = found {
        cx.simulate_click(found.center(), gpui::Modifiers::none());
    }
}
