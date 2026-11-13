use std::thread::sleep;
use std::time::Duration;

use gpui::VisualTestContext;

use crate::support::{bounds, redraw};

const ELEMENT_POLLS: usize = 200;
const ELEMENT_POLL_INTERVAL: Duration = Duration::from_millis(25);

pub fn click(cx: &mut VisualTestContext, selector: String) {
    let mut found = bounds(cx, selector.clone());
    for _ in 0..ELEMENT_POLLS {
        if found.is_some() {
            break;
        }
        sleep(ELEMENT_POLL_INTERVAL);
        redraw(cx);
        found = bounds(cx, selector.clone());
    }
    assert!(found.is_some(), "no element for {selector}");
    if let Some(found) = found {
        cx.simulate_click(found.center(), gpui::Modifiers::none());
    }
}
